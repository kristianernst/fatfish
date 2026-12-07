//! Quality-first `/onboard` subsystem (FAT-31):
//! - Sibling encrypted hot SQLCipher recorder (`hot`, `record`)
//! - Hot visual change detector, 2-frame blink-XOR, 2.5 s holdback & pre-click ring (`detector`)
//! - Deterministic 1D-DP scene segmentation & deictic alignment (`segment`)
//! - Leskovec–Krause 2-pass CELF submodular compaction & atomic cold commit (`compact`)
//! - Bounded explicit capture sessions (`session`)
//! - Zero-network `0600` UDS turn bridge (`ipc`)

pub mod compact;
pub mod detector;
pub mod hot;
pub mod ipc;
pub mod record;
pub mod segment;
pub mod session;
#[cfg(test)]
mod tests;

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Cursor, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zeroize::Zeroizing;

use crate::engine::looks_secret;

pub const MAX_IMAGE_PIXELS: u64 = 8_000_000;
pub const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;
pub const COLD_MAX_LONG_EDGE: u32 = 1568;
pub const CLICK_CROP_EDGE: u32 = 512;

/// Strict lowercase UUID validation (ASCII hex + dashes only, no traversal).
pub fn validate_session_uuid(uuid: &str) -> Result<(), String> {
    let bytes = uuid.as_bytes();
    let valid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        });
    if valid {
        Ok(())
    } else {
        Err("invalid_session_uuid".into())
    }
}

/// Validates an onboard slug: lowercase ASCII alphanumeric, `-`, `_`, 1..=64 bytes.
pub fn validate_slug(slug: &str) -> Result<(), String> {
    let bytes = slug.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'));
    if valid {
        Ok(())
    } else {
        Err("invalid_slug".into())
    }
}

/// Normalizes an arbitrary hint into a safe slug.
pub fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 48 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "session".to_owned()
    } else {
        out
    }
}

/// Hard ban on raw keystroke event kinds: never admitted into holdback or storage.
pub fn is_keystroke_event(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "key"
            | "keydown"
            | "keyup"
            | "keystroke"
            | "keypress"
            | "text_input"
            | "key_down"
            | "key_up"
            | "key_press"
            | "raw_key"
            | "key_event"
    )
}

/// Returns true if any text fragment triggers fatfish's fail-closed secret detector.
pub fn contains_secret_anywhere(texts: &[&str]) -> bool {
    texts.iter().any(|text| looks_secret(text))
}

pub fn now_wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Ensures `path` exists as a private `0700`, euid-owned, non-symlink directory.
/// Resolves any OS symlink in existing ancestors (e.g. macOS `/var -> /private/var`)
/// while verifying `path` itself via `lstat`.
pub fn ensure_private_dir(path: &Path) -> Result<PathBuf, String> {
    let target = canonical_parent_join(path)?;
    match fs::symlink_metadata(&target) {
        Ok(_) => verify_private_dir(&target)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = target.parent()
                && !parent.exists()
            {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(|_| "private_dir_create_failed")?;
            }
            DirBuilder::new()
                .mode(0o700)
                .create(&target)
                .map_err(|_| "private_dir_create_failed")?;
            verify_private_dir(&target)?;
        }
        Err(_) => return Err("private_dir_unavailable".into()),
    }
    Ok(target)
}

/// Verifies `path` is a real (non-symlink) directory owned by `geteuid()` with mode `0700`
/// (no group/other bits set).
pub fn verify_private_dir(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "private_dir_missing")?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("private_dir_not_directory".into());
    }
    if meta.uid() != euid {
        return Err("private_dir_wrong_owner".into());
    }
    if meta.mode() & 0o077 != 0 {
        return Err("private_dir_permissions_too_open".into());
    }
    Ok(())
}

/// Verifies `path` is a real (non-symlink) regular file owned by `geteuid()` with mode `0600`
/// (no group/other bits set).
pub fn verify_private_file(path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "private_file_missing")?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("private_file_not_regular".into());
    }
    if meta.uid() != euid {
        return Err("private_file_wrong_owner".into());
    }
    if meta.mode() & 0o077 != 0 {
        return Err("private_file_permissions_too_open".into());
    }
    Ok(meta)
}

