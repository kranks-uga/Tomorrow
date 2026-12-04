// SPDX-License-Identifier: GPL-3.0-or-later
use crate::font::{draw_char, GLYPH_H, GLYPH_W};
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// Дублировать ли экран в COM1. Включается шеллом: boot-лог уже пишется
/// в serial через `bootlog!`, и зеркалирование с загрузки дало бы дубли.
static MIRROR_SERIAL: AtomicBool = AtomicBool::new(false);

pub fn enable_serial_mirror() {
    MIRROR_SERIAL.store(true, Ordering::Relaxed);
}

pub struct Console {
    pub fb: *mut u8, // база линейного framebuffer (identity-mapped)
    pub pitch: u32,  // байт на строку пикселей (может быть > width*bpp/8)
    pub width: u32,  // ширина в пикселях
    pub height: u32, // высота в пикселях
    pub bpp: u32,    // 24 или 32 — GRUB может не выполнить запрос на 32
    pub cx: u32,     // курсор: колонка в СИМВОЛАХ (не пикселях)
    pub cy: u32,     // курсор: строка в символах
    /// Теневой буфер в обычной RAM (pitch * height байт).
    /// Framebuffer на реальном железе — MMIO/WC: запись нормальная, чтение
    /// очень медленное. Все изменения делаем в shadow, а в FB отправляем
    /// contiguous memcpy. Это убирает и чтение из FB, и россыпь мелких записей.
    shadow: Vec<u8>,
}

unsafe impl Send for Console {}

impl Console {
    pub fn new(fb: u64, pitch: u32, width: u32, height: u32, bpp: u32) -> Self {
        Self {
            fb: fb as *mut u8,
            pitch,
            width,
            height,
            bpp,
            cx: 0,
            cy: 0,
            shadow: Vec::new(),
        }
    }

    fn rows(&self) -> u32 {
        self.height / GLYPH_H
    }

    fn cols(&self) -> u32 {
        self.width / GLYPH_W
    }

    fn bytes_pp(&self) -> usize {
        (self.bpp / 8) as usize
    }

    /// Фреймбуфер пригоден для вывода: 24 или 32 bpp, строка вмещает пиксели.
    fn usable(&self) -> bool {
        let bytes_pp = self.bytes_pp();
        !self.fb.is_null()
            && (bytes_pp == 3 || bytes_pp == 4)
            && self.width >= GLYPH_W
            && self.height >= GLYPH_H
            && self.pitch as usize / bytes_pp >= self.width as usize
    }

    /// Выделить теневой буфер после инициализации кучи.
    pub fn init_backbuffer(&mut self) {
        let n = self.pitch as usize * self.height as usize;
        if n > 0 && self.shadow.len() != n {
            self.shadow = vec![0u8; n];
        }
    }

    fn has_shadow(&self) -> bool {
        !self.shadow.is_empty()
    }

    /// Скопировать прямоугольник из shadow в реальный framebuffer.
    fn flush_rect(&self, x: u32, y: u32, w: u32, h: u32) {
        if !self.has_shadow() || !self.usable() {
            return;
        }
        let bpp = self.bytes_pp();
        let row_bytes = (w as usize).saturating_mul(bpp);
        let max_x = x.saturating_add(w).min(self.width);
        let actual = (max_x.saturating_sub(x) as usize).saturating_mul(bpp);
        let bytes = actual.min(row_bytes);
        for row in 0..h {
            let py = y + row;
            if py >= self.height {
                break;
            }
            let off = py as usize * self.pitch as usize + x as usize * bpp;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.shadow.as_ptr().add(off),
                    self.fb.add(off),
                    bytes,
                );
            }
        }
    }

    /// Нарисовать глиф в shadow (если есть) или прямо в FB.
    fn draw_glyph(&mut self, c: u8, cx: u32, cy: u32) {
        let x = cx * GLYPH_W;
        let y = cy * GLYPH_H;
        let target = if self.has_shadow() {
            self.shadow.as_mut_ptr()
        } else {
            self.fb
        };
        draw_char(c, x, y, 0xFFFFFF, 0x000000, target, self.pitch, self.bpp);
        if self.has_shadow() {
            self.flush_rect(x, y, GLYPH_W, GLYPH_H);
        }
    }

    fn clear_cell(&mut self, cx: u32, cy: u32) {
        let x = cx * GLYPH_W;
        let y = cy * GLYPH_H;
        let target = if self.has_shadow() {
            self.shadow.as_mut_ptr()
        } else {
            self.fb
        };
        // Пробел — пустой глиф, но draw_char зальёт фон всей клетки.
        draw_char(b' ', x, y, 0xFFFFFF, 0x000000, target, self.pitch, self.bpp);
        if self.has_shadow() {
            self.flush_rect(x, y, GLYPH_W, GLYPH_H);
        }
    }

    pub fn write_byte(&mut self, b: u8) {
        if MIRROR_SERIAL.load(Ordering::Relaxed) {
            crate::serial::try_put_byte(b);
        }
        if !self.usable() {
            return;
        }
        match b {
            b'\n' => self.newline(),
            _ => {
                let (cx, cy) = (self.cx, self.cy);
                self.draw_glyph(b, cx, cy);
                self.cx += 1;
                if self.cx >= self.cols() {
                    self.newline();
                }
            }
        }
    }

    fn newline(&mut self) {
        self.cx = 0;
        self.cy += 1;
        let max_rows = self.rows();
        if max_rows == 0 {
            self.cy = 0;
            return;
        }
        if self.cy >= max_rows {
            self.scroll_up_one_row();
            self.cy = max_rows - 1;
        }
    }

    /// Сдвинуть экран на одну текстовую строку.
    fn scroll_up_one_row(&mut self) {
        let shift = GLYPH_H as usize;
        let height = self.height as usize;
        if height <= shift {
            return;
        }
        let row_bytes = self.pitch as usize;
        let total = height * row_bytes;
        let shift_bytes = shift * row_bytes;

        if self.has_shadow() {
            // Всё в обычной RAM: быстро.
            self.shadow.copy_within(shift_bytes..total, 0);
            for b in &mut self.shadow[total - shift_bytes..total] {
                *b = 0;
            }
            // Один contiguous memcpy в framebuffer — только запись.
            unsafe {
                core::ptr::copy_nonoverlapping(self.shadow.as_ptr(), self.fb, total);
            }
            return;
        }

        // Fallback до кучи: memmove по framebuffer (медленно на WC/MMIO).
        unsafe {
            core::ptr::copy(self.fb.add(shift_bytes), self.fb, total - shift_bytes);
            core::ptr::write_bytes(self.fb.add(total - shift_bytes), 0, shift_bytes);
        }
    }

    pub fn write_str(&mut self, s: &str) {
        for b in s.bytes() {
            self.write_byte(b);
        }
    }

    pub fn backspace(&mut self) {
        if !self.usable() {
            return;
        }
        if self.cx > 0 {
            self.cx -= 1;
        } else if self.cy > 0 {
            self.cy -= 1;
            self.cx = self.cols().saturating_sub(1);
        } else {
            return;
        }
        let (cx, cy) = (self.cx, self.cy);
        self.clear_cell(cx, cy);
    }

    pub fn clear(&mut self) {
        let total = self.pitch as usize * self.height as usize;
        if self.has_shadow() {
            for b in &mut self.shadow[..total] {
                *b = 0;
            }
            if self.usable() {
                unsafe {
                    core::ptr::copy_nonoverlapping(self.shadow.as_ptr(), self.fb, total);
                }
            }
        } else if self.usable() {
            unsafe {
                core::ptr::write_bytes(self.fb, 0, total);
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
