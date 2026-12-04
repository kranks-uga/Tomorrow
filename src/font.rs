// SPDX-License-Identifier: GPL-3.0-or-later
// PSF2 header: magic(4) + version(4) + headersize(4) + flags(4) + numglyph(4) + bytesperglyph(4) + height(4) + width(4)
const FONT_DATA: &[u8] = include_bytes!("font.psf");

pub fn glyph(c: u8) -> &'static [u8] {
    // headersize обычно 32, bytesperglyph = 16 для 8x16
    let header_size = u32::from_le_bytes(FONT_DATA[8..12].try_into().unwrap()) as usize;
    let bytes_per_glyph = u32::from_le_bytes(FONT_DATA[20..24].try_into().unwrap()) as usize;
    let offset = header_size + (c as usize) * bytes_per_glyph;
    &FONT_DATA[offset..offset + bytes_per_glyph]
}

pub const GLYPH_W: u32 = 8;
pub const GLYPH_H: u32 = 16;

/// Нарисовать глиф в линейном фреймбуфере.
///
/// `fb` — байтовый указатель, `pitch` — байт на строку, `bpp` — 24 или 32.
/// Пишем ровно `bpp / 8` байт на пиксель (24 bpp встречается на реальном железе).
/// `bg` заливает всю клетку — это убирает мерцание при repaint: не нужно
/// предварительно чистить весь экран.
pub fn draw_char(c: u8, x: u32, y: u32, fg: u32, bg: u32, fb: *mut u8, pitch: u32, bpp: u32) {
    let g = glyph(c);
    let bytes_pp = (bpp / 8) as usize;
    for row in 0..GLYPH_H {
        let byte = g[row as usize];
        for col in 0..GLYPH_W {
            let px = x + col;
            let py = y + row;
            let color = if byte & (0x80 >> col) != 0 { fg } else { bg };
            let off = py as usize * pitch as usize + px as usize * bytes_pp;
            unsafe {
                let p = fb.add(off);
                *p = color as u8;
                *p.add(1) = (color >> 8) as u8;
                *p.add(2) = (color >> 16) as u8;
                if bytes_pp == 4 {
                    *p.add(3) = (color >> 24) as u8;
                }
            }
        }
    }
}
