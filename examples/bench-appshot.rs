//! Wave 7 Stream C benchmark harness for appshot image encoding (`encode_stored` / stripped PNG).
//!
//! Builds a deterministic 10-image `1568x1045` UI screenshot corpus in pure Rust (plus
//! `docs/images/fatfish-app.png` downscaled to `1568x1045` when present) and measures:
//! - Encoded stripped PNG byte size and compression ratio vs raw RGBA8
//! - Release-mode encode latency (p50 / mean / max ms)
//! - Zero-metadata container purity (only `IHDR`, `IDAT`, `IEND`; `<= MAX_PNG_BYTES`)
//! - Bit-exact RGBA round-trip fidelity (PSNR, SSIM, 12-14px text contrast)
//!
//! Run: `cargo run --release --example bench-appshot`

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fatfish::appshot::{
    MAX_PNG_BYTES, MAX_STORED_LONG_EDGE, downscale_rgba_if_needed, encode_stored,
};
use zeroize::Zeroizing;

const WIDTH: u32 = 1568;
const HEIGHT: u32 = 1045;
const WARMUP: usize = 1;
const SAMPLES: usize = 5;

struct Fixture {
    name: &'static str,
    rgba: Vec<u8>,
    /// Bitmask per pixel: 1 = crisp text glyph ink pixel, 2 = 1px halo/background around text.
    text_mask: Vec<u8>,
}

struct Canvas {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
    text_mask: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32, bg: [u8; 3]) -> Self {
        let count = (w as usize) * (h as usize);
        let mut rgba = vec![0u8; count * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = bg[0];
            px[1] = bg[1];
            px[2] = bg[2];
            px[3] = 255;
        }
        Self {
            w: w as usize,
            h: h as usize,
            rgba,
            text_mask: vec![0u8; count],
        }
    }

    #[inline]
    fn set_px(&mut self, x: i32, y: i32, color: [u8; 3]) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let idx = (y as usize) * self.w + (x as usize);
        let off = idx * 4;
        self.rgba[off] = color[0];
        self.rgba[off + 1] = color[1];
        self.rgba[off + 2] = color[2];
        self.rgba[off + 3] = 255;
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, color: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || alpha == 0 {
            return;
        }
        let idx = (y as usize) * self.w + (x as usize);
        let off = idx * 4;
        if alpha == 255 {
            self.rgba[off] = color[0];
            self.rgba[off + 1] = color[1];
            self.rgba[off + 2] = color[2];
            self.rgba[off + 3] = 255;
            return;
        }
        let a = u16::from(alpha);
        let inv = 255 - a;
        for (c, &src) in color.iter().enumerate() {
            let v = (u16::from(src) * a + u16::from(self.rgba[off + c]) * inv + 127) / 255;
            self.rgba[off + c] = v as u8;
        }
        self.rgba[off + 3] = 255;
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 3]) {
        let x0 = x.max(0) as usize;
        let y0 = y.max(0) as usize;
        let x1 = (x + w).clamp(0, self.w as i32) as usize;
        let y1 = (y + h).clamp(0, self.h as i32) as usize;
        for py in y0..y1 {
            let row = py * self.w;
            for px in x0..x1 {
                let off = (row + px) * 4;
                self.rgba[off] = color[0];
                self.rgba[off + 1] = color[1];
                self.rgba[off + 2] = color[2];
                self.rgba[off + 3] = 255;
            }
        }
    }

    fn blend_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 3], alpha: u8) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.w as i32);
        let y1 = (y + h).min(self.h as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_px(px, py, color, alpha);
            }
        }
    }

    fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 3]) {
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: [u8; 3]) {
        let r = r.min(w / 2).min(h / 2).max(0);
        let r2 = r * r;
        for dy in 0..h {
            for dx in 0..w {
                let cx = if dx < r {
                    r - dx
                } else if dx >= w - r {
                    dx - (w - r - 1)
                } else {
                    0
                };
                let cy = if dy < r {
                    r - dy
                } else if dy >= h - r {
                    dy - (h - r - 1)
                } else {
                    0
                };
                if cx * cx + cy * cy <= r2 {
                    self.set_px(x + dx, y + dy, color);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: i32, cy: i32, r: i32, color: [u8; 3]) {
        let r2 = r * r;
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r2 {
                    self.set_px(cx + dx, cy + dy, color);
                }
            }
        }
    }

    fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: [u8; 3]) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set_px(x, y, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    fn fill_gradient_rect(&mut self, x: i32, y: i32, w: i32, h: i32, corners: [[u8; 3]; 4]) {
        let [tl, tr, bl, br] = corners;
        let denom_x = (w - 1).max(1) as f32;
        let denom_y = (h - 1).max(1) as f32;
        for dy in 0..h {
            let ty = dy as f32 / denom_y;
            for dx in 0..w {
                let tx = dx as f32 / denom_x;
                let mut col = [0u8; 3];
                for c in 0..3 {
                    let top = f32::from(tl[c]) * (1.0 - tx) + f32::from(tr[c]) * tx;
                    let bot = f32::from(bl[c]) * (1.0 - tx) + f32::from(br[c]) * tx;
                    col[c] = (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8;
                }
                self.set_px(x + dx, y + dy, col);
            }
        }
    }

    /// Renders crisp 12px tall (7x12 bitmap, 8px advance) ASCII text and records glyph + 1px halo mask.
    fn draw_text(&mut self, x: i32, y: i32, text: &str, color: [u8; 3], soft_aa: bool) {
        let mut cursor = x;
        for ch in text.chars() {
            let bmp = glyph_7x12(ch);
            for (row_idx, &bits) in bmp.iter().enumerate() {
                let py = y + row_idx as i32;
                if py < 0 || py >= self.h as i32 {
                    continue;
                }
                for col_idx in 0..7 {
                    let px = cursor + col_idx;
                    if px < 0 || px >= self.w as i32 {
                        continue;
                    }
                    let on = (bits & (1 << (6 - col_idx))) != 0;
                    if on {
                        self.set_px(px, py, color);
                        self.mark_text(px, py, 1);
                        for hy in -1..=1 {
                            for hx in -1..=1 {
                                if hx != 0 || hy != 0 {
                                    self.mark_text(px + hx, py + hy, 2);
                                }
                            }
                        }
                        if soft_aa {
                            let right_on = col_idx < 6 && (bits & (1 << (5 - col_idx))) != 0;
                            if !right_on {
                                self.blend_px(px + 1, py, color, 68);
                            }
                        }
                    }
                }
            }
            cursor += 8;
        }
    }

    /// Renders bold 14px-feel header text (1px double-strike horizontally).
    fn draw_text_bold(&mut self, x: i32, y: i32, text: &str, color: [u8; 3]) {
        self.draw_text(x, y, text, color, false);
        self.draw_text(x + 1, y, text, color, false);
    }

    #[inline]
    fn mark_text(&mut self, x: i32, y: i32, val: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let idx = (y as usize) * self.w + (x as usize);
        if val == 1 || self.text_mask[idx] == 0 {
            self.text_mask[idx] = val;
        }
    }

    fn into_fixture(self, name: &'static str) -> Fixture {
        Fixture {
            name,
            rgba: self.rgba,
            text_mask: self.text_mask,
        }
    }
}

/// Deterministic splitmix64 PRNG for synthetic textures and corpus data.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_u8(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }
}

const fn pack_glyph(rows: [&[u8; 7]; 12]) -> [u8; 12] {
    let mut out = [0u8; 12];
    let mut r = 0;
    while r < 12 {
        let mut bits = 0u8;
        let mut c = 0;
        while c < 7 {
            if rows[r][c] == b'#' {
                bits |= 1 << (6 - c);
            }
            c += 1;
        }
        out[r] = bits;
        r += 1;
    }
    out
}

