//! Quality-first `/onboard` subsystem:
//! - Sibling encrypted hot SQLCipher recorder (`hot`, `record`)
//! - Hot visual change detector, 2-frame blink-XOR, 2.5 s holdback & pre-click ring (`detector`)
//! - Deterministic 1D-DP scene segmentation & deictic alignment (`segment`)
//! - Leskovec–Krause 2-pass CELF submodular compaction & atomic cold commit (`compact`)
//! - Bounded explicit capture sessions (`session`)

pub mod brief;
pub mod celf;
pub mod compact;
pub mod detector;
pub mod hot;
pub mod record;
pub mod review;
pub mod segment;
pub mod session;
#[cfg(test)]
mod tests;
pub mod views;

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zeroize::Zeroizing;

use crate::engine::looks_secret;
use crate::storage::host::{self, PrivatePathError};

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

/// Interview text and screen text can wrap in the middle of a credential. Scan
/// from every word boundary: joining the *whole* string can glue a preceding
/// label onto the prefix and hide it from the boundary-aware secret detector.
pub fn contains_sensitive_text(text: &str) -> bool {
    if text.contains('\0') || looks_secret(text) {
        return true;
    }
    if !text.contains(char::is_whitespace) {
        return false;
    }
    if text.contains('\n') {
        let mut start = 0;
        loop {
            let end = text.floor_char_boundary(
                (start + crate::appshot::ocr::MAX_OCR_WIRE_TEXT_BYTES).min(text.len()),
            );
            if crate::appshot::ocr::scan_text_for_secrets(&text[start..end]).is_err() {
                return true;
            }
            if end == text.len() {
                break;
            }
            start = text.floor_char_boundary(end - 1024);
        }
    }
    contains_split_token(text, 6)
}

fn contains_split_token(text: &str, max_words: usize) -> bool {
    let mut words = text.split_whitespace();
    let mut joined = Zeroizing::new(String::new());
    while let Some(first) = words.next() {
        joined.clear();
        joined.push_str(first);
        if first.eq_ignore_ascii_case("bearer") || first.eq_ignore_ascii_case("basic") {
            joined.push(' ');
        }
        for piece in words.clone().take(max_words.saturating_sub(1)) {
            joined.push_str(piece);
            if looks_secret(&joined) {
                return true;
            }
        }
    }
    false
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
    host::verify_private_dir(path).map(|_| ()).map_err(|err| {
        match err {
            PrivatePathError::Missing => "private_dir_missing",
            PrivatePathError::WrongType => "private_dir_not_directory",
            PrivatePathError::WrongOwner => "private_dir_wrong_owner",
            PrivatePathError::PermissionsTooOpen => "private_dir_permissions_too_open",
        }
        .into()
    })
}

/// Verifies `path` is a real (non-symlink) regular file owned by `geteuid()` with mode `0600`
/// (no group/other bits set).
pub fn verify_private_file(path: &Path) -> Result<fs::Metadata, String> {
    host::verify_private_file(path).map_err(|err| {
        match err {
            PrivatePathError::Missing => "private_file_missing",
            PrivatePathError::WrongType => "private_file_not_regular",
            PrivatePathError::WrongOwner => "private_file_wrong_owner",
            PrivatePathError::PermissionsTooOpen => "private_file_permissions_too_open",
        }
        .into()
    })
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
    if !meta.is_file() {
        return Err("private_file_not_regular".into());
    }
    host::check_private_owner_and_mode(&meta).map_err(|err| {
        match err {
            PrivatePathError::WrongOwner => "private_file_wrong_owner",
            PrivatePathError::PermissionsTooOpen => "private_file_permissions_too_open",
            PrivatePathError::Missing => "private_file_missing",
            PrivatePathError::WrongType => "private_file_not_regular",
        }
        .to_owned()
    })?;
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
    crate::appshot::webp::encode_stripped_png_rgba(rgba, width, height, MAX_IMAGE_PIXELS, true)
        .map(Zeroizing::new)
        .map_err(str::to_owned)
}

/// Decodes and validates a PNG into 8-bit RGBA pixels.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Zeroizing<Vec<u8>>), String> {
    let (rgba, width, height) =
        crate::appshot::decode_png_rgba(bytes).map_err(|_| "invalid_png".to_owned())?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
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
    crate::appshot::decode_base64(input)
        .map(Zeroizing::new)
        .ok_or_else(|| "invalid_base64".into())
}

/// Minimal RFC 4648 base64 encoder (zero external crates).
pub use crate::appshot::encode_base64 as base64_encode;
