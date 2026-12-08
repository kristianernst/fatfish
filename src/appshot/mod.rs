//! Appshot core pipeline: 4-layer privacy redaction, $4\times 4$ tiled `dHash` dedup,
//! zero-alloc WebP validator + stripped PNG fallback, and 512 MiB ring eviction.

pub mod dhash;
pub mod redact;
pub mod ring;
pub mod webp;

use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::engine::{Reject, Window, looks_secret};

pub use dhash::{DedupConfig, DedupDecision, TiledDhash, ax_token_delta, evaluate_dedup};
pub use redact::{
    ExcludeReason, MAX_OPAQUE_MASKS, NormalizedRect, REDACT_PADDING_PX, REDACT_RGBA, Rect,
    check_window_exclusion, check_window_exclusion_with_app, contains_secret_anywhere, is_browser,
    is_browser_bundle, is_excluded_app_name, is_excluded_bundle, push_bounded_mask,
    redact_rgba_buffer,
};
pub use ring::{DEFAULT_IMAGE_RING_BYTES, RingEntry, retention_utility, select_evictions};
pub use webp::{
    MAX_ORIGINAL_PIXELS, MAX_PNG_BYTES, MAX_STORED_LONG_EDGE, MAX_WEBP_BYTES, WebpError, WebpInfo,
    WebpKind, downscale_rgba_if_needed, encode_stripped_png, validate_webp,
};

/// Projection version tags written into paired appshot envelopes.
pub const APPSHOT_TEXT_PROJECTION: &str = "appshot-text/1";
pub const APPSHOT_WEBP_PROJECTION: &str = "appshot-webp/1";
pub const APPSHOT_PNG_PROJECTION: &str = "appshot-png/1";

/// Raw RGBA pixel frame (zeroized on drop).
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Zeroizing<Vec<u8>>,
}

/// Image input accepted by [`prepare_appshot`].
pub enum ImageInput {
    /// Raw RGBA pixels + secure rects to redact BEFORE OCR/encode.
    RawRgba {
        frame: RgbaFrame,
        original_width: u32,
        original_height: u32,
        pixels_per_unit: f64,
        secure_rects: Vec<Rect>,
    },
    /// Already-encoded WebP or PNG bytes (validated strictly; PNG with secure_rects is
    /// decoded, painted `#080808`, and re-encoded stripped).
    Encoded {
        mime_type: String,
        bytes: Zeroizing<Vec<u8>>,
        original_width: u32,
        original_height: u32,
        pixels_per_unit: f64,
        secure_rects: Vec<Rect>,
        opaque_masks: Vec<Rect>,
        tiled_dhash: Option<TiledDhash>,
    },
}

/// Complete appshot capture input passed through the 4-layer redaction pipeline.
pub struct AppshotInput {
    pub app: String,
    pub bundle_id: String,
    pub window_title: String,
    pub private_mode: bool,
    pub ax_text: Zeroizing<String>,
    pub ocr_text: Option<Zeroizing<String>>,
    pub reference: Option<String>,
    pub pinned: bool,
    pub image: ImageInput,
}

/// Redacted, validated, secret-checked appshot ready for encrypted journal storage.
pub struct PreparedAppshot {
    pub locator: String,
    pub reference: Option<String>,
    pub text: Zeroizing<String>,
    pub mime_type: &'static str,
    pub projection_version: &'static str,
    pub image_bytes: Zeroizing<Vec<u8>>,
    pub original_width: u32,
    pub original_height: u32,
    pub stored_width: u32,
    pub stored_height: u32,
    pub pixels_per_unit: f64,
    pub opaque_masks: Vec<Rect>,
    pub tiled_dhash: Option<TiledDhash>,
    pub pinned: bool,
}

struct ProcessedImage {
    mime_type: &'static str,
    projection_version: &'static str,
    image_bytes: Zeroizing<Vec<u8>>,
    original_width: u32,
    original_height: u32,
    stored_width: u32,
    stored_height: u32,
    pixels_per_unit: f64,
    opaque_masks: Vec<Rect>,
    tiled_dhash: Option<TiledDhash>,
    computed_ocr: Option<String>,
}