/// Opens and reads a private regular file with `O_NOFOLLOW | O_CLOEXEC`, verifying `fstat`
/// ownership (`geteuid()`) and `0600` permissions on the opened descriptor (zero TOCTOU).
pub fn read_private_file_nofollow(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "private_file_unreadable")?;
    let meta = file.metadata().map_err(|_| "private_file_unreadable")?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if !meta.is_file() {
        return Err("private_file_not_regular".into());
    }
    if meta.uid() != euid {
        return Err("private_file_wrong_owner".into());
    }
    if meta.mode() & 0o077 != 0 {
        return Err("private_file_permissions_too_open".into());
    }
    if meta.len() > max_bytes as u64 {
        return Err("private_file_too_large".into());
    }
    let mut out = Vec::with_capacity(meta.len() as usize);
    file.by_ref()
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| "private_file_unreadable")?;
    if out.len() > max_bytes {
        return Err("private_file_too_large".into());
    }
    Ok(out)
}

/// Canonicalizes the deepest existing ancestor of `path` while keeping the leaf component(s)
/// literal so symlinks at the target itself are never followed.
pub(crate) fn canonical_parent_join(path: &Path) -> Result<PathBuf, String> {
    let abs = std::path::absolute(path).map_err(|_| "invalid_path")?;
    let mut tail = Vec::new();
    let mut cur = abs.as_path();
    while let Some(name) = cur.file_name() {
        if let Some(parent) = cur.parent() {
            if parent.exists() {
                let canon_parent =
                    fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                let mut out = canon_parent.join(name);
                for comp in tail.into_iter().rev() {
                    out.push(comp);
                }
                return Ok(out);
            }
            tail.push(name.to_os_string());
            cur = parent;
        } else {
            break;
        }
    }
    Ok(abs)
}

/// Encodes 8-bit RGBA pixels into a stripped PNG (standard chunks only, zero metadata).
pub fn encode_stripped_png(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Zeroizing<Vec<u8>>, String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err("invalid_image_dimensions".into());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("invalid_image_dimensions")?;
    if rgba.len() != expected {
        return Err("invalid_rgba_buffer_len".into());
    }
    let mut out = Zeroizing::new(Vec::new());
    {
        let mut encoder = png::Encoder::new(&mut *out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|_| "png_encode_failed")?;
        writer
            .write_image_data(rgba)
            .map_err(|_| "png_encode_failed")?;
    }
    if out.len() > MAX_PNG_BYTES {
        return Err("png_exceeds_limit".into());
    }
    Ok(out)
}