/// Clean 1px-stroke 7x12 ASCII bitmap font (12px glyph height in 14-18px line leading).
fn glyph_7x12(ch: char) -> [u8; 12] {
    match ch {
        ' ' => [0; 12],
        '!' => pack_glyph([
            b".......", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...",
            b".......", b"...#...", b".......", b".......", b".......",
        ]),
        '"' => pack_glyph([
            b".......", b"..#.#..", b"..#.#..", b"..#.#..", b".......", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '#' => pack_glyph([
            b".......", b"..#.#..", b"..#.#..", b".#####.", b"..#.#..", b"..#.#..", b".#####.",
            b"..#.#..", b"..#.#..", b".......", b".......", b".......",
        ]),
        '$' => pack_glyph([
            b"...#...", b"..####.", b".#.#...", b".#.#...", b"..###..", b"...#.#.", b"...#.#.",
            b".####..", b"...#...", b".......", b".......", b".......",
        ]),
        '%' => pack_glyph([
            b".......", b".##..#.", b".##..#.", b"....#..", b"...#...", b"..#....", b".#..##.",
            b".#..##.", b".......", b".......", b".......", b".......",
        ]),
        '&' => pack_glyph([
            b".......", b"..##...", b".#..#..", b".#..#..", b"..##...", b".#..#.#", b"#....#.",
            b"#...#..", b".###.#.", b".......", b".......", b".......",
        ]),
        '\'' => pack_glyph([
            b".......", b"...#...", b"...#...", b"..#....", b".......", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '(' => pack_glyph([
            b".......", b"....#..", b"...#...", b"..#....", b"..#....", b"..#....", b"..#....",
            b"...#...", b"....#..", b".......", b".......", b".......",
        ]),
        ')' => pack_glyph([
            b".......", b"..#....", b"...#...", b"....#..", b"....#..", b"....#..", b"....#..",
            b"...#...", b"..#....", b".......", b".......", b".......",
        ]),
        '*' => pack_glyph([
            b".......", b".......", b"...#...", b".#.#.#.", b"..###..", b".#.#.#.", b"...#...",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '+' => pack_glyph([
            b".......", b".......", b"...#...", b"...#...", b".#####.", b"...#...", b"...#...",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        ',' => pack_glyph([
            b".......", b".......", b".......", b".......", b".......", b".......", b".......",
            b"...#...", b"...#...", b"..#....", b".......", b".......",
        ]),
        '-' => pack_glyph([
            b".......", b".......", b".......", b".......", b".#####.", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '.' => pack_glyph([
            b".......", b".......", b".......", b".......", b".......", b".......", b".......",
            b"..##...", b"..##...", b".......", b".......", b".......",
        ]),
        '/' => pack_glyph([
            b".......", b".....#.", b"....#..", b"....#..", b"...#...", b"..#....", b"..#....",
            b".#.....", b".#.....", b".......", b".......", b".......",
        ]),
        '0' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#..##.", b".#.#.#.", b".##..#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        '1' => pack_glyph([
            b".......", b"...#...", b"..##...", b"...#...", b"...#...", b"...#...", b"...#...",
            b"...#...", b".#####.", b".......", b".......", b".......",
        ]),
        '2' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".....#.", b"....#..", b"...#...", b"..#....",
            b".#.....", b".#####.", b".......", b".......", b".......",
        ]),
        '3' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".....#.", b"..###..", b".....#.", b".....#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        '4' => pack_glyph([
            b".......", b"....#..", b"...##..", b"..#.#..", b".#..#..", b".#####.", b"....#..",
            b"....#..", b"....#..", b".......", b".......", b".......",
        ]),
        '5' => pack_glyph([
            b".......", b".#####.", b".#.....", b".####..", b".....#.", b".....#.", b".....#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        '6' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#.....", b".####..", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        '7' => pack_glyph([
            b".......", b".#####.", b".....#.", b"....#..", b"...#...", b"...#...", b"..#....",
            b"..#....", b"..#....", b".......", b".......", b".......",
        ]),
        '8' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#...#.", b"..###..", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        '9' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#...#.", b"..####.", b".....#.", b".....#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        ':' => pack_glyph([
            b".......", b".......", b".......", b"...#...", b"...#...", b".......", b"...#...",
            b"...#...", b".......", b".......", b".......", b".......",
        ]),
        ';' => pack_glyph([
            b".......", b".......", b".......", b"...#...", b"...#...", b".......", b"...#...",
            b"...#...", b"..#....", b".......", b".......", b".......",
        ]),
        '<' => pack_glyph([
            b".......", b".......", b"....#..", b"...#...", b"..#....", b".#.....", b"..#....",
            b"...#...", b"....#..", b".......", b".......", b".......",
        ]),
        '=' => pack_glyph([
            b".......", b".......", b".......", b".#####.", b".......", b".#####.", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '>' => pack_glyph([
            b".......", b".......", b"..#....", b"...#...", b"....#..", b".....#.", b"....#..",
            b"...#...", b"..#....", b".......", b".......", b".......",
        ]),
        '?' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".....#.", b"....#..", b"...#...", b"...#...",
            b".......", b"...#...", b".......", b".......", b".......",
        ]),
        '@' => pack_glyph([
            b".......", b"..###..", b".#...#.", b"#..###.", b"#.#..#.", b"#.#.##.", b"#.#....",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'A' => pack_glyph([
            b".......", b"...#...", b"..#.#..", b".#...#.", b".#...#.", b".#####.", b".#...#.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'B' => pack_glyph([
            b".......", b".####..", b".#...#.", b".#...#.", b".####..", b".#...#.", b".#...#.",
            b".#...#.", b".####..", b".......", b".......", b".......",
        ]),
        'C' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#.....", b".#.....", b".#.....", b".#.....",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'D' => pack_glyph([
            b".......", b".####..", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b".####..", b".......", b".......", b".......",
        ]),
        'E' => pack_glyph([
            b".......", b".#####.", b".#.....", b".#.....", b".####..", b".#.....", b".#.....",
            b".#.....", b".#####.", b".......", b".......", b".......",
        ]),
        'F' => pack_glyph([
            b".......", b".#####.", b".#.....", b".#.....", b".####..", b".#.....", b".#.....",
            b".#.....", b".#.....", b".......", b".......", b".......",
        ]),
        'G' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#.....", b".#..##.", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'H' => pack_glyph([
            b".......", b".#...#.", b".#...#.", b".#...#.", b".#####.", b".#...#.", b".#...#.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'I' => pack_glyph([
            b".......", b"..###..", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...",
            b"...#...", b"..###..", b".......", b".......", b".......",
        ]),
        'J' => pack_glyph([
            b".......", b"..####.", b"....#..", b"....#..", b"....#..", b"....#..", b".#..#..",
            b".#..#..", b"..##...", b".......", b".......", b".......",
        ]),
        'K' => pack_glyph([
            b".......", b".#...#.", b".#..#..", b".#.#...", b".##....", b".#.#...", b".#..#..",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'L' => pack_glyph([
            b".......", b".#.....", b".#.....", b".#.....", b".#.....", b".#.....", b".#.....",
            b".#.....", b".#####.", b".......", b".......", b".......",
        ]),
        'M' => pack_glyph([
            b".......", b"#.....#", b"##...##", b"#.#.#.#", b"#..#..#", b"#.....#", b"#.....#",
            b"#.....#", b"#.....#", b".......", b".......", b".......",
        ]),
        'N' => pack_glyph([
            b".......", b".#...#.", b".##..#.", b".##..#.", b".#.#.#.", b".#..##.", b".#..##.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'O' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'P' => pack_glyph([
            b".......", b".####..", b".#...#.", b".#...#.", b".####..", b".#.....", b".#.....",
            b".#.....", b".#.....", b".......", b".......", b".......",
        ]),
        'Q' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#.#.#.",
            b".#..#..", b"..##.#.", b".......", b".......", b".......",
        ]),
        'R' => pack_glyph([
            b".......", b".####..", b".#...#.", b".#...#.", b".####..", b".#.#...", b".#..#..",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'S' => pack_glyph([
            b".......", b"..###..", b".#...#.", b".#.....", b"..###..", b".....#.", b".....#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'T' => pack_glyph([
            b".......", b".#####.", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...",
            b"...#...", b"...#...", b".......", b".......", b".......",
        ]),
        'U' => pack_glyph([
            b".......", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'V' => pack_glyph([
            b".......", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b"..#.#..",
            b"..#.#..", b"...#...", b".......", b".......", b".......",
        ]),
        'W' => pack_glyph([
            b".......", b"#.....#", b"#.....#", b"#.....#", b"#..#..#", b"#..#..#", b"#.#.#.#",
            b"##...##", b"#.....#", b".......", b".......", b".......",
        ]),
        'X' => pack_glyph([
            b".......", b".#...#.", b".#...#.", b"..#.#..", b"...#...", b"..#.#..", b".#...#.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'Y' => pack_glyph([
            b".......", b".#...#.", b".#...#.", b"..#.#..", b"...#...", b"...#...", b"...#...",
            b"...#...", b"...#...", b".......", b".......", b".......",
        ]),
        'Z' => pack_glyph([
            b".......", b".#####.", b".....#.", b"....#..", b"...#...", b"..#....", b".#.....",
            b".#.....", b".#####.", b".......", b".......", b".......",
        ]),
        '[' => pack_glyph([
            b".......", b"..###..", b"..#....", b"..#....", b"..#....", b"..#....", b"..#....",
            b"..#....", b"..###..", b".......", b".......", b".......",
        ]),
        '\\' => pack_glyph([
            b".......", b".#.....", b"..#....", b"..#....", b"...#...", b"....#..", b"....#..",
            b".....#.", b".....#.", b".......", b".......", b".......",
        ]),
        ']' => pack_glyph([
            b".......", b"..###..", b"....#..", b"....#..", b"....#..", b"....#..", b"....#..",
            b"....#..", b"..###..", b".......", b".......", b".......",
        ]),
        '^' => pack_glyph([
            b".......", b"...#...", b"..#.#..", b".#...#.", b".......", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        '_' => pack_glyph([
            b".......", b".......", b".......", b".......", b".......", b".......", b".......",
            b".......", b".......", b".#####.", b".......", b".......",
        ]),
        '`' => pack_glyph([
            b".......", b"..#....", b"...#...", b".......", b".......", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        'a' => pack_glyph([
            b".......", b".......", b".......", b"..###..", b".....#.", b"..####.", b".#...#.",
            b".#..##.", b"..##.#.", b".......", b".......", b".......",
        ]),
        'b' => pack_glyph([
            b".......", b".#.....", b".#.....", b".####..", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b".####..", b".......", b".......", b".......",
        ]),
        'c' => pack_glyph([
            b".......", b".......", b".......", b"..###..", b".#...#.", b".#.....", b".#.....",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'd' => pack_glyph([
            b".......", b".....#.", b".....#.", b"..####.", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b"..####.", b".......", b".......", b".......",
        ]),
        'e' => pack_glyph([
            b".......", b".......", b".......", b"..###..", b".#...#.", b".#####.", b".#.....",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'f' => pack_glyph([
            b".......", b"...##..", b"..#..#.", b"..#....", b".####..", b"..#....", b"..#....",
            b"..#....", b"..#....", b".......", b".......", b".......",
        ]),
        'g' => pack_glyph([
            b".......", b".......", b".......", b"..####.", b".#...#.", b".#...#.", b".#...#.",
            b"..####.", b".....#.", b".#...#.", b"..###..", b".......",
        ]),
        'h' => pack_glyph([
            b".......", b".#.....", b".#.....", b".####..", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'i' => pack_glyph([
            b".......", b"...#...", b".......", b"..##...", b"...#...", b"...#...", b"...#...",
            b"...#...", b"..###..", b".......", b".......", b".......",
        ]),
        'j' => pack_glyph([
            b".......", b"....#..", b".......", b"...##..", b"....#..", b"....#..", b"....#..",
            b"....#..", b".#..#..", b".#..#..", b"..##...", b".......",
        ]),
        'k' => pack_glyph([
            b".......", b".#.....", b".#.....", b".#..#..", b".#.#...", b".##....", b".#.#...",
            b".#..#..", b".#...#.", b".......", b".......", b".......",
        ]),
        'l' => pack_glyph([
            b".......", b"..##...", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...",
            b"...#...", b"..###..", b".......", b".......", b".......",
        ]),
        'm' => pack_glyph([
            b".......", b".......", b".......", b"##.#...", b"#.#.#..", b"#.#.#..", b"#.#.#..",
            b"#.#.#..", b"#...#..", b".......", b".......", b".......",
        ]),
        'n' => pack_glyph([
            b".......", b".......", b".......", b".####..", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b".#...#.", b".......", b".......", b".......",
        ]),
        'o' => pack_glyph([
            b".......", b".......", b".......", b"..###..", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        'p' => pack_glyph([
            b".......", b".......", b".......", b".####..", b".#...#.", b".#...#.", b".#...#.",
            b".####..", b".#.....", b".#.....", b".#.....", b".......",
        ]),
        'q' => pack_glyph([
            b".......", b".......", b".......", b"..####.", b".#...#.", b".#...#.", b".#...#.",
            b"..####.", b".....#.", b".....#.", b".....#.", b".......",
        ]),
        'r' => pack_glyph([
            b".......", b".......", b".......", b".#.###.", b".##..#.", b".#.....", b".#.....",
            b".#.....", b".#.....", b".......", b".......", b".......",
        ]),
        's' => pack_glyph([
            b".......", b".......", b".......", b"..####.", b".#.....", b"..###..", b".....#.",
            b".#...#.", b"..###..", b".......", b".......", b".......",
        ]),
        't' => pack_glyph([
            b".......", b"..#....", b"..#....", b".####..", b"..#....", b"..#....", b"..#....",
            b"..#..#.", b"...##..", b".......", b".......", b".......",
        ]),
        'u' => pack_glyph([
            b".......", b".......", b".......", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b".#..##.", b"..##.#.", b".......", b".......", b".......",
        ]),
        'v' => pack_glyph([
            b".......", b".......", b".......", b".#...#.", b".#...#.", b".#...#.", b"..#.#..",
            b"..#.#..", b"...#...", b".......", b".......", b".......",
        ]),
        'w' => pack_glyph([
            b".......", b".......", b".......", b"#.....#", b"#.....#", b"#..#..#", b"#..#..#",
            b"#.#.#.#", b".#...#.", b".......", b".......", b".......",
        ]),
        'x' => pack_glyph([
            b".......", b".......", b".......", b".#...#.", b"..#.#..", b"...#...", b"...#...",
            b"..#.#..", b".#...#.", b".......", b".......", b".......",
        ]),
        'y' => pack_glyph([
            b".......", b".......", b".......", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b"..####.", b".....#.", b".#...#.", b"..###..", b".......",
        ]),
        'z' => pack_glyph([
            b".......", b".......", b".......", b".#####.", b"....#..", b"...#...", b"..#....",
            b".#.....", b".#####.", b".......", b".......", b".......",
        ]),
        '{' => pack_glyph([
            b".......", b"...##..", b"..#....", b"..#....", b".#.....", b"..#....", b"..#....",
            b"..#....", b"...##..", b".......", b".......", b".......",
        ]),
        '|' => pack_glyph([
            b".......", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...", b"...#...",
            b"...#...", b"...#...", b".......", b".......", b".......",
        ]),
        '}' => pack_glyph([
            b".......", b"..##...", b"....#..", b"....#..", b".....#.", b"....#..", b"....#..",
            b"....#..", b"..##...", b".......", b".......", b".......",
        ]),
        '~' => pack_glyph([
            b".......", b".......", b".......", b"..##.#.", b".#..##.", b".......", b".......",
            b".......", b".......", b".......", b".......", b".......",
        ]),
        _ => pack_glyph([
            b".......", b".#####.", b".#...#.", b".#...#.", b".#...#.", b".#...#.", b".#...#.",
            b".#...#.", b".#####.", b".......", b".......", b".......",
        ]),
    }
}

fn fixture_01_code_editor_dark() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [24, 26, 31]);
    // Title / tab bar
    c.fill_rect(0, 0, WIDTH as i32, 34, [33, 37, 43]);
    c.fill_circle(18, 17, 6, [255, 95, 86]);
    c.fill_circle(38, 17, 6, [255, 189, 46]);
    c.fill_circle(58, 17, 6, [39, 201, 63]);
    c.fill_rect(260, 0, 195, 34, [40, 44, 52]);
    c.fill_rect(260, 0, 195, 2, [97, 175, 239]);
    c.draw_text(274, 11, "src/appshot/webp.rs", [220, 223, 228], false);
    c.draw_text(472, 11, "src/appshot/mod.rs", [130, 137, 151], false);
    c.draw_text(648, 11, "examples/bench-appshot.rs", [130, 137, 151], false);

    // Sidebar file tree
    c.fill_rect(0, 34, 260, HEIGHT as i32 - 58, [29, 32, 38]);
    c.fill_rect(259, 34, 1, HEIGHT as i32 - 58, [48, 53, 62]);
    c.draw_text_bold(16, 46, "EXPLORER - FATFISH", [152, 160, 176]);
    let files = [
        "v src/",
        "  v appshot/",
        "    dhash.rs",
        "    import.rs",
        "    mod.rs",
        "    ocr.rs",
        "    provider.rs",
        "    redact.rs",
        "    ring.rs",
        "  > webp.rs",
        "  > engine/",
        "  > journal/",
        "  > bin/",
        "v examples/",
        "    bench-appshot.rs",
        "    bench-search.rs",
        "    bench-sync.rs",
        "    search-eval.rs",
        "v scripts/",
        "    check.sh",
        "    no-network.sh",
        "    supply-chain.sh",
        "  Cargo.toml",
        "  Cargo.lock",
        "  deny.toml",
    ];
    for (i, name) in files.iter().enumerate() {
        let y = 74 + (i as i32) * 20;
        if name.contains("webp.rs") {
            c.fill_rect(4, y - 3, 250, 18, [44, 50, 62]);
        }
        let col = if name.contains("webp.rs") {
            [230, 234, 240]
        } else {
            [156, 163, 175]
        };
        c.draw_text(14, y, name, col, false);
    }

    // Gutter + syntax-highlighted Rust code lines
    c.fill_rect(260, 34, 54, HEIGHT as i32 - 58, [26, 29, 35]);
    let code_lines: &[(&str, &str, &str)] = &[
        (
            "pub fn ",
            "validate_webp",
            "(bytes: &[u8]) -> Result<WebpInfo, WebpError> {",
        ),
        (
            "    if ",
            "bytes.is_empty()",
            " { return Err(WebpError::Empty); }",
        ),
        (
            "    if ",
            "bytes.len() > MAX_WEBP_BYTES",
            " { return Err(WebpError::TooLarge); }",
        ),
        (
            "    let ",
            "riff_size",
            " = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;",
        ),
        (
            "    let ",
            "Some(expected_len)",
            " = riff_size.checked_add(8) else { return Err(Truncated); };",
        ),
        (
            "    while ",
            "offset < bytes.len()",
            " { // strict zero-allocation RIFF chunk walk",
        ),
        (
            "        match ",
            "fourcc",
            " { b\"EXIF\" | b\"XMP \" | b\"ICCP\" => return Err(ForbiddenMetadata),",
        ),
        (
            "            b\"VP8 \" => ",
            "parse_vp8_dimensions",
            "(payload)?, // lossy keyframe header",
        ),
        (
            "            b\"VP8L\" => ",
            "parse_vp8l_dimensions",
            "(payload)?, // lossless header",
        ),
        (
            "            _ => ",
            "return Err",
            "(WebpError::UnknownChunk), // fail closed on unknown tags",
        ),
        (
            "        } // ",
            "offset = padded_end;",
            " enforce zero padding byte on odd chunk sizes",
        ),
        (
            "    } // ",
            "Ok(WebpInfo { width, height })",
            " verified <= 1568px long edge",
        ),
    ];
    for row in 0..56 {
        let y = 48 + row * 17;
        if row == 14 {
            c.fill_rect(314, y - 2, 1110, 17, [38, 43, 54]);
        }
        let ln = format!("{:>4}", row + 1);
        c.draw_text(270, y, &ln, [92, 99, 112], false);
        let (kw, ident, rest) = code_lines[(row as usize) % code_lines.len()];
        c.draw_text(326, y, kw, [198, 120, 221], false);
        let x1 = 326 + (kw.len() as i32) * 8;
        c.draw_text(x1, y, ident, [97, 175, 239], false);
        let x2 = x1 + (ident.len() as i32) * 8;
        let rest_col = if rest.contains("//") {
            [152, 195, 121]
        } else {
            [205, 212, 224]
        };
        c.draw_text(x2, y, rest, rest_col, false);
    }

    // Minimap on right
    c.fill_rect(1430, 34, 138, HEIGHT as i32 - 58, [22, 24, 29]);
    let mut rng = Rng(101);
    for row in 0..240 {
        let y = 44 + row * 4;
        let len = 24 + (rng.next_u8() as i32 % 90);
        let col = match row % 5 {
            0 => [120, 82, 140],
            1 => [72, 118, 160],
            2 => [98, 132, 88],
            _ => [95, 102, 114],
        };
        c.fill_rect(1442, y, len, 2, col);
    }

    // Status bar
    c.fill_rect(0, HEIGHT as i32 - 24, WIDTH as i32, 24, [33, 66, 112]);
    c.draw_text(
        14,
        HEIGHT as i32 - 18,
        "main*  w7c-webp-gate  |  0 errors  0 warnings  |  Ln 15, Col 42  UTF-8  Rust 2024",
        [235, 242, 255],
        false,
    );
    c.into_fixture("01_code_editor_dark")
}

fn fixture_02_light_doc_browser() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [252, 252, 253]);
    // Browser chrome
    c.fill_rect(0, 0, WIDTH as i32, 76, [238, 240, 244]);
    c.fill_rect(0, 75, WIDTH as i32, 1, [210, 214, 220]);
    c.fill_rounded_rect(16, 8, 220, 26, 6, [252, 252, 253]);
    c.draw_text(28, 15, "RFC 6386 & WebP Spec - Docs", [36, 41, 47], true);
    c.fill_rounded_rect(120, 42, 980, 26, 12, [255, 255, 255]);
    c.stroke_rect(120, 42, 980, 26, [208, 213, 221]);
    c.draw_text(
        138,
        49,
        "local://docs/architecture/appshot-storage-format#webp-benchmark-gate",
        [72, 82, 94],
        true,
    );

    // Left TOC sidebar
    c.fill_rect(0, 76, 270, HEIGHT as i32 - 76, [246, 248, 250]);
    c.fill_rect(269, 76, 1, HEIGHT as i32 - 76, [222, 226, 232]);
    let toc = [
        "1. Overview",
        "2. Capture Redaction",
        "3. Storage Budget",
        "4. WebP Container Rules",
        "   4.1 VP8 Keyframes",
        "   4.2 VP8L Lossless",
        "   4.3 Metadata Stripping",
        "5. Visual Legibility",
        "6. Ring Eviction (512 MiB)",
        "7. Encryption Envelope",
    ];
    for (i, item) in toc.iter().enumerate() {
        let y = 104 + (i as i32) * 28;
        let col = if i == 3 { [15, 98, 254] } else { [55, 65, 81] };
        c.draw_text(24, y, item, col, true);
    }

    // Main documentation article
    c.draw_text_bold(
        320,
        104,
        "4. WebP Container & Legibility Verification Gate",
        [17, 24, 39],
    );
    c.fill_rect(320, 126, 860, 1, [226, 232, 240]);

    let paragraphs = [
        "macOS ImageIO ships without a WebP encoder (org.webmproject.webp is absent on stock hosts).",
        "Every stored appshot frame is capped at 1568px on the long edge and stored inside SQLCipher.",
        "To keep the 512 MiB image ring deep enough for multi-week visual recall, the encoder must beat",
        "stripped PNG by at least 3.0x on median/mean size while staying <= 150 ms p50 in release mode.",
        "Crisp 12-14px UI text must remain sharp after decoding: numbers like 0/8/6/9, identifiers like",
        "encode_stripped_png, punctuation : ; / . -> and tight monospace grids must not smear or halo.",
    ];
    for (i, line) in paragraphs.iter().enumerate() {
        c.draw_text(320, 146 + (i as i32) * 22, line, [31, 41, 55], true);
    }

    // Callout box
    c.fill_rounded_rect(320, 296, 860, 92, 6, [239, 246, 255]);
    c.fill_rect(320, 296, 4, 92, [37, 99, 235]);
    c.draw_text_bold(
        340,
        310,
        "IMPORTANT: Zero-Metadata Container Invariant",
        [30, 64, 175],
    );
    c.draw_text(
        340,
        334,
        "EXIF, XMP, ICCP, and ANIM chunks are hard-rejected by validate_webp(&bytes).",
        [30, 58, 138],
        true,
    );
    c.draw_text(
        340,
        356,
        "Only clean single-chunk VP8 or VP8L payloads <= 1,048,576 bytes pass admission.",
        [30, 58, 138],
        true,
    );

    // Code block
    c.fill_rounded_rect(320, 412, 860, 150, 6, [243, 244, 246]);
    c.stroke_rect(320, 412, 860, 150, [209, 213, 219]);
    let snippet = [
        "let (mime, projection, bytes) = encode_stored(&rgba, 1568, 1045)?;",
        "assert_eq!(mime, \"image/webp\");",
        "let info = validate_webp(&bytes).expect(\"zero-metadata container\");",
        "assert_eq!((info.width, info.height), (1568, 1045));",
        "// 12px identifiers: lI1 O0Q rn/m vv/w 0123456789 !@#$%^&*()_+-=[]{}|;:',.<>/?",
    ];
    for (i, line) in snippet.iter().enumerate() {
        c.draw_text(340, 432 + (i as i32) * 24, line, [17, 24, 39], false);
    }

    // Additional paragraphs filling page
    for row in 0..18 {
        let y = 590 + row * 22;
        let line = format!(
            "Section 4.{:02}: Measured corpus item #{:02} - verify 1px vertical stems, diacritics, and contrast ratio >= 85%.",
            row + 1,
            (row % 10) + 1
        );
        c.draw_text(320, y, &line, [45, 55, 72], true);
    }
    c.into_fixture("02_light_doc_browser")
}

fn fixture_03_terminal_grid() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [16, 18, 22]);
    // Top tmux bar
    c.fill_rect(0, 0, WIDTH as i32, 24, [28, 33, 40]);
    c.draw_text(
        10,
        6,
        "[0] 0:cargo*  1:git  2:htop  3:bench  |  fatfish-worktree  |  17:08 UTC",
        [139, 233, 253],
        false,
    );
    // Split divider
    c.fill_rect(784, 24, 2, HEIGHT as i32 - 24, [68, 76, 86]);
    c.fill_rect(0, 520, WIDTH as i32, 2, [68, 76, 86]);

    // Pane 1 (top-left): cargo test output
    for i in 0..29 {
        let y = 34 + i * 16;
        let line = format!(
            "test appshot::webp::tests::case_{:02}_roundtrip_1568x1045 ... ok (0.{:02}ms)",
            i + 1,
            (i * 7 + 13) % 97
        );
        c.draw_text(12, y, &line, [166, 226, 46], false);
    }
    // Pane 2 (top-right): git log
    for i in 0..29 {
        let y = 34 + i * 16;
        let hash = format!("{:07x}", 0x7e0eafdu32.wrapping_sub((i as u32) * 0x13579));
        c.draw_text(798, y, &hash, [241, 250, 140], false);
        let msg = format!(
            " feat(appshot): gate fixture {:02} ratio=3.{:1}x p50={:2}ms",
            i + 1,
            (i % 9) + 1,
            18 + (i * 3) % 60
        );
        c.draw_text(862, y, &msg, [224, 230, 240], false);
    }
    // Pane 3 (bottom-left): htop-like bars
    for i in 0..16 {
        let y = 536 + i * 28;
        let label = format!("CPU{:02} [", i);
        c.draw_text(12, y, &label, [139, 233, 253], false);
        let pct = 15 + ((i * 23 + 11) % 78);
        let bar_w = pct * 5;
        let bar_col = if pct > 70 {
            [255, 85, 85]
        } else if pct > 45 {
            [241, 250, 140]
        } else {
            [80, 250, 123]
        };
        c.fill_rect(76, y + 1, bar_w, 10, bar_col);
        c.fill_rect(76 + bar_w, y + 1, 500 - bar_w, 10, [36, 41, 49]);
        c.draw_text(
            584,
            y,
            &format!("] {:2}.{:1}%", pct, (i * 3) % 10),
            [248, 248, 242],
            false,
        );
    }
    // Pane 4 (bottom-right): dense hex/metric dump
    let mut rng = Rng(303);
    for i in 0..30 {
        let y = 534 + i * 16;
        let row = format!(
            "{:08x}: {:08x} {:08x} {:08x} {:08x} | RIFF.WEBP.VP8L.{:02}",
            i * 16,
            rng.next_u64() as u32,
            rng.next_u64() as u32,
            rng.next_u64() as u32,
            rng.next_u64() as u32,
            i
        );
        c.draw_text(798, y, &row, [189, 147, 249], false);
    }
    c.into_fixture("03_terminal_grid")
}

fn fixture_04_dashboard_cards() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [15, 23, 42]);
    // Header gradient bar
    c.fill_gradient_rect(
        0,
        0,
        WIDTH as i32,
        68,
        [[30, 41, 59], [17, 24, 39], [15, 23, 42], [15, 23, 42]],
    );
    c.draw_text_bold(
        28,
        24,
        "FATFISH LOCAL TELEMETRY DASHBOARD (SYNTHETIC)",
        [248, 250, 252],
    );
    c.fill_rounded_rect(1340, 18, 196, 30, 14, [20, 83, 45]);
    c.draw_text(1360, 27, "RING HEALTH: 99.4%", [134, 239, 172], false);

    // 4 KPI cards across top
    let kpis = [
        ("STORED FRAMES", "4,812", "+12.4% vs 7d", [56, 189, 248]),
        ("MEDIAN RATIO", "4.28x", "Target >= 3.00x", [52, 211, 153]),
        ("ENCODE P50", "41.8ms", "Budget <= 150ms", [251, 191, 36]),
        ("RING USAGE", "318 MiB", "512 MiB cap", [167, 139, 250]),
    ];
    for (i, (title, val, sub, accent)) in kpis.iter().enumerate() {
        let x = 28 + (i as i32) * 384;
        c.fill_rounded_rect(x, 92, 360, 148, 12, [30, 41, 59]);
        c.stroke_rect(x, 92, 360, 148, [51, 65, 85]);
        c.fill_rect(x + 16, 108, 4, 34, *accent);
        c.draw_text(x + 30, 110, title, [148, 163, 184], false);
        c.draw_text_bold(x + 30, 136, val, [248, 250, 252]);
        c.draw_text(x + 30, 166, sub, *accent, false);
        // Sparkline
        for s in 0..38 {
            let sx0 = x + 28 + s * 8;
            let sy0 = 216 - ((s * 7 + (i as i32) * 13) % 24);
            let sy1 = 216 - (((s + 1) * 7 + (i as i32) * 13) % 24);
            c.draw_line(sx0, sy0, sx0 + 8, sy1, *accent);
        }
    }

    // Large bar-chart card left
    c.fill_rounded_rect(28, 266, 980, 420, 12, [30, 41, 59]);
    c.draw_text_bold(
        50,
        288,
        "Frame Payload Size by App Category (KiB)",
        [241, 245, 249],
    );
    for g in 0..6 {
        let gy = 340 + g * 52;
        c.fill_rect(90, gy, 880, 1, [51, 65, 85]);
        c.draw_text(
            42,
            gy - 5,
            &format!("{:>3}K", (5 - g) * 100),
            [148, 163, 184],
            false,
        );
    }
    let bars = [
        ("Code", 240, 62),
        ("Docs", 210, 58),
        ("Term", 185, 44),
        ("Dash", 310, 74),
        ("Grid", 275, 68),
        ("Diag", 195, 52),
        ("Grad", 490, 96),
        ("Chat", 260, 64),
        ("Foto", 520, 118),
        ("App", 380, 82),
    ];
    for (i, (lbl, png_h, webp_h)) in bars.iter().enumerate() {
        let bx = 112 + (i as i32) * 86;
        let ph = (*png_h * 250) / 550;
        let wh = (*webp_h * 250) / 550;
        c.fill_gradient_rect(
            bx,
            600 - ph,
            26,
            ph,
            [[96, 165, 250], [59, 130, 246], [37, 99, 235], [29, 78, 216]],
        );
        c.fill_gradient_rect(
            bx + 30,
            600 - wh,
            26,
            wh,
            [[52, 211, 153], [16, 185, 129], [5, 150, 105], [4, 120, 87]],
        );
        c.draw_text(bx + 4, 616, lbl, [203, 213, 225], false);
    }

    // Donut chart card right
    c.fill_rounded_rect(1032, 266, 508, 420, 12, [30, 41, 59]);
    c.draw_text_bold(1056, 288, "Storage Share Breakdown", [241, 245, 249]);
    let (cx, cy) = (1286i32, 468i32);
    for dy in -120..=120 {
        for dx in -120..=120 {
            let d2 = dx * dx + dy * dy;
            if (48 * 48..=118 * 118).contains(&d2) {
                let ang = (dy as f32).atan2(dx as f32);
                let col = if ang < -1.0 {
                    [56, 189, 248]
                } else if ang < 0.7 {
                    [52, 211, 153]
                } else if ang < 2.1 {
                    [251, 191, 36]
                } else {
                    [167, 139, 250]
                };
                c.set_px(cx + dx, cy + dy, col);
            }
        }
    }
    c.draw_text_bold(1254, 462, "512 MiB", [248, 250, 252]);
    c.draw_text(
        1066,
        628,
        "Code 34%  Docs 28%  Media 22%  Other 16%",
        [203, 213, 225],
        false,
    );

    // Bottom activity strip
    c.fill_rounded_rect(28, 712, 1512, 304, 12, [30, 41, 59]);
    c.draw_text_bold(50, 732, "Recent Synthetic Capture Runs", [241, 245, 249]);
    for row in 0..10 {
        let y = 766 + row * 24;
        if row % 2 == 0 {
            c.fill_rect(44, y - 3, 1480, 22, [36, 48, 68]);
        }
        let txt = format!(
            "2026-12-09T17:{:02}:12Z   fixture_{:02}   1568x1045   masks=2   dhash=ok   ocr_chars={:4}   status=STORED",
            10 + row,
            row + 1,
            420 + row * 37
        );
        c.draw_text(56, y, &txt, [226, 232, 240], false);
    }
    c.into_fixture("04_dashboard_cards")
}

fn fixture_05_dense_table() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [255, 255, 255]);
    c.fill_rect(0, 0, WIDTH as i32, 48, [241, 245, 249]);
    c.draw_text_bold(
        20,
        16,
        "LEDGER / BENCHMARK MATRIX - 1568x1045 DENSE TABULAR VIEW",
        [15, 23, 42],
    );

    // Table header
    c.fill_rect(0, 48, WIDTH as i32, 32, [30, 41, 59]);
    let cols = [
        (16, "ID"),
        (96, "FIXTURE NAME"),
        (320, "RESOLUTION"),
        (450, "PNG BYTES"),
        (590, "WEBP BYTES"),
        (730, "RATIO"),
        (830, "ENC MS"),
        (930, "PSNR DB"),
        (1040, "SSIM"),
        (1140, "TEXT MAE"),
        (1260, "CONTRAST"),
        (1390, "VERDICT"),
    ];
    for &(x, h) in &cols {
        c.draw_text_bold(x, 58, h, [248, 250, 252]);
    }

    for row in 0..46 {
        let y = 84 + row * 21;
        let bg = if row % 2 == 0 {
            [255, 255, 255]
        } else {
            [248, 250, 252]
        };
        c.fill_rect(0, y, WIDTH as i32, 21, bg);
        c.fill_rect(0, y + 20, WIDTH as i32, 1, [226, 232, 240]);

        let png_b = 180_000 + (row * 17_321) % 620_000;
        let webp_b = png_b / (3 + (row % 4));
        let ratio = png_b as f64 / webp_b as f64;
        let ms = 22.4 + ((row * 13) % 75) as f64;
        let psnr = 34.5 + ((row * 7) % 90) as f64 / 10.0;
        let ssim = 0.942 + ((row * 3) % 50) as f64 / 1000.0;

        c.draw_text(16, y + 4, &format!("R{:04}", row + 1), [71, 85, 105], false);
        c.draw_text(
            96,
            y + 4,
            &format!("screen_sample_{:02}.rgba", row + 1),
            [15, 23, 42],
            false,
        );
        c.draw_text(320, y + 4, "1568 x 1045", [51, 65, 85], false);
        c.draw_text(450, y + 4, &format!("{png_b:>9}"), [15, 23, 42], false);
        c.draw_text(590, y + 4, &format!("{webp_b:>9}"), [15, 23, 42], false);
        c.draw_text(730, y + 4, &format!("{ratio:>5.2}x"), [15, 118, 110], false);
        c.draw_text(830, y + 4, &format!("{ms:>5.1}ms"), [51, 65, 85], false);
        c.draw_text(930, y + 4, &format!("{psnr:>6.2}"), [30, 64, 175], false);
        c.draw_text(1040, y + 4, &format!("{ssim:>6.4}"), [30, 64, 175], false);
        c.draw_text(
            1140,
            y + 4,
            &format!("{:>5.2}", 1.2 + (row % 9) as f64 * 0.4),
            [100, 116, 139],
            false,
        );
        c.draw_text(
            1260,
            y + 4,
            &format!("{:>5.1}%", 88.0 + (row % 11) as f64),
            [22, 101, 52],
            false,
        );

        let pill_bg = if row % 5 == 0 {
            [254, 243, 199]
        } else {
            [220, 252, 231]
        };
        let pill_fg = if row % 5 == 0 {
            [146, 64, 14]
        } else {
            [22, 101, 52]
        };
        c.fill_rounded_rect(1388, y + 2, 112, 16, 7, pill_bg);
        c.draw_text(
            1402,
            y + 4,
            if row % 5 == 0 { "CHECK-Q" } else { "PASS-OK" },
            pill_fg,
            false,
        );
    }
    // Vertical column dividers
    for &(x, _) in &cols[1..] {
        c.fill_rect(x - 10, 48, 1, HEIGHT as i32 - 48, [226, 232, 240]);
    }
    c.into_fixture("05_dense_table")
}

fn fixture_06_diagram_canvas() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [248, 250, 252]);
    // Dot grid background
    for y in (24..HEIGHT as i32).step_by(24) {
        for x in (24..WIDTH as i32).step_by(24) {
            c.set_px(x, y, [203, 213, 225]);
        }
    }
    // Swimlanes
    let lanes = [
        (
            40,
            40,
            1488,
            290,
            [239, 246, 255],
            [147, 197, 253],
            "LANE 1: CAPTURE & REDACTION",
        ),
        (
            40,
            360,
            1488,
            300,
            [240, 253, 244],
            [134, 239, 172],
            "LANE 2: ENCODE & VALIDATE GATE",
        ),
        (
            40,
            690,
            1488,
            310,
            [250, 245, 255],
            [216, 180, 254],
            "LANE 3: SQLCIPHER JOURNAL & RING",
        ),
    ];
    for &(x, y, w, h, bg, bd, title) in &lanes {
        c.fill_rounded_rect(x, y, w, h, 14, bg);
        c.stroke_rect(x, y, w, h, bd);
        c.draw_text_bold(x + 20, y + 16, title, [30, 41, 59]);
    }

    // Nodes with subtle drop shadows
    let nodes = [
        (
            90,
            110,
            280,
            130,
            [255, 255, 255],
            [37, 99, 235],
            "1. Window Capture",
            "Raw RGBA 3136x2090",
            "Bundle denylist check",
        ),
        (
            470,
            110,
            280,
            130,
            [255, 255, 255],
            [37, 99, 235],
            "2. Pixel Redaction",
            "Paint #080808 +4px",
            "Before OCR & encode",
        ),
        (
            850,
            110,
            280,
            130,
            [255, 255, 255],
            [37, 99, 235],
            "3. Downscale",
            "Long edge <= 1568px",
            "Exact mask repaint",
        ),
        (
            1210,
            110,
            280,
            130,
            [255, 255, 255],
            [37, 99, 235],
            "4. OCR & dHash",
            "4x4 tiled dHash",
            "Secret gate drop",
        ),
        (
            160,
            440,
            320,
            140,
            [255, 255, 255],
            [5, 150, 105],
            "5. encode_stored()",
            "Pure-Rust encoder",
            "Zero C / zero unsafe",
        ),
        (
            620,
            440,
            320,
            140,
            [255, 255, 255],
            [5, 150, 105],
            "6. validate_webp()",
            "Single VP8/VP8L chunk",
            "Zero EXIF/XMP/ICCP",
        ),
        (
            1080,
            440,
            340,
            140,
            [255, 255, 255],
            [5, 150, 105],
            "7. Size & Quality",
            "<= 1 MiB payload cap",
            "Crisp 12-14px legibility",
        ),
        (
            260,
            770,
            420,
            150,
            [255, 255, 255],
            [126, 34, 206],
            "8. Paired Envelope",
            "appshot-text/1 + image",
            "Zeroizing<Vec<u8>>",
        ),
        (
            860,
            770,
            460,
            150,
            [255, 255, 255],
            [126, 34, 206],
            "9. 512 MiB Ring",
            "LRU eviction (unpinned)",
            "FTS5 + vector recall",
        ),
    ];
    for &(x, y, w, h, bg, accent, t, l1, l2) in &nodes {
        c.blend_rect(x + 6, y + 6, w, h, [15, 23, 42], 24);
        c.fill_rounded_rect(x, y, w, h, 10, bg);
        c.stroke_rect(x, y, w, h, accent);
        c.fill_rect(x, y, w, 6, accent);
        c.draw_text_bold(x + 18, y + 24, t, [15, 23, 42]);
        c.draw_text(x + 18, y + 58, l1, [51, 65, 85], true);
        c.draw_text(x + 18, y + 84, l2, [100, 116, 139], true);
    }

    // Arrows connecting nodes
    let edges = [
        (370, 175, 470, 175),
        (750, 175, 850, 175),
        (1130, 175, 1210, 175),
        (1350, 240, 320, 440),
        (480, 510, 620, 510),
        (940, 510, 1080, 510),
        (1250, 580, 470, 770),
        (680, 845, 860, 845),
    ];
    for &(x0, y0, x1, y1) in &edges {
        c.draw_line(x0, y0, x1, y1, [71, 85, 105]);
        c.draw_line(x0, y0 + 1, x1, y1 + 1, [71, 85, 105]);
    }
    c.into_fixture("06_diagram_canvas")
}

fn fixture_07_mixed_grad_text() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [12, 16, 28]);
    // Smooth multi-stop mesh gradient wallpaper backdrop with subtle radial glows
    let mut rng = Rng(707);
    for y in 0..HEIGHT as i32 {
        let fy = y as f32 / HEIGHT as f32;
        for x in 0..WIDTH as i32 {
            let fx = x as f32 / WIDTH as f32;
            let dx1 = fx - 0.25;
            let dy1 = fy - 0.30;
            let glow1 = (-(dx1 * dx1 + dy1 * dy1) * 7.0).exp();
            let dx2 = fx - 0.78;
            let dy2 = fy - 0.72;
            let glow2 = (-(dx2 * dx2 + dy2 * dy2) * 5.5).exp();
            let wave = ((fx * 9.0 + fy * 4.0).sin() * 0.5 + 0.5) * 28.0;
            let dither = (rng.next_u8() as i32 % 3) - 1;
            let r = (24.0 + fx * 62.0 + glow1 * 175.0 + glow2 * 55.0 + wave + dither as f32)
                .clamp(0.0, 255.0) as u8;
            let g = (28.0 + fy * 54.0 + glow1 * 68.0 + glow2 * 145.0 + dither as f32)
                .clamp(0.0, 255.0) as u8;
            let b = (68.0 + (1.0 - fx) * 95.0 + glow1 * 120.0 + glow2 * 165.0 + dither as f32)
                .clamp(0.0, 255.0) as u8;
            c.set_px(x, y, [r, g, b]);
        }
    }

    // Translucent floating glass panels with crisp 12-14px text overlays
    let cards = [
        (80, 90, 680, 410, "DARK GLASS PANEL - 12px CRISP TEXT"),
        (808, 90, 680, 410, "GRADIENT OVERLAY - HIGH CONTRAST CHECK"),
        (
            80,
            540,
            1408,
            420,
            "WIDE COMPOSITE PANEL - MIXED PHOTO + UI",
        ),
    ];
    for (idx, &(x, y, w, h, title)) in cards.iter().enumerate() {
        let base = if idx == 1 {
            [248, 250, 252]
        } else {
            [16, 22, 34]
        };
        let alpha = if idx == 1 { 215 } else { 196 };
        let fg = if idx == 1 {
            [15, 23, 42]
        } else {
            [241, 245, 249]
        };
        let muted = if idx == 1 {
            [71, 85, 105]
        } else {
            [165, 180, 204]
        };
        c.blend_rect(x, y, w, h, base, alpha);
        c.stroke_rect(x, y, w, h, [200, 214, 240]);
        c.draw_text_bold(x + 24, y + 22, title, fg);
        for line in 0..14 {
            let ly = y + 60 + line * 22;
            let sample = format!(
                "[{:02}] The quick brown fox jumps over 13 lazy dogs: 0O1Il 8B6G9Q {{a+b=c}} 98.7%",
                line + 1
            );
            c.draw_text(
                x + 24,
                ly,
                &sample[..sample.len().min(((w - 48) / 8) as usize)],
                if line % 3 == 0 { fg } else { muted },
                idx == 1,
            );
        }
    }
    c.into_fixture("07_mixed_grad_text")
}

fn fixture_08_chat_slack_ui() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [255, 255, 255]);
    // Left workspace + channel rail
    c.fill_gradient_rect(
        0,
        0,
        290,
        HEIGHT as i32,
        [[34, 24, 48], [45, 28, 64], [24, 18, 36], [30, 22, 44]],
    );
    c.draw_text_bold(20, 20, "fatfish-synth-team", [255, 255, 255]);
    let channels = [
        "# general",
        "# engineering",
        "# appshot-webp",
        "# perf-benchmarks",
        "# releases",
        "# design-qa",
        "DM: Alex Rivera",
        "DM: Samira Patel",
        "DM: Devon Brooks",
    ];
    for (i, ch) in channels.iter().enumerate() {
        let y = 66 + (i as i32) * 30;
        if i == 2 {
            c.fill_rounded_rect(12, y - 6, 266, 26, 6, [74, 48, 109]);
        }
        c.draw_text(
            24,
            y,
            ch,
            if i == 2 {
                [255, 255, 255]
            } else {
                [200, 188, 218]
            },
            false,
        );
    }

    // Header
    c.fill_rect(290, 0, WIDTH as i32 - 290, 56, [250, 250, 252]);
    c.fill_rect(290, 55, WIDTH as i32 - 290, 1, [226, 232, 240]);
    c.draw_text_bold(
        316,
        20,
        "# appshot-webp   |   Pure-Rust benchmark gate discussion",
        [15, 23, 42],
    );

    // Messages with shaded avatars and inline code blocks
    let msgs: [(&str, &str, [u8; 3], &str); 8] = [
        (
            "Alex Rivera",
            "16:42",
            [59, 130, 246],
            "Ran the 10-image synthetic corpus at 1568x1045 with stripped PNG baseline.",
        ),
        (
            "Samira Patel",
            "16:44",
            [16, 185, 129],
            "Check both VP8L lossless and VP8 lossy in image-webp 0.2.5 - watch 12px stem contrast!",
        ),
        (
            "Devon Brooks",
            "16:47",
            [245, 158, 11],
            "Remember D1 requires >= 3.0x compression ratio AND <= 150ms p50 AND <= 3 new crates.",
        ),
        (
            "Alex Rivera",
            "16:51",
            [59, 130, 246],
            "byteorder-lite + quick-error + image-webp is exactly +3 crates, all MIT/Apache-2.0.",
        ),
        (
            "Samira Patel",
            "16:55",
            [16, 185, 129],
            "Also check single-chunk VP8 container purity: no VP8X/EXIF/XMP/ICCP/ANIM bytes.",
        ),
        (
            "Devon Brooks",
            "17:01",
            [245, 158, 11],
            "Watch VP8 filter_level=63 on thin 1px fonts - measure text-region PSNR & contrast!",
        ),
        (
            "Alex Rivera",
            "17:04",
            [59, 130, 246],
            "Including docs/images/fatfish-app.png downscaled from 2160x1440 to 1568x1045.",
        ),
        (
            "Samira Patel",
            "17:07",
            [16, 185, 129],
            "If any gate criterion fails, revert deps cleanly and document exact measured numbers.",
        ),
    ];
    for (i, (author, ts, av_col, body)) in msgs.iter().enumerate() {
        let y = 78 + (i as i32) * 106;
        // Shaded circular avatar
        let (cx, cy) = (336, y + 24);
        for dy in -20..=20 {
            for dx in -20..=20 {
                let d2 = dx * dx + dy * dy;
                if d2 <= 400 {
                    let shade = 1.0 - ((dx + 8) * (dx + 8) + (dy + 8) * (dy + 8)) as f32 / 1400.0;
                    let s = shade.clamp(0.55, 1.25);
                    let col = [
                        (f32::from(av_col[0]) * s).clamp(0.0, 255.0) as u8,
                        (f32::from(av_col[1]) * s).clamp(0.0, 255.0) as u8,
                        (f32::from(av_col[2]) * s).clamp(0.0, 255.0) as u8,
                    ];
                    c.set_px(cx + dx, cy + dy, col);
                }
            }
        }
        c.draw_text_bold(374, y + 6, author, [15, 23, 42]);
        c.draw_text(
            374 + (author.len() as i32) * 8 + 16,
            y + 6,
            ts,
            [100, 116, 139],
            false,
        );
        c.draw_text(374, y + 28, body, [30, 41, 59], true);
        // Code pill + reaction pill
        c.fill_rounded_rect(374, y + 52, 340, 24, 6, [241, 245, 249]);
        c.stroke_rect(374, y + 52, 340, 24, [203, 213, 225]);
        c.draw_text(
            384,
            y + 58,
            "cargo run --release --example bench-appshot",
            [190, 24, 93],
            false,
        );
        c.fill_rounded_rect(728, y + 52, 74, 24, 10, [239, 246, 255]);
        c.draw_text(
            742,
            y + 58,
            &format!("+1 ({})", i + 2),
            [29, 78, 216],
            false,
        );
    }

    // Composer box
    c.fill_rounded_rect(
        314,
        HEIGHT as i32 - 84,
        WIDTH as i32 - 338,
        60,
        10,
        [248, 250, 252],
    );
    c.stroke_rect(
        314,
        HEIGHT as i32 - 84,
        WIDTH as i32 - 338,
        60,
        [203, 213, 225],
    );
    c.draw_text(
        334,
        HEIGHT as i32 - 60,
        "Message #appshot-webp (synthetic benchmark fixture)...",
        [148, 163, 184],
        true,
    );
    c.into_fixture("08_chat_slack_ui")
}

fn fixture_09_photo_inspector_ui() -> Fixture {
    let mut c = Canvas::new(WIDTH, HEIGHT, [28, 28, 30]);
    // Top toolbar
    c.fill_rect(0, 0, WIDTH as i32, 42, [38, 38, 42]);
    c.draw_text_bold(
        18,
        14,
        "MEDIA INSPECTOR - SYNTHETIC SCENE + UI CHROME",
        [235, 235, 240],
    );

    // Large natural-looking shaded landscape canvas (left 1160x960)
    let (vx, vy, vw, vh) = (24i32, 60i32, 1152i32, 960i32);
    let mut rng = Rng(909);
    for dy in 0..vh {
        let fy = dy as f32 / vh as f32;
        for dx in 0..vw {
            let fx = dx as f32 / vw as f32;
            let noise = ((rng.next_u8() as f32 / 255.0) - 0.5) * 8.0;
            // Sky gradient -> sunset glow -> layered mountain silhouettes -> water reflection
            let sun_dx = fx - 0.62;
            let sun_dy = fy - 0.34;
            let sun = (-(sun_dx * sun_dx * 12.0 + sun_dy * sun_dy * 18.0)).exp();
            let ridge1 = 0.48 + 0.07 * (fx * 7.5).sin() + 0.03 * (fx * 19.0).cos();
            let ridge2 = 0.60 + 0.05 * (fx * 11.0 + 1.4).sin() + 0.025 * (fx * 27.0).sin();
            let shore = 0.72;
            let (r, g, b) = if fy < ridge1 {
                (
                    38.0 + fy * 160.0 + sun * 185.0,
                    64.0 + fy * 95.0 + sun * 135.0,
                    128.0 + (1.0 - fy) * 95.0 + sun * 40.0,
                )
            } else if fy < ridge2 {
                let slope = ((fy - ridge1) / (ridge2 - ridge1)).clamp(0.0, 1.0);
                (
                    34.0 + slope * 28.0 + sun * 38.0,
                    46.0 + slope * 32.0 + sun * 22.0,
                    68.0 + slope * 24.0,
                )
            } else if fy < shore {
                let slope = ((fy - ridge2) / (shore - ridge2)).clamp(0.0, 1.0);
                let trees = ((fx * 160.0).sin() * (fy * 90.0).cos()) * 14.0;
                (
                    24.0 + slope * 22.0 + trees * 0.4,
                    48.0 + slope * 38.0 + trees,
                    38.0 + slope * 24.0 + trees * 0.3,
                )
            } else {
                let ripple = ((fy * 220.0 + (fx * 24.0).sin() * 2.0).sin()) * 12.0;
                let depth = (fy - shore) / (1.0 - shore);
                (
                    30.0 + (1.0 - depth) * 70.0 + sun * 95.0 + ripple,
                    58.0 + (1.0 - depth) * 65.0 + sun * 60.0 + ripple * 0.8,
                    92.0 + (1.0 - depth) * 75.0 + ripple * 0.6,
                )
            };
            c.set_px(
                vx + dx,
                vy + dy,
                [
                    (r + noise).clamp(0.0, 255.0) as u8,
                    (g + noise).clamp(0.0, 255.0) as u8,
                    (b + noise).clamp(0.0, 255.0) as u8,
                ],
            );
        }
    }
    c.stroke_rect(vx, vy, vw, vh, [68, 68, 74]);

    // Right inspector sidebar with histogram and crisp 12px sliders/values
    c.fill_rect(1200, 42, 368, HEIGHT as i32 - 42, [34, 34, 38]);
    c.fill_rect(1200, 42, 1, HEIGHT as i32 - 42, [58, 58, 64]);
    c.draw_text_bold(1220, 62, "HISTOGRAM & METADATA", [235, 235, 240]);
    c.fill_rect(1220, 88, 326, 120, [20, 20, 24]);
    for bin in 0..160 {
        let h_r = (35.0 + 45.0 * ((bin as f32 - 55.0) / 38.0).powi(2).neg_exp()) as i32;
        let h_g = (28.0 + 55.0 * ((bin as f32 - 82.0) / 42.0).powi(2).neg_exp()) as i32;
        let h_b = (32.0 + 62.0 * ((bin as f32 - 112.0) / 36.0).powi(2).neg_exp()) as i32;
        let x = 1223 + bin * 2;
        c.fill_rect(x, 207 - h_b, 2, h_b, [60, 120, 220]);
        c.blend_rect(x, 207 - h_g, 2, h_g, [70, 200, 110], 160);
        c.blend_rect(x, 207 - h_r, 2, h_r, [230, 85, 85], 150);
    }

    let sliders = [
        ("Exposure", "+0.35 EV", 62),
        ("Contrast", "+14", 58),
        ("Highlights", "-28", 36),
        ("Shadows", "+42", 72),
        ("Vibrance", "+18", 60),
        ("Sharpness", "1.40 px", 48),
        ("Noise Red.", "12%", 24),
        ("WebP Qual.", "85 / 100", 85),
    ];
    for (i, (label, val, pct)) in sliders.iter().enumerate() {
        let y = 240 + (i as i32) * 56;
        c.draw_text(1220, y, label, [210, 212, 220], false);
        c.draw_text(1460, y, val, [130, 196, 255], false);
        c.fill_rounded_rect(1220, y + 22, 320, 6, 3, [58, 58, 66]);
        c.fill_rounded_rect(1220, y + 22, (*pct * 320) / 100, 6, 3, [96, 165, 250]);
        c.fill_circle(1220 + (*pct * 320) / 100, y + 25, 7, [240, 242, 248]);
    }
    let notes = [
        "Color Space: sRGB (stripped)",
        "Stored Dim:  1568 x 1045",
        "Metadata:    EXIF/XMP/ICCP=0",
        "Codec Test:  VP8 vs VP8L vs PNG",
        "12px Check:  0123456789 AaBbGg",
    ];
    for (i, line) in notes.iter().enumerate() {
        c.draw_text(1220, 720 + (i as i32) * 24, line, [185, 190, 200], false);
    }
    c.into_fixture("09_photo_inspector_ui")
}

trait NegExp {
    fn neg_exp(self) -> f32;
}

impl NegExp for f32 {
    fn neg_exp(self) -> f32 {
        (-self).exp()
    }
}

fn fixture_10_fatfish_app() -> Fixture {
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/images/fatfish-app.png");
    let candidate = if manifest_path.is_file() {
        Some(manifest_path)
    } else if Path::new("docs/images/fatfish-app.png").is_file() {
        Some(PathBuf::from("docs/images/fatfish-app.png"))
    } else {
        None
    };

    if let Some(path) = candidate
        && let Ok((rgba, w, h)) = decode_png_file(&path)
        && let Ok((scaled, sw, sh)) =
            downscale_rgba_if_needed(Zeroizing::new(rgba), w, h, MAX_STORED_LONG_EDGE)
        && sw == WIDTH
        && sh == HEIGHT
    {
        // Detect high-contrast thin-edge pixels (UI text/lines) for edge-error measurement.
        let text_mask = detect_high_contrast_edges(&scaled, sw as usize, sh as usize);
        return Fixture {
            name: "10_fatfish_app_png",
            rgba: scaled.to_vec(),
            text_mask,
        };
    }

    // Deterministic fallback if docs/images/fatfish-app.png is absent.
    let mut c = Canvas::new(WIDTH, HEIGHT, [22, 24, 30]);
    c.fill_gradient_rect(
        0,
        0,
        WIDTH as i32,
        HEIGHT as i32,
        [[40, 56, 84], [24, 32, 48], [18, 22, 32], [32, 42, 62]],
    );
    c.fill_rounded_rect(420, 120, 728, 800, 18, [26, 28, 34]);
    c.stroke_rect(420, 120, 728, 800, [64, 70, 82]);
    c.draw_text_bold(
        456,
        156,
        "fatfish  (fallback synthetic popover)",
        [245, 247, 250],
    );
    for i in 0..24 {
        let y = 204 + i * 28;
        c.draw_text(
            456,
            y,
            &format!(
                "Window {:02}  |  1568x1045 local capture active  |  encrypted",
                i + 1
            ),
            [205, 212, 224],
            true,
        );
    }
    c.into_fixture("10_fatfish_app_fb")
}

fn decode_png_file(path: &Path) -> Result<(Vec<u8>, u32, u32), String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut decoder = png::Decoder::new(Cursor::new(raw));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader.output_buffer_size().ok_or("png buffer overflow")?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let expected = (info.width as usize) * (info.height as usize) * 4;
    if info.color_type != png::ColorType::Rgba || info.buffer_size() < expected {
        return Err("unexpected png color type".to_owned());
    }
    buf.truncate(expected);
    Ok((buf, info.width, info.height))
}

fn detect_high_contrast_edges(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut mask = vec![0u8; w * h];
    let luma = |x: usize, y: usize| -> i32 {
        let o = (y * w + x) * 4;
        (77 * i32::from(rgba[o]) + 150 * i32::from(rgba[o + 1]) + 29 * i32::from(rgba[o + 2])) >> 8
    };
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let c = luma(x, y);
            let gx = (luma(x + 1, y) - luma(x - 1, y)).abs();
            let gy = (luma(x, y + 1) - luma(x, y - 1)).abs();
            let diff = gx.max(gy);
            if diff >= 70 {
                mask[y * w + x] = 1;
            } else if diff >= 30 && (c < 240 || c > 15) {
                mask[y * w + x] = 2;
            }
        }
    }
    mask
}