/// Runs the full 4-layer redaction pipeline in strict order:
/// 1. Pre-capture bundle & private-window denylist -> aborts both AX text and pixels.
/// 2. Solid `#080808` (`+4 px` padded, clamped) redaction onto raw pixels BEFORE OCR & encode.
/// 3. Optional OCR callback invoked ONLY on the already-redacted pixel buffer, appended
///    under `## Visible screen text`.
/// 4. Unified expanded `looks_secret` across AX text, OCR text, ref, and locator -> on any
///    hit, drops BOTH text and image (zero bytes returned).
pub fn prepare_appshot_with_ocr<F>(
    input: AppshotInput,
    ocr_on_redacted: Option<F>,
) -> Result<PreparedAppshot, Reject>
where
    F: FnOnce(&[u8], u32, u32) -> Option<String>,
{
    // Layer 1: Pre-capture bundle, app-name & private-window denylist.
    if let Some(reason) = check_window_exclusion_with_app(
        &input.bundle_id,
        &input.app,
        &input.window_title,
        input.private_mode,
    ) {
        return Err(Reject::from(reason.code()));
    }

    let locator = input.app.replace('/', "-");
    let locator = if locator.trim().is_empty() {
        "window".to_owned()
    } else {
        locator
    };

    // Layer 2 & 3: Redact raw pixels first, then run OCR callback only on redacted pixels,
    // then validate/encode clean metadata-free WebP or PNG.
    let processed = match input.image {
        ImageInput::RawRgba {
            mut frame,
            original_width,
            original_height,
            pixels_per_unit,
            secure_rects,
        } => {
            check_original_pixels(original_width, original_height)?;
            check_original_pixels(frame.width, frame.height)?;
            let orig_masks =
                redact_rgba_buffer(&mut frame.pixels, frame.width, frame.height, &secure_rects)
                    .map_err(Reject::from)?;
            let (mut scaled, sw, sh) = downscale_rgba_if_needed(
                frame.pixels,
                frame.width,
                frame.height,
                MAX_STORED_LONG_EDGE,
            )
            .map_err(Reject::from)?;
            let masks = if (sw, sh) != (frame.width, frame.height) {
                let scaled_rects = scale_rects(&orig_masks, frame.width, frame.height, sw, sh);
                // Re-paint scaled mask bounds directly so downscaling never bleeds border pixels.
                paint_exact_masks(&mut scaled, sw, sh, &scaled_rects)
            } else {
                orig_masks
            };
            let ocr_from_pixels = ocr_on_redacted.and_then(|f| f(&scaled, sw, sh));
            let dhash = TiledDhash::from_rgba(&scaled, sw, sh).ok();
            let png = encode_stripped_png(&scaled, sw, sh).map_err(Reject::from)?;
            ProcessedImage {
                mime_type: "image/png",
                projection_version: APPSHOT_PNG_PROJECTION,
                image_bytes: Zeroizing::new(png),
                original_width: original_width.max(sw),
                original_height: original_height.max(sh),
                stored_width: sw,
                stored_height: sh,
                pixels_per_unit: sanitize_scale(pixels_per_unit),
                opaque_masks: masks,
                tiled_dhash: dhash,
                computed_ocr: ocr_from_pixels,
            }
        }
        ImageInput::Encoded {
            mime_type,
            bytes,
            original_width,
            original_height,
            pixels_per_unit,
            secure_rects,
            opaque_masks,
            tiled_dhash,
        } => match mime_type.as_str() {
            "image/webp" => {
                if !secure_rects.is_empty() {
                    // Raw WebP cannot be pixel-redacted without decoding; callers must
                    // redact before WebP encoding and pass `opaque_masks_in_stored_pixels`.
                    return Err(Reject::from("invalid_image"));
                }
                let info = validate_webp(&bytes).map_err(|_| Reject::from("invalid_image"))?;
                let orig_w = original_width.max(info.width);
                let orig_h = original_height.max(info.height);
                check_original_pixels(orig_w, orig_h)?;
                validate_masks(&opaque_masks, info.width, info.height)?;
                ProcessedImage {
                    mime_type: "image/webp",
                    projection_version: APPSHOT_WEBP_PROJECTION,
                    image_bytes: bytes,
                    original_width: orig_w,
                    original_height: orig_h,
                    stored_width: info.width,
                    stored_height: info.height,
                    pixels_per_unit: sanitize_scale(pixels_per_unit),
                    opaque_masks,
                    tiled_dhash,
                    computed_ocr: None,
                }
            }
            "image/png" => {
                let (mut rgba, w, h) = decode_png_rgba(&bytes)?;
                let orig_w = original_width.max(w);
                let orig_h = original_height.max(h);
                check_original_pixels(orig_w, orig_h)?;
                validate_masks(&opaque_masks, w, h)?;
                let mut masks = opaque_masks;
                if !secure_rects.is_empty() {
                    // Paint declared pre-existing masks too so none can remain unpainted.
                    if !masks.is_empty() {
                        masks = paint_exact_masks(&mut rgba, w, h, &masks);
                    }
                    let newly_masked =
                        redact_rgba_buffer(&mut rgba, w, h, &secure_rects).map_err(Reject::from)?;
                    for m in newly_masked {
                        push_bounded_mask(&mut masks, m);
                    }
                }
                let (mut scaled, sw, sh) =
                    downscale_rgba_if_needed(rgba, w, h, MAX_STORED_LONG_EDGE)
                        .map_err(Reject::from)?;
                if (sw, sh) != (w, h) {
                    let scaled_rects = scale_rects(&masks, w, h, sw, sh);
                    masks = paint_exact_masks(&mut scaled, sw, sh, &scaled_rects);
                } else if secure_rects.is_empty() && !masks.is_empty() {
                    verify_opaque_masks(&scaled, sw, sh, &masks)?;
                }
                validate_masks(&masks, sw, sh)?;
                let ocr_from_pixels = ocr_on_redacted.and_then(|f| f(&scaled, sw, sh));
                let dhash = tiled_dhash.or_else(|| TiledDhash::from_rgba(&scaled, sw, sh).ok());
                let reencoded = if !secure_rects.is_empty() || (sw, sh) != (w, h) {
                    Zeroizing::new(encode_stripped_png(&scaled, sw, sh).map_err(Reject::from)?)
                } else {
                    // Always verify incoming PNG is metadata-free (stripped) and <= MAX_PNG_BYTES.
                    if bytes.len() > MAX_PNG_BYTES || !is_stripped_png(&bytes) {
                        return Err(Reject::from("invalid_image"));
                    }
                    bytes
                };
                ProcessedImage {
                    mime_type: "image/png",
                    projection_version: APPSHOT_PNG_PROJECTION,
                    image_bytes: reencoded,
                    original_width: orig_w,
                    original_height: orig_h,
                    stored_width: sw,
                    stored_height: sh,
                    pixels_per_unit: sanitize_scale(pixels_per_unit),
                    opaque_masks: masks,
                    tiled_dhash: dhash,
                    computed_ocr: ocr_from_pixels,
                }
            }
            _ => return Err(Reject::from("invalid_image")),
        },
    };

    // Merge AX text + visible screen OCR text.
    let ocr_owned = processed
        .computed_ocr
        .map(Zeroizing::new)
        .or(input.ocr_text)
        .filter(|s| !s.trim().is_empty());

    // Layer 4: Unified secret check across BOTH AX text and OCR text (plus ref/locator).
    if contains_secret_anywhere(
        &input.ax_text,
        ocr_owned.as_deref().map(String::as_str),
        input.reference.as_deref(),
        Some(&locator),
    ) {
        return Err(Reject::from("secret_detected"));
    }

    if input.ax_text.trim().len() > 32 * 1024 {
        return Err(Reject::from("text_too_large"));
    }
    let combined = combine_ax_and_ocr(&input.ax_text, ocr_owned.as_deref().map(String::as_str));
    if combined.trim().is_empty() {
        return Err(Reject::from("empty_text"));
    }
    if combined.len() > 32 * 1024 {
        return Err(Reject::from("text_too_large"));
    }

    Ok(PreparedAppshot {
        locator,
        reference: input.reference,
        text: Zeroizing::new(combined),
        mime_type: processed.mime_type,
        projection_version: processed.projection_version,
        image_bytes: processed.image_bytes,
        original_width: processed.original_width,
        original_height: processed.original_height,
        stored_width: processed.stored_width,
        stored_height: processed.stored_height,
        pixels_per_unit: processed.pixels_per_unit,
        opaque_masks: processed.opaque_masks,
        tiled_dhash: processed.tiled_dhash,
        pinned: input.pinned,
    })
}

