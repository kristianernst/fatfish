//! End-to-end integration tests for `fatfish ingest --feeder note --image` (Wave 7D).

use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fatfish::appshot::{TiledDhash, encode_base64, encode_stripped_png};
use fatfish::clock::ManualClock;
use fatfish::engine::{Engine, Paths, Reader, Reads};
use serde_json::json;

use crate::common::{Run, TempHome as BaseTempHome, run_command};

struct Harness {
    temp: BaseTempHome,
}

impl Harness {
    fn new(tag: &str) -> Self {
        Self {
            temp: BaseTempHome::new(&format!("img-ingest-{tag}")),
        }
    }

    fn root(&self) -> &Path {
        self.temp.root()
    }

    fn home_dir(&self) -> PathBuf {
        self.temp.home()
    }

    fn run_with_provider(&self, args: &[&str], stdin: &str, provider: Option<&Path>) -> Run {
        let mut cmd = self.temp.command();
        cmd.arg("--home")
            .arg(self.home_dir())
            .args(args)
            .env_clear()
            .env("HOME", self.root())
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "UTC");
        if let Some(p) = provider {
            cmd.env("FATFISH_OCR_PROVIDER", p);
        }
        run_command(cmd, stdin, false)
    }

    fn run(&self, args: &[&str], stdin: &str) -> Run {
        self.run_with_provider(args, stdin, None)
    }

    fn init_with_notes(&self) {
        assert_eq!(self.run(&["init"], "").code, 0);
        assert_eq!(self.run(&["source", "enable", "notes"], "").code, 0);
    }

    /// Creates a `0700` private directory containing a `0700` fake OCR provider script.
    fn make_provider(&self, name: &str, script_body: &str) -> (PathBuf, PathBuf) {
        let dir = self.root().join(format!("provider-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let script = dir.join("fake-ocr.sh");
        fs::write(&script, script_body).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        (dir, script)
    }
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

fn make_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = Vec::with_capacity(12 + data.len());
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    let crc = crc32(&chunk[4..]);
    chunk.extend_from_slice(&crc.to_be_bytes());
    chunk
}

fn dirty_png_with_metadata(w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[((x * 7) % 256) as u8, ((y * 11) % 256) as u8, 160, 255]);
        }
    }
    let clean = encode_stripped_png(&rgba, w, h).unwrap();
    let iend_offset = clean.len() - 12;
    let mut dirty = clean[..iend_offset].to_vec();
    dirty.extend_from_slice(&make_chunk(
        b"eXIf",
        b"MM\x00*\x00\x00\x00\x08gps-exif-marker",
    ));
    dirty.extend_from_slice(&make_chunk(b"tEXt", b"Software\0synthetic-camera-marker"));
    dirty.extend_from_slice(&make_chunk(
        b"iTXt",
        b"Author\0\0\0\0\0synthetic-author-marker",
    ));
    dirty.extend_from_slice(&make_chunk(
        b"iCCP",
        b"icc\0\x00\x78\x9c\x03\x00\x00\x00\x00\x01",
    ));
    dirty.extend_from_slice(&clean[iend_offset..]);
    (rgba, dirty)
}

fn has_png_chunk(bytes: &[u8], tag: &[u8; 4]) -> bool {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    let mut offset = 8;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = &header[4..8];
        if kind == tag {
            return true;
        }
        let Some(next) = offset.checked_add(len).and_then(|n| n.checked_add(12)) else {
            break;
        };
        if next > bytes.len() {
            break;
        }
        offset = next;
    }
    false
}

fn now_ns() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    )
    .unwrap()
}

