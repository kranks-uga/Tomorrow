// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    pmm,
    process::{OpenFile, Process, PERM_READ, PERM_WRITE},
    scheduler,
};

// Linux x86-64 syscall numbers
pub const SYS_READ: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_OPEN: u64 = 2;
pub const SYS_CLOSE: u64 = 3;
pub const SYS_ACCESS: u64 = 21;
pub const SYS_YIELD: u64 = 24;
pub const SYS_EXIT: u64 = 60;
pub const SYS_CHMOD: u64 = 90;

const O_RDONLY: u64 = 0;
const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
const O_ACCMODE: u64 = 3; // маска двух младших бит
const EACCES: u64 = 13;

/// Битовая маска разрешённых syscall-ов. u128, а не u64: Linux-номер
/// `chmod` = 90 не помещается в 64-битную маску.
pub const SYSCALL_MASK: u128 = (1u128 << SYS_READ)
    | (1u128 << SYS_WRITE)
    | (1u128 << SYS_OPEN)
    | (1u128 << SYS_CLOSE)
    | (1u128 << SYS_ACCESS)
    | (1u128 << SYS_YIELD)
    | (1u128 << SYS_EXIT)
    | (1u128 << SYS_CHMOD);

/// Вершина ядерного стека для syscall-обработчика.
/// Экспортируется в syscall_entry.s через #[no_mangle].
#[no_mangle]
pub static mut SYSCALL_KERNEL_RSP: u64 = 0;

/// Отложенный запрос переключения. `sys_yield` не переключается сам: внутри
/// обработчика нет user RIP/RSP, а syscall-стек общий на все процессы.
/// Флаг проверяет `syscall_entry.s` сразу после возврата из обработчика —
/// там user-фрейм ещё цел, и `syscall_reschedule` может его сохранить.
#[no_mangle]
pub static mut RESCHED_PENDING: u8 = 0;

/// Раскладка стека `syscall_entry.s` в момент возврата из `syscall_handler`.
/// Поля идут в порядке push (r15 лежит выше всех, rsp — ниже всех).
#[repr(C)]
pub struct SyscallFrame {
    r15: u64,
    r14: u64,
    r13: u64,
    r12: u64,
    rbp: u64,
    rbx: u64,
    rip: u64,
    rflags: u64,
    rsp: u64,
}

/// Сохранить user-контекст текущего процесса из syscall-фрейма и переключиться
/// на следующий. Вызывается из `syscall_entry.s` (см. `RESCHED_PENDING`),
/// поэтому не возвращается: уходит в ring-3 через `resume_context`.
///
/// Syscall-стек после этого брошен — и это нормально: процесс продолжит с
/// user RIP (адреса после `syscall`), а не внутри ядра. Следующий syscall
/// снова начнёт с вершины `SYSCALL_KERNEL_RSP`.
#[no_mangle]
pub unsafe extern "C" fn syscall_reschedule(frame: *const SyscallFrame) -> ! {
    let f = &*frame;
    let current = scheduler::SCHEDULER.current;

    if let Some(p) = scheduler::SCHEDULER.processes[current].as_mut() {
        p.context.rax = 0; // yield возвращает 0
        p.context.rbx = f.rbx;
        p.context.rbp = f.rbp;
        p.context.r12 = f.r12;
        p.context.r13 = f.r13;
        p.context.r14 = f.r14;
        p.context.r15 = f.r15;
        p.context.rip = f.rip;
        p.context.rflags = f.rflags;
        p.context.rsp = f.rsp;
        p.context.cs = 0x23; // user code | RPL=3
        p.context.ss = 0x1B; // user data | RPL=3

        // caller-saved регистры обработчик уже испортил — по ABI пользователь
        // не вправе на них рассчитывать. Обнуляем, чтобы не тащить мусор.
        p.context.rcx = 0;
        p.context.rdx = 0;
        p.context.rsi = 0;
        p.context.rdi = 0;
        p.context.r8 = 0;
        p.context.r9 = 0;
        p.context.r10 = 0;
        p.context.r11 = 0;
    }

    // Если других Running нет — возвращаемся в тот же процесс (yield без
    // соперников = просто выход из syscall).
    let next = (*(&raw const scheduler::SCHEDULER))
        .next_running()
        .unwrap_or(current);
    scheduler::SCHEDULER.current = next;

    // Старый процесс больше не current: можно вернуть его страницы и закрыть
    // его fd (drop Arc). Делаем это до resume_context — прерывания ещё выключены,
    // а CR3 переключится в самом resume_context.
    (&raw mut scheduler::SCHEDULER).as_mut().unwrap().reap();

    let p = scheduler::SCHEDULER.processes[next].as_ref().unwrap();
    (&raw mut crate::tss::TSS).as_mut().unwrap().rsp0 = p.kernel_stack;

    scheduler::resume_context(&p.context as *const _)
}