fn build_corpus() -> Vec<Fixture> {
    vec![
        fixture_01_code_editor_dark(),
        fixture_02_light_doc_browser(),
        fixture_03_terminal_grid(),
        fixture_04_dashboard_cards(),
        fixture_05_dense_table(),
        fixture_06_diagram_canvas(),
        fixture_07_mixed_grad_text(),
        fixture_08_chat_slack_ui(),
        fixture_09_photo_inspector_ui(),
        fixture_10_fatfish_app(),
    ]
}

fn decode_png_rgba_bytes(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader.output_buffer_size().ok_or("png buffer overflow")?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let expected = (info.width as usize) * (info.height as usize) * 4;
    if info.color_type != png::ColorType::Rgba || info.buffer_size() < expected {
        return Err(format!(
            "unexpected decoded color type {:?}",
            info.color_type
        ));
    }
    buf.truncate(expected);
    Ok((buf, info.width, info.height))
}

/// Verifies a PNG contains only stripped chunks (`IHDR`, `IDAT`, `IEND`) and fits `MAX_PNG_BYTES`.
fn verify_stripped_png_purity(bytes: &[u8]) -> Result<u8, String> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("missing PNG signature".to_owned());
    }
    if bytes.len() > MAX_PNG_BYTES {
        return Err(format!("size {} > MAX_PNG_BYTES", bytes.len()));
    }
    let mut offset = 8usize;
    let mut color_type = 255u8;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = &header[4..8];
        let end = offset
            .checked_add(len)
            .and_then(|n| n.checked_add(12))
            .ok_or("chunk length overflow")?;
        if end > bytes.len() {
            return Err("truncated PNG chunk".to_owned());
        }
        match kind {
            b"IHDR" => {
                if len != 13 {
                    return Err("invalid IHDR length".to_owned());
                }
                color_type = bytes[offset + 8 + 9];
            }
            b"IDAT" => {}
            b"IEND" => {
                if len != 0 || end != bytes.len() {
                    return Err("trailing bytes after IEND".to_owned());
                }
                return Ok(color_type);
            }
            other => {
                return Err(format!(
                    "unexpected ancillary/metadata chunk {:?}",
                    String::from_utf8_lossy(other)
                ));
            }
        }
        offset = end;
    }
    Err("missing IEND".to_owned())
}