/// 1. PNG carrying eXIf/tEXt/iTXt/iCCP chunks -> ingested via `--feeder note --image FILE`:
///    - OCR provider receives already-stripped PNG with scrubbed env
///    - stored bytes contain ZERO eXIf/tEXt/iTXt/iCCP chunks
///    - `show --image` round-trips
///    - `pinned = 1` (survives zero-cap ring eviction) and 30-day image retention!
#[test]
fn file_ingest_strips_metadata_round_trips_pins_and_retains_30_days() {
    let h = Harness::new("file-roundtrip");
    h.init_with_notes();

    let (_, dirty_png) = dirty_png_with_metadata(64, 48);
    assert!(has_png_chunk(&dirty_png, b"eXIf"));
    assert!(has_png_chunk(&dirty_png, b"tEXt"));
    assert!(has_png_chunk(&dirty_png, b"iCCP"));

    let img_file = h.root().join("whiteboard.png");
    fs::write(&img_file, &dirty_png).unwrap();

    let ocr_seen_path = h.root().join("ocr-seen.png");
    let (_, provider) = h.make_provider(
        "good",
        &format!(
            concat!(
                "#!/bin/sh\n",
                "set -eu\n",
                "[ \"$1\" = \"--ocr-stdin\" ]\n",
                "[ \"$(pwd)\" = \"/\" ]\n",
                "[ -z \"${{FATFISH_HOME:-}}\" ]\n",
                "[ -z \"${{HOME:-}}\" ]\n",
                "cat > \"{}\"\n",
                "printf '{{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[{{\"t\":\"Queue backpressure diagram\",\"c\":0.96}},{{\"t\":\"X\",\"c\":0.99}}]}}\\n'\n",
            ),
            ocr_seen_path.display()
        ),
    );

    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Whiteboard note from architecture review",
            "--ref",
            "arch-whiteboard-1",
            "--locator",
            "fatfish",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.out, res.err);
    let ingested = res.first_json();
    assert_eq!(ingested["status"], "ok");
    let id = ingested["id"].as_str().unwrap().to_owned();

    // Verify OCR provider received already-stripped PNG bytes.
    let ocr_seen = fs::read(&ocr_seen_path).unwrap();
    assert!(ocr_seen.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(!has_png_chunk(&ocr_seen, b"eXIf"));
    assert!(!has_png_chunk(&ocr_seen, b"tEXt"));
    assert!(!has_png_chunk(&ocr_seen, b"iCCP"));

    // Verify `show --image` round-trips with zero metadata chunks and owner-only permissions.
    let shown = h.run(&["show", "--id", &id, "--image"], "");
    assert_eq!(shown.code, 0, "stderr={}", shown.err);
    let shown_json = shown.first_json();
    assert_eq!(shown_json["feeder"], "note");
    assert_eq!(shown_json["mime_type"], "image/png");
    assert_eq!(shown_json["width"], 64);
    assert_eq!(shown_json["height"], 48);
    let text = shown_json["text"].as_str().unwrap();
    assert!(text.contains("Whiteboard note from architecture review"));
    assert!(text.contains("## Visible screen text\nQueue backpressure diagram"));
    assert!(!text.contains("\nX"));

    let view_path = PathBuf::from(shown_json["image_path"].as_str().unwrap());
    assert_eq!(
        fs::symlink_metadata(&view_path).unwrap().mode() & 0o777,
        0o600
    );
    let stored_bytes = fs::read(&view_path).unwrap();
    assert!(stored_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(!has_png_chunk(&stored_bytes, b"eXIf"));
    assert!(!has_png_chunk(&stored_bytes, b"tEXt"));
    assert!(!has_png_chunk(&stored_bytes, b"iTXt"));
    assert!(!has_png_chunk(&stored_bytes, b"zTXt"));
    assert!(!has_png_chunk(&stored_bytes, b"iCCP"));

    // Verify searchable via both user text and OCR text, and visible in `recent`.
    let search = h.run(&["search", "backpressure", "whiteboard"], "");
    assert_eq!(search.code, 0, "stderr={}", search.err);
    assert_eq!(search.first_json()["id"], id);
    assert_eq!(search.first_json()["image"], true);

    let recent = h.run(&["recent", "--feeder", "note"], "");
    assert_eq!(recent.code, 0, "stderr={}", recent.err);
    assert_eq!(recent.first_json()["id"], id);
    assert_eq!(recent.first_json()["image"], true);

    // Also verify `--image FILE` works WITHOUT `--text` when OCR supplies the visible text.
    let no_text = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--ref",
            "arch-whiteboard-ocr-only",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(
        no_text.code, 0,
        "stdout={} stderr={}",
        no_text.out, no_text.err
    );
    let ocr_only_id = no_text.first_json()["id"].as_str().unwrap().to_owned();
    let ocr_only_show = h.run(&["show", "--id", &ocr_only_id], "");
    assert_eq!(ocr_only_show.code, 0);
    assert_eq!(
        ocr_only_show.first_json()["text"],
        "## Visible screen text\nQueue backpressure diagram"
    );

    // Verify `pinned = 1` (survives zero-cap ring eviction) and 30-day image retention.
    let paths = Paths::under(&h.home_dir()).unwrap();
    let day_ns = 86_400_000_000_000u64;
    let base_ns = now_ns();
    {
        let clock = Rc::new(ManualClock::new(base_ns + 60_000_000_000));
        let mut engine = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        assert!(
            engine.evict_image_ring(0).unwrap().is_empty(),
            "pinned user image note must survive ring eviction"
        );
    }
    {
        // At +10 days (past 7-day window screenshot expiry), note image is STILL retained.
        let clock_10d = Rc::new(ManualClock::new(base_ns + 10 * day_ns));
        let reader = Reader::open(&paths, clock_10d, Duration::ZERO).unwrap();
        let img = reader.show_image(&id).unwrap();
        assert_eq!(img.bytes.as_slice(), stored_bytes.as_slice());
    }
    {
        // At +31 days, note and its image expire cleanly.
        let clock_31d = Rc::new(ManualClock::new(base_ns + 31 * day_ns));
        let reader = Reader::open(&paths, clock_31d, Duration::ZERO).unwrap();
        assert_eq!(reader.show_image(&id).err().unwrap().code, "not_found");
    }
}

/// 2. Secret in OCR (single line AND wrapped across two OCR lines) drops BOTH text and pixels
///    (`secret_detected`), storing 0 observations!
#[test]
fn secret_in_ocr_including_wrapped_lines_drops_text_and_pixels() {
    let h = Harness::new("ocr-secret");
    h.init_with_notes();

    let (_, png) = dirty_png_with_metadata(32, 24);
    let img_file = h.root().join("secret-screen.png");
    fs::write(&img_file, &png).unwrap();

    // Case A: Single-line token in OCR.
    let (_, single_provider) = h.make_provider(
        "single-secret",
        concat!(
            "#!/bin/sh\n",
            "cat >/dev/null\n",
            "printf '{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[{\"t\":\"Token: ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789\",\"c\":0.94}]}\\n'\n",
        ),
    );
    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Benign note caption",
        ],
        "",
        Some(&single_provider),
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["status"], "rejected");
    assert_eq!(res.first_json()["code"], "secret_detected");

    // Case B: Secret wrapped across two separate OCR lines!
    let (_, wrapped_provider) = h.make_provider(
        "wrapped-secret",
        concat!(
            "#!/bin/sh\n",
            "cat >/dev/null\n",
            "printf '{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[{\"t\":\"sk-proj-AbCdEfGhIj\",\"c\":0.91},{\"t\":\"KlMnOpQrStUvWx_yz0123456789\",\"c\":0.25}]}\\n'\n",
        ),
    );
    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Benign note caption",
        ],
        "",
        Some(&wrapped_provider),
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["status"], "rejected");
    assert_eq!(res.first_json()["code"], "secret_detected");

    // Zero observations stored.
    let recent = h.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert!(
        recent.out.trim().is_empty(),
        "expected 0 items, got: {}",
        recent.out
    );
}