const MSR_STAR: u32 = 0xC0000081;
const MSR_LSTAR: u32 = 0xC0000082;
const MSR_SYSCALL_MASK: u32 = 0xC0000084;

// Номера ошибок
const EPERM: u64 = 1;
const EFAULT: u64 = 14;
const ENOENT: u64 = 2;
const ESRCH: u64 = 3;
const EBADF: u64 = 9;
const EINVAL: u64 = 22;
const EMFILE: u64 = 24;
const EFBIG: u64 = 27;
const ENAMETOOLONG: u64 = 36;
const ENOSYS: u64 = 38;

/// Предел размера fd-таблицы процесса (включая 0/1/2).
const MAX_FDS: usize = 16;
/// fd 0/1/2 зарезервированы под консоль, файлы выдаются с 3.
const FIRST_FILE_FD: usize = 3;

unsafe fn write_msr(msr: u32, value: u64) {
    let low = value as u32;
    let high = (value >> 32) as u32;
    core::arch::asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") low,
        in("edx") high,
    );
}

extern "C" {
    fn syscall_entry();
}

pub fn init() {
    unsafe {
        // Выделяем отдельную страницу для ядерного стека syscall-обработчика.
        // Адресуем через identity map (phys==virt), а НЕ через higher-half:
        // higher-half покрывает лишь первые 2 MB → стек за этой границей даёт #PF/#DF.
        let page = pmm::alloc();
        SYSCALL_KERNEL_RSP = page + 4096; // вершина страницы

        // Включаем SCE бит в EFER
        core::arch::asm!(
            "mov ecx, 0xC0000080",
            "rdmsr",
            "or eax, 1",
            "wrmsr",
            out("eax") _,
            out("edx") _,
            out("ecx") _,
        );

        // LSTAR — адрес обработчика
        write_msr(MSR_LSTAR, syscall_entry as *const () as u64);

        // STAR: [47:32]=0x0008 — SYSCALL грузит kernel CS=0x08, SS=0x10.
        // [63:48]=0x0013 — на SYSRET: user CS=base+16=0x23, user SS=base+8=0x1B.
        // RPL=3 зашит в саму базу: Intel при SYSRET принудительно делает |3,
        // а AMD берёт SS как есть — с базой 0x0010 там получался SS=0x18 (RPL 0),
        // и первый же iretq таймера обратно в этот процесс падал в #GP(0x18).
        // Раскладка GDT: 0x08 kCS, 0x10 kSS, 0x18 uSS, 0x20 uCS.
        write_msr(MSR_STAR, 0x0013_0008_0000_0000);

        // SYSCALL_MASK — сбрасывает IF при входе
        write_msr(MSR_SYSCALL_MASK, 0x200);
    }
}

fn syscall_exists(nr: u64) -> bool {
    matches!(
        nr,
        SYS_READ
            | SYS_WRITE
            | SYS_OPEN
            | SYS_CLOSE
            | SYS_ACCESS
            | SYS_YIELD
            | SYS_EXIT
            | SYS_CHMOD
    )
}

#[no_mangle]
pub unsafe extern "C" fn syscall_handler(
    nr: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    _arg4: u64,
    _arg5: u64,
) -> u64 {
    if !syscall_exists(nr) {
        // Первый шаг трека F: по serial-логу сразу видно, какой вызов просит
        // Linux-бинарь. Печатать дешевле, чем искать вслепую.
        crate::sprintln!("unknown syscall {}", nr);
        return err(ENOSYS);
    }
    if !syscall_allowed(nr) {
        return err(EPERM);
    }
    match nr {
        SYS_WRITE => sys_write(arg1, arg2 as *const u8, arg3),
        SYS_READ => sys_read(arg1, arg2, arg3),
        SYS_OPEN => sys_open(arg1, arg2, arg3),
        SYS_CLOSE => sys_close(arg1),
        SYS_ACCESS => sys_access(arg1, arg2, arg3),
        SYS_EXIT => sys_exit(arg1),
        SYS_YIELD => sys_yield(),
        SYS_CHMOD => sys_chmod(arg1, arg2, arg3),
        _ => err(ENOSYS),
    }
}

fn user_range_ok(p: &Process, ptr: u64, len: u64) -> bool {
    let Some(ptr_end) = ptr.checked_add(len) else {
        return false;
    };

    for &(start, end) in p.user_regions.iter() {
        if start <= ptr && ptr_end <= end {
            return true;
        }
    }
    false
}