struct QualityMetrics {
    rgb_psnr: f64,
    y_ssim: f64,
    text_psnr: f64,
    text_mae: f64,
    text_p95_err: u8,
    contrast_retention_pct: f64,
}

#[inline]
fn rgb_luma(r: u8, g: u8, b: u8) -> f64 {
    0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)
}

fn measure_quality(
    orig: &[u8],
    dec: &[u8],
    text_mask: &[u8],
    w: usize,
    h: usize,
) -> QualityMetrics {
    let n_px = w * h;
    let mut sse_rgb = 0.0f64;
    let mut text_sse = 0.0f64;
    let mut text_abs = 0.0f64;
    let mut text_count = 0usize;
    let mut hist = [0u64; 256];

    let mut orig_y = vec![0.0f64; n_px];
    let mut dec_y = vec![0.0f64; n_px];

    for i in 0..n_px {
        let o = i * 4;
        let dr = (i32::from(orig[o]) - i32::from(dec[o])).unsigned_abs() as u8;
        let dg = (i32::from(orig[o + 1]) - i32::from(dec[o + 1])).unsigned_abs() as u8;
        let db = (i32::from(orig[o + 2]) - i32::from(dec[o + 2])).unsigned_abs() as u8;
        let sq = f64::from(dr) * f64::from(dr)
            + f64::from(dg) * f64::from(dg)
            + f64::from(db) * f64::from(db);
        sse_rgb += sq;
        orig_y[i] = rgb_luma(orig[o], orig[o + 1], orig[o + 2]);
        dec_y[i] = rgb_luma(dec[o], dec[o + 1], dec[o + 2]);

        if text_mask[i] != 0 {
            text_sse += sq;
            text_abs += f64::from(dr) + f64::from(dg) + f64::from(db);
            text_count += 1;
            let mx = dr.max(dg).max(db);
            hist[mx as usize] += 1;
        }
    }

    let mse_rgb = sse_rgb / (n_px as f64 * 3.0);
    let rgb_psnr = if mse_rgb == 0.0 {
        99.99
    } else {
        10.0 * (255.0 * 255.0 / mse_rgb).log10()
    };

    let text_psnr = if text_count == 0 {
        rgb_psnr
    } else {
        let tmse = text_sse / (text_count as f64 * 3.0);
        if tmse == 0.0 {
            99.99
        } else {
            10.0 * (255.0 * 255.0 / tmse).log10()
        }
    };
    let text_mae = if text_count == 0 {
        0.0
    } else {
        text_abs / (text_count as f64 * 3.0)
    };

    let p95_target = ((text_count as f64) * 0.95).ceil() as u64;
    let mut acc = 0u64;
    let mut text_p95_err = 0u8;
    for (err, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= p95_target && p95_target > 0 {
            text_p95_err = err as u8;
            break;
        }
    }

    // 8x8 block SSIM on luma
    const C1: f64 = 6.5025; // (0.01 * 255)^2
    const C2: f64 = 58.5225; // (0.03 * 255)^2
    let mut ssim_sum = 0.0f64;
    let mut blocks = 0u64;
    for by in (0..h.saturating_sub(7)).step_by(8) {
        for bx in (0..w.saturating_sub(7)).step_by(8) {
            let mut mx = 0.0;
            let mut my = 0.0;
            for dy in 0..8 {
                let row = (by + dy) * w + bx;
                for dx in 0..8 {
                    mx += orig_y[row + dx];
                    my += dec_y[row + dx];
                }
            }
            mx /= 64.0;
            my /= 64.0;
            let mut vx = 0.0;
            let mut vy = 0.0;
            let mut cov = 0.0;
            for dy in 0..8 {
                let row = (by + dy) * w + bx;
                for dx in 0..8 {
                    let ax = orig_y[row + dx] - mx;
                    let ay = dec_y[row + dx] - my;
                    vx += ax * ax;
                    vy += ay * ay;
                    cov += ax * ay;
                }
            }
            vx /= 63.0;
            vy /= 63.0;
            cov /= 63.0;
            let num = (2.0 * mx * my + C1) * (2.0 * cov + C2);
            let den = (mx * mx + my * my + C1) * (vx + vy + C2);
            ssim_sum += num / den;
            blocks += 1;
        }
    }
    let y_ssim = ssim_sum / blocks.max(1) as f64;

    // Contrast retention on 1px text strokes (mask == 1 vs neighboring mask == 2).
    let mut orig_contrast = 0.0f64;
    let mut dec_contrast = 0.0f64;
    let mut contrast_samples = 0u64;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let idx = y * w + x;
            if text_mask[idx] != 1 {
                continue;
            }
            let mut bg_o = 0.0;
            let mut bg_d = 0.0;
            let mut bg_n = 0;
            for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                let nidx = ny * w + nx;
                if text_mask[nidx] == 2 {
                    bg_o += orig_y[nidx];
                    bg_d += dec_y[nidx];
                    bg_n += 1;
                }
            }
            if bg_n > 0 {
                let oc = (orig_y[idx] - bg_o / f64::from(bg_n)).abs();
                if oc >= 40.0 {
                    let dc = (dec_y[idx] - bg_d / f64::from(bg_n)).abs();
                    orig_contrast += oc;
                    dec_contrast += dc;
                    contrast_samples += 1;
                }
            }
        }
    }
    let contrast_retention_pct = if contrast_samples == 0 || orig_contrast == 0.0 {
        100.0
    } else {
        (dec_contrast / orig_contrast) * 100.0
    };

    QualityMetrics {
        rgb_psnr,
        y_ssim,
        text_psnr,
        text_mae,
        text_p95_err,
        contrast_retention_pct,
    }
}

