//! End-to-end integration tests for Wave 7E agent multimodal recall:
//! 1. `context` without `--with-images` stays byte-identical even with retained images.
//! 2. `context --with-images [--max-images N]` materializes `0600` view files in `<cache>/views/`,
//!    emits `  image: <abs_path> (<w>x<h>, <mime>)`, respects `1..=8` cap (rejecting `0` and `9`),
//!    and stays strictly within the `budget * 4` byte cap.
//! 3. Multi-ID `show --id A --id B --image` supports 1..=8 IDs, rejects 9 IDs and `--out` with 2+
//!    IDs, keeps single-ID output identical, and reports missing/no-image IDs cleanly.
//! 4. `search --has-image`, `recent --has-image`, `Journal::context` with `images_only`, RPC
//!    `"has_image": true`, and hybrid vector scoring return ONLY live retained images.
//! 5. 15-minute `<cache>/views/` TTL sweep removes backdated views on CLI startup and RPC
//!    materialization, keeps fresh views, refreshes `mtime` on reuse, and never follows symlinks.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, symlink};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::common::{Run, TempHome as BaseTempHome, run_command};
use fatfish::appshot::webp::synthetic_webp_vp8l;
use fatfish::appshot::{APPSHOT_WEBP_PROJECTION, PreparedAppshot, encode_base64};
use fatfish::clock::ManualClock;
use fatfish::engine::{
    AppshotStore, Ask, Brief, Engine, Paths, Query, Reader, Reads, sweep_expired_views_with_ttl,
};
use fatfish::ids::{Feeder, WorkspaceId};
use fatfish::journal::{Encoder, Filter, Journal, MODEL_ID};

const VEC_DIM: usize = 256;
use serde_json::{Value, json};
use zeroize::Zeroizing;

struct RecallHome(BaseTempHome);

impl RecallHome {
    fn new(tag: &str) -> Self {
        Self(BaseTempHome::new(&format!("recall-{tag}")))
    }

    fn home_dir(&self) -> PathBuf {
        self.0.home()
    }

    fn views_dir(&self) -> PathBuf {
        self.home_dir().join("cache/views")
    }

    fn run(&self, args: &[&str], stdin: &str) -> Run {
        self.run_mode(args, stdin, false)
    }

    fn run_tty(&self, args: &[&str], stdin: &str) -> Run {
        self.run_mode(args, stdin, true)
    }

    fn run_mode(&self, args: &[&str], stdin: &str, tty: bool) -> Run {
        let mut cmd = self.0.command();
        cmd.arg("--home")
            .arg(self.home_dir())
            .args(args)
            .env_clear()
            .env("HOME", self.0.root())
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "UTC");
        run_command(cmd, stdin, tty)
    }

    fn init_with_sources(&self) {
        assert_eq!(self.run(&["init"], "").code, 0);
        assert_eq!(self.run(&["source", "enable", "notes"], "").code, 0);
        assert_eq!(
            self.run(&["source", "enable", "window", "--images"], "")
                .code,
            0
        );
    }

    fn ingest_note(&self, text: &str, reference: Option<&str>) -> String {
        let mut args = vec!["ingest", "--feeder", "note", "--text", text];
        if let Some(r) = reference {
            args.extend(["--ref", r]);
        }
        let r = self.run(&args, "");
        assert_eq!(r.code, 0, "{r:?}");
        r.first_json()["id"].as_str().unwrap().to_owned()
    }

    fn capture_webp_appshot(
        &self,
        app: &str,
        title: &str,
        text: &str,
        w: u32,
        h: u32,
    ) -> (String, Vec<u8>) {
        let webp = synthetic_webp_vp8l(w, h);
        let payload = json!({
            "v": 1,
            "app": app,
            "bundle": format!("dev.synthetic.{}", app.to_ascii_lowercase()),
            "window_title": title,
            "ax_text": format!("{title}\n{text}"),
            "image": {
                "mime_type": "image/webp",
                "data_base64": encode_base64(&webp),
                "original_width": w,
                "original_height": h
            },
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": []
            }
        })
        .to_string();
        let r = self.run(&["capture", "--image"], &payload);
        assert_eq!(r.code, 0, "{r:?}");
        let j = r.first_json();
        assert_eq!(j["status"], "ok", "{j}");
        assert_eq!(j["image"], true, "{j}");
        (j["id"].as_str().unwrap().to_owned(), webp)
    }

    fn capture_png_appshot(
        &self,
        app: &str,
        title: &str,
        text: &str,
        w: u32,
        h: u32,
        color: [u8; 4],
    ) -> (String, Vec<u8>) {
        let png_bytes = synthetic_png(w, h, color);
        let payload = json!({
            "v": 1,
            "app": app,
            "bundle": format!("dev.synthetic.{}", app.to_ascii_lowercase()),
            "window_title": title,
            "ax_text": format!("{title}\n{text}"),
            "image": {
                "mime_type": "image/png",
                "data_base64": encode_base64(&png_bytes),
                "original_width": w,
                "original_height": h
            },
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": []
            }
        })
        .to_string();
        let r = self.run(&["capture", "--image"], &payload);
        assert_eq!(r.code, 0, "{r:?}");
        let j = r.first_json();
        assert_eq!(j["status"], "ok", "{j}");
        assert_eq!(j["image"], true, "{j}");
        (j["id"].as_str().unwrap().to_owned(), png_bytes)
    }
}

