//! Appshot core pipeline: 4-layer privacy redaction, $4\times 4$ tiled `dHash`,
//! zero-alloc WebP validator + stripped PNG fallback, and 512 MiB ring eviction.

pub mod dhash;
pub mod import;
pub mod ocr;
pub mod provider;
pub mod redact;
pub mod ring;
pub mod webp;

use std::borrow::Cow;

use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::engine::{Reject, Window, looks_secret};

pub use dhash::TiledDhash;
pub use ocr::{OcrLine, OcrPayload, OcrStatus, process_ocr_lines};
pub use redact::{
    ExcludeReason, MAX_OPAQUE_MASKS, REDACT_PADDING_PX, REDACT_RGBA, Rect, check_window_exclusion,
    check_window_exclusion_with_app, contains_secret_anywhere, is_browser, is_browser_bundle,
    is_excluded_app_name, is_excluded_bundle, push_bounded_mask, redact_rgba_buffer,
};
pub use ring::{DEFAULT_IMAGE_RING_BYTES, RingEntry, select_evictions};
pub use webp::{
    MAX_ORIGINAL_PIXELS, MAX_PNG_BYTES, MAX_STORED_LONG_EDGE, MAX_WEBP_BYTES, WebpError, WebpInfo,
    downscale_rgba_if_needed, encode_stored, encode_stripped_png, validate_webp,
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

    let locator = normalize_locator(&input.app);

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
            let (mime_type, projection_version, image_bytes) =
                encode_stored(&scaled, sw, sh).map_err(Reject::from)?;
            ProcessedImage {
                mime_type,
                projection_version,
                image_bytes,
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
                // Fast path: when a stripped <=1568px PNG already carries a pre-computed
                // tiled dHash and needs no pixel redaction, mask verification, or pixel OCR,
                // validate container structure and chunk allowlist without zlib decompression.
                let fast_png = if tiled_dhash.is_some()
                    && secure_rects.is_empty()
                    && opaque_masks.is_empty()
                    && ocr_on_redacted.is_none()
                {
                    match validate_stripped_png_container(&bytes) {
                        FastPngOutcome::Ready { width, height } => Some((width, height)),
                        FastPngOutcome::NeedsDownscale => None,
                        FastPngOutcome::Invalid => return Err(Reject::from("invalid_image")),
                    }
                } else {
                    None
                };

                if let Some((w, h)) = fast_png {
                    let orig_w = original_width.max(w);
                    let orig_h = original_height.max(h);
                    check_original_pixels(orig_w, orig_h)?;
                    ProcessedImage {
                        mime_type: "image/png",
                        projection_version: APPSHOT_PNG_PROJECTION,
                        image_bytes: bytes,
                        original_width: orig_w,
                        original_height: orig_h,
                        stored_width: w,
                        stored_height: h,
                        pixels_per_unit: sanitize_scale(pixels_per_unit),
                        opaque_masks,
                        tiled_dhash,
                        computed_ocr: None,
                    }
                } else {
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
                        let newly_masked = redact_rgba_buffer(&mut rgba, w, h, &secure_rects)
                            .map_err(Reject::from)?;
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
                    let (stored_mime, stored_projection, reencoded) =
                        if !secure_rects.is_empty() || (sw, sh) != (w, h) {
                            encode_stored(&scaled, sw, sh).map_err(Reject::from)?
                        } else {
                            // Always verify incoming PNG is metadata-free (stripped) and <= MAX_PNG_BYTES.
                            if bytes.len() > MAX_PNG_BYTES || !is_stripped_png(&bytes) {
                                return Err(Reject::from("invalid_image"));
                            }
                            ("image/png", APPSHOT_PNG_PROJECTION, bytes)
                        };
                    ProcessedImage {
                        mime_type: stored_mime,
                        projection_version: stored_projection,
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

    // Layer 4: Unified secret check across BOTH AX text and OCR text (plus ref/locator),
    // including wrapped-secret sliding windows on any OCR text supplied directly or via callback.
    if contains_secret_anywhere(
        &input.ax_text,
        ocr_owned.as_deref().map(String::as_str),
        input.reference.as_deref(),
        Some(&locator),
    ) {
        return Err(Reject::from("secret_detected"));
    }
    if let Some(ocr_text) = ocr_owned.as_deref() {
        ocr::scan_text_for_secrets(ocr_text)?;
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

/// Result of single-pass parsing for `fatfish capture --image`.
pub enum ParsedCapture {
    /// Verified OCR succeeded (structured `ocr` with `status == "ok"` or legacy `ocr_text`);
    /// ready for paired `[text, image]` storage via [`prepare_appshot`].
    Appshot(Box<AppshotInput>),
    /// Pixels were dropped before storage because verified on-device OCR was missing or did
    /// not succeed (`status != "ok"`). AX text passed Layer 1 and Layer 4 and is safe to
    /// store text-only.
    TextOnly {
        locator: String,
        reference: Option<String>,
        text: Zeroizing<String>,
        image_dropped: &'static str,
    },
}

/// Typed AX node shared with `engine::lens` so `capture --image` parses JSON once.
#[derive(Default, Deserialize)]
pub(crate) struct AxNode {
    #[serde(default)]
    pub(crate) depth: usize,
    #[serde(default)]
    pub(crate) role: String,
    #[serde(default)]
    pub(crate) subrole: String,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) value: String,
    #[serde(default)]
    pub(crate) url: String,
    #[serde(default)]
    pub(crate) selected: bool,
    #[serde(default)]
    pub(crate) focused: bool,
}

impl Drop for AxNode {
    fn drop(&mut self) {
        self.title.zeroize();
        self.description.zeroize();
        self.value.zeroize();
        self.url.zeroize();
    }
}

/// Parses JSON stdin for `fatfish capture --image` in a single pass, enforcing Layer 1
/// exclusions, raw-AX secret scanning, structured Vision OCR secret/quality/bigram-dedup
/// filtering, and the fail-closed OCR gate (dropping pixels to `TextOnly` whenever verified
/// OCR is missing or `status != "ok"`).
pub fn parse_capture_payload(raw: &[u8]) -> Result<ParsedCapture, Reject> {
    let mut parsed: CaptureJson =
        serde_json::from_slice(raw).map_err(|_| Reject::from("invalid_json"))?;
    if parsed.v != 1 {
        return Err(Reject::from("unsupported_version"));
    }

    let window_title = parsed
        .window_title
        .as_deref()
        .filter(|t| !t.is_empty())
        .or_else(|| {
            parsed.nodes.as_deref().and_then(|nodes| {
                nodes
                    .first()
                    .filter(|n| !n.title.is_empty())
                    .or_else(|| {
                        nodes.iter().find(|n| {
                            matches!(n.role.as_str(), "AXWindow" | "AXWebArea")
                                && !n.title.is_empty()
                        })
                    })
                    .map(|n| n.title.as_str())
            })
        })
        .unwrap_or("")
        .to_owned();

    // Layer 1: pre-capture bundle, app-name & private-window denylist before any text/pixels.
    if let Some(reason) = check_window_exclusion_with_app(
        &parsed.bundle,
        &parsed.app,
        &window_title,
        parsed.private_mode,
    ) {
        return Err(Reject::from(reason.code()));
    }

    // Scan raw app, window title, ref, and ALL raw AX node fields BEFORE lens filtering
    // discards secondary panes, sidebars, chrome/URLs, controls, or >30 KiB tails so visible
    // secrets never reach stored screenshot pixels or text.
    if looks_secret(&parsed.app)
        || looks_secret(&window_title)
        || parsed.reference.as_deref().is_some_and(looks_secret)
        || parsed.nodes.as_deref().is_some_and(ax_nodes_contain_secret)
    {
        return Err(Reject::from("secret_detected"));
    }

    let ax_text = if let Some(ax) = parsed.ax_text.as_deref() {
        if looks_secret(ax) {
            return Err(Reject::from("secret_detected"));
        }
        ax.to_owned()
    } else if let Some(nodes) = parsed.nodes.as_deref() {
        Window::from_parts(
            &parsed.app,
            &parsed.bundle,
            &window_title,
            parsed.private_mode,
            nodes,
        )?
        .text
    } else {
        window_title.clone()
    };

    if parsed.image.is_none() {
        return Err(Reject::from("invalid_image"));
    }

    // Scan legacy flat `ocr_text` whenever present so a secret there always drops both text & pixels.
    if let Some(legacy) = parsed.ocr_text.as_deref() {
        ocr::scan_text_for_secrets(legacy)?;
    }

    // Fail-closed OCR gate (Security Invariants #1, #3, #4):
    // - Structured `ocr` with `status == "ok"`: validate wire bounds, scan all lines (plus
    //   newline/space/no-separator joins), filter junk, and deduplicate against the RAW AX
    //   corpus (built from raw AX nodes BEFORE lens filtering!).
    // - Structured `ocr` with `status != "ok"` OR missing `ocr` without non-empty legacy
    //   `ocr_text`: NEVER store pixels! Drop image and return `TextOnly` with `ocr_required`.
    let ocr_text = match parsed.ocr.take() {
        Some(ocr_payload) => {
            ocr_payload.validate()?;
            // Even when status != "ok", scan any partial lines so secrets still fail closed.
            ocr::scan_lines_for_secrets(&ocr_payload.lines)?;
            if ocr_payload.status != OcrStatus::Ok {
                return build_text_only_fallback(
                    &parsed.app,
                    parsed.reference.take(),
                    ax_text,
                    "ocr_required",
                );
            }
            let raw_ax_corpus = build_raw_ax_corpus(
                &window_title,
                parsed.nodes.as_deref(),
                parsed.ax_text.as_deref(),
            );
            ocr::process_ocr_lines(&ocr_payload.lines, &raw_ax_corpus)?
        }
        None => match parsed.ocr_text.take().filter(|s| !s.trim().is_empty()) {
            Some(legacy) => {
                // Route legacy flat `ocr_text` through the same junk filter and raw-AX dedup
                // as structured Vision OCR (Security Invariant #4 / P1-6).
                let legacy_lines: Vec<OcrLine> = legacy
                    .lines()
                    .map(|l| OcrLine {
                        t: l.to_owned(),
                        c: 1.0,
                    })
                    .collect();
                let raw_ax_corpus = build_raw_ax_corpus(
                    &window_title,
                    parsed.nodes.as_deref(),
                    parsed.ax_text.as_deref(),
                );
                ocr::process_ocr_lines(&legacy_lines, &raw_ax_corpus)?
            }
            None => {
                return build_text_only_fallback(
                    &parsed.app,
                    parsed.reference.take(),
                    ax_text,
                    "ocr_required",
                );
            }
        },
    };

    let mut img = parsed
        .image
        .take()
        .ok_or_else(|| Reject::from("invalid_image"))?;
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

    Ok(ParsedCapture::Appshot(Box::new(AppshotInput {
        app: std::mem::take(&mut parsed.app),
        bundle_id: std::mem::take(&mut parsed.bundle),
        window_title,
        private_mode: parsed.private_mode,
        ax_text: Zeroizing::new(ax_text),
        ocr_text,
        reference: parsed.reference.take(),
        pinned: parsed.pinned,
        image,
    })))
}

/// Parses JSON stdin for `fatfish capture --image`, failing closed with `ocr_required`
/// when verified on-device OCR is absent or failed.
pub fn parse_capture_json(raw: &[u8]) -> Result<AppshotInput, Reject> {
    match parse_capture_payload(raw)? {
        ParsedCapture::Appshot(input) => Ok(*input),
        ParsedCapture::TextOnly { image_dropped, .. } => Err(Reject::from(image_dropped)),
    }
}

fn normalize_locator(app: &str) -> String {
    let locator = app.replace('/', "-");
    if locator.trim().is_empty() {
        "window".to_owned()
    } else {
        locator
    }
}

fn build_text_only_fallback(
    app: &str,
    reference: Option<String>,
    ax_text: String,
    image_dropped: &'static str,
) -> Result<ParsedCapture, Reject> {
    let locator = normalize_locator(app);
    if contains_secret_anywhere(&ax_text, None, reference.as_deref(), Some(&locator)) {
        return Err(Reject::from("secret_detected"));
    }
    let trimmed = ax_text.trim();
    if trimmed.is_empty() {
        return Err(Reject::from("empty_text"));
    }
    if trimmed.len() > 32 * 1024 {
        return Err(Reject::from("text_too_large"));
    }
    Ok(ParsedCapture::TextOnly {
        locator,
        reference,
        text: Zeroizing::new(trimmed.to_owned()),
        image_dropped,
    })
}

fn ax_nodes_contain_secret(nodes: &[AxNode]) -> bool {
    nodes.iter().any(|node| {
        (node.subrole == "AXSecureTextField" && !node.value.is_empty())
            || looks_secret(&node.title)
            || looks_secret(&node.description)
            || looks_secret(&node.value)
            || looks_secret(&node.url)
    })
}

/// Builds the raw AX deduplication corpus from ALL raw AX nodes BEFORE `lens.rs` drops
/// sidebars, tabs, toolbars, and navigation landmarks (Security Invariant #4).
fn build_raw_ax_corpus(
    window_title: &str,
    nodes: Option<&[AxNode]>,
    explicit_ax_text: Option<&str>,
) -> Zeroizing<String> {
    let mut cap = window_title.len() + explicit_ax_text.map_or(0, str::len) + 16;
    if let Some(nodes) = nodes {
        for n in nodes {
            cap = cap.saturating_add(
                n.title.len() + n.description.len() + n.value.len() + n.url.len() + 4,
            );
        }
    }
    let mut out = Zeroizing::new(String::with_capacity(cap.min(4 * 1024 * 1024)));
    let mut push_piece = |s: &str| {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
        }
    };
    push_piece(window_title);
    if let Some(nodes) = nodes {
        for node in nodes {
            push_piece(&node.title);
            push_piece(&node.description);
            push_piece(&node.value);
            push_piece(&node.url);
        }
    }
    if let Some(ax) = explicit_ax_text {
        push_piece(ax);
    }
    out
}

#[derive(Deserialize)]
struct CaptureJson<'a> {
    v: u8,
    app: String,
    #[serde(default)]
    bundle: String,
    #[serde(default)]
    window_title: Option<String>,
    #[serde(default)]
    private_mode: bool,
    #[serde(default)]
    nodes: Option<Vec<AxNode>>,
    #[serde(default)]
    ax_text: Option<String>,
    #[serde(default)]
    ocr: Option<OcrPayload>,
    #[serde(default)]
    ocr_text: Option<String>,
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(borrow)]
    image: Option<CaptureImageJson<'a>>,
}

impl Drop for CaptureJson<'_> {
    fn drop(&mut self) {
        if let Some(t) = &mut self.window_title {
            t.zeroize();
        }
        if let Some(ax) = &mut self.ax_text {
            ax.zeroize();
        }
        if let Some(ocr) = &mut self.ocr_text {
            ocr.zeroize();
        }
    }
}

