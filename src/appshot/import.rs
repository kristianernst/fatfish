//! User-provided PNG image validation, EXIF/ancillary stripping, downscaling, and note
//! envelope assembly for `fatfish ingest --feeder note --image`.

use std::collections::HashSet;

use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::appshot::{
    MAX_ORIGINAL_PIXELS, MAX_STORED_LONG_EDGE, TiledDhash, downscale_rgba_if_needed, encode_stored,
    encode_stripped_png,
};
use crate::engine::{Issue, Line, Reject, looks_secret};
use crate::ids::Feeder;

/// Maximum raw user-provided PNG input size (`16 MiB`).
pub const MAX_RAW_PNG_BYTES: usize = 16 * 1024 * 1024;
/// Maximum original pixel dimension per axis allowed by the journal schema.
pub const MAX_IMAGE_DIM: u32 = 16_384;
/// Minimum Vision OCR line confidence retained for indexing.
pub const MIN_OCR_CONFIDENCE: f32 = 0.5;
/// Maximum OCR lines appended under `## Visible screen text`.
pub const MAX_OCR_LINES: usize = 200;
/// Maximum UTF-8 bytes of OCR text appended under `## Visible screen text`.
pub const MAX_OCR_BYTES: usize = 8 * 1024;
/// Maximum combined note text size (`32 KiB`, matching `engine::ingest`).
const MAX_NOTE_TEXT_BYTES: usize = 32 * 1024;
/// Upper bound on PNG decoder heap allocations (8K Retina RGBA + decoder scratch).
const MAX_DECODER_MEM_BYTES: usize = (MAX_ORIGINAL_PIXELS as usize) * 4 + 16 * 1024 * 1024;
/// Heading prepended when kept OCR lines are non-empty.
const OCR_HEADING: &str = "## Visible screen text\n";

/// One line emitted by the headless on-device OCR provider.
#[derive(Clone, Debug, Deserialize)]
pub struct OcrLine {
    pub t: String,
    pub c: f32,
}

impl Drop for OcrLine {
    fn drop(&mut self) {
        self.t.zeroize();
    }
}

/// Structured on-device OCR transcript (`{"v":1,"engine":"vn-text/3","status":"ok","lines":[...]}`).
#[derive(Clone, Debug, Deserialize)]
pub struct ImportedOcr {
    pub v: u8,
    #[serde(default)]
    pub engine: String,
    pub status: String,
    #[serde(default)]
    pub lines: Vec<OcrLine>,
}

impl Drop for ImportedOcr {
    fn drop(&mut self) {
        self.engine.zeroize();
        self.status.zeroize();
        for line in &mut self.lines {
            line.t.zeroize();
        }
    }
}

/// Decoded, downscaled, and metadata-stripped user image ready for OCR and secret gating.
pub struct NormalizedUserImage {
    pub mime_type: &'static str,
    pub projection_version: &'static str,
    pub image_bytes: Zeroizing<Vec<u8>>,
    ocr_png: Option<Zeroizing<Vec<u8>>>,
    pub original_width: u32,
    pub original_height: u32,
    pub stored_width: u32,
    pub stored_height: u32,
    pub tiled_dhash: TiledDhash,
}

impl NormalizedUserImage {
    /// Returns stripped, downscaled PNG bytes suitable for piping into `--ocr-stdin`.
    pub fn ocr_png_bytes(&self) -> &[u8] {
        self.ocr_png
            .as_deref()
            .map(Vec::as_slice)
            .unwrap_or(self.image_bytes.as_slice())
    }

    /// Overrides the reported pre-downscale original dimensions when a caller (such as
    /// `fatfish.app`) already downscaled the image before sending PNG over stdin.
    pub fn with_original_dims(
        mut self,
        original_width: Option<u32>,
        original_height: Option<u32>,
    ) -> Result<Self, Reject> {
        let orig_w = original_width.unwrap_or(self.original_width);
        let orig_h = original_height.unwrap_or(self.original_height);
        if orig_w < self.stored_width
            || orig_h < self.stored_height
            || orig_w > MAX_IMAGE_DIM
            || orig_h > MAX_IMAGE_DIM
            || u64::from(orig_w) * u64::from(orig_h) > MAX_ORIGINAL_PIXELS
        {
            return Err(Reject::from("invalid_image"));
        }
        self.original_width = orig_w;
        self.original_height = orig_h;
        Ok(self)
    }
}

