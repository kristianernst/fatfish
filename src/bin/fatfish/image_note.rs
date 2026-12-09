//! CLI handler for `fatfish ingest --feeder note --image <FILE|->`.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use fatfish::appshot;
use fatfish::appshot::import::{
    ImportedOcr, MAX_RAW_PNG_BYTES, PreparedImageNote, finalize_image_note, normalize_user_png,
};
use fatfish::appshot::provider::{OcrProviderError, run_ocr_on_png};
use fatfish::engine::{Engine, Error, Reject, Status};
use fatfish::ids::Feeder;
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::{Cli, Fail, terminal_stdin};

/// Upper bound on stdin JSON payload for `ingest --feeder note --image -` (`24 MiB`:
/// accommodates up to `16 MiB` base64-encoded PNG plus note text and OCR lines).
const MAX_STDIN_IMAGE_JSON_BYTES: u64 = 24 * 1024 * 1024;

#[derive(Deserialize)]
struct StdinImageNoteJson {
    v: u8,
    #[serde(default)]
    text: Option<String>,
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    #[serde(default)]
    locator: Option<String>,
    #[serde(default)]
    image: Option<StdinImageJson>,
    #[serde(default)]
    ocr: Option<ImportedOcr>,
}

impl Drop for StdinImageNoteJson {
    fn drop(&mut self) {
        if let Some(text) = &mut self.text {
            text.zeroize();
        }
        if let Some(reference) = &mut self.reference {
            reference.zeroize();
        }
        if let Some(locator) = &mut self.locator {
            locator.zeroize();
        }
    }
}

#[derive(Deserialize)]
struct StdinImageJson {
    mime_type: String,
    data_base64: String,
    #[serde(default)]
    original_width: Option<u32>,
    #[serde(default)]
    original_height: Option<u32>,
    #[serde(default)]
    tiled_dhash_base64: Option<String>,
}

impl Drop for StdinImageJson {
    fn drop(&mut self) {
        self.data_base64.zeroize();
        if let Some(dhash) = &mut self.tiled_dhash_base64 {
            dhash.zeroize();
        }
    }
}

pub(crate) fn ingest_image(cli: &Cli, engine: &mut Engine) -> Result<u8, Fail> {
    let image_args = cli.args.all("--image");
    let [image_arg] = image_args.as_slice() else {
        return Err(Fail::Usage(
            "ingest takes one --image. See fatfish ingest --help".into(),
        ));
    };
    if cli.args.all("--feeder").as_slice() != ["note"] {
        return Err(Fail::Usage(
            "ingest --image requires --feeder note. See fatfish ingest --help".into(),
        ));
    }

    // Refuse BEFORE touching the image file, reading stdin, or spawning an OCR provider
    // when `notes` consent is off or paused.
    if let Some(hold) = engine.source_hold(Feeder::Note)? {
        return cli.report(&[Status::Refused {
            feeder: Feeder::Note,
            hold,
        }]);
    }

    if *image_arg == "-" {
        ingest_stdin_json(cli, engine)
    } else {
        ingest_file(cli, engine, Path::new(image_arg))
    }
}

fn ingest_file(cli: &Cli, engine: &mut Engine, path: &Path) -> Result<u8, Fail> {
    let raw_bytes = match read_png_file_nofollow(path) {
        Ok(bytes) => bytes,
        Err(reject) => return cli.report(&[Status::Rejected(reject)]),
    };
    let normalized = match normalize_user_png(raw_bytes) {
        Ok(norm) => norm,
        Err(reject) => return cli.report(&[Status::Rejected(reject)]),
    };
    let ocr = match run_ocr_on_png(normalized.ocr_png_bytes()) {
        Ok(ocr) => ocr,
        Err(OcrProviderError::Unavailable) => {
            return Err(Fail::Engine(ocr_unavailable_error()));
        }
        Err(OcrProviderError::Timeout) => {
            return cli.report(&[Status::Rejected(Reject::from("ocr_timeout"))]);
        }
        Err(OcrProviderError::Failed | OcrProviderError::InvalidOutput) => {
            return cli.report(&[Status::Rejected(Reject::from("ocr_required"))]);
        }
    };
    let user_text = Zeroizing::new(cli.args.one("--text").unwrap_or("").to_owned());
    let reference = cli.args.one("--ref").map(str::to_owned);
    let locator = cli.args.one("--locator").map(str::to_owned);
    let prepared = match finalize_image_note(normalized, user_text, reference, locator, ocr) {
        Ok(note) => note,
        Err(reject) => return cli.report(&[Status::Rejected(reject)]),
    };
    let status = engine.store_image_note(&prepared)?;
    cli.report(&[status])
}

