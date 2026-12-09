//! Zero-allocation WebP RIFF container/header validator and pure-Rust stripped PNG encoder.
//!
//! Enforces:
//! - Valid `RIFF`/`WEBP` framing with exact byte length (no trailing bytes or truncation).
//! - `VP8 `, `VP8L`, and `VP8X` (+ optional `ALPH`) bitstream dimension extraction.
//! - Stored long-edge cap `<= 1568 px` and WebP encoded size cap `<= 1_048_576` bytes (`1 MiB`).
//! - Hard ban on animation (`ANIM`, `ANMF`, `VP8X` anim flag) and metadata (`EXIF`, `XMP `, `ICCP`).

use std::fmt;

use zeroize::Zeroizing;

/// Maximum stored long-edge pixel dimension for appshots.
pub const MAX_STORED_LONG_EDGE: u32 = 1568;
/// Maximum encoded WebP payload size (`1 MiB`).
pub const MAX_WEBP_BYTES: usize = 1_048_576;
/// Maximum original Retina source pixels (`7680 * 4320`, 8K / 6K Retina).
pub const MAX_ORIGINAL_PIXELS: u64 = 33_177_600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WebpInfo {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebpError {
    Empty,
    TooLarge,
    NotWebp,
    Truncated,
    TrailingBytes,
    NonZeroPadding,
    ForbiddenMetadata(&'static str),
    AnimatedNotAllowed,
    UnknownChunk,
    InvalidBitstream,
    DimensionMismatch,
    DimensionsOutOfRange,
}

impl fmt::Display for WebpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty_webp"),
            Self::TooLarge => f.write_str("webp_too_large"),
            Self::NotWebp => f.write_str("not_webp"),
            Self::Truncated => f.write_str("webp_truncated"),
            Self::TrailingBytes => f.write_str("webp_trailing_bytes"),
            Self::NonZeroPadding => f.write_str("webp_nonzero_padding"),
            Self::ForbiddenMetadata(tag) => write!(f, "webp_forbidden_metadata:{tag}"),
            Self::AnimatedNotAllowed => f.write_str("webp_animation_forbidden"),
            Self::UnknownChunk => f.write_str("webp_unknown_chunk"),
            Self::InvalidBitstream => f.write_str("webp_invalid_bitstream"),
            Self::DimensionMismatch => f.write_str("webp_dimension_mismatch"),
            Self::DimensionsOutOfRange => f.write_str("webp_dimensions_out_of_range"),
        }
    }
}