/// 3. Missing, non-existent, group-writable, or symlinked OCR provider rejects with exit 2
///    (`ocr_unavailable`) and stores NOTHING. Provider timeout rejects with `ocr_required`.
#[test]
fn unavailable_or_unsafe_ocr_provider_rejects_and_stores_nothing() {
    let h = Harness::new("provider-guard");
    h.init_with_notes();

    let (_, png) = dirty_png_with_metadata(24, 24);
    let img_file = h.root().join("diagram.png");
    fs::write(&img_file, &png).unwrap();

    // Missing / empty override.
    let empty = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Diagram",
        ],
        "",
        Some(Path::new("")),
    );
    assert_eq!(empty.code, 2, "stdout={} stderr={}", empty.out, empty.err);
    assert_eq!(empty.first_json()["code"], "ocr_unavailable");

    // Non-existent override.
    let missing = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Diagram",
        ],
        "",
        Some(&h.root().join("does-not-exist")),
    );
    assert_eq!(missing.code, 2);
    assert_eq!(missing.first_json()["code"], "ocr_unavailable");

    // Group-writable provider script must NEVER be executed.
    let sentinel = h.root().join("unsafe-provider-ran");
    let (_, bad_mode_provider) = h.make_provider(
        "group-writable",
        &format!(
            "#!/bin/sh\ntouch \"{}\"\nprintf '{{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[]}}\\n'\n",
            sentinel.display()
        ),
    );
    fs::set_permissions(&bad_mode_provider, fs::Permissions::from_mode(0o720)).unwrap();
    let gw = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Diagram",
        ],
        "",
        Some(&bad_mode_provider),
    );
    assert_eq!(gw.code, 2, "stdout={} stderr={}", gw.out, gw.err);
    assert_eq!(gw.first_json()["code"], "ocr_unavailable");
    assert!(!sentinel.exists(), "group-writable provider must not run");

    // Symlinked provider must NEVER be executed.
    fs::set_permissions(&bad_mode_provider, fs::Permissions::from_mode(0o700)).unwrap();
    let link = h.root().join("provider-symlink.sh");
    symlink(&bad_mode_provider, &link).unwrap();
    let sym = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Diagram",
        ],
        "",
        Some(&link),
    );
    assert_eq!(sym.code, 2, "stdout={} stderr={}", sym.out, sym.err);
    assert_eq!(sym.first_json()["code"], "ocr_unavailable");
    assert!(!sentinel.exists(), "symlinked provider must not run");

    // Provider reporting status="timeout" rejects with ocr_required and stores nothing.
    let (_, timeout_provider) = h.make_provider(
        "timeout-status",
        "#!/bin/sh\ncat >/dev/null\nprintf '{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"timeout\",\"lines\":[]}\\n'\n",
    );
    let timed = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            img_file.to_str().unwrap(),
            "--text",
            "Diagram",
        ],
        "",
        Some(&timeout_provider),
    );
    assert_eq!(timed.code, 1, "stdout={} stderr={}", timed.out, timed.err);
    assert_eq!(timed.first_json()["code"], "ocr_required");

    let recent = h.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert!(recent.out.trim().is_empty());
}