/// Validated, stripped, secret-checked user-provided image note ready for journal commit.
pub struct PreparedImageNote {
    pub text: Zeroizing<String>,
    pub reference: Option<String>,
    pub locator: Option<String>,
    pub mime_type: &'static str,
    pub projection_version: &'static str,
    pub image_bytes: Zeroizing<Vec<u8>>,
    pub original_width: u32,
    pub original_height: u32,
    pub stored_width: u32,
    pub stored_height: u32,
    pub tiled_dhash: TiledDhash,
    pub pinned: bool,
}

impl Drop for PreparedImageNote {
    fn drop(&mut self) {
        if let Some(reference) = &mut self.reference {
            reference.zeroize();
        }
        if let Some(locator) = &mut self.locator {
            locator.zeroize();
        }
    }
}

/// Verifies PNG magic, decodes RGBA cleanly, enforces pixel/size bounds, downscales to
/// `<= MAX_STORED_LONG_EDGE`, computes `TiledDhash`, and re-encodes through `encode_stored`
/// (stripping all `eXIf`, `tEXt`, `iTXt`, `zTXt`, `iCCP`, and other ancillary chunks).
pub fn normalize_user_png(png_bytes: Zeroizing<Vec<u8>>) -> Result<NormalizedUserImage, Reject> {
    let (mut rgba, orig_w, orig_h) = decode_user_png_rgba(&png_bytes)?;
    drop(png_bytes);
    // Security Invariant #1/#2: flatten alpha onto solid white BEFORE downscaling, dHash,
    // encoding, and OCR so dark text on transparent PNGs can never collapse to invisible
    // black-on-black in OCR while remaining visible with alpha in stored pixels.
    flatten_rgba_onto_white(&mut rgba);
    let (scaled, sw, sh) = downscale_rgba_if_needed(rgba, orig_w, orig_h, MAX_STORED_LONG_EDGE)
        .map_err(Reject::from)?;
    let tiled_dhash = TiledDhash::from_rgba(&scaled, sw, sh).map_err(Reject::from)?;
    let (mime_type, projection_version, image_bytes) =
        encode_stored(&scaled, sw, sh).map_err(Reject::from)?;
    let ocr_png = if mime_type == "image/png" {
        None
    } else {
        Some(Zeroizing::new(
            encode_stripped_png(&scaled, sw, sh).map_err(Reject::from)?,
        ))
    };
    Ok(NormalizedUserImage {
        mime_type,
        projection_version,
        image_bytes,
        ocr_png,
        original_width: orig_w,
        original_height: orig_h,
        stored_width: sw,
        stored_height: sh,
        tiled_dhash,
    })
}

/// Validates a user-provided PNG, downscales & strips all metadata chunks, enforces
/// fail-closed OCR (`status == "ok"`) and fail-closed secret scanning across user text,
/// metadata, individual OCR lines, newline-joined OCR lines, and no-separator-joined OCR
/// lines, filters icon-glyph junk, deduplicates against `user_text`, and assembles a
/// `PreparedImageNote` ready for `Engine::store_image_note`.
pub fn prepare_image_note_from_png(
    png_bytes: Zeroizing<Vec<u8>>,
    user_text: Zeroizing<String>,
    reference: Option<String>,
    locator: Option<String>,
    ocr: ImportedOcr,
) -> Result<PreparedImageNote, Reject> {
    let normalized = normalize_user_png(png_bytes)?;
    finalize_image_note(normalized, user_text, reference, locator, ocr)
}