/// Validates a WebP byte slice with zero heap allocations.
pub fn validate_webp(bytes: &[u8]) -> Result<WebpInfo, WebpError> {
    if bytes.is_empty() {
        return Err(WebpError::Empty);
    }
    if bytes.len() > MAX_WEBP_BYTES {
        return Err(WebpError::TooLarge);
    }
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err(WebpError::NotWebp);
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let Some(expected_len) = riff_size.checked_add(8) else {
        return Err(WebpError::Truncated);
    };
    if expected_len < bytes.len() {
        return Err(WebpError::TrailingBytes);
    }
    if expected_len > bytes.len() {
        return Err(WebpError::Truncated);
    }

    let mut offset = 12usize;
    let mut vp8x_dims: Option<(u32, u32, bool)> = None;
    let mut seen_alph = false;
    let mut image_info: Option<(u32, u32, bool)> = None;

    while offset < bytes.len() {
        let Some(header) = bytes.get(offset..offset + 8) else {
            return Err(WebpError::Truncated);
        };
        let fourcc = &header[0..4];
        let chunk_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let payload_start = offset + 8;
        let Some(payload_end) = payload_start.checked_add(chunk_size) else {
            return Err(WebpError::Truncated);
        };
        let Some(payload) = bytes.get(payload_start..payload_end) else {
            return Err(WebpError::Truncated);
        };
        let padded_end = if chunk_size % 2 == 1 {
            let Some(&pad) = bytes.get(payload_end) else {
                return Err(WebpError::Truncated);
            };
            if pad != 0 {
                return Err(WebpError::NonZeroPadding);
            }
            payload_end + 1
        } else {
            payload_end
        };

        match fourcc {
            b"EXIF" => return Err(WebpError::ForbiddenMetadata("EXIF")),
            b"XMP " => return Err(WebpError::ForbiddenMetadata("XMP ")),
            b"ICCP" => return Err(WebpError::ForbiddenMetadata("ICCP")),
            b"ANIM" | b"ANMF" => return Err(WebpError::AnimatedNotAllowed),
            b"VP8X" => {
                if offset != 12 || chunk_size != 10 {
                    return Err(WebpError::InvalidBitstream);
                }
                let flags = payload[0];
                if flags & 0x20 != 0 {
                    return Err(WebpError::ForbiddenMetadata("ICCP"));
                }
                if flags & 0x08 != 0 {
                    return Err(WebpError::ForbiddenMetadata("EXIF"));
                }
                if flags & 0x04 != 0 {
                    return Err(WebpError::ForbiddenMetadata("XMP "));
                }
                if flags & 0x02 != 0 {
                    return Err(WebpError::AnimatedNotAllowed);
                }
                // Reserved flag bits (7, 6, 0) and reserved 24-bit field must be zero.
                if flags & 0xC1 != 0 || payload[1..4] != [0, 0, 0] {
                    return Err(WebpError::InvalidBitstream);
                }
                let has_alpha = flags & 0x10 != 0;
                let w = u32::from_le_bytes([payload[4], payload[5], payload[6], 0]) + 1;
                let h = u32::from_le_bytes([payload[7], payload[8], payload[9], 0]) + 1;
                vp8x_dims = Some((w, h, has_alpha));
            }
            b"ALPH" => {
                let Some((_, _, has_alpha)) = vp8x_dims else {
                    return Err(WebpError::InvalidBitstream);
                };
                if !has_alpha || seen_alph || image_info.is_some() || payload.is_empty() {
                    return Err(WebpError::InvalidBitstream);
                }
                seen_alph = true;
            }
            b"VP8 " => {
                if image_info.is_some() {
                    return Err(WebpError::InvalidBitstream);
                }
                let (w, h) = parse_vp8_dimensions(payload)?;
                image_info = Some((w, h, seen_alph));
            }
            b"VP8L" => {
                if image_info.is_some() || seen_alph {
                    return Err(WebpError::InvalidBitstream);
                }
                let (w, h, alpha) = parse_vp8l_dimensions(payload)?;
                image_info = Some((w, h, alpha));
            }
            _ => return Err(WebpError::UnknownChunk),
        }

        offset = padded_end;
    }

    let Some((width, height, bitstream_alpha)) = image_info else {
        return Err(WebpError::InvalidBitstream);
    };
    if let Some((xw, xh, x_alpha)) = vp8x_dims {
        if width != xw || height != xh {
            return Err(WebpError::DimensionMismatch);
        }
        if x_alpha && !seen_alph && !bitstream_alpha {
            return Err(WebpError::InvalidBitstream);
        }
    }
    if width == 0 || height == 0 || width > MAX_STORED_LONG_EDGE || height > MAX_STORED_LONG_EDGE {
        return Err(WebpError::DimensionsOutOfRange);
    }
    Ok(WebpInfo { width, height })
}

fn parse_vp8_dimensions(payload: &[u8]) -> Result<(u32, u32), WebpError> {
    if payload.len() < 10 {
        return Err(WebpError::InvalidBitstream);
    }
    // Bit 0 of frame tag must be 0 (keyframe).
    if payload[0] & 0x01 != 0 {
        return Err(WebpError::InvalidBitstream);
    }
    // VP8 keyframe start code.
    if payload[3..6] != [0x9D, 0x01, 0x2A] {
        return Err(WebpError::InvalidBitstream);
    }
    let width = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
    let height = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
    if width == 0 || height == 0 {
        return Err(WebpError::DimensionsOutOfRange);
    }
    Ok((width, height))
}

