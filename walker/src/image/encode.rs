//! Stripped 8-bit RGBA PNG encoding and 4x4 tiled dHash computation.

use super::check_rgba_buffer;

/// Maximum encoded PNG payload size (4 MiB).
pub const MAX_PNG_BYTES: usize = 4_194_304;
/// 4x4 grid of 64-bit tile hashes = 128 bytes.
pub const DHASH_BYTES: usize = 128;

const TILE_GRID: usize = 4;
const SAMPLE_COLS: usize = 9;
const SAMPLE_ROWS: usize = 8;
const MAX_CELL_SAMPLES: usize = 6;

/// Encodes an RGBA8 buffer to a metadata-stripped 8-bit PNG, enforcing `MAX_PNG_BYTES`.
pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    encode_rgba_png_with_limit(rgba, width, height, MAX_PNG_BYTES)
}

fn encode_rgba_png_with_limit(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    check_rgba_buffer(rgba, width, height)?;
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("png header error: {e}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("png encode error: {e}"))?;
    writer
        .finish()
        .map_err(|e| format!("png finish error: {e}"))?;
    if out.len() > max_bytes {
        return Err(format!(
            "encoded PNG exceeds {max_bytes} bytes ({} bytes)",
            out.len()
        ));
    }
    Ok(out)
}

/// Computes the 128-byte 4x4 tiled `dHash` matching `src/appshot/dhash.rs`:
/// 4x4 tiles, 9x8 strided area mean (max 6 samples/axis) using integer Rec.601 luma
/// `(77*R + 150*G + 29*B) >> 8`, horizontal comparison `row_means[c] > row_means[c + 1]`
/// packed as 16 little-endian `u64` words.
pub fn tiled_dhash_4x4(rgba: &[u8], width: u32, height: u32) -> Result<[u8; DHASH_BYTES], String> {
    check_rgba_buffer(rgba, width, height)?;
    let w = width as usize;
    let h = height as usize;
    let mut out = [0u8; DHASH_BYTES];

    for ty in 0..TILE_GRID {
        let tile_y0 = ty * h / TILE_GRID;
        let tile_y1 = ((ty + 1) * h / TILE_GRID).max(tile_y0 + 1).min(h);
        let tile_h = tile_y1 - tile_y0;
        for tx in 0..TILE_GRID {
            let tile_x0 = tx * w / TILE_GRID;
            let tile_x1 = ((tx + 1) * w / TILE_GRID).max(tile_x0 + 1).min(w);
            let tile_w = tile_x1 - tile_x0;
            let mut hash = 0u64;
            let mut bit = 0u32;
            for r in 0..SAMPLE_ROWS {
                let y0 = tile_y0 + r * tile_h / SAMPLE_ROWS;
                let y1 = (tile_y0 + (r + 1) * tile_h / SAMPLE_ROWS)
                    .max(y0 + 1)
                    .min(h);
                let step_y = ((y1 - y0) / MAX_CELL_SAMPLES).max(1);
                let mut row_means = [0u32; SAMPLE_COLS];
                for (c, mean) in row_means.iter_mut().enumerate() {
                    let x0 = tile_x0 + c * tile_w / SAMPLE_COLS;
                    let x1 = (tile_x0 + (c + 1) * tile_w / SAMPLE_COLS)
                        .max(x0 + 1)
                        .min(w);
                    let step_x = ((x1 - x0) / MAX_CELL_SAMPLES).max(1);
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    let mut y = y0;
                    while y < y1 {
                        let mut x = x0;
                        while x < x1 {
                            let off = (y * w + x) * 4;
                            sum += (77 * u32::from(rgba[off])
                                + 150 * u32::from(rgba[off + 1])
                                + 29 * u32::from(rgba[off + 2]))
                                >> 8;
                            count += 1;
                            x += step_x;
                        }
                        y += step_y;
                    }
                    *mean = sum / count.max(1);
                }
                for c in 0..8 {
                    if row_means[c] > row_means[c + 1] {
                        hash |= 1u64 << bit;
                    }
                    bit += 1;
                }
            }
            let tile_idx = ty * TILE_GRID + tx;
            out[tile_idx * 8..tile_idx * 8 + 8].copy_from_slice(&hash.to_le_bytes());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{MaskRect, apply_masks, decode_base64, encode_base64};

    #[test]
    fn tiled_dhash_is_deterministic_128_bytes_and_sensitive_to_changes() {
        let (w, h) = (64u32, 64u32);
        let mut img = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                // Horizontal gradient: bright on left, dark on right -> every bit = 1!
                let v = (255 - (x * 4)) as u8;
                img[off] = v;
                img[off + 1] = v;
                img[off + 2] = v;
                img[off + 3] = 255;
            }
        }
        let h1 = tiled_dhash_4x4(&img, w, h).unwrap();
        let h2 = tiled_dhash_4x4(&img, w, h).unwrap();
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), DHASH_BYTES);
        // Strictly decreasing horizontal luma sets all 64 bits in every tile.
        assert_eq!(h1, [0xffu8; 128]);

        // Flip gradient inside the bottom-right tile only (tile index 15).
        let mut edited = img.clone();
        for y in 48..64 {
            for x in 48..64 {
                let off = ((y * w + x) * 4) as usize;
                let v = ((x - 48) * 16) as u8;
                edited[off] = v;
                edited[off + 1] = v;
                edited[off + 2] = v;
            }
        }
        let h3 = tiled_dhash_4x4(&edited, w, h).unwrap();
        // First 15 tiles unchanged; 16th tile flipped to 0.
        assert_eq!(&h3[..120], &[0xffu8; 120]);
        assert_eq!(&h3[120..128], &[0x00u8; 8]);

        // Base64 round-trip produces exact 128 bytes.
        let b64 = encode_base64(&h3);
        assert_eq!(decode_base64(&b64), h3);

        // Non-divisible and tiny edge dimensions (1x1, 3x3, 17x19) never panic or fail.
        for &(ew, eh) in &[(1u32, 1u32), (3, 3), (17, 19)] {
            let mut small = vec![0u8; (ew * eh * 4) as usize];
            for y in 0..eh {
                for x in 0..ew {
                    let off = ((y * ew + x) * 4) as usize;
                    small[off] = ((x * 23 + y * 7) & 0xff) as u8;
                    small[off + 1] = ((x * 11 + y * 19) & 0xff) as u8;
                    small[off + 2] = 128;
                    small[off + 3] = 255;
                }
            }
            let dh = tiled_dhash_4x4(&small, ew, eh).unwrap();
            assert_eq!(dh.len(), DHASH_BYTES);
            assert_eq!(dh, tiled_dhash_4x4(&small, ew, eh).unwrap());
        }
    }

    #[test]
    fn post_mask_dhash_is_invariant_to_secret_pixels_inside_password_box() {
        let (w, h) = (64u32, 64u32);
        let rect = MaskRect {
            x: 16,
            y: 16,
            width: 24,
            height: 12,
        };
        let mut frame_a = vec![120u8; (w * h * 4) as usize];
        let mut frame_b = vec![120u8; (w * h * 4) as usize];
        // Draw two completely different patterns inside the password box.
        for y in 16..28u32 {
            for x in 16..40u32 {
                let off = ((y * w + x) * 4) as usize;
                frame_a[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
                frame_b[off..off + 4].copy_from_slice(&[0, 255, 255, 255]);
            }
        }
        apply_masks(&mut frame_a, w, h, &[rect]).unwrap();
        apply_masks(&mut frame_b, w, h, &[rect]).unwrap();
        assert_eq!(
            tiled_dhash_4x4(&frame_a, w, h).unwrap(),
            tiled_dhash_4x4(&frame_b, w, h).unwrap()
        );
    }

    #[test]
    fn png_round_trip_is_stripped_and_preserves_pixels() {
        let (w, h) = (16u32, 12u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = (x * 16) as u8;
                rgba[off + 1] = (y * 20) as u8;
                rgba[off + 2] = ((x + y) * 7) as u8;
                rgba[off + 3] = 255;
            }
        }
        let png_bytes = encode_rgba_png(&rgba, w, h).unwrap();
        assert!(png_bytes.len() <= MAX_PNG_BYTES);
        assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

        // Verify no ancillary text/metadata chunks exist.
        let mut cursor = 8usize;
        while cursor + 12 <= png_bytes.len() {
            let len =
                u32::from_be_bytes(png_bytes[cursor..cursor + 4].try_into().unwrap()) as usize;
            let ctype = &png_bytes[cursor + 4..cursor + 8];
            assert!(
                matches!(ctype, b"IHDR" | b"IDAT" | b"IEND"),
                "unexpected PNG chunk: {:?}",
                String::from_utf8_lossy(ctype)
            );
            cursor += 12 + len;
        }

        // Decode back with png crate and verify exact RGBA pixel equality.
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (w, h));
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&decoded[..info.buffer_size()], rgba.as_slice());

        // Byte limit enforcement rejects oversized encoded PNGs.
        assert!(encode_rgba_png_with_limit(&rgba, w, h, png_bytes.len() - 1).is_err());
        assert!(encode_rgba_png_with_limit(&rgba, w, h, png_bytes.len()).is_ok());
    }
}