/// Скопировать путь из user-памяти в буфер ядра.
///
/// Все проверки длины/диапазона собраны в одном месте, чтобы open/access/chmod
/// не расходились в том, какие указатели они считают допустимыми.
unsafe fn user_path(
    p: &Process,
    ptr: u64,
    len: u64,
) -> Result<[u8; crate::ramfs::MAX_PATH], u64> {
    if len == 0 {
        return Err(err(EINVAL));
    }
    if len > crate::ramfs::MAX_PATH as u64 {
        return Err(err(ENAMETOOLONG));
    }
    if !user_range_ok(p, ptr, len) {
        return Err(err(EFAULT));
    }

    let src = core::slice::from_raw_parts(ptr as *const u8, len as usize);
    let mut buf = [0u8; crate::ramfs::MAX_PATH];
    buf[..src.len()].copy_from_slice(src);
    Ok(buf)
}

/// Проверяет `Process::syscall_mask` текущего процесса — бит `nr` должен быть
/// установлен, иначе syscall запрещён. Маска заполняется при создании
/// процесса (см. process.rs), но раньше ничем не проверялась.
unsafe fn syscall_allowed(nr: u64) -> bool {
    match &scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current] {
        Some(p) if nr < 128 => (p.syscall_mask >> nr) & 1 != 0,
        _ => false,
    }
}

unsafe fn sys_write(fd: u64, buf: *const u8, len: u64) -> u64 {
    let fd = fd as usize;
    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    if fd >= p.fds.len() {
        return err(EBADF);
    }

    if !user_range_ok(p, buf as u64, len) {
        return err(EFAULT);
    }
    let src = core::slice::from_raw_parts(buf, len as usize);

    // stdout/stderr. Вывод идёт через шелл, а не напрямую в консоль: иначе он
    // вклинивается в набираемую строку ввода (см. shell::program_output).
    if fd == 1 || fd == 2 {
        crate::shell::program_output(src);
        return len;
    }

    let Some(f) = p.fds[fd].as_mut() else {
        return err(EBADF);
    };
    if f.perms & PERM_WRITE == 0 {
        return err(EBADF);
    }

    let Some(end) = f.inode.write_at(f.offset, src) else {
        return err(EFBIG);
    };
    f.offset = end;
    len
}

fn err(e: u64) -> u64 {
    (-(e as i64)) as u64
}

unsafe fn sys_open(path_ptr: u64, path_len: u64, flags: u64) -> u64 {
    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    // O_CREAT и прочие биты пока не поддерживаем — лучше явно отказать, чем молча игнорировать.
    if flags & !O_ACCMODE != 0 {
        return err(EINVAL);
    }
    let need: u16 = match flags & O_ACCMODE {
        O_RDONLY => PERM_READ,
        O_WRONLY => PERM_WRITE,
        O_RDWR => PERM_READ | PERM_WRITE,
        _ => return err(EINVAL),
    };

    let name_buf = match user_path(p, path_ptr, path_len) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let name = &name_buf[..path_len as usize];

    // Grant проверяется ДО lookup: иначе по ENOENT/EACCES процесс без прав
    // мог бы узнать, какие файлы существуют. Берём perms (u16, Copy), а не &Grant,
    // чтобы не держать заимствование p.grants при push в p.fds.
    let granted = p
        .grants
        .iter()
        .find(|g| g.name.as_bytes() == name)
        .map_or(0, |g| g.perms);
    if granted & need != need {
        return err(EACCES);
    }

    let Some(inode) = crate::ramfs::lookup(name) else {
        return err(ENOENT);
    };

    // DAC: grant разрешает процессу «назвать» файл, но не отменяет rwx.
    // Проверка идёт после lookup — существование уже не секрет, grant пройден.
    if !crate::perm::allowed(
        inode.mode(),
        inode.uid(),
        inode.gid(),
        p.uid,
        p.gid,
        need,
    ) {
        return err(EACCES);
    }

    let file = OpenFile {
        inode,
        offset: 0,
        perms: need,
    };

    // Первый свободный слот начиная с 3, иначе — растим таблицу до MAX_FDS.
    if let Some(fd) = (FIRST_FILE_FD..p.fds.len()).find(|&i| p.fds[i].is_none()) {
        p.fds[fd] = Some(file);
        return fd as u64;
    }
    if p.fds.len() >= MAX_FDS {
        return err(EMFILE);
    }
    p.fds.push(Some(file));
    (p.fds.len() - 1) as u64
}