fn parse_vp8l_dimensions(payload: &[u8]) -> Result<(u32, u32, bool), WebpError> {
    if payload.len() < 5 || payload[0] != 0x2F {
        return Err(WebpError::InvalidBitstream);
    }
    let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
    let version = (bits >> 29) & 0x07;
    if version != 0 {
        return Err(WebpError::InvalidBitstream);
    }
    let width = (bits & 0x3FFF) + 1;
    let height = ((bits >> 14) & 0x3FFF) + 1;
    let alpha = ((bits >> 28) & 0x01) != 0;
    Ok((width, height, alpha))
}

/// Maximum allowed encoded PNG size in bytes (`4 MiB`), matching `001_journal.sql`.
pub const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;

/// Single seam producing the stored image MIME type, projection version, and bytes for
/// appshots and image notes. Delegates cleanly to [`encode_stripped_png`] (only `IHDR`,
/// `IDAT`, `IEND` — zero metadata, zero extra crates).
///
/// # Wave 7C / D1 Pure-Rust WebP Benchmark Gate Verdict: STAYED ON PNG
/// Evaluated `image-webp = "=0.2.5"` (+3 pure-Rust MIT/Apache-2.0 crates: `image-webp`,
/// `byteorder-lite`, `quick-error`) on the 10-image `1568x1045` synthetic + `fatfish-app.png`
/// UI corpus (`examples/bench-appshot.rs`) against stripped PNG (`2,986,657 B` total,
/// `298,666 B` mean, `19.7 ms` p50):
/// - **Gate 1 (Compression `>= 3.0x` median & mean): FAIL.** Lossless `VP8L` achieved only
///   `1.07x` mean / `0.72x` median (larger than PNG on 7/10 UI fixtures: static Huffman + RLE
///   without LZ77/color-cache). Lossy `VP8 ` achieved `1.54x` mean / `0.40x` median at `q=75`,
///   `1.34x` / `0.35x` at `q=80`, `1.15x` / `0.30x` at `q=85`, `0.93x` / `0.24x` at `q=90`,
///   and `0.75x` / `0.19x` at `q=95` (DC-only 16x16 intra prediction without RD search bloats
///   sharp 1px UI text 2x-10x above PNG); even destructive `q=50` (`0.81x` median) and `q=30`
///   (`1.54x` median) missed `>= 3.0x` median.
/// - **Gate 2 (Encode speed `<= 150 ms` p50): PASS** (`3.4 ms` `VP8L`, `38-49 ms` `VP8`).
/// - **Gate 3 (Dependency budget `<= 3` new crates, pure Rust, MIT/Apache-2.0): PASS** (+3).
/// - **Gate 4 (Container purity `validate_webp`, single `VP8 `/`VP8L`, `<= 1 MiB`): PASS**
///   for `VP8L` and `VP8 q<=98` (FAIL at `q=100`, where two dense text fixtures exceed 1 MiB).
/// - **Gate 5 (12-14px text legibility): PASS** for `VP8L`; **FAIL** for `VP8 ` at competitive
///   sizes (`q<=75`: min text PSNR `19.45 dB`, p95 error `94`, 4:2:0 chroma bleed + hardcoded
///   `filter_level=63`).
///
/// Reverted WebP dependencies (`0` new crates added). Keeps 8-bit `ColorType::Rgba` stripped
/// PNG so callers decoding raw PNG frames without alpha-expansion transforms stay bit-exact.
pub fn encode_stored(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(&'static str, &'static str, Zeroizing<Vec<u8>>), &'static str> {
    let png = encode_stripped_png(rgba, width, height)?;
    Ok((
        "image/png",
        crate::appshot::APPSHOT_PNG_PROJECTION,
        Zeroizing::new(png),
    ))
}