fn synthetic_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(&[
                rgba[0].wrapping_add((x & 0x1f) as u8),
                rgba[1].wrapping_add((y & 0x1f) as u8),
                rgba[2],
                rgba[3],
            ]);
        }
    }
    writer.write_image_data(&pixels).unwrap();
    drop(writer);
    out
}

#[cfg(target_os = "macos")]
fn has_backup_exclude_xattr(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let Ok(cname) = std::ffi::CString::new(fatfish::engine::BACKUP_EXCLUDE_XATTR) else {
        return false;
    };
    let mut buf = [0u8; 128];
    // SAFETY: NUL-terminated strings and valid stack buffer; XATTR_NOFOLLOW never follows symlinks.
    let len = unsafe {
        libc::getxattr(
            cpath.as_ptr(),
            cname.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            0,
            libc::XATTR_NOFOLLOW,
        )
    };
    len == fatfish::engine::BACKUP_EXCLUDE_VALUE.len() as isize
        && buf[..len as usize] == fatfish::engine::BACKUP_EXCLUDE_VALUE
}

/// `context` without `--with-images` stays byte-identical even when items have retained images,
/// and never creates any plaintext view files in `<cache>/views/`.
#[test]
fn context_without_with_images_is_byte_identical_with_retained_images() {
    let home = RecallHome::new("ctx-text-only");
    home.init_with_sources();

    home.ingest_note(
        "Canvas layout checklist for dashboard cards",
        Some("layout-1"),
    );
    home.capture_png_appshot(
        "SyntheticCanvas",
        "Dashboard mockup",
        "Canvas spacing grid and sidebar header",
        160,
        100,
        [40, 120, 200, 255],
    );

    let cli_ctx = home.run(&["context", "canvas", "--budget", "800"], "");
    assert_eq!(cli_ctx.code, 0, "{cli_ctx:?}");
    assert!(cli_ctx.out.contains("[appshot]"), "{}", cli_ctx.out);
    assert!(
        !cli_ctx.out.contains("  image: "),
        "text-only context must not emit image lines:\n{}",
        cli_ctx.out
    );
    assert!(
        !home.views_dir().exists(),
        "text-only context must not materialize views dir"
    );

    // Must match Engine/Reader::context with `max_images: 0` byte-for-byte.
    let paths = Paths::under(&home.home_dir()).unwrap();
    let clock = Rc::new(fatfish::clock::MonotonicClock::default());
    let reader = Reader::open(&paths, clock, Duration::from_secs(5)).unwrap();
    let engine_ctx = reader
        .context(
            "canvas",
            &Brief {
                budget: 800,
                max_images: 0,
                ..Brief::default()
            },
        )
        .unwrap();
    assert_eq!(cli_ctx.out, engine_ctx);
}