#[derive(Deserialize)]
struct CaptureImageJson<'a> {
    mime_type: String,
    #[serde(borrow)]
    data_base64: Cow<'a, str>,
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
    #[serde(default, borrow)]
    tiled_dhash_base64: Option<Cow<'a, str>>,
}

impl Drop for CaptureImageJson<'_> {
    fn drop(&mut self) {
        if let Cow::Owned(s) = &mut self.data_base64 {
            s.zeroize();
        }
        if let Some(Cow::Owned(s)) = &mut self.tiled_dhash_base64 {
            s.zeroize();
        }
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

enum FastPngOutcome {
    Ready { width: u32, height: u32 },
    NeedsDownscale,
    Invalid,
}

const PNG_CRC32_TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1usize;
    while t < 8 {
        let mut j = 0usize;
        while j < 256 {
            let prev = tables[t - 1][j];
            tables[t][j] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            j += 1;
        }
        t += 1;
    }
    tables
};

/// Slice-by-8 IEEE CRC-32 (~4+ GB/s in safe Rust, keeping 3.2 MiB PNG verification < 1 ms).
fn png_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let (chunks, tail) = data.as_chunks::<8>();
    for chunk in chunks {
        let lo = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ crc;
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        crc = PNG_CRC32_TABLES[7][(lo & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[4][(lo >> 24) as usize]
            ^ PNG_CRC32_TABLES[3][(hi & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ PNG_CRC32_TABLES[0][(hi >> 24) as usize];
    }
    for &byte in tail {
        crc = PNG_CRC32_TABLES[0][((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Validates PNG signature, `IHDR` dimensions/format/CRC, strict stripped chunk allowlist
/// (rejecting `eXIf`, `tEXt`, `iTXt`, `zTXt`, `iCCP`, `acTL`, etc.), contiguous `IDAT` with
/// valid zlib header, and clean `IEND` + CRC without decompressing pixel data.
fn validate_stripped_png_container(bytes: &[u8]) -> FastPngOutcome {
    const IEND_CRC32: u32 = 0xAE42_6082;
    if bytes.len() < 33 || bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return FastPngOutcome::Invalid;
    }

    let mut offset = 8usize;
    let mut dims: Option<(u32, u32)> = None;
    let mut color_type = 0u8;
    let mut seen_srgb = false;
    let mut seen_plte = false;
    let mut seen_trns = false;
    let mut seen_idat = false;
    let mut idat_bytes = 0usize;
    let mut idat_prefix = [0u8; 2];
    let mut idat_prefix_len = 0usize;

    while let Some(header) = bytes.get(offset..offset + 8) {
        let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let Some(data_end) = offset.checked_add(8).and_then(|n| n.checked_add(length)) else {
            return FastPngOutcome::Invalid;
        };
        let Some(chunk_end) = data_end.checked_add(4) else {
            return FastPngOutcome::Invalid;
        };
        if chunk_end > bytes.len() {
            return FastPngOutcome::Invalid;
        }
        let kind = &header[4..8];
        let data = &bytes[offset + 8..data_end];
        let crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);

        match kind {
            b"IHDR" => {
                if offset != 8 || dims.is_some() || length != 13 {
                    return FastPngOutcome::Invalid;
                }
                if png_crc32(&bytes[offset + 4..data_end]) != crc {
                    return FastPngOutcome::Invalid;
                }
                let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                let bit_depth = data[8];
                let ct = data[9];
                let compression = data[10];
                let filter = data[11];
                let interlace = data[12];
                if width == 0
                    || height == 0
                    || u64::from(width) * u64::from(height) > MAX_ORIGINAL_PIXELS
                    || compression != 0
                    || filter != 0
                    || interlace > 1
                {
                    return FastPngOutcome::Invalid;
                }
                let valid_format = matches!(
                    (ct, bit_depth),
                    (0, 1 | 2 | 4 | 8 | 16)
                        | (2, 8 | 16)
                        | (3, 1 | 2 | 4 | 8)
                        | (4, 8 | 16)
                        | (6, 8 | 16)
                );
                if !valid_format {
                    return FastPngOutcome::Invalid;
                }
                dims = Some((width, height));
                color_type = ct;
            }
            b"sRGB" => {
                if dims.is_none()
                    || seen_srgb
                    || seen_plte
                    || seen_idat
                    || length != 1
                    || data[0] > 3
                    || png_crc32(&bytes[offset + 4..data_end]) != crc
                {
                    return FastPngOutcome::Invalid;
                }
                seen_srgb = true;
            }
            b"PLTE" => {
                if dims.is_none()
                    || seen_plte
                    || seen_trns
                    || seen_idat
                    || !matches!(color_type, 2 | 3 | 6)
                    || length == 0
                    || length > 768
                    || !length.is_multiple_of(3)
                    || png_crc32(&bytes[offset + 4..data_end]) != crc
                {
                    return FastPngOutcome::Invalid;
                }
                seen_plte = true;
            }
            b"tRNS" => {
                if dims.is_none() || seen_trns || seen_idat {
                    return FastPngOutcome::Invalid;
                }
                let valid_len = match color_type {
                    0 => length == 2,
                    2 => length == 6,
                    3 => seen_plte && length > 0 && length <= 256,
                    _ => false,
                };
                if !valid_len || png_crc32(&bytes[offset + 4..data_end]) != crc {
                    return FastPngOutcome::Invalid;
                }
                seen_trns = true;
            }
            b"IDAT" => {
                if dims.is_none()
                    || (color_type == 3 && !seen_plte)
                    || png_crc32(&bytes[offset + 4..data_end]) != crc
                {
                    return FastPngOutcome::Invalid;
                }
                seen_idat = true;
                idat_bytes = idat_bytes.saturating_add(length);
                if idat_prefix_len < 2 && !data.is_empty() {
                    let take = (2 - idat_prefix_len).min(data.len());
                    idat_prefix[idat_prefix_len..idat_prefix_len + take]
                        .copy_from_slice(&data[..take]);
                    idat_prefix_len += take;
                }
            }
            b"IEND" => {
                let Some((width, height)) = dims else {
                    return FastPngOutcome::Invalid;
                };
                if !seen_idat
                    || length != 0
                    || chunk_end != bytes.len()
                    || crc != IEND_CRC32
                    || idat_bytes < 6
                    || idat_prefix_len < 2
                {
                    return FastPngOutcome::Invalid;
                }
                let cmf = idat_prefix[0];
                let flg = idat_prefix[1];
                let zlib_ok = (cmf & 0x0F) == 8
                    && (cmf >> 4) <= 7
                    && ((u16::from(cmf) << 8) | u16::from(flg)).is_multiple_of(31);
                if !zlib_ok {
                    return FastPngOutcome::Invalid;
                }
                return if width <= MAX_STORED_LONG_EDGE && height <= MAX_STORED_LONG_EDGE {
                    FastPngOutcome::Ready { width, height }
                } else {
                    FastPngOutcome::NeedsDownscale
                };
            }
            _ => return FastPngOutcome::Invalid,
        }
        offset = chunk_end;
    }

    FastPngOutcome::Invalid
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

    fn make_png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = Vec::with_capacity(12 + data.len());
        chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(data);
        let crc = png_crc32(&chunk[4..]);
        chunk.extend_from_slice(&crc.to_be_bytes());
        chunk
    }

    fn inject_png_chunk_before_iend(png: &[u8], kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let iend_len = 12usize;
        assert!(png.len() > iend_len && &png[png.len() - 8..png.len() - 4] == b"IEND");
        let mut out = Vec::with_capacity(png.len() + 12 + data.len());
        out.extend_from_slice(&png[..png.len() - iend_len]);
        out.extend_from_slice(&make_png_chunk(kind, data));
        out.extend_from_slice(&png[png.len() - iend_len..]);
        out
    }

    #[test]
    fn fast_png_path_skips_zlib_decode_and_rejects_forbidden_chunks() {
        assert_eq!(png_crc32(b"IEND"), 0xAE42_6082);

        // Build a structurally valid stripped PNG container whose IDAT starts with a valid
        // zlib header (0x78, 0x9C) followed by undecodable deflate bytes:
        // - With tiled_dhash: None -> decode_png_rgba runs and rejects it.
        // - With tiled_dhash: Some(...) -> fast container path skips decode_png_rgba and succeeds.
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&640u32.to_be_bytes());
        ihdr[4..8].copy_from_slice(&400u32.to_be_bytes());
        ihdr[8] = 8; // 8-bit
        ihdr[9] = 6; // RGBA
        let mut synth_png = Vec::new();
        synth_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        synth_png.extend_from_slice(&make_png_chunk(b"IHDR", &ihdr));
        synth_png.extend_from_slice(&make_png_chunk(
            b"IDAT",
            &[0x78, 0x9C, 0xFF, 0xFF, 0x00, 0x00],
        ));
        synth_png.extend_from_slice(&make_png_chunk(b"IEND", &[]));

        let mk_input = |png_bytes: Vec<u8>, dhash: Option<TiledDhash>| AppshotInput {
            app: "SyntheticCanvas".into(),
            bundle_id: "dev.synthetic.canvas".into(),
            window_title: "Canvas".into(),
            private_mode: false,
            ax_text: Zeroizing::new("Canvas title".into()),
            ocr_text: None,
            reference: None,
            pinned: false,
            image: ImageInput::Encoded {
                mime_type: "image/png".into(),
                bytes: Zeroizing::new(png_bytes),
                original_width: 1280,
                original_height: 800,
                pixels_per_unit: 2.0,
                secure_rects: vec![],
                opaque_masks: vec![],
                tiled_dhash: dhash,
            },
        };

        // Slow path (no tiled_dhash) invokes decode_png_rgba and rejects the corrupt deflate payload.
        assert_eq!(
            prepare_appshot(mk_input(synth_png.clone(), None))
                .err()
                .unwrap()
                .code,
            "invalid_image"
        );
        // Fast path (pre-supplied tiled_dhash, no masks/redaction/pixel-OCR) skips decode_png_rgba.
        let dhash = TiledDhash([0x1234_5678_9ABC_DEF0; 16]);
        let fast = prepare_appshot(mk_input(synth_png, Some(dhash))).unwrap();
        assert_eq!((fast.stored_width, fast.stored_height), (640, 400));
        assert_eq!(fast.tiled_dhash, Some(dhash));

        // Real clean stripped PNG passes fast path, while injected metadata/animation chunks reject.
        let rgba = vec![100u8; 64 * 48 * 4];
        let clean_png = encode_stripped_png(&rgba, 64, 48).unwrap();
        assert!(prepare_appshot(mk_input(clean_png.clone(), Some(dhash))).is_ok());

        for forbidden in [b"eXIf", b"tEXt", b"iTXt", b"zTXt", b"iCCP", b"acTL"] {
            let dirty = inject_png_chunk_before_iend(&clean_png, forbidden, b"meta-payload");
            assert_eq!(
                prepare_appshot(mk_input(dirty, Some(dhash)))
                    .err()
                    .unwrap()
                    .code,
                "invalid_image",
                "chunk {:?} must be rejected on fast path",
                std::str::from_utf8(forbidden)
            );
        }

        // Trailing bytes after IEND are rejected on fast path.
        let mut trailing = clean_png.clone();
        trailing.extend_from_slice(b"junk");
        assert_eq!(
            prepare_appshot(mk_input(trailing, Some(dhash)))
                .err()
                .unwrap()
                .code,
            "invalid_image"
        );

        // Corrupt IHDR CRC is rejected on fast path.
        let mut bad_crc = clean_png;
        bad_crc[32] ^= 0xFF;
        assert_eq!(
            prepare_appshot(mk_input(bad_crc, Some(dhash)))
                .err()
                .unwrap()
                .code,
            "invalid_image"
        );
    }

    #[test]
    fn fast_png_3_2_mib_prepare_latency_avoids_decode() {
        use std::time::Instant;

        // Build a synthetic ~3.2 MiB stripped 1568x980 PNG (mixed high-entropy + smooth bands).
        let (w, h) = (1568u32, 980u32);
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for y in 0..h {
            let noisy = y < 485;
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                if noisy {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    rgba[off] = (seed >> 56) as u8;
                    rgba[off + 1] = (seed >> 48) as u8;
                    rgba[off + 2] = (seed >> 40) as u8;
                    rgba[off + 3] = 255;
                } else {
                    rgba[off] = (x % 256) as u8;
                    rgba[off + 1] = (y % 256) as u8;
                    rgba[off + 2] = 200;
                    rgba[off + 3] = 255;
                }
            }
        }
        let png_bytes = crate::appshot::webp::encode_stripped_png_rgba(
            &rgba,
            w,
            h,
            u64::from(MAX_STORED_LONG_EDGE) * u64::from(MAX_STORED_LONG_EDGE),
            true,
        )
        .unwrap();
        let dhash = TiledDhash::from_rgba(&rgba, w, h).unwrap();
        assert!(
            png_bytes.len() > 2_500_000 && png_bytes.len() <= MAX_PNG_BYTES,
            "expected ~3.2 MiB synthetic PNG, got {} bytes",
            png_bytes.len()
        );

        let mk_input = |with_dhash: bool| AppshotInput {
            app: "SyntheticApp".into(),
            bundle_id: "dev.synthetic.app".into(),
            window_title: "Perf Window".into(),
            private_mode: false,
            ax_text: Zeroizing::new("Perf Window\nBody content".into()),
            ocr_text: Some(Zeroizing::new("Canvas label".into())),
            reference: None,
            pinned: false,
            image: ImageInput::Encoded {
                mime_type: "image/png".into(),
                bytes: Zeroizing::new(png_bytes.clone()),
                original_width: w * 2,
                original_height: h * 2,
                pixels_per_unit: 2.0,
                secure_rects: vec![],
                opaque_masks: vec![],
                tiled_dhash: with_dhash.then_some(dhash),
            },
        };

        let t_slow = Instant::now();
        let slow = prepare_appshot(mk_input(false)).unwrap();
        let slow_ms = t_slow.elapsed().as_secs_f64() * 1000.0;
        assert_eq!((slow.stored_width, slow.stored_height), (w, h));

        let t_fast = Instant::now();
        let fast = prepare_appshot(mk_input(true)).unwrap();
        let fast_ms = t_fast.elapsed().as_secs_f64() * 1000.0;
        assert_eq!((fast.stored_width, fast.stored_height), (w, h));
        assert_eq!(fast.tiled_dhash, Some(dhash));

        // Also benchmark single-pass JSON parse + base64 decode + fast prepare end-to-end.
        let json_payload = serde_json::json!({
            "v": 1,
            "app": "SyntheticApp",
            "bundle": "dev.synthetic.app",
            "window_title": "Perf Window",
            "nodes": [
                {"depth": 0, "role": "AXWindow", "title": "Perf Window"},
                {"depth": 1, "role": "AXStaticText", "value": "Body content"}
            ],
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": [
                    {"t": "Body content", "c": 1.0},
                    {"t": "Keep Apple Pay above the card form", "c": 1.0}
                ]
            },
            "image": {
                "mime_type": "image/png",
                "data_base64": encode_base64(&png_bytes),
                "width": w,
                "height": h,
                "original_width": w * 2,
                "original_height": h * 2,
                "pixels_per_unit": 2.0,
                "tiled_dhash_base64": encode_base64(&dhash.to_bytes())
            }
        })
        .to_string();
        let t_e2e = Instant::now();
        let ParsedCapture::Appshot(parsed_e2e) =
            parse_capture_payload(json_payload.as_bytes()).unwrap()
        else {
            panic!("expected Appshot");
        };
        let prep_e2e = prepare_appshot(*parsed_e2e).unwrap();
        let e2e_ms = t_e2e.elapsed().as_secs_f64() * 1000.0;
        assert_eq!((prep_e2e.stored_width, prep_e2e.stored_height), (w, h));

        eprintln!(
            "[appshot png perf] size={} bytes ({:.2} MiB) slow_prepare={slow_ms:.2} ms fast_prepare={fast_ms:.3} ms single_parse_e2e={e2e_ms:.2} ms",
            png_bytes.len(),
            png_bytes.len() as f64 / (1024.0 * 1024.0),
        );
        #[cfg(not(debug_assertions))]
        assert!(
            fast_ms <= 4.0,
            "fast prepare_appshot on {:.2} MiB PNG took {fast_ms:.2} ms (budget <= 4.0 ms)",
            png_bytes.len() as f64 / (1024.0 * 1024.0),
        );
    }
}