pub fn encode_stripped_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, &'static str> {
    if width > MAX_STORED_LONG_EDGE || height > MAX_STORED_LONG_EDGE {
        return Err("invalid_image");
    }
    encode_stripped_png_rgba(
        rgba,
        width,
        height,
        u64::from(MAX_STORED_LONG_EDGE) * u64::from(MAX_STORED_LONG_EDGE),
        false,
    )
    .map_err(|_| "invalid_image")
}

/// Shared stripped RGBA8 PNG encoder bounded by `max_pixels` and `MAX_PNG_BYTES`.
pub(crate) fn encode_stripped_png_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_pixels: u64,
    fast: bool,
) -> Result<Vec<u8>, &'static str> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > max_pixels {
        return Err("invalid_image_dimensions");
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or("invalid_image_dimensions")?;
    if rgba.len() != expected {
        return Err("invalid_rgba_buffer_len");
    }
    let mut out = Vec::with_capacity((expected / 16).min(262_144));
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if fast {
        encoder.set_compression(png::Compression::Fast);
    }
    let mut writer = encoder.write_header().map_err(|_| "png_encode_failed")?;
    writer
        .write_image_data(rgba)
        .map_err(|_| "png_encode_failed")?;
    writer.finish().map_err(|_| "png_encode_failed")?;
    if out.len() > MAX_PNG_BYTES {
        return Err("png_exceeds_limit");
    }
    Ok(out)
}

/// Downscales an RGBA8 frame so its long edge is at most `max_long_edge`, preserving aspect ratio.
/// Never upscales; passes the buffer through untouched when already within bounds.
pub fn downscale_rgba_if_needed(
    rgba: Zeroizing<Vec<u8>>,
    width: u32,
    height: u32,
    max_long_edge: u32,
) -> Result<(Zeroizing<Vec<u8>>, u32, u32), &'static str> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or("invalid_image")?;
    if width == 0 || height == 0 || max_long_edge == 0 || rgba.len() != expected {
        return Err("invalid_image");
    }
    let long_edge = width.max(height);
    if long_edge <= max_long_edge {
        return Ok((rgba, width, height));
    }
    let (new_w, new_h) = if width >= height {
        let nh = ((u64::from(height) * u64::from(max_long_edge) + u64::from(width) / 2)
            / u64::from(width))
        .max(1) as u32;
        (max_long_edge, nh)
    } else {
        let nw = ((u64::from(width) * u64::from(max_long_edge) + u64::from(height) / 2)
            / u64::from(height))
        .max(1) as u32;
        (nw, max_long_edge)
    };
    let mut out = Zeroizing::new(vec![0u8; (new_w as usize) * (new_h as usize) * 4]);
    for ny in 0..new_h {
        let y0 = (u64::from(ny) * u64::from(height) / u64::from(new_h)) as u32;
        let y1 = ((u64::from(ny + 1) * u64::from(height) / u64::from(new_h)) as u32)
            .max(y0 + 1)
            .min(height);
        for nx in 0..new_w {
            let x0 = (u64::from(nx) * u64::from(width) / u64::from(new_w)) as u32;
            let x1 = ((u64::from(nx + 1) * u64::from(width) / u64::from(new_w)) as u32)
                .max(x0 + 1)
                .min(width);
            let mut sums = [0u64; 4];
            let mut count = 0u64;
            for sy in y0..y1 {
                let row_off = (sy as usize) * (width as usize);
                for sx in x0..x1 {
                    let off = (row_off + (sx as usize)) * 4;
                    for c in 0..4 {
                        sums[c] += u64::from(rgba[off + c]);
                    }
                    count += 1;
                }
            }
            let dst = ((ny as usize) * (new_w as usize) + (nx as usize)) * 4;
            for c in 0..4 {
                out[dst + c] = (sums[c] / count.max(1)) as u8;
            }
        }
    }
    Ok((out, new_w, new_h))
}