/// Finalizes an already-normalized user image with its verified OCR transcript and user text.
pub fn finalize_image_note(
    normalized: NormalizedUserImage,
    user_text: Zeroizing<String>,
    reference: Option<String>,
    locator: Option<String>,
    ocr: ImportedOcr,
) -> Result<PreparedImageNote, Reject> {
    // Security Invariant #3: scan ALL raw text, metadata, and OCR lines BEFORE any
    // status/confidence/junk filtering, deduplication, or line/byte capping.
    if has_secret_in_note_or_ocr(
        &user_text,
        reference.as_deref(),
        locator.as_deref(),
        &ocr.lines,
    ) {
        return Err(Reject::from("secret_detected"));
    }

    // Security Invariant #1: fail closed unless verified on-device OCR succeeded.
    if ocr.v != 1 {
        return Err(Reject::from("ocr_required"));
    }
    if ocr.status == "timeout" {
        return Err(Reject::from("ocr_timeout"));
    }
    if ocr.status != "ok" {
        return Err(Reject::from("ocr_required"));
    }

    if user_text.as_bytes().contains(&0) {
        return Err(Reject {
            code: "field_invalid",
            field: Some(("text", Issue::Control)),
        });
    }

    let base = user_text.trim();
    if base.len() > MAX_NOTE_TEXT_BYTES {
        return Err(Reject::from("text_too_large"));
    }

    // Keep combined text within MAX_NOTE_TEXT_BYTES while capping OCR strictly at 8 KiB.
    let heading_overhead = if base.is_empty() {
        OCR_HEADING.len()
    } else {
        2 + OCR_HEADING.len()
    };
    let ocr_byte_budget = MAX_NOTE_TEXT_BYTES
        .saturating_sub(base.len().saturating_add(heading_overhead))
        .min(MAX_OCR_BYTES);
    let kept_ocr = filter_and_dedup_ocr(base, &ocr.lines, ocr_byte_budget);
    // Security Invariants #1/#3: rescan post-filter OCR text so dropping a junk,
    // low-confidence, or user-text-covered middle line cannot leave wrapped secret
    // halves adjacent in the stored note.
    if !kept_ocr.is_empty() {
        crate::appshot::ocr::scan_text_for_secrets(&kept_ocr)?;
    }

    let combined = if kept_ocr.is_empty() {
        if base.is_empty() {
            return Err(Reject::from("empty_text"));
        }
        Zeroizing::new(base.to_owned())
    } else {
        let mut merged = Zeroizing::new(String::with_capacity(
            base.len() + heading_overhead + kept_ocr.len(),
        ));
        if !base.is_empty() {
            merged.push_str(base);
            merged.push_str("\n\n");
        }
        merged.push_str(OCR_HEADING);
        merged.push_str(&kept_ocr);
        merged
    };
    crate::appshot::ocr::scan_text_for_secrets(&combined)?;

    // Validate combined text, ref, and locator by the exact same rules as plain notes.
    let validated = Line::new(
        Feeder::Note,
        combined,
        reference.as_deref(),
        locator.as_deref(),
    )?;

    Ok(PreparedImageNote {
        text: Zeroizing::new(validated.text().to_owned()),
        reference: validated.reference().map(str::to_owned),
        locator: validated.locator().map(str::to_owned),
        mime_type: normalized.mime_type,
        projection_version: normalized.projection_version,
        image_bytes: normalized.image_bytes,
        original_width: normalized.original_width,
        original_height: normalized.original_height,
        stored_width: normalized.stored_width,
        stored_height: normalized.stored_height,
        tiled_dhash: normalized.tiled_dhash,
        pinned: true,
    })
}

fn decode_user_png_rgba(bytes: &[u8]) -> Result<(Zeroizing<Vec<u8>>, u32, u32), Reject> {
    if bytes.is_empty()
        || bytes.len() > MAX_RAW_PNG_BYTES
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Err(Reject::from("invalid_image"));
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_DECODER_MEM_BYTES,
    });
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|_| Reject::from("invalid_image"))?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || info.width > MAX_IMAGE_DIM
        || info.height > MAX_IMAGE_DIM
        || info.animation_control.is_some()
        || u64::from(info.width) * u64::from(info.height) > MAX_ORIGINAL_PIXELS
    {
        return Err(Reject::from("invalid_image"));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| Reject::from("invalid_image"))?;
    let max_rgba = (MAX_ORIGINAL_PIXELS as usize) * 4;
    if size > max_rgba {
        return Err(Reject::from("invalid_image"));
    }
    let mut buf = Zeroizing::new(vec![0u8; size]);
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|_| Reject::from("invalid_image"))?;
    reader.finish().map_err(|_| Reject::from("invalid_image"))?;
    if frame.bit_depth != png::BitDepth::Eight {
        return Err(Reject::from("invalid_image"));
    }
    let (w, h) = (frame.width, frame.height);
    let pixel_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| Reject::from("invalid_image"))?;
    let expected_rgba = pixel_count
        .checked_mul(4)
        .ok_or_else(|| Reject::from("invalid_image"))?;
    let pixels = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => {
            if pixels.len() != expected_rgba {
                return Err(Reject::from("invalid_image"));
            }
            buf.truncate(expected_rgba);
            buf
        }
        png::ColorType::GrayscaleAlpha => {
            if pixels.len() != pixel_count.checked_mul(2).ok_or("invalid_image")? {
                return Err(Reject::from("invalid_image"));
            }
            let mut out = Zeroizing::new(Vec::with_capacity(expected_rgba));
            for px in pixels.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Rgb | png::ColorType::Grayscale | png::ColorType::Indexed => {
            return Err(Reject::from("invalid_image"));
        }
    };
    Ok((rgba, w, h))
}