/// Convenience wrapper when OCR text is already supplied (e.g. from macOS Vision bridge).
pub fn prepare_appshot(input: AppshotInput) -> Result<PreparedAppshot, Reject> {
    prepare_appshot_with_ocr::<fn(&[u8], u32, u32) -> Option<String>>(input, None)
}

/// Appends OCR text under `## Visible screen text`, staying within the 32 KiB ingest cap.
pub fn combine_ax_and_ocr(ax_text: &str, ocr_text: Option<&str>) -> String {
    let ax = ax_text.trim();
    let Some(ocr) = ocr_text.map(str::trim).filter(|s| !s.is_empty()) else {
        return ax.to_owned();
    };
    let merged = if ax.is_empty() {
        format!("## Visible screen text\n{ocr}")
    } else {
        format!("{ax}\n\n## Visible screen text\n{ocr}")
    };
    const CAP: usize = 32 * 1024;
    if merged.len() <= CAP {
        merged
    } else {
        let mut end = CAP;
        while !merged.is_char_boundary(end) {
            end -= 1;
        }
        merged[..end].to_owned()
    }
}

/// Parses JSON stdin for `fatfish capture --image`.
pub fn parse_capture_json(raw: &[u8]) -> Result<AppshotInput, Reject> {
    let parsed: CaptureJson =
        serde_json::from_slice(raw).map_err(|_| Reject::from("invalid_json"))?;
    if parsed.v != 1 {
        return Err(Reject::from("unsupported_version"));
    }
    let window_title = parsed
        .window_title
        .clone()
        .or_else(|| {
            parsed
                .nodes
                .as_ref()
                .and_then(|n| n.first())
                .and_then(|v| v.get("title"))
                .and_then(|t| t.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_default();

    // Scan raw window title and ALL raw AX node fields BEFORE Window::parse discards
    // secondary panes, chrome/URLs, controls, or >30 KiB tails so visible secrets never
    // reach stored screenshot pixels.
    if looks_secret(&window_title)
        || parsed
            .nodes
            .as_ref()
            .is_some_and(|nodes| nodes.iter().any(json_value_contains_secret))
    {
        return Err(Reject::from("secret_detected"));
    }

    let ax_text = if let Some(ax) = parsed.ax_text {
        ax
    } else if parsed.nodes.is_some() {
        Window::parse(raw)?.text
    } else {
        window_title.clone()
    };

    let mut img = parsed.image.ok_or_else(|| Reject::from("invalid_image"))?;
    let bytes = Zeroizing::new(decode_base64(&img.data_base64).ok_or("invalid_image")?);
    let pixels_per_unit = img.pixels_per_unit.unwrap_or(1.0);
    let tiled_dhash = match img.tiled_dhash_base64.as_deref() {
        Some(b64) => {
            let raw = decode_base64(b64).ok_or("invalid_image")?;
            let arr: [u8; 128] = raw.try_into().map_err(|_| Reject::from("invalid_image"))?;
            Some(TiledDhash::from_bytes(&arr))
        }
        None => None,
    };
    let image = match img.mime_type.as_str() {
        "raw/rgba" => {
            let width = img.width.ok_or("invalid_image")?;
            let height = img.height.ok_or("invalid_image")?;
            ImageInput::RawRgba {
                frame: RgbaFrame {
                    width,
                    height,
                    pixels: bytes,
                },
                original_width: img.original_width.unwrap_or(width),
                original_height: img.original_height.unwrap_or(height),
                pixels_per_unit,
                secure_rects: std::mem::take(&mut img.secure_rects),
            }
        }
        "image/webp" | "image/png" => ImageInput::Encoded {
            mime_type: std::mem::take(&mut img.mime_type),
            bytes,
            original_width: img.original_width.or(img.width).unwrap_or(0),
            original_height: img.original_height.or(img.height).unwrap_or(0),
            pixels_per_unit,
            secure_rects: std::mem::take(&mut img.secure_rects),
            opaque_masks: std::mem::take(&mut img.opaque_masks_in_stored_pixels),
            tiled_dhash,
        },
        _ => return Err(Reject::from("invalid_image")),
    };

    Ok(AppshotInput {
        app: parsed.app,
        bundle_id: parsed.bundle,
        window_title,
        private_mode: parsed.private_mode,
        ax_text: Zeroizing::new(ax_text),
        ocr_text: parsed.ocr_text.map(Zeroizing::new),
        reference: parsed.reference,
        pinned: parsed.pinned,
        image,
    })
}

#[derive(Deserialize)]
struct CaptureJson {
    v: u8,
    app: String,
    #[serde(default)]
    bundle: String,
    #[serde(default)]
    window_title: Option<String>,
    #[serde(default)]
    private_mode: bool,
    #[serde(default)]
    nodes: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    ax_text: Option<String>,
    #[serde(default)]
    ocr_text: Option<String>,
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    pinned: bool,
    image: Option<CaptureImageJson>,
}

#[derive(Deserialize)]
struct CaptureImageJson {
    mime_type: String,
    data_base64: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    original_width: Option<u32>,
    #[serde(default)]
    original_height: Option<u32>,
    #[serde(default)]
    pixels_per_unit: Option<f64>,
    #[serde(default)]
    secure_rects: Vec<Rect>,
    #[serde(default)]
    opaque_masks_in_stored_pixels: Vec<Rect>,
    #[serde(default)]
    tiled_dhash_base64: Option<String>,
}

impl Drop for CaptureImageJson {
    fn drop(&mut self) {
        self.data_base64.zeroize();
    }
}

fn check_original_pixels(w: u32, h: u32) -> Result<(), Reject> {
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_ORIGINAL_PIXELS {
        return Err(Reject::from("invalid_image"));
    }
    Ok(())
}

fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 && scale <= 16.0 {
        scale
    } else {
        1.0
    }
}

fn validate_masks(masks: &[Rect], w: u32, h: u32) -> Result<(), Reject> {
    if masks.len() > MAX_OPAQUE_MASKS {
        return Err(Reject::from("invalid_image"));
    }
    for m in masks {
        if m.width == 0
            || m.height == 0
            || m.x.checked_add(m.width).is_none_or(|end| end > w)
            || m.y.checked_add(m.height).is_none_or(|end| end > h)
        {
            return Err(Reject::from("invalid_image"));
        }
    }
    Ok(())
}

fn scale_rects(rects: &[Rect], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<Rect> {
    rects
        .iter()
        .filter_map(|r| {
            let x0 = (u64::from(r.x) * u64::from(dst_w) / u64::from(src_w)) as u32;
            let y0 = (u64::from(r.y) * u64::from(dst_h) / u64::from(src_h)) as u32;
            let x1 =
                (u64::from(r.x + r.width) * u64::from(dst_w)).div_ceil(u64::from(src_w)) as u32;
            let y1 =
                (u64::from(r.y + r.height) * u64::from(dst_h)).div_ceil(u64::from(src_h)) as u32;
            let x1 = x1.min(dst_w);
            let y1 = y1.min(dst_h);
            (x1 > x0 && y1 > y0).then_some(Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            })
        })
        .collect()
}

fn paint_exact_masks(rgba: &mut [u8], width: u32, height: u32, rects: &[Rect]) -> Vec<Rect> {
    let stride = width as usize * 4;
    let mut out = Vec::with_capacity(rects.len().min(MAX_OPAQUE_MASKS));
    for &r in rects {
        let x1 = r.x.saturating_add(r.width).min(width);
        let y1 = r.y.saturating_add(r.height).min(height);
        if x1 <= r.x || y1 <= r.y {
            continue;
        }
        for y in r.y..y1 {
            let row = y as usize * stride;
            for x in r.x..x1 {
                let off = row + x as usize * 4;
                rgba[off..off + 4].copy_from_slice(&REDACT_RGBA);
            }
        }
        push_bounded_mask(
            &mut out,
            Rect {
                x: r.x,
                y: r.y,
                width: x1 - r.x,
                height: y1 - r.y,
            },
        );
    }
    out
}

fn verify_opaque_masks(rgba: &[u8], width: u32, height: u32, masks: &[Rect]) -> Result<(), Reject> {
    let stride = width as usize * 4;
    for &r in masks {
        let x1 = r.x.checked_add(r.width).ok_or("invalid_image")?;
        let y1 = r.y.checked_add(r.height).ok_or("invalid_image")?;
        if x1 > width || y1 > height || r.width == 0 || r.height == 0 {
            return Err(Reject::from("invalid_image"));
        }
        for y in r.y..y1 {
            let row = y as usize * stride;
            for x in r.x..x1 {
                let off = row + x as usize * 4;
                if rgba[off..off + 4] != REDACT_RGBA {
                    return Err(Reject::from("invalid_image"));
                }
            }
        }
    }
    Ok(())
}

fn json_value_contains_secret(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::String(s) => looks_secret(s),
        serde_json::Value::Array(arr) => arr.iter().any(json_value_contains_secret),
        serde_json::Value::Object(map) => map.values().any(json_value_contains_secret),
        _ => false,
    }
}

pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Result<(Zeroizing<Vec<u8>>, u32, u32), Reject> {
    if bytes.is_empty() || bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(Reject::from("invalid_image"));
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 32 * 1024 * 1024,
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
        || info.animation_control.is_some()
        || u64::from(info.width) * u64::from(info.height) > MAX_ORIGINAL_PIXELS
    {
        return Err(Reject::from("invalid_image"));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| Reject::from("invalid_image"))?;
    if size > 32 * 1024 * 1024 {
        return Err(Reject::from("invalid_image"));
    }
    let mut buf = Zeroizing::new(vec![0u8; size]);
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|_| Reject::from("invalid_image"))?;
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
        // EXPAND | ALPHA always promotes Rgb/Indexed -> Rgba and Grayscale -> GrayscaleAlpha.
        png::ColorType::Rgb | png::ColorType::Grayscale | png::ColorType::Indexed => {
            return Err(Reject::from("invalid_image"));
        }
    };
    Ok((rgba, w, h))
}