/// 4. `notes` source off or paused -> refused BEFORE touching the image file or spawning OCR!
#[test]
fn notes_off_or_paused_refuses_before_touching_file_or_ocr_provider() {
    let h = Harness::new("consent-gate");
    assert_eq!(h.run(&["init"], "").code, 0);

    let sentinel = h.root().join("ocr-should-not-run");
    let (_, provider) = h.make_provider(
        "sentinel",
        &format!(
            "#!/bin/sh\ntouch \"{}\"\nprintf '{{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[]}}\\n'\n",
            sentinel.display()
        ),
    );

    // Pass a nonexistent image path AND valid sentinel provider while `notes` is OFF:
    // consent must refuse BEFORE trying to open the file or run OCR.
    let missing_file = h.root().join("never-opened.png");
    let off = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            missing_file.to_str().unwrap(),
            "--text",
            "Should be refused",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(off.code, 1, "stdout={} stderr={}", off.out, off.err);
    assert_eq!(off.first_json()["status"], "rejected");
    assert_eq!(off.first_json()["code"], "source_disabled");
    assert!(!sentinel.exists());

    // Enable then pause `notes`: must refuse with `source_paused` before touching file or OCR.
    assert_eq!(h.run(&["source", "enable", "notes"], "").code, 0);
    assert_eq!(h.run(&["source", "pause", "notes"], "").code, 0);

    let paused = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            missing_file.to_str().unwrap(),
            "--text",
            "Should be paused",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(
        paused.code, 1,
        "stdout={} stderr={}",
        paused.out, paused.err
    );
    assert_eq!(paused.first_json()["status"], "rejected");
    assert_eq!(paused.first_json()["code"], "source_paused");
    assert!(!sentinel.exists());

    // Also refused in `--image -` stdin JSON mode while paused.
    let paused_stdin = h.run(&["ingest", "--feeder", "note", "--image", "-"], "{}");
    assert_eq!(paused_stdin.code, 1);
    assert_eq!(paused_stdin.first_json()["code"], "source_paused");
}

