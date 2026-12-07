//! X11 ZPixmap RGBA8 unpacking across 24/32-bit depths, byte orders, and visual masks.

use super::check_dimensions;

/// Byte order reported by the X11 server (`Setup.image_byte_order`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ByteOrder {
    LsbFirst,
    MsbFirst,
}

/// X11 ZPixmap image layout descriptor for RGBA8 unpacking.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZPixmapFormat {
    pub width: u32,
    pub height: u32,
    pub depth: u8,
    pub bits_per_pixel: u8,
    pub scanline_pad: u8,
    pub byte_order: ByteOrder,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
}

/// Unpacks an X11 `ZPixmap` pixel buffer (depth 24/32, LSBFirst/MSBFirst, arbitrary visual
/// RGB bitmasks, row stride/pad) into opaque RGBA8 bytes.
pub fn unpack_zpixmap_to_rgba(data: &[u8], fmt: &ZPixmapFormat) -> Result<Vec<u8>, String> {
    check_dimensions(fmt.width, fmt.height)?;
    if !matches!(fmt.depth, 24 | 32) {
        return Err(format!("unsupported ZPixmap depth: {}", fmt.depth));
    }
    if !matches!(fmt.bits_per_pixel, 24 | 32) {
        return Err(format!(
            "unsupported ZPixmap bits_per_pixel: {}",
            fmt.bits_per_pixel
        ));
    }
    if !matches!(fmt.scanline_pad, 8 | 16 | 32) {
        return Err(format!(
            "unsupported ZPixmap scanline_pad: {}",
            fmt.scanline_pad
        ));
    }
    let (rm, gm, bm) = (fmt.red_mask, fmt.green_mask, fmt.blue_mask);
    if rm == 0 || gm == 0 || bm == 0 || (rm & gm) != 0 || (rm & bm) != 0 || (gm & bm) != 0 {
        return Err("invalid ZPixmap visual RGB masks".into());
    }
    if fmt.bits_per_pixel == 24 && ((rm | gm | bm) >> 24) != 0 {
        return Err("invalid 24bpp ZPixmap RGB mask outside pixel width".into());
    }
    let r_chan = ChannelMask::new(rm);
    let g_chan = ChannelMask::new(gm);
    let b_chan = ChannelMask::new(bm);
    for ch in [&r_chan, &g_chan, &b_chan] {
        let plus_one = ch
            .max
            .checked_add(1)
            .ok_or("non-contiguous ZPixmap RGB mask")?;
        if !plus_one.is_power_of_two() {
            return Err("non-contiguous ZPixmap RGB mask".into());
        }
    }

    let w = fmt.width as usize;
    let h = fmt.height as usize;
    let bpp = usize::from(fmt.bits_per_pixel);
    let pad = usize::from(fmt.scanline_pad);
    let row_bits = w
        .checked_mul(bpp)
        .ok_or_else(|| "ZPixmap row width overflow".to_string())?;
    let padded_bits = row_bits
        .div_ceil(pad)
        .checked_mul(pad)
        .ok_or_else(|| "ZPixmap stride overflow".to_string())?;
    let row_stride = padded_bits / 8;
    let needed = row_stride
        .checked_mul(h)
        .ok_or_else(|| "ZPixmap buffer size overflow".to_string())?;
    if data.len() < needed {
        return Err("ZPixmap buffer shorter than expected".into());
    }

    let bytes_per_pixel = bpp / 8;

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &data[y * row_stride..y * row_stride + row_stride];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let s = x * bytes_per_pixel;
            let pixel = match (bytes_per_pixel, fmt.byte_order) {
                (4, ByteOrder::LsbFirst) => {
                    u32::from_le_bytes([src_row[s], src_row[s + 1], src_row[s + 2], src_row[s + 3]])
                }
                (4, ByteOrder::MsbFirst) => {
                    u32::from_be_bytes([src_row[s], src_row[s + 1], src_row[s + 2], src_row[s + 3]])
                }
                (3, ByteOrder::LsbFirst) => {
                    u32::from(src_row[s])
                        | (u32::from(src_row[s + 1]) << 8)
                        | (u32::from(src_row[s + 2]) << 16)
                }
                (3, ByteOrder::MsbFirst) => {
                    (u32::from(src_row[s]) << 16)
                        | (u32::from(src_row[s + 1]) << 8)
                        | u32::from(src_row[s + 2])
                }
                _ => unreachable!("bits_per_pixel validated as 24 or 32"),
            };
            let d = x * 4;
            dst_row[d] = r_chan.extract(pixel);
            dst_row[d + 1] = g_chan.extract(pixel);
            dst_row[d + 2] = b_chan.extract(pixel);
            dst_row[d + 3] = 255;
        }
    }
    Ok(rgba)
}