fn time_p50<T>(mut f: impl FnMut() -> Result<T, String>) -> Result<(T, f64), String> {
    for _ in 0..WARMUP {
        let _ = f()?;
    }
    let mut times = Vec::with_capacity(SAMPLES);
    let mut last = None;
    for _ in 0..SAMPLES {
        let t0 = Instant::now();
        let val = f()?;
        times.push(t0.elapsed());
        last = Some(val);
    }
    times.sort();
    let p50 = times[times.len() / 2].as_secs_f64() * 1000.0;
    Ok((last.unwrap(), p50))
}

fn median(vals: &mut [f64]) -> f64 {
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        (vals[n / 2 - 1] + vals[n / 2]) / 2.0
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("bench-appshot: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let t_build = Instant::now();
    let corpus = build_corpus();
    println!(
        "bench-appshot: {} fixtures @ {}x{} (corpus built in {:.1}ms, warmup={WARMUP}, samples={SAMPLES})",
        corpus.len(),
        WIDTH,
        HEIGHT,
        t_build.elapsed().as_secs_f64() * 1000.0
    );

    let raw_bytes = (WIDTH as usize) * (HEIGHT as usize) * 4;
    println!("\n=== Stored Encoder: encode_stored() (Stripped RGBA8 PNG) ===");
    println!(
        "{:<22} {:>10} {:>8} {:>8} {:>5} {:>6} {:>6} {:>7} {:>6} {:>6} {:>7}",
        "fixture",
        "png_bytes",
        "raw_x",
        "enc_ms",
        "ct",
        "psnr",
        "ssim",
        "tx_psnr",
        "tx_mae",
        "tx_p95",
        "ctr%"
    );

    let mut stored_sizes = Vec::with_capacity(corpus.len());
    let mut stored_ms = Vec::with_capacity(corpus.len());

    for f in &corpus {
        let ((mime, proj, bytes), ms) =
            time_p50(|| encode_stored(&f.rgba, WIDTH, HEIGHT).map_err(|e| e.to_owned()))?;
        if mime != "image/png" || proj != fatfish::appshot::APPSHOT_PNG_PROJECTION {
            return Err(format!("unexpected stored encoding {mime} / {proj}"));
        }
        let ct = verify_stripped_png_purity(&bytes)?;
        let (decoded, dw, dh) = decode_png_rgba_bytes(&bytes)?;
        if dw != WIDTH || dh != HEIGHT || decoded != f.rgba {
            return Err(format!("lossless round-trip mismatch on {}", f.name));
        }
        let qm = measure_quality(
            &f.rgba,
            &decoded,
            &f.text_mask,
            WIDTH as usize,
            HEIGHT as usize,
        );
        let raw_ratio = raw_bytes as f64 / bytes.len().max(1) as f64;
        stored_sizes.push(bytes.len());
        stored_ms.push(ms);

        println!(
            "{:<22} {:>10} {:>7.1}x {:>8.2} {:>5} {:>6.2} {:>6.4} {:>7.2} {:>6.2} {:>6} {:>6.1}%",
            f.name,
            bytes.len(),
            raw_ratio,
            ms,
            if ct == 2 { "RGB" } else { "RGBA" },
            qm.rgb_psnr,
            qm.y_ssim,
            qm.text_psnr,
            qm.text_mae,
            qm.text_p95_err,
            qm.contrast_retention_pct,
        );
    }

    let stored_total: usize = stored_sizes.iter().sum();
    let mut sizes_f: Vec<f64> = stored_sizes.iter().map(|&n| n as f64).collect();
    let med_bytes = median(&mut sizes_f);
    let mut stored_ms_s = stored_ms.clone();
    let stored_p50 = median(&mut stored_ms_s);
    let stored_mean = stored_ms.iter().sum::<f64>() / stored_ms.len() as f64;
    let stored_max = stored_ms.iter().copied().fold(0.0f64, f64::max);

    println!(
        "\nencode_stored() : total={stored_total} bytes (mean {:.0} B, median {med_bytes:.0} B), p50={stored_p50:.2} ms, mean={stored_mean:.2} ms, max={stored_max:.2} ms",
        stored_total as f64 / corpus.len() as f64,
    );
    println!(
        "Wave 7C D1 gate : STAYED ON PNG (image-webp 0.2.5 failed Gate 1 >=3.0x: VP8L 1.07x mean / 0.72x median; VP8 q75 1.54x mean / 0.40x median with 19.45 dB min text PSNR)."
    );
    Ok(())
}