/// `context --with-images` and `--max-images N` materialize `0600` view files in `<cache>/views/`,
/// emit `  image: <abs_path> (<w>x<h>, <mime>)` beneath bullets, enforce `1..=8`, and stay strictly
/// within the `budget * 4` byte cap.
#[test]
fn context_with_images_materializes_caps_and_respects_budget() {
    let home = RecallHome::new("ctx-with-images");
    home.init_with_sources();

    // Validation: reject 0 and 9 (with or without `--with-images`) without writing any views.
    for bad_args in [
        &["context", "canvas", "--max-images", "0"][..],
        &["context", "canvas", "--max-images", "9"][..],
        &["context", "canvas", "--with-images", "--max-images", "0"][..],
        &["context", "canvas", "--with-images", "--max-images", "9"][..],
    ] {
        let bad = home.run(bad_args, "");
        assert_eq!(bad.code, 64, "{bad_args:?} -> {bad:?}");
        assert!(bad.err.contains("1 to 8"), "{bad:?}");
    }
    assert!(!home.views_dir().exists());

    // Store 5 distinct pictured appshots (mix of PNG and WebP) plus 1 text-only note.
    home.ingest_note(
        "Canvas typography token audit for release dashboard",
        Some("canvas-note"),
    );
    let mut stored_images: Vec<(String, String, u32, u32, Vec<u8>)> = Vec::new();
    for i in 0..5u32 {
        let topic = format!(
            "Canvas design panel number {i} inspecting unique widget_{i} calibration chart_{i}"
        );
        if i % 2 == 0 {
            let (w, h) = (120 + i * 10, 80 + i * 8);
            let (id, bytes) = home.capture_png_appshot(
                &format!("SyntheticApp{i}"),
                &format!("Canvas Panel {i}"),
                &topic,
                w,
                h,
                [20 + (i as u8) * 30, 80, 180, 255],
            );
            stored_images.push((id, "image/png".into(), w, h, bytes));
        } else {
            let (w, h) = (320 + i * 16, 200 + i * 8);
            let (id, bytes) = home.capture_webp_appshot(
                &format!("SyntheticApp{i}"),
                &format!("Canvas Panel {i}"),
                &topic,
                w,
                h,
            );
            stored_images.push((id, "image/webp".into(), w, h, bytes));
        }
    }

    // Default `--with-images` attaches up to 3 images.
    let ctx_default = home.run(&["context", "canvas", "--with-images"], "");
    assert_eq!(ctx_default.code, 0, "{ctx_default:?}");
    assert!(
        ctx_default.out.len() <= 800 * 4,
        "len {} exceeded budget {}",
        ctx_default.out.len(),
        800 * 4
    );
    let lines: Vec<&str> = ctx_default.out.lines().collect();
    let img_lines: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("  image: "))
        .map(|(idx, &line)| (idx, line))
        .collect();
    assert_eq!(
        img_lines.len(),
        3,
        "default --with-images must attach 3 images:\n{}",
        ctx_default.out
    );

    assert_eq!(
        fs::symlink_metadata(home.views_dir()).unwrap().mode() & 0o777,
        0o700
    );
    #[cfg(target_os = "macos")]
    assert!(has_backup_exclude_xattr(&home.views_dir()));

    for (line_idx, line) in &img_lines {
        // Must sit directly beneath an `[appshot]` bullet.
        assert!(*line_idx > 0);
        assert!(
            lines[line_idx - 1].starts_with("- [") && lines[line_idx - 1].contains("[appshot]"),
            "image line must sit directly beneath an [appshot] bullet:\n{}\n{}",
            lines[line_idx - 1],
            line
        );
        let rest = line.strip_prefix("  image: ").unwrap();
        let (path_str, meta_paren) = rest.rsplit_once(" (").unwrap();
        let path = PathBuf::from(path_str);
        assert!(path.is_absolute(), "path must be absolute: {path_str}");
        assert!(
            path.starts_with(home.views_dir()),
            "path must live in views dir: {path_str}"
        );
        let meta = fs::symlink_metadata(&path).unwrap();
        assert!(meta.is_file() && !meta.file_type().is_symlink());
        assert_eq!(meta.mode() & 0o777, 0o600);
        #[cfg(target_os = "macos")]
        assert!(has_backup_exclude_xattr(&path));

        let stem = path.file_stem().unwrap().to_str().unwrap();
        let (_, mime, w, h, expected_bytes) = stored_images
            .iter()
            .find(|(id, ..)| id == stem)
            .expect("image path stem matches stored id");
        assert_eq!(
            meta_paren,
            format!("{w}x{h}, {mime})"),
            "dimensions and mime must match stored image: {line}"
        );
        // For WebP, stored bytes equal input; for PNG, encoder strips metadata into valid PNG.
        let disk_bytes = fs::read(&path).unwrap();
        if mime == "image/webp" {
            assert_eq!(disk_bytes, *expected_bytes);
        } else {
            assert!(disk_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }

    // Explicit `--with-images --max-images 2` caps at 2 image lines.
    let ctx_two = home.run(
        &["context", "canvas", "--with-images", "--max-images", "2"],
        "",
    );
    assert_eq!(ctx_two.code, 0, "{ctx_two:?}");
    let two_count = ctx_two
        .out
        .lines()
        .filter(|l| l.starts_with("  image: "))
        .count();
    assert_eq!(two_count, 2, "{}", ctx_two.out);
    assert!(ctx_two.out.len() <= 800 * 4);

    // `--max-images 1` alone implies `--with-images` and attaches 1 image.
    let ctx_one = home.run(&["context", "canvas", "--max-images", "1"], "");
    assert_eq!(ctx_one.code, 0, "{ctx_one:?}");
    assert_eq!(
        ctx_one
            .out
            .lines()
            .filter(|l| l.starts_with("  image: "))
            .count(),
        1,
        "{}",
        ctx_one.out
    );

    // Tight budget invariant (`--budget 100` = 400 bytes AND `--budget 140` = 560 bytes):
    // NEVER overflow `budget * 4` and NEVER materialize images whose `  image: ...` line
    // would exceed budget!
    fs::remove_dir_all(home.views_dir()).unwrap();
    let tight_100 = home.run(
        &[
            "context",
            "canvas",
            "--budget",
            "100",
            "--with-images",
            "--max-images",
            "5",
        ],
        "",
    );
    assert_eq!(tight_100.code, 0, "{tight_100:?}");
    assert!(
        tight_100.out.len() <= 100 * 4,
        "tight budget 100 overflowed: {} > 400:\n{}",
        tight_100.out.len(),
        tight_100.out
    );
    let emitted_100 = tight_100
        .out
        .lines()
        .filter(|l| l.starts_with("  image: "))
        .count();
    let disk_100 = if home.views_dir().exists() {
        fs::read_dir(home.views_dir()).unwrap().flatten().count()
    } else {
        0
    };
    assert_eq!(
        disk_100, emitted_100,
        "must not materialize views skipped due to budget 100"
    );

    if home.views_dir().exists() {
        fs::remove_dir_all(home.views_dir()).unwrap();
    }
    let tight = home.run(
        &[
            "context",
            "canvas",
            "--budget",
            "160",
            "--with-images",
            "--max-images",
            "5",
        ],
        "",
    );
    assert_eq!(tight.code, 0, "{tight:?}");
    assert!(
        tight.out.len() <= 160 * 4,
        "tight budget overflowed: {} > 640:\n{}",
        tight.out.len(),
        tight.out
    );
    let emitted_paths: Vec<PathBuf> = tight
        .out
        .lines()
        .filter_map(|l| l.strip_prefix("  image: "))
        .map(|rest| PathBuf::from(rest.rsplit_once(" (").unwrap().0))
        .collect();
    assert!(
        !emitted_paths.is_empty() && emitted_paths.len() < 5,
        "tight budget 160 must fit at least 1 image and stop before 5:\n{}",
        tight.out
    );
    let disk_views: Vec<PathBuf> = fs::read_dir(home.views_dir())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(
        disk_views.len(),
        emitted_paths.len(),
        "must not materialize images skipped due to budget: disk={disk_views:?} emitted={emitted_paths:?}"
    );
}

/// Multi-ID `show --id A --id B --image` (1..=8 IDs), rejecting 9 IDs and `--out` with 2+ IDs,
/// keeping single-ID output identical, and reporting missing/imageless IDs cleanly.
#[test]
fn show_multi_id_with_image_supports_1_to_8_and_guards_out_and_missing() {
    let home = RecallHome::new("show-multi-img");
    home.init_with_sources();

    let mut img_ids = Vec::new();
    let mut img_bytes = Vec::new();
    for i in 0..9u32 {
        let (id, bytes) = home.capture_webp_appshot(
            &format!("App{i}"),
            &format!("Screen {i}"),
            &format!("Multi-ID show image test payload {i}"),
            128 + i * 8,
            96 + i * 8,
        );
        img_ids.push(id);
        img_bytes.push(bytes);
    }
    let note_id = home.ingest_note("Text-only note without image", Some("plain-note"));

    // Reject 9 `--id` flags with `--image` (exit 64).
    let mut nine_args = vec!["show", "--image"];
    for id in &img_ids {
        nine_args.push("--id");
        nine_args.push(id);
    }
    let nine = home.run(&nine_args, "");
    assert_eq!(nine.code, 64, "{nine:?}");
    assert_eq!(nine.first_json()["code"], "usage");

    // Reject `--out` combined with 2+ `--id` flags (exit 64) without creating output file.
    let out_file = home.0.join("multi-out.webp");
    let multi_out = home.run(
        &[
            "show",
            "--id",
            &img_ids[0],
            "--id",
            &img_ids[1],
            "--image",
            "--out",
            out_file.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(multi_out.code, 64, "{multi_out:?}");
    assert_eq!(multi_out.first_json()["code"], "usage");
    assert!(!out_file.exists());

    // Single-ID `--image` (JSON + TTY + `--out`) remains identical.
    let single_json = home.run(&["show", "--id", &img_ids[0], "--image"], "");
    assert_eq!(
        (single_json.code, single_json.lines().len()),
        (0, 1),
        "{single_json:?}"
    );
    let sj = single_json.first_json();
    assert_eq!(sj["v"], 1);
    assert_eq!(sj["id"], img_ids[0]);
    assert_eq!(sj["mime_type"], "image/webp");
    assert_eq!(sj["width"], 128);
    assert_eq!(sj["height"], 96);

    let single_tty = home.run_tty(&["show", "--id", &img_ids[0], "--image"], "");
    assert_eq!(single_tty.code, 0, "{single_tty:?}");
    assert!(
        single_tty.out.contains("Image: ") && single_tty.out.contains("(image/webp 128x96)"),
        "{}",
        single_tty.out
    );

    let single_missing = home.run(&["show", "--id", &note_id, "--image"], "");
    assert_eq!(single_missing.code, 1);
    assert_eq!(single_missing.first_json()["code"], "image_not_found");
    assert!(single_missing.first_json().get("id").is_none());

    let single_out = home.run(
        &[
            "show",
            "--id",
            &img_ids[0],
            "--image",
            "--out",
            out_file.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(single_out.code, 0, "{single_out:?}");
    assert_eq!(fs::read(&out_file).unwrap(), img_bytes[0]);

    // 8 `--id` flags with `--image` succeeds, preserving caller order as JSONL.
    let mut eight_args = vec!["show", "--image"];
    for id in img_ids[..8].iter().rev() {
        eight_args.push("--id");
        eight_args.push(id);
    }
    let eight = home.run(&eight_args, "");
    assert_eq!((eight.code, eight.lines().len()), (0, 8), "{eight:?}");
    let rows = eight.json();
    for (idx, row) in rows.iter().enumerate() {
        let orig = 7 - idx;
        assert_eq!(row["v"], 1);
        assert_eq!(row["id"], img_ids[orig]);
        let path = PathBuf::from(row["image_path"].as_str().unwrap());
        assert_eq!(fs::symlink_metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&path).unwrap(), img_bytes[orig]);
    }

    // Multi-ID TTY prints both blocks separated by a blank line.
    let two_tty = home.run_tty(
        &["show", "--id", &img_ids[0], "--id", &img_ids[1], "--image"],
        "",
    );
    assert_eq!(two_tty.code, 0, "{two_tty:?}");
    assert_eq!(
        two_tty
            .out
            .lines()
            .filter(|l| l.starts_with("Image: "))
            .count(),
        2,
        "{}",
        two_tty.out
    );

    // Multi-ID with a text-only item + missing item reports each clearly without partial/temp files.
    let mixed = home.run(
        &[
            "show",
            "--id",
            &img_ids[2],
            "--id",
            &note_id,
            "--id",
            "does-not-exist",
            "--image",
        ],
        "",
    );
    assert_eq!((mixed.code, mixed.lines().len()), (1, 3), "{mixed:?}");
    let mrows = mixed.json();
    assert_eq!(mrows[0]["id"], img_ids[2]);
    assert!(
        PathBuf::from(mrows[0]["image_path"].as_str().unwrap()).exists(),
        "{mrows:?}"
    );
    assert_eq!(mrows[1]["ok"], false);
    assert_eq!(mrows[1]["id"], note_id);
    assert_eq!(mrows[1]["code"], "image_not_found");
    assert_eq!(mrows[2]["ok"], false);
    assert_eq!(mrows[2]["id"], "does-not-exist");
    assert_eq!(mrows[2]["code"], "not_found");

    // No `.fatfish-view.*` partial temp files and no files for note_id / missing ID.
    assert!(!home.views_dir().join(format!("{note_id}.webp")).exists());
    assert!(!home.views_dir().join(format!("{note_id}.png")).exists());
    let temp_files: Vec<_> = fs::read_dir(home.views_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".fatfish-view.")
        })
        .collect();
    assert!(temp_files.is_empty(), "leftover temp files: {temp_files:?}");

    // Multi-ID mixed in TTY mode writes valid item to stdout and errors to stderr.
    let mixed_tty = home.run_tty(
        &["show", "--id", &img_ids[2], "--id", &note_id, "--image"],
        "",
    );
    assert_eq!(mixed_tty.code, 1, "{mixed_tty:?}");
    assert!(mixed_tty.out.contains("Image: "), "{}", mixed_tty.out);
    assert!(
        mixed_tty.err.contains(&note_id) && mixed_tty.err.contains("no retained image"),
        "{}",
        mixed_tty.err
    );
}

/// Deterministic encoder for hybrid vector `--has-image` verification.
/// Maps background distractors onto distinct orthogonal basis axes so corpus-cone centering and
/// MAD extreme-value gating both activate (`n_eff >= 8`), while mapping semantic query + target
/// items onto a shared semantic direction (dimension 0) with ZERO BM25 lexical overlap.
struct SemanticRecallEncoder;

impl SemanticRecallEncoder {
    fn unit_basis(idx: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; VEC_DIM];
        v[idx % VEC_DIM] = 1.0;
        v
    }

    fn semantic_mix(primary: f32, secondary_dim: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; VEC_DIM];
        let secondary = (1.0 - primary * primary).max(0.0).sqrt();
        v[0] = primary;
        v[secondary_dim % VEC_DIM] = secondary;
        v
    }
}