/// 5. `--image -` stdin JSON mode stores image note with zero temp files, enforces OCR +
///    secret gate, rejects missing/timeout OCR (`ocr_required`), and rejects non-`note` feeder.
#[test]
fn stdin_json_mode_stores_strips_enforces_ocr_secret_and_feeder() {
    let h = Harness::new("stdin-json");
    h.init_with_notes();

    let (rgba, dirty_png) = dirty_png_with_metadata(40, 30);
    let dhash = TiledDhash::from_rgba(&rgba, 40, 30).unwrap();
    let png_b64 = encode_base64(&dirty_png);
    let dhash_b64 = encode_base64(&dhash.to_bytes());

    let before_entries: Vec<_> = fs::read_dir(h.root())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();

    let payload = json!({
        "v": 1,
        "text": "Pasted architecture screenshot from app",
        "ref": "app-drop-1",
        "locator": "fatfish",
        "image": {
            "mime_type": "image/png",
            "data_base64": png_b64,
            "original_width": 80,
            "original_height": 60,
            "tiled_dhash_base64": dhash_b64,
        },
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [
                {"t": "Cache invalidation timeline", "c": 0.95},
                {"t": "Pasted architecture screenshot from app", "c": 0.99},
                {"t": "Q W", "c": 0.99}
            ]
        }
    })
    .to_string();

    // Notice: NO FATFISH_OCR_PROVIDER set! `--image -` uses verified app OCR directly with zero temp files.
    let ok = h.run_with_provider(
        &["ingest", "--feeder", "note", "--image", "-"],
        &payload,
        Some(Path::new("")),
    );
    assert_eq!(ok.code, 0, "stdout={} stderr={}", ok.out, ok.err);
    assert_eq!(ok.first_json()["status"], "ok");
    let id = ok.first_json()["id"].as_str().unwrap().to_owned();

    // No plaintext temp files created in temp root or cache/views during ingest.
    let after_entries: Vec<_> = fs::read_dir(h.root())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(before_entries, after_entries);
    assert!(!h.home_dir().join("cache/views").exists());

    // Stored PNG is stripped and text deduplicated `user_text` while keeping new OCR line.
    let shown = h.run(&["show", "--id", &id, "--image"], "");
    assert_eq!(shown.code, 0, "stderr={}", shown.err);
    let shown_json = shown.first_json();
    assert_eq!(
        shown_json["text"],
        "Pasted architecture screenshot from app\n\n## Visible screen text\nCache invalidation timeline"
    );
    let view_bytes = fs::read(shown_json["image_path"].as_str().unwrap()).unwrap();
    assert!(!has_png_chunk(&view_bytes, b"eXIf"));
    assert!(!has_png_chunk(&view_bytes, b"tEXt"));
    assert!(!has_png_chunk(&view_bytes, b"iCCP"));

    // Missing `ocr` field -> rejected with `ocr_required`.
    let missing_ocr = json!({
        "v": 1,
        "text": "Missing OCR payload",
        "image": {
            "mime_type": "image/png",
            "data_base64": png_b64,
        }
    })
    .to_string();
    let res = h.run(
        &["ingest", "--feeder", "note", "--image", "-"],
        &missing_ocr,
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "ocr_required");

    // Timeout `ocr` status -> rejected with `ocr_required`.
    let timeout_ocr = json!({
        "v": 1,
        "text": "Timeout OCR payload",
        "image": {
            "mime_type": "image/png",
            "data_base64": png_b64,
        },
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "timeout",
            "lines": []
        }
    })
    .to_string();
    let res = h.run(
        &["ingest", "--feeder", "note", "--image", "-"],
        &timeout_ocr,
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "ocr_required");

    // Secret in stdin JSON OCR -> never skipped, rejected with `secret_detected`.
    let secret_ocr = json!({
        "v": 1,
        "text": "Clean caption",
        "image": {
            "mime_type": "image/png",
            "data_base64": png_b64,
        },
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [
                {"t": "glpat-AbCdEf", "c": 0.9},
                {"t": "GhIjKlMnOpQrSt", "c": 0.9}
            ]
        }
    })
    .to_string();
    let res = h.run(&["ingest", "--feeder", "note", "--image", "-"], &secret_ocr);
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "secret_detected");

    // Non-`note` feeder rejected with usage (exit 64).
    for feeder in ["git", "window", "shell"] {
        let wrong_feeder = h.run(&["ingest", "--feeder", feeder, "--image", "-"], &payload);
        assert_eq!(wrong_feeder.code, 64, "feeder={feeder}");
        assert_eq!(wrong_feeder.first_json()["code"], "usage");
    }

    // Still only the 1 valid item stored.
    let recent = h.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert_eq!(recent.json().len(), 1);
}