/// Composites straight RGBA8 pixels onto solid white (`#FFFFFF`) and forces opaque alpha (`255`).
fn flatten_rgba_onto_white(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        if a == 255 {
            continue;
        }
        let inv = 255u16 - a;
        px[0] = ((u16::from(px[0]) * a + 255 * inv + 127) / 255) as u8;
        px[1] = ((u16::from(px[1]) * a + 255 * inv + 127) / 255) as u8;
        px[2] = ((u16::from(px[2]) * a + 255 * inv + 127) / 255) as u8;
        px[3] = 255;
    }
}

/// Fail-closed secret check across user text, metadata, every OCR line individually,
/// newline/space/tight joins across all lines, and sliding 2–4 line windows starting at
/// every line (catching wrapped secrets below label lines and header/token splits like
/// `["Authorization: Bearer", "<token>"]` or basic-auth command flags).
fn has_secret_in_note_or_ocr(
    user_text: &str,
    reference: Option<&str>,
    locator: Option<&str>,
    ocr_lines: &[OcrLine],
) -> bool {
    if [Some(user_text), reference, locator]
        .into_iter()
        .flatten()
        .any(looks_secret)
    {
        return true;
    }
    if ocr_lines.is_empty() {
        return false;
    }
    let mut total_bytes = 0usize;
    for line in ocr_lines {
        if looks_secret(&line.t) {
            return true;
        }
        total_bytes = total_bytes.saturating_add(line.t.len());
    }

    if ocr_lines.len() > 1 {
        let mut joined_nl = Zeroizing::new(String::with_capacity(
            total_bytes.saturating_add(ocr_lines.len()),
        ));
        let mut joined_space = Zeroizing::new(String::with_capacity(
            total_bytes.saturating_add(ocr_lines.len()),
        ));
        let mut joined_raw_tight = Zeroizing::new(String::with_capacity(total_bytes));
        let mut joined_trim_tight = Zeroizing::new(String::with_capacity(total_bytes));
        for (idx, line) in ocr_lines.iter().enumerate() {
            if idx > 0 {
                joined_nl.push('\n');
                joined_space.push(' ');
            }
            joined_nl.push_str(&line.t);
            joined_space.push_str(&line.t);
            joined_raw_tight.push_str(&line.t);
            joined_trim_tight.push_str(line.t.trim());
        }
        if looks_secret(&joined_nl)
            || looks_secret(&joined_space)
            || looks_secret(&joined_raw_tight)
            || (joined_trim_tight.as_str() != joined_raw_tight.as_str()
                && looks_secret(&joined_trim_tight))
        {
            return true;
        }

        // Sliding 2..=4 line windows starting at each line so a preceding label line
        // (e.g. "API key" above "sk-proj-..." + "...") never glues onto the key prefix
        // and breaks word boundaries.
        let mut win_tight = Zeroizing::new(String::new());
        let mut win_first_sp = Zeroizing::new(String::new());
        let mut win_space = Zeroizing::new(String::new());
        for start in 0..ocr_lines.len() {
            let max_end = (start + 4).min(ocr_lines.len());
            win_tight.clear();
            win_first_sp.clear();
            win_space.clear();
            let first = ocr_lines[start].t.trim();
            win_tight.push_str(first);
            win_first_sp.push_str(first);
            win_space.push_str(first);
            for (offset, line) in ocr_lines[start + 1..max_end].iter().enumerate() {
                let piece = line.t.trim();
                win_tight.push_str(piece);
                if offset == 0 {
                    win_first_sp.push(' ');
                }
                win_first_sp.push_str(piece);
                win_space.push(' ');
                win_space.push_str(piece);
                if looks_secret(&win_tight)
                    || looks_secret(&win_first_sp)
                    || looks_secret(&win_space)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Filters icon-glyph junk (`c >= 0.5`, `>= 3` alnum, `>= 50%` alnum of non-whitespace,
/// at least one token `>= 3` alnum), deduplicates against `user_text` and prior OCR lines,
/// and bounds output to `MAX_OCR_LINES` lines and `byte_budget` UTF-8 bytes.
fn filter_and_dedup_ocr(
    user_text: &str,
    ocr_lines: &[OcrLine],
    byte_budget: usize,
) -> Zeroizing<String> {
    if ocr_lines.is_empty() || byte_budget == 0 {
        return Zeroizing::new(String::new());
    }
    let user_lines: HashSet<String> = user_text
        .lines()
        .map(normalize_line)
        .filter(|s| !s.is_empty())
        .collect();
    let user_tokens: Vec<String> = tokenize_norm(user_text);
    let user_bigrams: HashSet<(&str, &str)> = user_tokens
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect();

    let mut seen_ocr: HashSet<String> = HashSet::new();
    let mut out = Zeroizing::new(String::new());
    let mut kept_count = 0usize;

    for line in ocr_lines {
        if kept_count >= MAX_OCR_LINES {
            break;
        }
        if !line.c.is_finite() || line.c < MIN_OCR_CONFIDENCE {
            continue;
        }
        let cleaned = sanitize_ocr_line(&line.t);
        if !passes_ocr_quality(&cleaned) {
            continue;
        }
        let norm = normalize_line(&cleaned);
        if norm.is_empty() || user_lines.contains(&norm) || !seen_ocr.insert(norm) {
            continue;
        }
        if is_dup_of_user_text(&cleaned, &user_tokens, &user_bigrams) {
            continue;
        }
        let added = cleaned.len() + usize::from(kept_count > 0);
        if out.len().saturating_add(added) > byte_budget {
            break;
        }
        if kept_count > 0 {
            out.push('\n');
        }
        out.push_str(&cleaned);
        kept_count += 1;
    }
    out
}

fn sanitize_ocr_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_ws = true;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(ch);
            last_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn passes_ocr_quality(line: &str) -> bool {
    let mut alnum = 0usize;
    let mut non_ws = 0usize;
    for ch in line.chars() {
        if !ch.is_whitespace() {
            non_ws += 1;
            if ch.is_alphanumeric() {
                alnum += 1;
            }
        }
    }
    if alnum < 3 || non_ws == 0 || alnum * 2 < non_ws {
        return false;
    }
    line.split_whitespace()
        .any(|tok| tok.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
}

fn normalize_line(s: &str) -> String {
    tokenize_norm(s).join(" ")
}

fn tokenize_norm(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn is_dup_of_user_text(
    cleaned_line: &str,
    user_tokens: &[String],
    user_bigrams: &HashSet<(&str, &str)>,
) -> bool {
    if user_tokens.is_empty() {
        return false;
    }
    let tokens = tokenize_norm(cleaned_line);
    if tokens.is_empty() {
        return true;
    }
    if tokens.len() <= user_tokens.len() && user_tokens.windows(tokens.len()).any(|w| w == tokens) {
        return true;
    }
    if tokens.len() >= 3 && !user_bigrams.is_empty() {
        let total = tokens.len() - 1;
        let matched = tokens
            .windows(2)
            .filter(|w| user_bigrams.contains(&(w[0].as_str(), w[1].as_str())))
            .count();
        if matched * 5 >= total * 4 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appshot::is_stripped_png;

    fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let rgba = [80u8, 140, 200, 255].repeat((w * h) as usize);
        encode_stripped_png(&rgba, w, h).unwrap()
    }

    fn png_with_ancillary_chunks(base_png: &[u8]) -> Vec<u8> {
        // Insert valid-CRC eXIf, tEXt, iTXt, zTXt, and iCCP chunks immediately before IEND.
        let iend_offset = base_png.len() - 12;
        let mut out = base_png[..iend_offset].to_vec();
        let make_chunk = |kind: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut chunk = Vec::with_capacity(12 + data.len());
            chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
            chunk.extend_from_slice(kind);
            chunk.extend_from_slice(data);
            let crc = crc32(&chunk[4..]);
            chunk.extend_from_slice(&crc.to_be_bytes());
            chunk
        };
        out.extend_from_slice(&make_chunk(b"eXIf", b"MM\x00*\x00\x00\x00\x08secret-gps"));
        out.extend_from_slice(&make_chunk(b"tEXt", b"Comment\0synthetic-metadata"));
        out.extend_from_slice(&make_chunk(b"iTXt", b"Author\0\0\0\0\0synthetic-author"));
        out.extend_from_slice(&make_chunk(
            b"zTXt",
            b"Comment\0\x00\x78\x9c\x03\x00\x00\x00\x00\x01",
        ));
        out.extend_from_slice(&make_chunk(
            b"iCCP",
            b"icc\0\x00\x78\x9c\x03\x00\x00\x00\x00\x01",
        ));
        out.extend_from_slice(&base_png[iend_offset..]);
        out
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn ok_ocr(lines: &[(&str, f32)]) -> ImportedOcr {
        ImportedOcr {
            v: 1,
            engine: "vn-text/3".into(),
            status: "ok".into(),
            lines: lines
                .iter()
                .map(|(t, c)| OcrLine {
                    t: (*t).to_owned(),
                    c: *c,
                })
                .collect(),
        }
    }

    #[test]
    fn strips_ancillary_chunks_downscales_and_computes_dhash() {
        let (w, h) = (3136u32, 1960u32);
        let rgba = [90u8, 120, 150, 255].repeat((w * h) as usize);
        let mut raw_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut raw_png, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&rgba).unwrap();
        }
        let dirty = png_with_ancillary_chunks(&raw_png);
        assert!(dirty.windows(4).any(|w| w == b"eXIf"));
        assert!(dirty.windows(4).any(|w| w == b"tEXt"));
        assert!(dirty.windows(4).any(|w| w == b"iCCP"));

        let prepared = prepare_image_note_from_png(
            Zeroizing::new(dirty),
            Zeroizing::new("Architecture diagram from whiteboard".into()),
            Some("whiteboard-1".into()),
            Some("fatfish".into()),
            ok_ocr(&[("Service gateway handles auth", 0.94)]),
        )
        .unwrap();

        assert_eq!((prepared.original_width, prepared.original_height), (w, h));
        assert_eq!((prepared.stored_width, prepared.stored_height), (1568, 980));
        assert!(prepared.pinned);
        assert!(is_stripped_png(&prepared.image_bytes));
        assert!(!prepared.image_bytes.windows(4).any(|w| w == b"eXIf"));
        assert!(!prepared.image_bytes.windows(4).any(|w| w == b"tEXt"));
        assert!(!prepared.image_bytes.windows(4).any(|w| w == b"iTXt"));
        assert!(!prepared.image_bytes.windows(4).any(|w| w == b"zTXt"));
        assert!(!prepared.image_bytes.windows(4).any(|w| w == b"iCCP"));
        assert!(
            prepared
                .text
                .contains("Architecture diagram from whiteboard\n\n## Visible screen text\nService gateway handles auth")
        );
    }

    #[test]
    fn fails_closed_on_non_ok_ocr_and_wrapped_secrets() {
        let png = sample_png(32, 24);

        // Non-ok OCR status rejects with ocr_timeout (on timeout) or ocr_required (other failures).
        for (bad_status, expected) in [
            ("timeout", "ocr_timeout"),
            ("error", "ocr_required"),
            ("failed", "ocr_required"),
            ("", "ocr_required"),
        ] {
            let err = prepare_image_note_from_png(
                Zeroizing::new(png.clone()),
                Zeroizing::new("Benign note".into()),
                None,
                None,
                ImportedOcr {
                    v: 1,
                    engine: "vn-text/3".into(),
                    status: bad_status.into(),
                    lines: vec![],
                },
            )
            .err()
            .expect("non-ok OCR must reject");
            assert_eq!(err.code, expected, "{bad_status}");
        }

        // Secret split across two OCR lines (even with low confidence on line 2!) must reject.
        let wrapped = ok_ocr(&[
            ("sk-proj-AbCdEfGhIj", 0.9),
            ("KlMnOpQrStUvWx_yz0123456789", 0.1),
        ]);
        let err = prepare_image_note_from_png(
            Zeroizing::new(png.clone()),
            Zeroizing::new("Totally benign note".into()),
            None,
            None,
            wrapped,
        )
        .err()
        .expect("wrapped OCR secret must reject");
        assert_eq!(err.code, "secret_detected");

        // Secret on line 205 (beyond the 200-line kept cap) must still reject!
        let mut many_lines: Vec<OcrLine> = (0..205)
            .map(|i| OcrLine {
                t: format!("Visible diagram label number {i}"),
                c: 0.95,
            })
            .collect();
        many_lines.push(OcrLine {
            t: "ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789".into(),
            c: 0.2,
        });
        let err = prepare_image_note_from_png(
            Zeroizing::new(png),
            Zeroizing::new("Benign note".into()),
            None,
            None,
            ImportedOcr {
                v: 1,
                engine: "vn-text/3".into(),
                status: "ok".into(),
                lines: many_lines,
            },
        )
        .err()
        .expect("late low-confidence OCR secret must reject");
        assert_eq!(err.code, "secret_detected");
    }

    #[test]
    fn filters_icon_junk_deduplicates_against_user_text_and_caps_lines() {
        let png = sample_png(32, 24);
        let prepared = prepare_image_note_from_png(
            Zeroizing::new(png.clone()),
            Zeroizing::new("Deploy failed on staging cluster".into()),
            None,
            None,
            ok_ocr(&[
                ("low confidence text", 0.49),
                ("X Q Z", 0.99),
                ("+ - * /", 0.99),
                ("ab", 0.99),
                ("[x] Ok", 0.95),
                ("Deploy failed on staging cluster", 0.98),
                ("staging cluster", 0.95),
                ("Timeout connecting to shard-3", 0.92),
                ("Timeout connecting to shard-3", 0.91),
            ]),
        )
        .unwrap();
        assert_eq!(
            prepared.text.as_str(),
            "Deploy failed on staging cluster\n\n## Visible screen text\nTimeout connecting to shard-3"
        );

        // When all OCR lines are junk or empty, omit the heading completely.
        let no_ocr = prepare_image_note_from_png(
            Zeroizing::new(png.clone()),
            Zeroizing::new("Plain whiteboard photo".into()),
            None,
            None,
            ok_ocr(&[("X", 0.99), ("---", 0.99)]),
        )
        .unwrap();
        assert_eq!(no_ocr.text.as_str(), "Plain whiteboard photo");

        // Cap at 200 lines / 8 KiB.
        let lines: Vec<OcrLine> = (0..300)
            .map(|i| OcrLine {
                t: format!("Distinct visible row {i:03}"),
                c: 0.95,
            })
            .collect();
        let capped = prepare_image_note_from_png(
            Zeroizing::new(png),
            Zeroizing::new("Big table".into()),
            None,
            None,
            ImportedOcr {
                v: 1,
                engine: "vn-text/3".into(),
                status: "ok".into(),
                lines,
            },
        )
        .unwrap();
        let ocr_part = capped
            .text
            .split_once("## Visible screen text\n")
            .unwrap()
            .1;
        assert_eq!(ocr_part.lines().count(), MAX_OCR_LINES);
        assert!(ocr_part.len() <= MAX_OCR_BYTES);
    }

    #[test]
    fn rejects_non_png_and_empty_note_with_empty_ocr() {
        let jpeg_err = prepare_image_note_from_png(
            Zeroizing::new(b"\xff\xd8\xff\xe0not-a-png".to_vec()),
            Zeroizing::new("Hello".into()),
            None,
            None,
            ok_ocr(&[]),
        )
        .err()
        .unwrap();
        assert_eq!(jpeg_err.code, "invalid_image");

        let empty_err = prepare_image_note_from_png(
            Zeroizing::new(sample_png(16, 16)),
            Zeroizing::new("   ".into()),
            None,
            None,
            ok_ocr(&[]),
        )
        .err()
        .unwrap();
        assert_eq!(empty_err.code, "empty_text");
    }

    #[test]
    fn decodes_rgb_and_grayscale_png_color_types() {
        let mut rgb_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut rgb_png, 8, 8);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&[100u8; 8 * 8 * 3]).unwrap();
        }
        let prepared_rgb = prepare_image_note_from_png(
            Zeroizing::new(rgb_png),
            Zeroizing::new(String::new()),
            None,
            None,
            ok_ocr(&[("OCR only text from RGB PNG", 0.9)]),
        )
        .unwrap();
        assert_eq!(
            prepared_rgb.text.as_str(),
            "## Visible screen text\nOCR only text from RGB PNG"
        );
        assert!(is_stripped_png(&prepared_rgb.image_bytes));

        let mut gray_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_png, 8, 8);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&[180u8; 8 * 8]).unwrap();
        }
        let prepared_gray = prepare_image_note_from_png(
            Zeroizing::new(gray_png),
            Zeroizing::new("Grayscale diagram".into()),
            None,
            None,
            ok_ocr(&[]),
        )
        .unwrap();
        assert_eq!(prepared_gray.text.as_str(), "Grayscale diagram");
        assert!(is_stripped_png(&prepared_gray.image_bytes));
    }

    #[test]
    fn flattens_transparent_png_onto_opaque_white() {
        let mut transparent_png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut transparent_png, 2, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            // Pixel 0: fully transparent black; Pixel 1: opaque black ink.
            writer
                .write_image_data(&[0, 0, 0, 0, 0, 0, 0, 255])
                .unwrap();
        }
        let norm = normalize_user_png(Zeroizing::new(transparent_png)).unwrap();
        let (decoded, w, h) = decode_user_png_rgba(&norm.image_bytes).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&decoded[0..4], &[255, 255, 255, 255]);
        assert_eq!(&decoded[4..8], &[0, 0, 0, 255]);
    }

    #[test]
    fn catches_wrapped_secrets_below_label_and_header_splits() {
        let cases: &[&[(&str, f32)]] = &[
            // Label line above wrapped OpenAI project key (P0-1 regression).
            &[
                ("API key", 0.99),
                ("sk-proj-AbCdEf", 0.99),
                ("GhIjKlMnOpQrStUvWx012345", 0.99),
            ],
            // Label line above wrapped HuggingFace token.
            &[
                ("Token", 0.95),
                ("hf_AbCdEfGhIjKl", 0.95),
                ("MnOpQrStUvWxYz0123456789", 0.95),
            ],
            // Label line above wrapped Google API key.
            &[
                ("Key", 0.95),
                ("AIzaSyAbCdEfGhIj", 0.95),
                ("KlMnOpQrStUvWxYz0123456", 0.95),
            ],
            // Header + 2-line wrapped Bearer token.
            &[
                ("Authorization: Bearer", 0.98),
                ("AbCdEfGhIjKlMnOpQrSt", 0.98),
                ("UvWxYz0123456789abcd", 0.98),
            ],
            // Single-line split Authorization header (P0-2 regression).
            &[
                ("Authorization: Bearer", 0.98),
                ("AbCdEfGhIjKlMnOpQrStUvWxYz0123456789", 0.98),
            ],
            // Split CLI basic-auth credentials (P0-2 regression).
            &[
                (concat!("cu", "rl -u"), 0.95),
                ("admin:supersecretpass https://api.example.com", 0.95),
            ],
            // Filtered junk / low-confidence middle line between wrapped secret halves (P0-1 regression).
            &[
                ("sk-proj-AbCdEf", 0.99),
                ("D B <>", 1.0),
                ("GhIjKlMnOpQrStUvWx012345", 0.99),
            ],
            &[
                ("sk-proj-AbCdEf", 0.99),
                ("< >", 0.3),
                ("GhIjKlMnOpQrStUvWx012345", 0.99),
            ],
            // Caption-deduplicated middle line between wrapped secret halves.
            &[
                ("sk-proj-AbCdEf", 0.99),
                ("Screenshot note", 0.99),
                ("GhIjKlMnOpQrStUvWx012345", 0.99),
            ],
        ];
        for lines in cases {
            let err = prepare_image_note_from_png(
                Zeroizing::new(sample_png(16, 16)),
                Zeroizing::new("Screenshot note".into()),
                None,
                None,
                ok_ocr(lines),
            )
            .err()
            .unwrap_or_else(|| panic!("expected secret_detected for {lines:?}"));
            assert_eq!(err.code, "secret_detected", "case={lines:?}");
        }
    }
}