impl Encoder for SemanticRecallEncoder {
    fn model_id(&self) -> &str {
        MODEL_ID
    }

    fn embed_document(&self, text: &str) -> Result<Vec<f32>, String> {
        if text.contains("SEMANTIC_TEXT_ONLY") {
            return Ok(Self::unit_basis(0));
        }
        if text.contains("SEMANTIC_EXPIRED_IMG") {
            return Ok(Self::semantic_mix(0.99, 1));
        }
        if text.contains("SEMANTIC_LIVE_IMG") {
            return Ok(Self::semantic_mix(0.96, 2));
        }
        if let Some(rest) = text.split("DISTRACTOR_AXIS_").nth(1)
            && let Some(num) = rest.split_whitespace().next()
            && let Ok(axis) = num.parse::<usize>()
        {
            return Ok(Self::unit_basis(10 + axis));
        }
        Ok(Self::unit_basis(200))
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        if text.contains("visual mockup") {
            return Ok(Self::unit_basis(0));
        }
        Ok(Self::unit_basis(250))
    }
}

fn make_appshot(
    locator: &str,
    reference: &str,
    text: &str,
    w: u32,
    h: u32,
    pinned: bool,
) -> PreparedAppshot {
    let webp = synthetic_webp_vp8l(w, h);
    PreparedAppshot {
        locator: locator.into(),
        reference: Some(reference.into()),
        text: Zeroizing::new(text.into()),
        mime_type: "image/webp",
        projection_version: APPSHOT_WEBP_PROJECTION,
        image_bytes: Zeroizing::new(webp),
        original_width: w,
        original_height: h,
        stored_width: w,
        stored_height: h,
        pixels_per_unit: 1.0,
        opaque_masks: Vec::new(),
        tiled_dhash: None,
        pinned,
    }
}