fn ingest_stdin_json(cli: &Cli, engine: &mut Engine) -> Result<u8, Fail> {
    terminal_stdin("ingest", "an image note as JSON")?;
    let mut input = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(MAX_STDIN_IMAGE_JSON_BYTES + 1)
        .read_to_end(&mut input)
        .map_err(|_| Error::of("internal"))?;
    if input.len() as u64 > MAX_STDIN_IMAGE_JSON_BYTES {
        return cli.report(&[Status::Rejected(Reject::from("batch_too_large"))]);
    }
    let prepared = match parse_stdin_image_note(&input, cli) {
        Ok(note) => note,
        Err(reject) => return cli.report(&[Status::Rejected(reject)]),
    };
    let status = engine.store_image_note(&prepared)?;
    cli.report(&[status])
}

fn parse_stdin_image_note(raw: &[u8], cli: &Cli) -> Result<PreparedImageNote, Reject> {
    let mut parsed: StdinImageNoteJson =
        serde_json::from_slice(raw).map_err(|_| Reject::from("invalid_json"))?;
    if parsed.v != 1 {
        return Err(Reject::from("unsupported_version"));
    }
    let ocr = parsed
        .ocr
        .take()
        .ok_or_else(|| Reject::from("ocr_required"))?;
    if ocr.v != 1 {
        return Err(Reject::from("ocr_required"));
    }
    if ocr.status != "ok" && ocr.status != "timeout" {
        return Err(Reject::from("ocr_required"));
    }
    let img = parsed
        .image
        .take()
        .ok_or_else(|| Reject::from("invalid_image"))?;
    if img.mime_type != "image/png" {
        return Err(Reject::from("invalid_image"));
    }
    if let Some(dhash_b64) = img.tiled_dhash_base64.as_deref() {
        let dhash_raw = appshot::decode_base64(dhash_b64).ok_or("invalid_image")?;
        if dhash_raw.len() != 128 {
            return Err(Reject::from("invalid_image"));
        }
    }
    let png_bytes =
        Zeroizing::new(appshot::decode_base64(&img.data_base64).ok_or("invalid_image")?);
    let normalized = normalize_user_png(png_bytes)?
        .with_original_dims(img.original_width, img.original_height)?;

    let user_text = Zeroizing::new(
        parsed
            .text
            .take()
            .filter(|s| !s.is_empty())
            .or_else(|| cli.args.one("--text").map(str::to_owned))
            .unwrap_or_default(),
    );
    let reference = parsed
        .reference
        .take()
        .or_else(|| cli.args.one("--ref").map(str::to_owned));
    let locator = parsed
        .locator
        .take()
        .or_else(|| cli.args.one("--locator").map(str::to_owned));

    finalize_image_note(normalized, user_text, reference, locator, ocr)
}

fn read_png_file_nofollow(path: &Path) -> Result<Zeroizing<Vec<u8>>, Reject> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| Reject::from("invalid_image"))?;
    let meta = file.metadata().map_err(|_| Reject::from("invalid_image"))?;
    if !meta.is_file() || meta.len() > MAX_RAW_PNG_BYTES as u64 {
        return Err(Reject::from("invalid_image"));
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(meta.len() as usize));
    file.take(MAX_RAW_PNG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Reject::from("invalid_image"))?;
    if bytes.is_empty() || bytes.len() > MAX_RAW_PNG_BYTES {
        return Err(Reject::from("invalid_image"));
    }
    Ok(bytes)
}

fn ocr_unavailable_error() -> Error {
    Error {
        code: "ocr_unavailable",
        newer_format: None,
        feeder: None,
        detail: None,
    }
}
