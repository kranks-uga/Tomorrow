// SPDX-License-Identifier: GPL-3.0-or-later
//! Чистый парсер восьмеричных полей USTAR. Не зависит от ядра и железа,
//! поэтому подключается и в ядро, и в хостовые тесты.

/// Прочитать восьмеричное число из `[base+off, base+off+len)`.
/// Останавливается на первой не-цифре (NUL, пробел или мусор).
pub fn parse_octal(base: u64, off: u64, len: u64) -> u64 {
    let mut result: u64 = 0;
    for i in 0..len {
        let c = unsafe { *((base + off + i) as *const u8) };
        if c < b'0' || c > b'7' {
            break;
        }
        result = result * 8 + (c - b'0') as u64;
    }
    result
}