/// `search --has-image`, `recent --has-image`, `Journal::context(images_only)`, RPC
/// `"has_image": true`, and hybrid vector scoring return ONLY items with live retained images
/// (excluding text-only, evicted-image, and 7-day-expired-image items).
#[test]
fn has_image_filters_cli_rpc_evicted_expired_and_hybrid_paths() {
    // Part A: CLI + RPC + eviction filtering (stamped at current wall time so CLI sees live items).
    let home = RecallHome::new("has-image-cli");
    let paths = Paths::under(&home.home_dir()).unwrap();
    let now_ns = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    let clock = Rc::new(ManualClock::new(now_ns.saturating_sub(60_000_000_000)));
    Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    engine.set_window_images(true).unwrap();

    // 1 pinned live appshot + 1 unpinned appshot (we'll evict its image) + 1 text-only note.
    let AppshotStore::Paired(live_id) = engine
        .store_appshot(
            &make_appshot(
                "CanvasLive",
                "img-live",
                "kaleidoscope dashboard live pictured screen",
                96,
                64,
                true,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired live appshot");
    };
    clock.advance(1_000_000_000);
    let AppshotStore::Paired(evicted_id) = engine
        .store_appshot(
            &make_appshot(
                "CanvasEvicted",
                "img-evicted",
                "kaleidoscope dashboard evicted image screen",
                128,
                80,
                false,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired evicted appshot");
    };
    clock.advance(1_000_000_000);
    let note_line = fatfish::engine::Line::new(
        Feeder::Note,
        Zeroizing::new("kaleidoscope dashboard text only note".into()),
        Some("img-text-note"),
        Some("fatfish"),
    )
    .unwrap();
    let fatfish::engine::Status::Ok(note_id) = engine.store(&note_line).unwrap() else {
        panic!("expected note ok");
    };

    // Evict unpinned images (`cap_bytes = 0`): `evicted_id` keeps its text, loses its image;
    // pinned `live_id` keeps its image.
    let evicted = engine.evict_image_ring(0).unwrap();
    assert_eq!(evicted, vec![evicted_id.clone()]);
    drop(engine);

    // CLI `recent --has-image`: ONLY `live_id`.
    let recent_img = home.run(&["recent", "--has-image"], "");
    assert_eq!(recent_img.code, 0, "{recent_img:?}");
    let recent_ids: Vec<String> = recent_img
        .json()
        .iter()
        .map(|v| v["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(recent_ids, vec![live_id.clone()]);

    // CLI `recent` without `--has-image`: all 3 items.
    let recent_all = home.run(&["recent"], "");
    assert_eq!(recent_all.code, 0);
    assert_eq!(recent_all.lines().len(), 3);

    // CLI `search kaleidoscope --has-image`: ONLY `live_id` (excludes evicted + note).
    let search_img = home.run(&["search", "kaleidoscope", "--has-image"], "");
    assert_eq!(
        (search_img.code, search_img.lines().len()),
        (0, 1),
        "{search_img:?}"
    );
    assert_eq!(search_img.first_json()["id"], live_id);
    assert_eq!(search_img.first_json()["image"], true);

    // CLI typo fallback `search kaleidoscopx --has-image`: STILL returns ONLY `live_id`.
    let search_typo = home.run(&["search", "kaleidoscopx", "--has-image"], "");
    assert_eq!(
        (search_typo.code, search_typo.lines().len()),
        (0, 1),
        "{search_typo:?}"
    );
    assert_eq!(search_typo.first_json()["id"], live_id);

    // CLI `search` on a term that only exists in the text-only note returns miss (exit 1).
    let search_miss = home.run(&["search", "only", "--has-image"], "");
    assert_eq!(search_miss.code, 1, "{search_miss:?}");
    assert!(search_miss.out.is_empty());

    // RPC `"recent"` and `"search"` with `"has_image": true` / `false` / invalid type.
    let mut cmd = home.0.command();
    cmd.arg("--home")
        .arg(home.home_dir())
        .arg("rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |req: &str| -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad json {line:?}: {e}"))
    };

    let rpc_recent = call(r#"{"id":1,"cmd":"recent","has_image":true}"#);
    assert_eq!(rpc_recent["ok"], true, "{rpc_recent}");
    let arr = rpc_recent["result"].as_array().unwrap();
    assert_eq!(arr.len(), 1, "{rpc_recent}");
    assert_eq!(arr[0]["id"], live_id);

    let rpc_search = call(r#"{"id":2,"cmd":"search","terms":"kaleidoscope","has_image":true}"#);
    assert_eq!(rpc_search["ok"], true, "{rpc_search}");
    let sarr = rpc_search["result"].as_array().unwrap();
    assert_eq!(sarr.len(), 1, "{rpc_search}");
    assert_eq!(sarr[0]["id"], live_id);

    let rpc_all = call(r#"{"id":3,"cmd":"recent","has_image":false}"#);
    assert_eq!(rpc_all["ok"], true, "{rpc_all}");
    assert_eq!(rpc_all["result"].as_array().unwrap().len(), 3);

    let rpc_bad = call(r#"{"id":4,"cmd":"search","terms":"kaleidoscope","has_image":"yes"}"#);
    assert_eq!(
        (rpc_bad["ok"].as_bool(), rpc_bad["code"].as_str()),
        (Some(false), Some("usage")),
        "{rpc_bad}"
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
    let _ = note_id;

    // Part B: 7-day image expiry + hybrid vector scoring (`search_filtered` & `context`).
    let hyb_home = RecallHome::new("has-image-hybrid");
    let hyb_paths = Paths::under(&hyb_home.home_dir()).unwrap();
    let t0 = 1_790_812_800_000_000_000u64;
    let hyb_clock = Rc::new(ManualClock::new(t0));
    Engine::init(&hyb_paths, hyb_clock.clone(), Duration::ZERO).unwrap();
    let mut hyb_engine = Engine::open(&hyb_paths, hyb_clock.clone(), Duration::ZERO).unwrap();
    hyb_engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    hyb_engine.set_window_images(true).unwrap();

    // Store an unpinned image at t0 whose image will expire after 7 days while text lives 30 days.
    let AppshotStore::Paired(expired_img_id) = hyb_engine
        .store_appshot(
            &make_appshot(
                "OldDesign",
                "hyb-expired",
                "SEMANTIC_EXPIRED_IMG early wireframe draft",
                104,
                72,
                false,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired expired appshot");
    };

    // Advance 8 days: `expired_img_id`'s image payload is now past its 7-day TTL, text stays live!
    hyb_clock.advance(8 * 86_400 * 1_000_000_000);

    // Store 10 orthogonal distractors so corpus-cone centering + MAD EV gate activate.
    for i in 0..10usize {
        let line = fatfish::engine::Line::new(
            Feeder::Note,
            Zeroizing::new(format!("DISTRACTOR_AXIS_{i} routine engineering log {i}")),
            Some(&format!("dist-{i}")),
            Some("fatfish"),
        )
        .unwrap();
        assert!(matches!(
            hyb_engine.store(&line).unwrap(),
            fatfish::engine::Status::Ok(_)
        ));
    }

    // Higher-cosine text-only item (cosine 1.0 with "visual mockup", no keyword overlap).
    let text_line = fatfish::engine::Line::new(
        Feeder::Note,
        Zeroizing::new("SEMANTIC_TEXT_ONLY pure prose layout notes".into()),
        Some("hyb-text"),
        Some("fatfish"),
    )
    .unwrap();
    let fatfish::engine::Status::Ok(text_only_id) = hyb_engine.store(&text_line).unwrap() else {
        panic!("expected text note ok");
    };

    // Live-image item (cosine 0.96 with "visual mockup", no keyword overlap).
    let AppshotStore::Paired(live_img_id) = hyb_engine
        .store_appshot(
            &make_appshot(
                "FreshDesign",
                "hyb-live",
                "SEMANTIC_LIVE_IMG canvas prototype artifact",
                144,
                96,
                false,
            ),
            false,
        )
        .unwrap()
    else {
        panic!("expected paired live appshot");
    };
    drop(hyb_engine);

    // Open Journal directly with the deterministic encoder and backfill all text embeddings.
    let key = fatfish::engine::read_key_bytes(&hyb_paths).unwrap();
    let journal = Journal::open_at_with_views(
        &hyb_paths.journal,
        key.as_ref(),
        false,
        Box::new(hyb_clock.clone()),
        Some(hyb_paths.views.clone()),
    )
    .unwrap();
    let encoder: Arc<dyn Encoder> = Arc::new(SemanticRecallEncoder);
    let embedded = journal.backfill_with_encoder(encoder.as_ref()).unwrap();
    assert!(embedded >= 13, "expected all docs embedded, got {embedded}");
    journal.set_encoder(encoder);

    let ws = WorkspaceId::parse("agents").unwrap();
    let unfiltered = Filter::default();
    let images_only = Filter {
        images_only: true,
        ..Filter::default()
    };

    // Unfiltered hybrid search hits text-only + expired-image + live-image via dense vectors.
    let all_hits = journal
        .search_filtered(&ws, "visual mockup", &unfiltered, 10)
        .unwrap();
    let all_ids: Vec<&str> = all_hits
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap())
        .collect();
    assert!(
        all_ids.contains(&text_only_id.as_str())
            && all_ids.contains(&expired_img_id.as_str())
            && all_ids.contains(&live_img_id.as_str()),
        "unfiltered hybrid search must find all three semantic hits: {all_ids:?}"
    );

    // Filtered hybrid `search_filtered` (`images_only: true`): ONLY `live_img_id`!
    let img_hits = journal
        .search_filtered(&ws, "visual mockup", &images_only, 10)
        .unwrap();
    let img_ids: Vec<&str> = img_hits
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        img_ids,
        vec![live_img_id.as_str()],
        "hybrid search with images_only must exclude text-only and expired-image items"
    );

    // Filtered hybrid `context` (`images_only: true`): ONLY `live_img_id`!
    let (ctx_hits, _) = journal
        .context(&ws, Some("visual mockup"), &images_only)
        .unwrap();
    let ctx_ids: Vec<&str> = ctx_hits
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ctx_ids,
        vec![live_img_id.as_str()],
        "hybrid context with images_only must exclude text-only and expired-image items"
    );

    // Filtered `recent` (`images_only: true`) and `context(None, images_only)`: ONLY `live_img_id`!
    let rec_hits = journal.recent(&ws, &images_only, 10).unwrap();
    let rec_ids: Vec<&str> = rec_hits
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap())
        .collect();
    assert_eq!(rec_ids, vec![live_img_id.as_str()]);
    let (ctx_recent, _) = journal.context(&ws, None, &images_only).unwrap();
    let ctx_recent_ids: Vec<&str> = ctx_recent
        .iter()
        .map(|r| r.envelope["observation_id"].as_str().unwrap())
        .collect();
    assert_eq!(ctx_recent_ids, vec![live_img_id.as_str()]);

    // Also verify Engine::recent / Engine::search with `Query { images_only: true }`!
    drop(journal);
    let reader = Reader::open(&hyb_paths, hyb_clock, Duration::ZERO).unwrap();
    let q = Query {
        images_only: true,
        ..Query::default()
    };
    let r_hits = reader.recent(&q).unwrap();
    assert_eq!(r_hits.len(), 1);
    assert_eq!(r_hits[0].id, live_img_id);
}

/// 15-minute `<cache>/views/` TTL sweep: backdated view file (20 min ago) is removed
/// automatically on CLI startup & RPC `show_image`, fresh view file is kept, reused view file
/// refreshes its `mtime`, and symlinks in `views/` are NEVER followed.
#[test]
fn views_ttl_sweep_cli_startup_rpc_mtime_refresh_and_symlink_safety() {
    let home = RecallHome::new("views-ttl");
    home.init_with_sources();

    let (old_id, _) = home.capture_webp_appshot("OldApp", "Old screen", "old ttl item", 80, 60);
    let (fresh_id, _) =
        home.capture_webp_appshot("FreshApp", "Fresh screen", "fresh ttl item", 80, 60);
    let (rpc_id, _) = home.capture_webp_appshot("RpcApp", "Rpc screen", "rpc ttl item", 80, 60);

    // Materialize `old_id` and `fresh_id` via `show --image`.
    let r1 = home.run(&["show", "--id", &old_id, "--image"], "");
    assert_eq!(r1.code, 0, "{r1:?}");
    let old_path = PathBuf::from(r1.first_json()["image_path"].as_str().unwrap());
    let r2 = home.run(&["show", "--id", &fresh_id, "--image"], "");
    assert_eq!(r2.code, 0, "{r2:?}");
    let fresh_path = PathBuf::from(r2.first_json()["image_path"].as_str().unwrap());

    // Backdate `old_path` to 20 minutes ago, `fresh_path` to 5 minutes ago, plus a dead temp file.
    let now = SystemTime::now();
    let twenty_min_ago = now - Duration::from_secs(20 * 60);
    let five_min_ago = now - Duration::from_secs(5 * 60);
    fs::File::options()
        .write(true)
        .open(&old_path)
        .unwrap()
        .set_modified(twenty_min_ago)
        .unwrap();
    fs::File::options()
        .write(true)
        .open(&fresh_path)
        .unwrap()
        .set_modified(five_min_ago)
        .unwrap();
    let stale_tmp = home
        .views_dir()
        .join(".fatfish-view.424242.abcdef0123456789");
    fs::write(&stale_tmp, b"abandoned").unwrap();
    fs::File::options()
        .write(true)
        .open(&stale_tmp)
        .unwrap()
        .set_modified(twenty_min_ago)
        .unwrap();

    // Plant a symlink in `views/` pointing to an outside file with an old mtime.
    let victim = home.0.join("victim-outside.png");
    fs::write(&victim, b"precious-outside-data").unwrap();
    fs::File::options()
        .write(true)
        .open(&victim)
        .unwrap()
        .set_modified(twenty_min_ago)
        .unwrap();
    let sym = home.views_dir().join("outside-symlink.png");
    symlink(&victim, &sym).unwrap();

    // Running any CLI command sweeps expired views at startup!
    let status = home.run(&["recent", "--limit", "1"], "");
    assert_eq!(status.code, 0, "{status:?}");
    assert!(
        !old_path.exists(),
        "20-minute-old view file must be swept on CLI startup"
    );
    assert!(
        !stale_tmp.exists(),
        "20-minute-old .fatfish-view.* temp must be swept on CLI startup"
    );
    assert!(
        fresh_path.exists(),
        "5-minute-old view file must be kept by 15-minute TTL sweep"
    );
    assert!(
        victim.exists() && fs::read(&victim).unwrap() == b"precious-outside-data",
        "symlink target must never be modified or deleted"
    );
    assert!(fs::symlink_metadata(&sym).unwrap().file_type().is_symlink());

    // Reusing `fresh_path` via `show --id <fresh_id> --image` refreshes its mtime to now!
    let mtime_before = fs::symlink_metadata(&fresh_path)
        .unwrap()
        .modified()
        .unwrap();
    let reuse = home.run(&["show", "--id", &fresh_id, "--image"], "");
    assert_eq!(reuse.code, 0, "{reuse:?}");
    let mtime_after = fs::symlink_metadata(&fresh_path)
        .unwrap()
        .modified()
        .unwrap();
    assert!(
        mtime_after > mtime_before + Duration::from_secs(60),
        "reused cache view must refresh mtime: before={mtime_before:?} after={mtime_after:?}"
    );

    // Deterministic `sweep_expired_views_with_ttl` helper boundary check.
    assert_eq!(
        sweep_expired_views_with_ttl(
            &home.views_dir(),
            mtime_after + Duration::from_secs(10),
            Duration::from_secs(30)
        ),
        0
    );
    assert!(fresh_path.exists());

    // Inside a running `fatfish rpc` process, `"show_image"` sweeps newly-expired views too.
    let mut cmd = home.0.command();
    cmd.arg("--home")
        .arg(home.home_dir())
        .arg("rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |req: &str| -> Value {
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    // Backdate `fresh_path` to 20 minutes ago AFTER `rpc` started, then invoke `show_image`.
    fs::File::options()
        .write(true)
        .open(&fresh_path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(20 * 60))
        .unwrap();
    let rpc_res = call(&format!(
        r#"{{"id":1,"cmd":"show_image","item_id":"{rpc_id}"}}"#
    ));
    assert_eq!(rpc_res["ok"], true, "{rpc_res}");
    assert!(
        !fresh_path.exists(),
        "backdated view must be swept by rpc show_image"
    );
    assert!(
        PathBuf::from(rpc_res["result"]["image_path"].as_str().unwrap()).exists(),
        "requested rpc view must be materialized"
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
