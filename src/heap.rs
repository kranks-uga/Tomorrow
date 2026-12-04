// SPDX-License-Identifier: GPL-3.0-or-later
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;
use spin::Mutex;

// Чистая логика списка лежит в `src/freelist.rs` — её же тестируем на хосте.
// Модуль объявлен на верхнем уровне в `main.rs`, поэтому тут `crate::`.
use crate::freelist::{size_align, FreeList};

// ====================== Global Allocator ======================

pub struct LockedHeap {
    inner: Mutex<FreeList>,
}

impl LockedHeap {
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(FreeList::new()),
        }
    }

    pub fn init(&self, addr: u64, size: u64) {
        self.with_lock(|fl| unsafe { fl.init(addr as usize, size as usize) });
    }

    /// Лок кучи с выключенными прерываниями. Если обработчик прерывания
    /// попробует аллоцировать, пока ядро держит этот спинлок, — дедлок;
    /// поэтому на время лока гасим IF и восстанавливаем как было.
    fn with_lock<R>(&self, f: impl FnOnce(&mut FreeList) -> R) -> R {
        let rflags: u64;
        unsafe {
            core::arch::asm!("pushfq; pop {}; cli", out(reg) rflags, options(nomem));
        }
        let ret = {
            let mut fl = self.inner.lock();
            f(&mut fl)
        };
        if rflags & (1 << 9) != 0 {
            unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
        }
        ret
    }
}

#[global_allocator]
pub static HEAP: LockedHeap = LockedHeap::new();

unsafe impl GlobalAlloc for LockedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let (size, align) = size_align(layout);
        self.with_lock(|fl| unsafe { fl.alloc(size, align) })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // Тот же size_align, что и при alloc: освобождаем ровно то, что выдали.
        let (size, _) = size_align(layout);
        self.with_lock(|fl| unsafe { fl.dealloc(ptr, size) })
    }
}

// ====================== Удобные функции ======================

/// Прогон кучи при загрузке. Суммарно просит в разы больше памяти, чем
/// есть в куче (16 МиБ через 1 МиБ), — выживает, только если dealloc
/// реально возвращает блоки в список. Падение = паника с file:line.
pub fn self_test() {
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    // 1) churn: bump-аллокатор умер бы на ~256-й итерации
    for i in 0..4096u64 {
        let mut v: Vec<u8> = Vec::with_capacity(4096);
        v.push(i as u8);
        assert_eq!(v[0], i as u8);
    }

    // 2) много мелких блоков вперемешку + проверка, что данные не побились
    for round in 0..64u64 {
        let boxes: Vec<Box<u64>> = (0..64).map(|i| Box::new(round * 1000 + i)).collect();
        for (i, b) in boxes.iter().enumerate() {
            assert_eq!(**b, round * 1000 + i as u64);
        }
    }

    // 3) выравнивание
    let p = kmalloc_aligned(64, 4096);
    assert!(!p.is_null());
    assert_eq!(p as usize % 4096, 0);
}

pub fn kmalloc_aligned(size: usize, align: usize) -> *mut u8 {
    match Layout::from_size_align(size, align) {
        Ok(layout) => unsafe { HEAP.alloc(layout) },
        Err(_) => null_mut(),
    }
}