/// access(path, len, mode) — проверить права, не открывая файл.
///
/// `mode`: R_OK=4, W_OK=2, X_OK=1, F_OK=0 — как в Linux. Это единственное
/// место, где сейчас реально проверяется бит `x` (exec появится в треке C).
unsafe fn sys_access(path_ptr: u64, path_len: u64, mode: u64) -> u64 {
    if mode & !0o7 != 0 {
        return err(EINVAL);
    }
    let need = mode as u16;

    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    let name_buf = match user_path(p, path_ptr, path_len) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let name = &name_buf[..path_len as usize];

    // Capability-слой. F_OK (need == 0) тоже требует grant: иначе процесс
    // мог бы перебирать имена и узнавать, какие файлы существуют.
    let granted = p
        .grants
        .iter()
        .find(|g| g.name.as_bytes() == name)
        .map_or(0, |g| g.perms);
    if granted == 0 || granted & need != need {
        return err(EACCES);
    }

    let Some(inode) = crate::ramfs::lookup(name) else {
        return err(ENOENT);
    };
    if !crate::perm::allowed(
        inode.mode(),
        inode.uid(),
        inode.gid(),
        p.uid,
        p.gid,
        need,
    ) {
        return err(EACCES);
    }
    0
}

/// chmod(path, len, mode) — сменить rwx-режим. Менять может владелец или root.
unsafe fn sys_chmod(path_ptr: u64, path_len: u64, mode: u64) -> u64 {
    if mode & !0o777 != 0 {
        return err(EINVAL);
    }

    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    let name_buf = match user_path(p, path_ptr, path_len) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let name = &name_buf[..path_len as usize];

    // Сначала grant (любой): без него процесс не должен даже узнать,
    // существует ли файл. Потом lookup и проверка владельца.
    let granted = p
        .grants
        .iter()
        .find(|g| g.name.as_bytes() == name)
        .map_or(0, |g| g.perms);
    if granted == 0 {
        return err(EACCES);
    }

    let Some(inode) = crate::ramfs::lookup(name) else {
        return err(ENOENT);
    };
    if p.uid != 0 && p.uid != inode.uid() {
        return err(EPERM);
    }

    inode.set_mode(mode as u16);
    0
}

unsafe fn sys_read(fd: u64, buf: u64, len: u64) -> u64 {
    let fd = fd as usize;
    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    if fd >= p.fds.len() {
        return err(EBADF);
    }

    if !user_range_ok(p, buf, len) {
        return err(EFAULT);
    }

    let Some(f) = p.fds[fd].as_mut() else {
        return err(EBADF);
    };
    if f.perms & PERM_READ == 0 {
        return err(EBADF);
    }

    let dst = core::slice::from_raw_parts_mut(buf as *mut u8, len as usize);
    let n = f.inode.read_at(f.offset, dst);
    f.offset += n;
    n as u64
}

unsafe fn sys_close(fd: u64) -> u64 {
    let fd = fd as usize;
    let Some(p) = scheduler::SCHEDULER.processes[scheduler::SCHEDULER.current].as_mut() else {
        return err(ESRCH);
    };
    if fd >= p.fds.len() {
        return err(EBADF);
    }
    if p.fds[fd].is_none() {
        return err(EBADF);
    }

    p.fds[fd] = None;
    0
}

unsafe fn sys_exit(_code: u64) -> u64 {
    let current = scheduler::SCHEDULER.current;
    if let Some(p) = scheduler::SCHEDULER.processes[current].as_mut() {
        p.state = crate::process::ProcessState::Dead;
    } else {
        return 0;
    }

    // Если есть куда переключиться — просим syscall_entry сделать это сразу.
    // В syscall_reschedule после смены current процесс будет отдан в reap(),
    // и его стек/таблицы страниц вернутся в PMM.
    if (&raw const scheduler::SCHEDULER)
        .as_ref()
        .unwrap()
        .next_running()
        .is_some()
    {
        RESCHED_PENDING = 1;
        return 0;
    }

    // Один завершающийся процесс — переключаться некуда. Остаёмся в ядре с
    // включёнными прерываниями: шелл живёт в IRQ, а reap всё равно пропустит
    // текущий процесс, пока он занимает свой kernel-стек.
    core::arch::asm!("sti");
    loop {
        core::arch::asm!("hlt");
    }
}

unsafe fn sys_yield() -> u64 {
    // Переключение выполнит syscall_entry.s после возврата из обработчика:
    // здесь нет user RIP/RSP, а syscall-стек общий на все процессы.
    RESCHED_PENDING = 1;
    0
}