pub(crate) fn is_stripped_png(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    let mut offset = 8;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let Some(end) = offset.checked_add(length).and_then(|n| n.checked_add(12)) else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        let kind = &header[4..8];
        if !matches!(
            kind,
            b"IHDR" | b"PLTE" | b"tRNS" | b"sRGB" | b"IDAT" | b"IEND"
        ) {
            return false;
        }
        if kind == b"IEND" {
            return length == 0 && end == bytes.len();
        }
        offset = end;
    }
    false
}

/// Minimal zero-dep RFC 4648 base64 decoder (ignores ASCII whitespace).
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    const TABLE: [u8; 256] = {
        let mut t = [0xFFu8; 256];
        let alpha = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut i = 0;
        while i < 64 {
            t[alpha[i] as usize] = i as u8;
            i += 1;
        }
        t
    };

    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut pos = 0usize;

    for q in bytes.chunks_exact(4) {
        let a = TABLE[q[0] as usize];
        let b = TABLE[q[1] as usize];
        let c = TABLE[q[2] as usize];
        let d = TABLE[q[3] as usize];
        if (a | b | c | d) & 0xC0 != 0 {
            break;
        }
        out.extend_from_slice(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d]);
        pos += 4;
    }

    let mut buf = [0u8; 4];
    let mut len = 0usize;
    let mut pad = 0usize;
    while pos < bytes.len() {
        let b = bytes[pos];
        pos += 1;
        if b.is_ascii_whitespace() {
            if len == 0 && pad == 0 {
                for q in bytes[pos..].chunks_exact(4) {
                    let a = TABLE[q[0] as usize];
                    let b1 = TABLE[q[1] as usize];
                    let c = TABLE[q[2] as usize];
                    let d = TABLE[q[3] as usize];
                    if (a | b1 | c | d) & 0xC0 != 0 {
                        break;
                    }
                    out.extend_from_slice(&[
                        (a << 2) | (b1 >> 4),
                        (b1 << 4) | (c >> 2),
                        (c << 6) | d,
                    ]);
                    pos += 4;
                }
            }
            continue;
        }
        if pad > 0 && b != b'=' {
            return None;
        }
        let val = if b == b'=' {
            pad += 1;
            0
        } else {
            let v = TABLE[b as usize];
            if v == 0xFF {
                return None;
            }
            v
        };
        buf[len] = val;
        len += 1;
        if len == 4 {
            if pad > 2 {
                return None;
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
    (len == 0).then_some(out)
}

/// Minimal zero-dep RFC 4648 base64 encoder (used by tests and CLI fixtures).
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn secure_rect_is_painted_080808_before_ocr_and_verified_in_decoded_output() {
        let (w, h) = (40u32, 30u32);
        // Distinct bright color inside the password field so any leak is immediately visible.
        let mut pixels = vec![180u8; (w * h * 4) as usize];
        for y in 10..16 {
            for x in 10..20 {
                let off = ((y * w + x) * 4) as usize;
                pixels[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let ocr_saw_redacted = Cell::new(false);
        let input = AppshotInput {
            app: "Browser".into(),
            bundle_id: "com.google.Chrome".into(),
            window_title: "Sign in".into(),
            private_mode: false,
            ax_text: Zeroizing::new("Sign in form".into()),
            ocr_text: None,
            reference: None,
            pinned: false,
            image: ImageInput::RawRgba {
                frame: RgbaFrame {
                    width: w,
                    height: h,
                    pixels: Zeroizing::new(pixels),
                },
                original_width: w,
                original_height: h,
                pixels_per_unit: 1.0,
                secure_rects: vec![Rect {
                    x: 10,
                    y: 10,
                    width: 10,
                    height: 6,
                }],
            },
        };
        let prepared = prepare_appshot_with_ocr(
            input,
            Some(|rgba: &[u8], rw: u32, _rh: u32| {
                // Verify OCR callback sees `#080808` across the entire +4px padded rect (6..24, 6..20).
                let all_masked = (6..20).all(|y| {
                    (6..24).all(|x| {
                        let off = ((y * rw + x) * 4) as usize;
                        rgba[off..off + 4] == REDACT_RGBA
                    })
                });
                ocr_saw_redacted.set(all_masked);
                Some("Visible button text".into())
            }),
        )
        .unwrap();

        assert!(ocr_saw_redacted.get(), "OCR must run on redacted pixels");
        assert_eq!(
            prepared.opaque_masks,
            vec![Rect {
                x: 6,
                y: 6,
                width: 18,
                height: 14,
            }]
        );
        assert!(
            prepared
                .text
                .contains("## Visible screen text\nVisible button text")
        );

        // Decode stored PNG pixel-by-pixel and verify `#080808` covers the entire padded box.
        let (decoded, dw, dh) = decode_png_rgba(&prepared.image_bytes).unwrap();
        assert_eq!((dw, dh), (w, h));
        for y in 6..20 {
            for x in 6..24 {
                let off = ((y * dw + x) * 4) as usize;
                assert_eq!(&decoded[off..off + 4], &REDACT_RGBA, "leaked at ({x},{y})");
            }
        }
    }

    #[test]
    fn secret_in_ocr_or_ax_drops_both_text_and_image() {
        let mk = |ax: &str, ocr: Option<&str>| AppshotInput {
            app: "Terminal".into(),
            bundle_id: "com.apple.Terminal".into(),
            window_title: "shell".into(),
            private_mode: false,
            ax_text: Zeroizing::new(ax.into()),
            ocr_text: ocr.map(|s| Zeroizing::new(s.into())),
            reference: None,
            pinned: false,
            image: ImageInput::Encoded {
                mime_type: "image/webp".into(),
                bytes: Zeroizing::new(webp::synthetic_webp_vp8l(64, 64)),
                original_width: 64,
                original_height: 64,
                pixels_per_unit: 1.0,
                secure_rects: vec![],
                opaque_masks: vec![],
                tiled_dhash: None,
            },
        };
        assert_eq!(
            prepare_appshot(mk("normal window", Some("API_KEY=supersecretvalue999")))
                .err()
                .unwrap()
                .code,
            "secret_detected"
        );
        assert_eq!(
            prepare_appshot(mk(
                "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                None
            ))
            .err()
            .unwrap()
            .code,
            "secret_detected"
        );
    }

    #[test]
    fn base64_round_trip() {
        for sample in [b"".as_slice(), b"a", b"ab", b"abc", b"hello appshots!"] {
            let enc = encode_base64(sample);
            assert_eq!(decode_base64(&enc).as_deref(), Some(sample));
        }
    }

    #[test]
    fn decode_base64_matches_reference_decoder() {
        fn reference_decode(input: &str) -> Option<Vec<u8>> {
            let mut out = Vec::with_capacity(input.len() * 3 / 4);
            let mut buf = [0u8; 4];
            let mut len = 0usize;
            let mut pad = 0usize;
            for b in input.bytes() {
                if b.is_ascii_whitespace() {
                    continue;
                }
                if pad > 0 && b != b'=' {
                    return None;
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
                    _ => return None,
                };
                buf[len] = val;
                len += 1;
                if len == 4 {
                    if pad > 2 {
                        return None;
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
            (len == 0).then_some(out)
        }

        // Deterministic PRNG covering all payload lengths 0..=257 (all mod-3 residues & padding).
        let mut seed = 0x517c_c1b7_2722_0a95u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for len in 0..=257usize {
            let raw: Vec<u8> = (0..len).map(|_| (next() >> 56) as u8).collect();
            let enc = encode_base64(&raw);
            assert_eq!(decode_base64(&enc), reference_decode(&enc));
            assert_eq!(decode_base64(&enc).as_deref(), Some(raw.as_slice()));

            // Line-wrapped with mixed ASCII whitespace.
            let mut wrapped = String::new();
            for (i, ch) in enc.chars().enumerate() {
                if i % 16 == 0 {
                    wrapped.push_str(" \t\r\n");
                }
                if i == 3 || i == enc.len().saturating_sub(1) {
                    wrapped.push('\x0C');
                }
                wrapped.push(ch);
            }
            wrapped.push_str("\n  ");
            assert_eq!(decode_base64(&wrapped), reference_decode(&wrapped));
            assert_eq!(decode_base64(&wrapped).as_deref(), Some(raw.as_slice()));
        }

        // Edge cases, malformed padding, bad characters, non-ASCII, vertical tab.
        let cases = [
            "",
            "   \t\r\n\x0C  ",
            "A",
            "AA",
            "AAA",
            "AAAAA",
            "=",
            "==",
            "===",
            "====",
            "Q===",
            "QQ==",
            "QQ= ",
            "QQ== ",
            "Q\nQ\t=\r=",
            "QR==",
            "QRA=",
            "QQ==QQ==",
            "QQ======",
            "QQ===",
            "Q=Q=",
            "Q==Q",
            "=QQQ",
            "AAAA\x0BAAAA",
            "AAAA!AAA",
            "AAAA_AAA",
            "AAAA-AAA",
            "AAAAéAAA",
            "TWFu\nTWFu\nTWFu",
            "TW\nFuTWFu",
        ];
        for case in cases {
            assert_eq!(
                decode_base64(case),
                reference_decode(case),
                "mismatch on case {case:?}"
            );
        }
    }

    #[test]
    fn decode_png_rgba_handles_rgb_and_grayscale_via_alpha_transform() {
        let encode_with_color = |color: png::ColorType, raw: &[u8], w: u32, h: u32| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(raw).unwrap();
            writer.finish().unwrap();
            out
        };

        // 2x2 RGB PNG: EXPAND | ALPHA promotes to ColorType::Rgba.
        let rgb_png = encode_with_color(
            png::ColorType::Rgb,
            &[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
            2,
            2,
        );
        let (rgba, w, h) = decode_png_rgba(&rgb_png).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba.as_slice(),
            &[
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ]
        );

        // 2x2 Grayscale PNG: EXPAND | ALPHA promotes to ColorType::GrayscaleAlpha.
        let gray_png = encode_with_color(png::ColorType::Grayscale, &[12, 84, 156, 240], 2, 2);
        let (rgba, w, h) = decode_png_rgba(&gray_png).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba.as_slice(),
            &[
                12, 12, 12, 255, 84, 84, 84, 255, 156, 156, 156, 255, 240, 240, 240, 255
            ]
        );
    }
}
