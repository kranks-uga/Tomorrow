// SPDX-License-Identifier: GPL-3.0-or-later
use crate::pml4;
use crate::pmm;
use crate::ramfs::Inode;
use crate::scheduler::Context;
use crate::vmm::PAGE_SIZE;
use crate::vmm::PAGE_USER;
use crate::vmm::PAGE_WRITABLE;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Сколько страниц кода мапится процессу. Демо-программы — функции ядра
/// короче 4 КБ, но могут начинаться у конца страницы → нужно две.
const CODE_PAGES: u64 = 2;

// Права rwx
pub const PERM_EXEC: u16 = crate::perm::X; // 1
pub const PERM_WRITE: u16 = crate::perm::W; // 2
pub const PERM_READ: u16 = crate::perm::R; // 4

pub struct Grant {
    pub name: String,
    pub perms: u16,
}

#[derive(PartialEq)]
pub enum ProcessState {
    Running,
    Blocked,
    Dead,
}

pub struct Process {
    pub pid: u64,
    pub syscall_mask: u128,
    pub domain: u8,
    pub token: u64,
    pub uid: u32,
    pub gid: u32,
    pub state: ProcessState,
    pub kernel_stack: u64,
    pub user_regions: [(u64, u64); 2],
    // Базовые ФИЗИЧЕСКИЕ адреса страниц от pmm::alloc — reap() возвращает
    // их в PMM явно. kernel_stack/user_stack в структуре — вершины (virt),
    // освобождать по ним нельзя; user-стек НЕ ищется через PML4.
    pub kernel_stack_phys: u64,
    pub user_stack_phys: u64,
    pub pml4_phys: u64,
    pub context: Context,
    pub fds: Vec<Option<OpenFile>>,
    pub grants: Vec<Grant>,
}

pub struct OpenFile {
    pub perms: u16,
    pub inode: Arc<Inode>,
    pub offset: usize,
}

impl Process {
    pub fn new(
        pid: u64,
        syscall_mask: u128,
        domain: u8,
        entry: u64,
        grants: Vec<Grant>,
        uid: u32,
        gid: u32,
    ) -> Self {
        let stack = unsafe { pmm::alloc() };
        let user_stack_phys = unsafe { pmm::alloc() };

        const KERNEL_VIRT: u64 = 0xFFFF800000000000;
        // Стек ядра адресуем через identity map (phys==virt, 0-1TB RW supervisor),
        // НЕ через higher-half: higher-half в boot.s покрывает лишь первые 2 MB,
        // а страницы стека после аллокаций xHCI уходят за эту границу → #PF/#DF.
        // (TSS-стек в main.rs тоже физический — здесь приводим к тому же инварианту.)
        let stack_top = (stack + 4096) & !0xF;

        // user stack маппим с флагом USER.
        // Адрес за пределами identity-map (0-1TB покрыта large pages):
        // pml4[2] пустой → vmm::map создаст нормальные 4KB таблицы.
        // У процесса свой PML4, поэтому адрес одинаков у всех процессов.
        let user_stack_virt: u64 = 0x0000_0100_0000_0000;

        let fn_phys = (entry - KERNEL_VIRT) & !0xFFF;
        let fn_offset = entry & 0xFFF;
        // 0x400000 попадает в 1GB large page boot-таблицы (pml4[0]),
        // vmm не может создать 4KB внутри неё — берём pml4[4] (свободен).
        let user_code_virt: u64 = 0x0000_0200_0000_0000;

        // user_stack_top теперь указывает на верхушку этой страницы
        let user_stack_top = user_stack_virt + 4096;

        // Своё адресное пространство: отдельный PML4 на процесс.
        let proc_pml4_phys = unsafe { pmm::alloc() };
        if proc_pml4_phys == 0 {
            panic!("Process: out of memory for PML4");
        }

        unsafe {
            let proc_pml4 = proc_pml4_phys as *mut crate::vmm::PageTable;
            core::ptr::write_bytes(proc_pml4 as *mut u8, 0, 4096);

            // Ядерные записи должны пережить смену CR3: identity map
            // (0-1TB) нужен PMM/стекам/heap, higher-half — коду и данным
            // ядра. PML4[256] — это 0xFFFF_8000_0000_0000, а не 511.
            let kernel_pml4 = &pml4 as *const _ as *const crate::vmm::PageTable;
            for idx in [0usize, 1, 256] {
                (*proc_pml4).entries[idx] = (*kernel_pml4).entries[idx];
            }

            (*proc_pml4).map(user_stack_virt, user_stack_phys, PAGE_WRITABLE | PAGE_USER);

            // Функция может начинаться у конца страницы и продолжаться на
            // следующей — мапим CODE_PAGES подряд. Ядро лежит в физической
            // памяти сплошным куском, поэтому следующая страница — fn_phys + 4K.
            for i in 0..CODE_PAGES {
                (*proc_pml4).map(
                    user_code_virt + i * PAGE_SIZE,
                    fn_phys + i * PAGE_SIZE,
                    PAGE_WRITABLE | PAGE_USER,
                );
            }
        }

        Process {
            pid,
            syscall_mask,
            domain,
            token: 0,
            uid,
            gid,
            state: ProcessState::Running,
            kernel_stack: stack_top,
            kernel_stack_phys: stack,
            user_regions: [
                (user_code_virt, user_code_virt + CODE_PAGES * PAGE_SIZE),
                (user_stack_virt, user_stack_virt + PAGE_SIZE),
            ],
            user_stack_phys,
            pml4_phys: proc_pml4_phys,
            context: Context {
                rax: 0,
                rbx: 0,
                rcx: 0,
                rdx: 0,
                rsi: 0,
                rdi: 0,
                rbp: 0,
                r8: 0,
                r9: 0,
                r10: 0,
                r11: 0,
                r12: 0,
                r13: 0,
                r14: 0,
                r15: 0,
                rip: user_code_virt + fn_offset,
                rflags: 0x202,
                cs: 0x23, // user code  (DPL=3)
                ss: 0x1B, // user data  (DPL=3)
                rsp: user_stack_top,
                cr3: proc_pml4_phys,
                kernel_stack: stack_top,
            },
            fds: Vec::from([None, None, None]),
            grants,
        }
    }
}
