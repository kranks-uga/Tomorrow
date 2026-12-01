// SPDX-License-Identifier: GPL-3.0-or-later
use crate::font::{draw_char, GLYPH_H, GLYPH_W};
use core::sync::atomic::{AtomicBool, Ordering};

/// Дублировать ли экран в COM1. Включается шеллом: boot-лог уже пишется
/// в serial через `bootlog!`, и зеркалирование с загрузки дало бы дубли.
/// Нужно для headless-демонстрации: `-serial file:...` показывает ровно то,
/// что видно на экране.
static MIRROR_SERIAL: AtomicBool = AtomicBool::new(false);

pub fn enable_serial_mirror() {
    MIRROR_SERIAL.store(true, Ordering::Relaxed);
}

pub struct Console {
    pub fb: *mut u32,
    pub pitch: u32,
    pub width: u32,
    pub height: u32,
    pub cx: u32, // текущая колонка в символах
    pub cy: u32, // текущая строка в символах
}

unsafe impl Send for Console {}

impl Console {
    pub fn write_byte(&mut self, b: u8) {
        if MIRROR_SERIAL.load(Ordering::Relaxed) {
            crate::serial::try_put_byte(b);
        }
        match b {
            b'\n' => self.newline(),
            _ => {
                draw_char(
                    b,
                    self.cx * GLYPH_W,
                    self.cy * GLYPH_H,
                    0xFFFFFF,
                    self.fb,
                    self.pitch,
                );
                self.cx += 1;
                if self.cx * GLYPH_W >= self.width {
                    self.newline();
                }
            }
        }
    }

    /// Перейти на новую строку; на последней строке сдвинуть экран вверх.
    fn newline(&mut self) {
        self.cx = 0;
        self.cy += 1;
        let max_rows = self.height / GLYPH_H;
        if self.cy >= max_rows {
            self.scroll_up_one_row();
            self.cy = max_rows - 1;
        }
    }

    /// Сдвинуть содержимое фреймбуфера ровно на высоту одного глифа вверх
    /// и залить свободную нижнюю строку чёрным.
    fn scroll_up_one_row(&mut self) {
        let stride = (self.pitch / 4) as usize; // u32 на строку, включая padding
        let shift = GLYPH_H as usize;
        let height = self.height as usize;
        if height <= shift {
            return;
        }
        unsafe {
            // Источник лежит выше приёмника → нужен memmove-семантичный copy,
            // copy_nonoverlapping здесь испортил бы картинку.
            core::ptr::copy(
                self.fb.add(shift * stride),
                self.fb,
                (height - shift) * stride,
            );
            // чистим нижние GLYPH_H строк (включая хвост height % GLYPH_H)
            core::ptr::write_bytes(self.fb.add((height - shift) * stride), 0, shift * stride);
        }
    }

    pub fn write_str(&mut self, s: &str) {
        for b in s.bytes() {
            self.write_byte(b);
        }
    }

    pub fn backspace(&mut self) {
        if self.cx == 0 && self.cy == 0 {
            return; // в самом начале — стирать нечего
        }
        if self.cx > 0 {
            self.cx -= 1;
        } else {
            self.cy -= 1;
            self.cx = self.width / GLYPH_W - 1;
        }
        // затереть символ на новой позиции: пробел в шрифте — пустой глиф,
        // draw_char(' ') не сбросит ни одного пикселя, поэтому заливаем всю
        // ячейку фоновым цветом вручную.
        let x0 = self.cx * GLYPH_W;
        let y0 = self.cy * GLYPH_H;
        let stride = self.pitch / 4;
        for row in 0..GLYPH_H {
            for col in 0..GLYPH_W {
                let px = x0 + col;
                let py = y0 + row;
                unsafe {
                    *self.fb.add((py * stride + px) as usize) = 0x000000;
                }
            }
        }
    }

    pub fn clear(&mut self) {
        let pixels = self.pitch / 4 * self.height;
        for i in 0..pixels {
            unsafe {
                *self.fb.add(i as usize) = 0x000000;
            }
        }
        self.cx = 0;
        self.cy = 0;
    }

    pub fn write_hex(&mut self, val: u64) {
        for i in (0..16).rev() {
            let nibble = (val >> (i * 4)) & 0xF;
            let ch = if nibble < 10 {
                b'0' + nibble as u8
            } else {
                b'a' + (nibble as u8 - 10)
            };
            self.write_byte(ch);
        }
    }

    pub fn write_dec(&mut self, val: u64) {
        if val == 0 {
            self.write_byte(b'0');
            return;
        }
        let mut buf = [0u8; 20];
        let mut len = 0;
        let mut n = val;
        while n > 0 {
            buf[len] = b'0' + (n % 10) as u8;
            len += 1;
            n /= 10;
        }
        for i in (0..len).rev() {
            self.write_byte(buf[i]);
        }
    }
}