struct ChannelMask {
    mask: u32,
    shift: u32,
    max: u32,
}

impl ChannelMask {
    fn new(mask: u32) -> Self {
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        Self { mask, shift, max }
    }

    #[inline(always)]
    fn extract(&self, pixel: u32) -> u8 {
        let value = (pixel & self.mask) >> self.shift;
        if self.max == 255 {
            value as u8
        } else {
            ((u64::from(value) * 255 + u64::from(self.max) / 2) / u64::from(self.max)) as u8
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::MAX_IMAGE_DIM;

    #[test]
    fn unpack_zpixmap_handles_24_and_32bit_lsb_msb_rgb_bgr_and_stride() {
        // 3x2 image with 32-bit LSB BGRX (standard Xorg TrueColor depth 24, bpp 32).
        let fmt_32_lsb = ZPixmapFormat {
            width: 3,
            height: 2,
            depth: 24,
            bits_per_pixel: 32,
            scanline_pad: 32,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        // Pixel (R=0x12, G=0x34, B=0x56) -> 0x00123456 -> LE bytes [0x56, 0x34, 0x12, 0x00].
        let mut buf = Vec::new();
        for i in 0..6u8 {
            buf.extend_from_slice(&[0x50 + i, 0x30 + i, 0x10 + i, 0x00]);
        }
        let rgba = unpack_zpixmap_to_rgba(&buf, &fmt_32_lsb).unwrap();
        assert_eq!(rgba.len(), 3 * 2 * 4);
        assert_eq!(&rgba[0..4], &[0x10, 0x30, 0x50, 255]);
        assert_eq!(&rgba[20..24], &[0x15, 0x35, 0x55, 255]);

        // 2x1 image with 32-bit MSB RGBX (red in high byte).
        let fmt_32_msb = ZPixmapFormat {
            width: 2,
            height: 1,
            depth: 32,
            bits_per_pixel: 32,
            scanline_pad: 32,
            byte_order: ByteOrder::MsbFirst,
            red_mask: 0xff00_0000,
            green_mask: 0x00ff_0000,
            blue_mask: 0x0000_ff00,
        };
        let msb_buf = [0xaa, 0xbb, 0xcc, 0x00, 0x11, 0x22, 0x33, 0x7f];
        let rgba = unpack_zpixmap_to_rgba(&msb_buf, &fmt_32_msb).unwrap();
        assert_eq!(rgba, vec![0xaa, 0xbb, 0xcc, 255, 0x11, 0x22, 0x33, 255]);

        // 3x2 image with 24-bit LSB BGR + 32-bit scanline_pad (9 bytes -> padded to 12 bytes/row).
        let fmt_24_lsb = ZPixmapFormat {
            width: 3,
            height: 2,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 32,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        let row0 = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0xee, 0xee, 0xee];
        let row1 = [10, 20, 30, 40, 50, 60, 70, 80, 90, 0xff, 0xff, 0xff];
        let mut padded = Vec::new();
        padded.extend_from_slice(&row0);
        padded.extend_from_slice(&row1);
        let rgba = unpack_zpixmap_to_rgba(&padded, &fmt_24_lsb).unwrap();
        assert_eq!(&rgba[0..4], &[3, 2, 1, 255]);
        assert_eq!(&rgba[8..12], &[9, 8, 7, 255]);
        assert_eq!(&rgba[12..16], &[30, 20, 10, 255]);
        assert_eq!(&rgba[20..24], &[90, 80, 70, 255]);

        // 1x1 image with 24-bit MSB RGB.
        let fmt_24_msb = ZPixmapFormat {
            width: 1,
            height: 1,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 8,
            byte_order: ByteOrder::MsbFirst,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        let rgba = unpack_zpixmap_to_rgba(&[0xde, 0xad, 0xbe], &fmt_24_msb).unwrap();
        assert_eq!(rgba, vec![0xde, 0xad, 0xbe, 255]);

        // Dimension cap enforced.
        let too_wide = ZPixmapFormat {
            width: MAX_IMAGE_DIM + 1,
            height: 1,
            ..fmt_32_lsb
        };
        assert!(unpack_zpixmap_to_rgba(&[], &too_wide).is_err());

        // 24bpp channel mask outside pixel width is rejected.
        let bad_mask = ZPixmapFormat {
            width: 1,
            height: 1,
            depth: 24,
            bits_per_pixel: 24,
            scanline_pad: 8,
            byte_order: ByteOrder::LsbFirst,
            red_mask: 0xff00_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
        };
        assert!(unpack_zpixmap_to_rgba(&[0, 0, 0], &bad_mask).is_err());
    }
}