/// Builds a synthetic clean `VP8L` WebP container for tests (no external encoder needed).
pub fn synthetic_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
    assert!((1..=16384).contains(&width) && (1..=16384).contains(&height));
    let bits: u32 = ((width - 1) & 0x3FFF) | (((height - 1) & 0x3FFF) << 14);
    let mut payload = vec![0x2F];
    payload.extend_from_slice(&bits.to_le_bytes());
    payload.extend_from_slice(&[0x00, 0x00, 0x00]); // minimal padding payload
    wrap_riff_chunks(&[(b"VP8L", &payload)])
}

/// Builds a synthetic clean `VP8 ` keyframe WebP container for tests.
pub fn synthetic_webp_vp8(width: u32, height: u32) -> Vec<u8> {
    assert!((1..=16383).contains(&width) && (1..=16383).contains(&height));
    let mut payload = vec![0x10, 0x00, 0x00, 0x9D, 0x01, 0x2A];
    payload.extend_from_slice(&(width as u16).to_le_bytes());
    payload.extend_from_slice(&(height as u16).to_le_bytes());
    wrap_riff_chunks(&[(b"VP8 ", &payload)])
}

/// Packs `(fourcc, data)` chunks into a valid `RIFF`/`WEBP` container.
pub fn wrap_riff_chunks(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    for &(fourcc, data) in chunks {
        body.extend_from_slice(fourcc);
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp8x_chunk(flags: u8, w: u32, h: u32) -> [u8; 10] {
        let wm1 = (w - 1).to_le_bytes();
        let hm1 = (h - 1).to_le_bytes();
        [
            flags, 0, 0, 0, wm1[0], wm1[1], wm1[2], hm1[0], hm1[1], hm1[2],
        ]
    }

    #[test]
    fn accepts_clean_vp8_vp8l_and_vp8x_alpha_within_bounds() {
        let vp8l = synthetic_webp_vp8l(1568, 980);
        assert_eq!(
            validate_webp(&vp8l),
            Ok(WebpInfo {
                width: 1568,
                height: 980,
            })
        );

        let vp8 = synthetic_webp_vp8(1280, 800);
        assert_eq!(
            validate_webp(&vp8),
            Ok(WebpInfo {
                width: 1280,
                height: 800,
            })
        );

        let vp8x = vp8x_chunk(0x10, 640, 480);
        let vp8_body = [0x10, 0x00, 0x00, 0x9D, 0x01, 0x2A, 0x80, 0x02, 0xE0, 0x01];
        let ext = wrap_riff_chunks(&[(b"VP8X", &vp8x), (b"ALPH", &[0x00]), (b"VP8 ", &vp8_body)]);
        assert_eq!(
            validate_webp(&ext),
            Ok(WebpInfo {
                width: 640,
                height: 480,
            })
        );
    }

    #[test]
    fn rejects_exif_xmp_iccp_anim_oversized_and_trailing_bytes() {
        let vp8_body = [0x10, 0x00, 0x00, 0x9D, 0x01, 0x2A, 0x40, 0x01, 0xF0, 0x00];
        let vp8x_clean = vp8x_chunk(0x00, 320, 240);

        // Forbidden metadata chunks (both via chunk FourCC and via VP8X flags).
        for (tag, flag) in [("EXIF", 0x08u8), ("XMP ", 0x04), ("ICCP", 0x20)] {
            let chunk = wrap_riff_chunks(&[
                (b"VP8X", &vp8x_clean),
                (b"VP8 ", &vp8_body),
                (tag.as_bytes().try_into().unwrap(), b"secret-meta"),
            ]);
            assert_eq!(
                validate_webp(&chunk),
                Err(WebpError::ForbiddenMetadata(tag)),
                "chunk {tag}"
            );
            let flagged =
                wrap_riff_chunks(&[(b"VP8X", &vp8x_chunk(flag, 320, 240)), (b"VP8 ", &vp8_body)]);
            assert_eq!(
                validate_webp(&flagged),
                Err(WebpError::ForbiddenMetadata(tag)),
                "flag {tag}"
            );
        }

        // Animation rejected via VP8X flag and via ANIM/ANMF chunks.
        let anim_flag =
            wrap_riff_chunks(&[(b"VP8X", &vp8x_chunk(0x02, 320, 240)), (b"VP8 ", &vp8_body)]);
        assert_eq!(
            validate_webp(&anim_flag),
            Err(WebpError::AnimatedNotAllowed)
        );
        let anim_chunk = wrap_riff_chunks(&[(b"VP8X", &vp8x_clean), (b"ANIM", &[0; 6])]);
        assert_eq!(
            validate_webp(&anim_chunk),
            Err(WebpError::AnimatedNotAllowed)
        );

        // Oversized dimensions (> 1568 px long edge).
        assert_eq!(
            validate_webp(&synthetic_webp_vp8l(1569, 800)),
            Err(WebpError::DimensionsOutOfRange)
        );
        assert_eq!(
            validate_webp(&synthetic_webp_vp8(800, 1569)),
            Err(WebpError::DimensionsOutOfRange)
        );

        // Spoofed VP8X dimensions mismatch.
        let spoof =
            wrap_riff_chunks(&[(b"VP8X", &vp8x_chunk(0x00, 640, 480)), (b"VP8 ", &vp8_body)]);
        assert_eq!(validate_webp(&spoof), Err(WebpError::DimensionMismatch));

        // Oversized payload (> 1 MiB).
        let huge = vec![0u8; MAX_WEBP_BYTES + 1];
        assert_eq!(validate_webp(&huge), Err(WebpError::TooLarge));

        // Trailing bytes rejected.
        let mut trailing = synthetic_webp_vp8l(320, 240);
        trailing.extend_from_slice(b"junk");
        assert_eq!(validate_webp(&trailing), Err(WebpError::TrailingBytes));
    }

    #[test]
    fn downscale_and_stripped_png_fallback_round_trip() {
        let (w, h) = (3136u32, 1960u32);
        let rgba = Zeroizing::new(vec![90u8; (w * h * 4) as usize]);
        let (scaled, sw, sh) = downscale_rgba_if_needed(rgba, w, h, MAX_STORED_LONG_EDGE).unwrap();
        assert_eq!((sw, sh), (1568, 980));
        let png = encode_stripped_png(&scaled, sw, sh).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(!png.windows(4).any(|w| w == b"tEXt" || w == b"iTXt"));

        // When already <= max_long_edge, buffer is returned untouched without reallocating.
        let small = Zeroizing::new(vec![42u8; 32 * 24 * 4]);
        let orig_ptr = small.as_ptr();
        let (same, pw, ph) = downscale_rgba_if_needed(small, 32, 24, MAX_STORED_LONG_EDGE).unwrap();
        assert_eq!((pw, ph), (32, 24));
        assert_eq!(same.as_ptr(), orig_ptr);
    }

    #[test]
    fn encode_stored_delegates_to_stripped_rgba8_png_with_exact_round_trip() {
        let (w, h) = (32u32, 24u32);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let alpha = if x == 0 && y == 0 { 128 } else { 255 };
                pixels.extend_from_slice(&[
                    (x * 7) as u8,
                    (y * 9) as u8,
                    ((x + y) * 3) as u8,
                    alpha,
                ]);
            }
        }
        let (mime, proj, encoded) = encode_stored(&pixels, w, h).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(proj, crate::appshot::APPSHOT_PNG_PROJECTION);
        assert!(crate::appshot::is_stripped_png(&encoded));
        // PNG signature (8) + IHDR len/tag (8) + width(4)+height(4)+bitdepth(1) = offset 25 for color_type (6 = RGBA).
        assert_eq!(encoded[25], 6, "stored PNG must remain 8-bit RGBA");
        assert_eq!(validate_webp(&encoded), Err(WebpError::NotWebp));
        let (decoded, dw, dh) = crate::appshot::decode_png_rgba(&encoded).unwrap();
        assert_eq!((dw, dh), (w, h));
        assert_eq!(*decoded, pixels);
    }
}