/// 6. Non-PNG files (JPEG, plain text) and symlinked image files are rejected cleanly on CLI
///    without invoking the OCR provider.
#[test]
fn non_png_and_symlinked_files_are_rejected_cleanly() {
    let h = Harness::new("non-png");
    h.init_with_notes();

    let sentinel = h.root().join("ocr-invoked-on-bad-file");
    let (_, provider) = h.make_provider(
        "sentinel-bad",
        &format!(
            "#!/bin/sh\ntouch \"{}\"\nprintf '{{\"v\":1,\"engine\":\"vn-text/3\",\"status\":\"ok\",\"lines\":[]}}\\n'\n",
            sentinel.display()
        ),
    );

    // JPEG magic bytes rejected as invalid_image.
    let jpeg = h.root().join("photo.jpg");
    fs::write(
        &jpeg,
        b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01",
    )
    .unwrap();
    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            jpeg.to_str().unwrap(),
            "--text",
            "JPEG attempt",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "invalid_image");
    assert!(!sentinel.exists(), "OCR must not run on JPEG");

    // Plain text file rejected as invalid_image.
    let txt = h.root().join("notes.txt");
    fs::write(&txt, b"plain text not a png").unwrap();
    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            txt.to_str().unwrap(),
            "--text",
            "Text attempt",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "invalid_image");
    assert!(!sentinel.exists(), "OCR must not run on plain text");

    // Symlink to a valid PNG file refused by O_NOFOLLOW.
    let (_, valid_png) = dirty_png_with_metadata(16, 16);
    let real_png = h.root().join("real.png");
    fs::write(&real_png, &valid_png).unwrap();
    let link_png = h.root().join("link.png");
    symlink(&real_png, &link_png).unwrap();
    let res = h.run_with_provider(
        &[
            "ingest",
            "--feeder",
            "note",
            "--image",
            link_png.to_str().unwrap(),
            "--text",
            "Symlink attempt",
        ],
        "",
        Some(&provider),
    );
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.out, res.err);
    assert_eq!(res.first_json()["code"], "invalid_image");
    assert!(!sentinel.exists(), "OCR must not run on symlinked file");

    let recent = h.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert!(recent.out.trim().is_empty());
}
