// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(dead_code)] // модули подключены целиком; в тестах используется не всё
//! Хостовые тесты чистой логики ядра.
//! Запуск: cd host-tests && cargo test

#[path = "../../src/freelist.rs"]
mod freelist;
#[path = "../../src/perm.rs"]
mod perm;
#[path = "../../src/tar.rs"]
mod tar;

use std::boxed::Box;

fn arena() -> Box<[u64; 256]> {
    Box::new([0; 256])
}

#[test]
fn dac_owner_group_other_and_root() {
    assert!(perm::allowed(
        0o600, 1000, 1000, 1000, 1000,
        perm::R | perm::W,
    ));
    assert!(!perm::allowed(0o600, 1000, 1000, 1001, 1000, perm::R));
    assert!(perm::allowed(0o060, 1000, 1000, 1001, 1000, perm::R | perm::W));
    assert!(!perm::allowed(0o060, 1000, 1000, 1001, 1000, perm::R | perm::W | perm::X));
    assert!(perm::allowed(0o001, 1000, 1000, 1001, 1001, perm::X)); // other
    assert!(!perm::allowed(0o006, 1000, 1000, 1001, 1001, perm::X)); // 006 = rw, не x
    assert!(perm::allowed(0o000, 1000, 1000, 0, 0, perm::R)); // root
    assert!(perm::allowed(0o000, 1000, 1000, 1000, 1000, 0)); // F_OK
    assert!(!perm::allowed(0o777, 1000, 1000, 1000, 1000, 0b1000)); // не-rwx бит
}

#[test]
fn mode_string_matches_mode_bits() {
    assert_eq!(perm::mode_string(0o754), *b"rwxr-xr--");
}

#[test]
fn tar_octal_fields() {
    assert_eq!(tar::parse_octal(b"0000644\0".as_ptr() as u64, 0, 8), 0o644);
    // "23" в восьмеричной системе = 19 decimal
    assert_eq!(tar::parse_octal(b"00000000023\0".as_ptr() as u64, 0, 12), 0o23);
    // остановка на первой не-цифре: "12x7" → 0o12
    assert_eq!(tar::parse_octal(b"12x7".as_ptr() as u64, 0, 4), 0o12);
}

#[test]
fn freelist_reuses_freed_block() {
    let mut mem = arena();
    let mut fl = freelist::FreeList::new();
    unsafe {
        let base = mem.as_mut_ptr() as usize;
        fl.init(base, core::mem::size_of_val(mem.as_ref()));

        let p = fl.alloc(64, 8);
        assert!(!p.is_null());
        core::ptr::write_bytes(p, 0xAB, 64);

        fl.dealloc(p, 64);
        let q = fl.alloc(64, 8);
        assert_eq!(p, q, "освобождённый блок должен быть выдан снова");
        fl.dealloc(q, 64);
    }
}

#[test]
fn freelist_honors_alignment() {
    let mut mem = arena();
    let mut fl = freelist::FreeList::new();
    unsafe {
        let base = mem.as_mut_ptr() as usize;
        let size = core::mem::size_of_val(mem.as_ref());
        fl.init(base, size);

        let p = fl.alloc(32, 64);
        assert!(!p.is_null());
        assert_eq!(p as usize % 64, 0);
        assert!((base..base + size).contains(&(p as usize)));
        fl.dealloc(p, 32);
    }
}

#[test]
fn freelist_returns_null_when_exhausted() {
    let mut mem = Box::new([0u64; 8]); // 64 байта = ровно один блок
    let mut fl = freelist::FreeList::new();
    unsafe {
        fl.init(
            mem.as_mut_ptr() as usize,
            core::mem::size_of_val(mem.as_ref()),
        );
        let p = fl.alloc(64, 8);
        assert!(!p.is_null());
        assert!(fl.alloc(64, 8).is_null());
        fl.dealloc(p, 64);
    }
}