/// Decodes and validates a PNG into 8-bit RGBA pixels.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Zeroizing<Vec<u8>>), String> {
    if bytes.is_empty() || bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("invalid_png".into());
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 32 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_| "invalid_png")?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
        || info.animation_control.is_some()
    {
        return Err("invalid_png_dimensions".into());
    }
    let buf_size = reader.output_buffer_size().ok_or("invalid_png")?;
    if buf_size > 32 * 1024 * 1024 {
        return Err("invalid_png_dimensions".into());
    }
    let mut raw = Zeroizing::new(vec![0u8; buf_size]);
    let frame = reader.next_frame(&mut raw).map_err(|_| "invalid_png")?;
    if frame.bit_depth != png::BitDepth::Eight {
        return Err("unsupported_png_bit_depth".into());
    }
    let pixels = &raw[..frame.buffer_size()];
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or("invalid_png_dimensions")?;
    let expected_rgba = pixel_count.checked_mul(4).ok_or("invalid_png_dimensions")?;
    let mut rgba = Zeroizing::new(Vec::with_capacity(expected_rgba));
    match frame.color_type {
        png::ColorType::Rgba => {
            if pixels.len() != expected_rgba {
                return Err("invalid_png_dimensions".into());
            }
            rgba.extend_from_slice(pixels);
        }
        png::ColorType::Rgb => {
            if pixels.len() != pixel_count.checked_mul(3).ok_or("invalid_png_dimensions")? {
                return Err("invalid_png_dimensions".into());
            }
            for px in pixels.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            if pixels.len() != pixel_count {
                return Err("invalid_png_dimensions".into());
            }
            for &g in pixels {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if pixels.len() != pixel_count.checked_mul(2).ok_or("invalid_png_dimensions")? {
                return Err("invalid_png_dimensions".into());
            }
            for px in pixels.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Indexed => return Err("unsupported_png_color".into()),
    }
    if rgba.len() != expected_rgba {
        return Err("invalid_png_dimensions".into());
    }
    Ok((width, height, rgba))
}

/// Downscales an 8-bit RGBA image cleanly via integer box averaging so `max(w, h) <= max_edge`.
pub fn downscale_rgba_max_edge(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_edge: u32,
) -> (u32, u32, Zeroizing<Vec<u8>>) {
    if width <= max_edge && height <= max_edge {
        return (width, height, Zeroizing::new(rgba.to_vec()));
    }
    let (nw, nh) = if width >= height {
        let nh = ((u64::from(height) * u64::from(max_edge) + u64::from(width) / 2)
            / u64::from(width))
        .max(1) as u32;
        (max_edge.max(1), nh)
    } else {
        let nw = ((u64::from(width) * u64::from(max_edge) + u64::from(height) / 2)
            / u64::from(height))
        .max(1) as u32;
        (nw, max_edge.max(1))
    };
    let mut out = Zeroizing::new(vec![0u8; (nw as usize) * (nh as usize) * 4]);
    let w = width as usize;
    let h = height as usize;
    let dnw = nw as usize;
    let dnh = nh as usize;
    for dy in 0..dnh {
        let y0 = dy * h / dnh;
        let y1 = (((dy + 1) * h).div_ceil(dnh)).max(y0 + 1).min(h);
        for dx in 0..dnw {
            let x0 = dx * w / dnw;
            let x1 = (((dx + 1) * w).div_ceil(dnw)).max(x0 + 1).min(w);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in y0..y1 {
                let row = &rgba[(y * w + x0) * 4..(y * w + x1) * 4];
                for px in row.chunks_exact(4) {
                    sum[0] += u64::from(px[0]);
                    sum[1] += u64::from(px[1]);
                    sum[2] += u64::from(px[2]);
                    sum[3] += u64::from(px[3]);
                    count += 1;
                }
            }
            let dst = (dy * dnw + dx) * 4;
            if count > 0 {
                for c in 0..4 {
                    out[dst + c] = (sum[c] / count) as u8;
                }
            }
        }
    }
    (nw, nh, out)
}

pub type CroppedRgba = (u32, u32, u32, u32, Zeroizing<Vec<u8>>);

/// Extracts a clamped `<= crop_edge x crop_edge` RGBA crop centered on `(cx, cy)`.
/// Returns `(x0, y0, crop_w, crop_h, rgba)`. Uses `i64` arithmetic so extreme `cx`/`cy`
/// values (e.g. `i32::MIN`) never underflow or wrap.
pub fn crop_rgba_centered(
    rgba: &[u8],
    width: u32,
    height: u32,
    cx: i32,
    cy: i32,
    crop_edge: u32,
) -> Result<CroppedRgba, String> {
    if width == 0 || height == 0 || crop_edge == 0 {
        return Err("invalid_image_dimensions".into());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or("invalid_image_dimensions")?;
    if rgba.len() != expected {
        return Err("invalid_rgba_buffer_len".into());
    }
    let cw = crop_edge.min(width).max(1);
    let ch = crop_edge.min(height).max(1);
    let max_x = i64::from(width - cw);
    let max_y = i64::from(height - ch);
    let x0 = (i64::from(cx) - i64::from(cw) / 2).clamp(0, max_x) as u32;
    let y0 = (i64::from(cy) - i64::from(ch) / 2).clamp(0, max_y) as u32;
    let mut out = Zeroizing::new(Vec::with_capacity((cw as usize) * (ch as usize) * 4));
    let stride = (width as usize) * 4;
    let row_bytes = (cw as usize) * 4;
    for row in 0..ch as usize {
        let start = (y0 as usize + row) * stride + (x0 as usize) * 4;
        out.extend_from_slice(&rgba[start..start + row_bytes]);
    }
    Ok((x0, y0, cw, ch, out))
}

/// Minimal RFC 4648 base64 decoder (zero external crates).
pub fn base64_decode(input: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut out = Zeroizing::new(Vec::with_capacity(input.len() * 3 / 4));
    let mut buf = [0u8; 4];
    let mut len = 0usize;
    let mut pad = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if pad > 0 && b != b'=' {
            return Err("invalid_base64".into());
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                0
            }
            _ => return Err("invalid_base64".into()),
        };
        buf[len] = val;
        len += 1;
        if len == 4 {
            if pad > 2 {
                return Err("invalid_base64".into());
            }
            out.push((buf[0] << 2) | (buf[1] >> 4));
            if pad < 2 {
                out.push((buf[1] << 4) | (buf[2] >> 2));
            }
            if pad < 1 {
                out.push((buf[2] << 6) | buf[3]);
            }
            len = 0;
        }
    }
    if len != 0 {
        return Err("invalid_base64".into());
    }
    Ok(out)
}

/// Minimal RFC 4648 base64 encoder (zero external crates).
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
