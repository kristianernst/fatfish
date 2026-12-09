//! End-to-end synthetic integration proofs for appshots:
//! (a) `AXSecureTextField` +4 px `#080808` pixel redaction before OCR & encode
//! (b) Unified expanded `looks_secret` across AX and OCR text dropping BOTH text and image
//! (c) Pre-capture bundle & private-window denylist aborting BOTH text and image
//! (d) Zero-alloc WebP validator rejecting metadata/animation/oversized and storing clean WebP
//! (e) 512 MiB ring eviction utility U(i) preserving 100% pinned, thinning unpinned, keeping text, unlinking views
//! (f) Separate `window --images` consent, `[appshot]` context tag, safe `show --image` (`0600`/`0700`/xattr/no-symlink), atomic `forget` & 7d/30d expiry view unlink.

use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::common::{Run, TempHome as BaseTempHome, run_command};
use fatfish::appshot::webp::{synthetic_webp_vp8, synthetic_webp_vp8l, wrap_riff_chunks};
use fatfish::appshot::{
    AppshotInput, ImageInput, REDACT_RGBA, Rect, RgbaFrame, TiledDhash, WebpError, encode_base64,
    prepare_appshot, prepare_appshot_with_ocr, validate_webp,
};
use fatfish::clock::ManualClock;
use fatfish::engine::{AppshotStore, Brief, Engine, Paths, Query, Reader, Reads};
use serde_json::json;
use zeroize::Zeroizing;

struct TempHome(BaseTempHome);

impl TempHome {
    fn new(tag: &str) -> Self {
        Self(BaseTempHome::new(&format!("appshot-{tag}")))
    }

    fn home_dir(&self) -> PathBuf {
        self.0.home()
    }

    fn views_dir(&self) -> PathBuf {
        self.home_dir().join("cache/views")
    }

    fn run(&self, args: &[&str], stdin: &str) -> Run {
        let mut cmd = self.0.command();
        cmd.arg("--home")
            .arg(self.home_dir())
            .args(args)
            .env_clear()
            .env("HOME", self.0.root())
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "UTC");
        run_command(cmd, stdin, false)
    }
}

fn decode_png_rgba(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let (w, h) = (info.width, info.height);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        other => panic!("unexpected color type {other:?}"),
    };
    (rgba, w, h)
}

fn pixel_at(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * w + x) * 4) as usize;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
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
    // SAFETY: NUL-terminated paths and valid stack buffer with matching size; XATTR_NOFOLLOW avoids symlinks.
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

/// (a) AXSecureTextField rect (+4 px padded, clamped) painted `#080808` BEFORE OCR and
/// encode, verified pixel-by-pixel on the materialized stored PNG via `fatfish show --image`.
#[test]
fn criterion_a_secure_rect_painted_080808_before_ocr_and_verified_pixel_by_pixel() {
    let (w, h) = (80u32, 48u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        rgba.extend_from_slice(&[240, 30, 210, 255]); // Bright sentinel outside mask
    }

    // First verify pre-OCR ordering directly on prepare_appshot_with_ocr.
    let secure = Rect {
        x: 20,
        y: 12,
        width: 30,
        height: 10,
    };
    let edge = Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 4,
    };
    let mut ocr_saw_redacted = false;
    let prep = prepare_appshot_with_ocr(
        AppshotInput {
            app: "SyntheticLogin".into(),
            bundle_id: "dev.synthetic.login".into(),
            window_title: "Workspace Sign-in".into(),
            private_mode: false,
            ax_text: Zeroizing::new("Workspace Sign-in\nEnter account email".into()),
            ocr_text: None,
            reference: Some("ax-redaction-1".into()),
            pinned: false,
            image: ImageInput::RawRgba {
                frame: RgbaFrame {
                    width: w,
                    height: h,
                    pixels: Zeroizing::new(rgba.clone()),
                },
                original_width: w,
                original_height: h,
                pixels_per_unit: 2.0,
                secure_rects: vec![secure, edge],
            },
        },
        Some(|pixels: &[u8], pw: u32, ph: u32| {
            assert_eq!((pw, ph), (w, h));
            // Every pixel inside +4 px padded [16..54]x[8..26] and clamped [0..8]x[0..8] must be #080808.
            for y in 8..26u32 {
                for x in 16..54u32 {
                    assert_eq!(pixel_at(pixels, pw, x, y), REDACT_RGBA);
                }
            }
            for y in 0..8u32 {
                for x in 0..8u32 {
                    assert_eq!(pixel_at(pixels, pw, x, y), REDACT_RGBA);
                }
            }
            // Border pixels outside +4 px padding stay untouched.
            assert_eq!(pixel_at(pixels, pw, 15, 12), [240, 30, 210, 255]);
            assert_eq!(pixel_at(pixels, pw, 54, 12), [240, 30, 210, 255]);
            ocr_saw_redacted = true;
            Some("Visible button: Continue".into())
        }),
    )
    .unwrap();
    assert!(ocr_saw_redacted);
    assert!(
        prep.text
            .contains("## Visible screen text\nVisible button: Continue")
    );
    assert_eq!(
        prep.opaque_masks,
        vec![
            Rect {
                x: 16,
                y: 8,
                width: 38,
                height: 18
            },
            Rect {
                x: 0,
                y: 0,
                width: 8,
                height: 8
            },
        ]
    );

    // Now verify end-to-end through the fatfish CLI (`capture --image` -> `show --image`).
    let home = TempHome::new("redact");
    assert_eq!(home.run(&["init"], "").code, 0);
    assert_eq!(
        home.run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );

    let payload = json!({
        "v": 1,
        "app": "SyntheticEditor",
        "bundle": "dev.synthetic.editor",
        "window_title": "Settings — SyntheticEditor",
        "ax_text": "Settings — SyntheticEditor\nWorkspace region eu-west",
        "ocr_text": "Save Preferences",
        "image": {
            "mime_type": "raw/rgba",
            "width": w,
            "height": h,
            "original_width": w,
            "original_height": h,
            "pixels_per_unit": 2.0,
            "data_base64": encode_base64(&rgba),
            "secure_rects": [
                {"x": 20, "y": 12, "width": 30, "height": 10}
            ]
        }
    })
    .to_string();

    let cap = home.run(&["capture", "--image"], &payload);
    assert_eq!(cap.code, 0, "stderr={}", cap.err);
    let cap_json = cap.first_json();
    assert_eq!(cap_json["status"], "ok");
    assert_eq!(cap_json["image"], true);
    assert_eq!(cap_json["opaque_masks"], 1);
    let id = cap_json["id"].as_str().unwrap().to_owned();

    let shown = home.run(&["show", "--id", &id, "--image"], "");
    assert_eq!(shown.code, 0, "stderr={}", shown.err);
    let shown_json = shown.first_json();
    let img_path = PathBuf::from(shown_json["image_path"].as_str().unwrap());
    let stored_bytes = fs::read(&img_path).unwrap();
    let (decoded, dw, dh) = decode_png_rgba(&stored_bytes);
    assert_eq!((dw, dh), (w, h));
    for y in 8..26u32 {
        for x in 16..54u32 {
            assert_eq!(
                pixel_at(&decoded, dw, x, y),
                REDACT_RGBA,
                "leaked pixel at ({x},{y})"
            );
        }
    }
    assert_eq!(pixel_at(&decoded, dw, 15, 12), [240, 30, 210, 255]);
    assert_eq!(pixel_at(&decoded, dw, 70, 40), [240, 30, 210, 255]);
}

/// (b) Secret detected in AX OR OCR visible text (JWT, GitLab, npm, PyPI, .env KEY=secret)
/// drops BOTH text and image — zero bytes / zero rows stored!
#[test]
fn criterion_b_secrets_in_ax_or_ocr_drop_both_text_and_image() {
    let home = TempHome::new("secrets");
    assert_eq!(home.run(&["init"], "").code, 0);
    assert_eq!(
        home.run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );

    let clean_webp = encode_base64(&synthetic_webp_vp8l(320, 200));
    let secrets = [
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
        "glpat-AbCdEfGhIjKlMnOpQrSt",
        "npm_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
        "pypi-AgEIcHlwaS5vcmcCJDEyMzQ1Njc4LTkwYWItY2RlZi0xMjM0LTU2Nzg5MGFiY2RlZg",
        "DATABASE_SECRET=s3cr3tValue987654321",
    ];

    for (idx, secret) in secrets.iter().enumerate() {
        // 1) Secret in AX text.
        let ax_payload = json!({
            "v": 1,
            "app": "SyntheticTerm",
            "bundle": "dev.synthetic.term",
            "window_title": "Deploy",
            "ax_text": format!("Deploy log\n{secret}"),
            "ocr_text": "Clean visible status line",
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp,
                "original_width": 640,
                "original_height": 400
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &ax_payload);
        assert_eq!(res.code, 1, "AX secret #{idx} must be rejected");
        assert_eq!(res.first_json()["code"], "secret_detected");

        // 2) Secret in OCR visible screen text ONLY (AX text is benign).
        let ocr_payload = json!({
            "v": 1,
            "app": "SyntheticTerm",
            "bundle": "dev.synthetic.term",
            "window_title": "Deploy",
            "ax_text": "Deploy log\nAll checks clean",
            "ocr_text": format!("Printed on canvas: {secret}"),
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp,
                "original_width": 640,
                "original_height": 400
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &ocr_payload);
        assert_eq!(res.code, 1, "OCR secret #{idx} must be rejected");
        assert_eq!(res.first_json()["code"], "secret_detected");
    }

    // Zero observations stored in the journal!
    let recent = home.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert!(
        recent.out.trim().is_empty(),
        "expected 0 stored items, got {:?}",
        recent.out
    );
}

/// (c) Excluded bundle (`com.1password.1password`, Keychain, SecurityAgent, etc.) and
/// Private/Incognito browser windows abort BOTH text and image cleanly.
#[test]
fn criterion_c_excluded_bundles_and_private_windows_abort_completely() {
    let home = TempHome::new("denylist");
    assert_eq!(home.run(&["init"], "").code, 0);
    assert_eq!(
        home.run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );

    let clean_webp = encode_base64(&synthetic_webp_vp8l(320, 200));

    for bundle in [
        "com.1password.1password",
        "com.agilebits.onepassword7",
        "com.bitwarden.desktop",
        "com.apple.Passwords",
        "com.apple.keychainaccess",
        "com.apple.SecurityAgent",
        "org.keepassxc.keepassxc",
        "com.chase.banking",
    ] {
        let payload = json!({
            "v": 1,
            "app": "Vault",
            "bundle": bundle,
            "window_title": "Vault Items",
            "ax_text": "Vault Items\nBenign label",
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &payload);
        assert_eq!(res.code, 1, "bundle {bundle} must abort");
        assert_eq!(
            res.first_json()["code"],
            "appshot_excluded_app",
            "bundle {bundle}"
        );
    }

    for (bundle, title, private_mode) in [
        ("com.apple.Safari", "Docs — Private Browsing", false),
        ("com.google.Chrome", "Search - Incognito", false),
        (
            "org.mozilla.firefox",
            "Mozilla Firefox (Private Browsing)",
            false,
        ),
        ("com.microsoft.edgemac", "Portal [InPrivate]", false),
        ("com.apple.Safari", "Regular Title", true),
    ] {
        let payload = json!({
            "v": 1,
            "app": "Browser",
            "bundle": bundle,
            "window_title": title,
            "private_mode": private_mode,
            "ax_text": "Regular page text",
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &payload);
        assert_eq!(res.code, 1, "private window {bundle} / {title} must abort");
        assert_eq!(res.first_json()["code"], "appshot_private_window");
    }

    let recent = home.run(&["recent"], "");
    assert_eq!(recent.code, 0);
    assert!(recent.out.trim().is_empty(), "zero rows must be stored");
}

/// (d) Zero-alloc WebP validator rejects `EXIF`, `XMP `, `ICCP`, `ANIM`, oversized dims,
/// and accepts clean stripped WebP (including 5K Retina original metadata downscaled <= 1568 px).
#[test]
fn criterion_d_webp_validator_rejects_bad_containers_and_stores_clean_webp() {
    let home = TempHome::new("webp");
    assert_eq!(home.run(&["init"], "").code, 0);
    assert_eq!(
        home.run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );

    let vp8_body = [0x10, 0x00, 0x00, 0x9D, 0x01, 0x2A, 0x40, 0x01, 0xF0, 0x00]; // 320x240
    let vp8x_clean = [0x00u8, 0, 0, 0, 0x3F, 0x01, 0x00, 0xEF, 0x00, 0x00];

    let bad_webps: Vec<(&str, Vec<u8>)> = vec![
        (
            "EXIF",
            wrap_riff_chunks(&[
                (b"VP8X", &vp8x_clean),
                (b"VP8 ", &vp8_body),
                (b"EXIF", b"camera-serial"),
            ]),
        ),
        (
            "XMP",
            wrap_riff_chunks(&[
                (b"VP8X", &vp8x_clean),
                (b"VP8 ", &vp8_body),
                (b"XMP ", b"<xmp/>"),
            ]),
        ),
        (
            "ICCP",
            wrap_riff_chunks(&[
                (b"VP8X", &vp8x_clean),
                (b"VP8 ", &vp8_body),
                (b"ICCP", b"display-profile"),
            ]),
        ),
        (
            "ANIM",
            wrap_riff_chunks(&[(b"VP8X", &vp8x_clean), (b"ANIM", &[0; 6])]),
        ),
        ("oversized-1569", synthetic_webp_vp8l(1569, 900)),
    ];

    for (label, bytes) in &bad_webps {
        assert!(validate_webp(bytes).is_err(), "{label} must fail validator");
        let payload = json!({
            "v": 1,
            "app": "SyntheticBrowser",
            "bundle": "dev.synthetic.browser",
            "window_title": "Spec",
            "ax_text": format!("Spec window {label}"),
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": []
            },
            "image": {
                "mime_type": "image/webp",
                "data_base64": encode_base64(bytes)
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &payload);
        assert_eq!(res.code, 1, "{label} must be rejected by CLI");
        assert_eq!(res.first_json()["code"], "invalid_image", "{label}");
    }
    assert_eq!(
        validate_webp(&synthetic_webp_vp8(1600, 900)),
        Err(WebpError::DimensionsOutOfRange)
    );

    // Clean Retina 5K original (5120x2880 = 14.7M px <= 33.17M px) scaled to 1568x882 WebP.
    let good_webp = synthetic_webp_vp8(1568, 882);
    assert!(validate_webp(&good_webp).is_ok());
    let payload = json!({
        "v": 1,
        "app": "SyntheticFigma",
        "bundle": "dev.synthetic.figma",
        "window_title": "Design Tokens",
        "ax_text": "Design Tokens\nSPACE cool gray canvas",
        "ocr_text": "Primary CTA #1E2430",
        "image": {
            "mime_type": "image/webp",
            "data_base64": encode_base64(&good_webp),
            "original_width": 5120,
            "original_height": 2880,
            "pixels_per_unit": 2.0
        }
    })
    .to_string();
    let res = home.run(&["capture", "--image"], &payload);
    assert_eq!(res.code, 0, "stderr={}", res.err);
    let cap_json = res.first_json();
    assert_eq!(cap_json["status"], "ok");
    assert_eq!(cap_json["mime_type"], "image/webp");
    assert_eq!(cap_json["width"], 1568);
    assert_eq!(cap_json["height"], 882);
    let id = cap_json["id"].as_str().unwrap();

    let shown = home.run(&["show", "--id", id, "--image"], "");
    assert_eq!(shown.code, 0, "stderr={}", shown.err);
    let shown_json = shown.first_json();
    assert_eq!(shown_json["mime_type"], "image/webp");
    assert_eq!(shown_json["width"], 1568);
    assert_eq!(shown_json["height"], 882);
    let materialized = fs::read(shown_json["image_path"].as_str().unwrap()).unwrap();
    assert_eq!(materialized, good_webp);
}

/// (f) Ring eviction utility U(i) through Engine/Journal: preserves 100% pinned images,
/// thins unpinned burst logarithmically, keeps observation + text intact, and unlinks
/// evicted `views/<id>.*` files from disk.
#[test]
fn criterion_f_ring_eviction_preserves_pinned_keeps_text_and_unlinks_views() {
    let home = TempHome::new("ring");
    let paths = Paths::under(&home.home_dir()).unwrap();
    let clock = Rc::new(ManualClock::new(1_760_000_000_000_000_000));
    Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
    engine.set_window_images(true).unwrap();

    // Build distinct synthetic valid WebPs (~4 KiB each) so each frame has its own
    // content-addressed payload row in SQLite and ring quota cleanly triggers eviction.
    let make_webp_4k = |seed: u8| {
        let mut vp8_chunk = vec![0x10, 0x00, 0x00, 0x9D, 0x01, 0x2A, 0x40, 0x01, 0xF0, 0x00];
        vp8_chunk.resize(4096, 0x42 ^ seed);
        wrap_riff_chunks(&[(b"VP8 ", &vp8_chunk)])
    };
    let one_size = make_webp_4k(0).len() as u64;

    // Set a huge cap while inserting 12 items, then enforce a tight cap via evict_image_ring.
    engine.set_image_ring_cap(u64::MAX);
    let mut ids = Vec::new();
    for i in 0..12u32 {
        clock.advance(5_000_000_000); // 5s apart
        let mut rgba = vec![24u8; 64 * 64 * 4];
        for px in rgba.chunks_exact_mut(4).take((i as usize + 1) * 160) {
            px.copy_from_slice(&[200, 200, 200, 255]);
        }
        let dhash = TiledDhash::from_rgba(&rgba, 64, 64).unwrap();
        let pinned = i == 1 || i == 4; // Pin two older frames!
        let prep = prepare_appshot(AppshotInput {
            app: "SyntheticIDE".into(),
            bundle_id: "dev.synthetic.ide".into(),
            window_title: format!("Module {i}"),
            private_mode: false,
            ax_text: Zeroizing::new(format!(
                "Module {i}\nring eviction synthetic marker item_{i}"
            )),
            ocr_text: None,
            reference: Some(format!("ring-shot-{i:02}")),
            pinned,
            image: ImageInput::Encoded {
                mime_type: "image/webp".into(),
                bytes: Zeroizing::new(make_webp_4k(i as u8)),
                original_width: 640,
                original_height: 480,
                pixels_per_unit: 2.0,
                secure_rects: vec![],
                opaque_masks: vec![],
                tiled_dhash: Some(dhash),
            },
        })
        .unwrap();
        let AppshotStore::Paired(id) = engine.store_appshot(&prep, false).unwrap() else {
            panic!("expected paired appshot");
        };
        // Materialize view file for every item so we verify eviction unlinks evicted views!
        let view = engine.materialize_image(&id, &paths.views, None).unwrap();
        assert!(view.path.exists());
        ids.push((i, pinned, id, view.path));
    }

    // Cap unpinned ring quota to 5 images (2 pinned preserved + 5 unpinned kept -> 5 evicted).
    let evicted = engine.evict_image_ring(one_size * 5).unwrap();
    assert_eq!(
        evicted.len(),
        5,
        "expected 5 evicted unpinned images, got {evicted:?}"
    );

    for (i, pinned, id, view_path) in &ids {
        // Every single observation's TEXT stays intact and searchable!
        let shown = engine.show(id).unwrap();
        assert!(
            shown.snippet.contains(&format!("item_{i}")),
            "eviction must preserve observation text for item_{i}"
        );
        if *pinned {
            assert!(
                !evicted.contains(id),
                "pinned item {i} ({id}) must NEVER be evicted"
            );
            assert!(engine.show_image(id).is_ok());
            assert!(view_path.exists(), "pinned view file must remain on disk");
        } else if evicted.contains(id) {
            assert_eq!(engine.show_image(id).err().unwrap().code, "image_not_found");
            assert!(
                !view_path.exists(),
                "evicted view file {} must be unlinked",
                view_path.display()
            );
        } else {
            assert!(engine.show_image(id).is_ok());
            assert!(view_path.exists());
        }
    }
}

/// (g) Separate `window --images` consent (default-deny), `[appshot]` context tag,
/// safe `show --image` (`0700` dir, `0600` file, Time-Machine xattr, symlink & existing-file
/// refusal), revoking pixels keeps text-only window capture, and atomic `forget` + 7d/30d
/// expiry view cleanup.
#[test]
fn criterion_g_consent_context_tag_safe_show_image_and_atomic_forget_expiry() {
    let home = TempHome::new("lifecycle");
    assert_eq!(home.run(&["init"], "").code, 0);

    // 1. Default-deny: enabling `window` alone allows text-only capture, refuses `--image`.
    assert_eq!(home.run(&["source", "enable", "window"], "").code, 0);
    let status_no_img = home.run(&["status"], "").first_json();
    assert!(status_no_img["sources"][0].get("images_enabled").is_none());

    let text_window = json!({
        "v": 1,
        "app": "SyntheticNotes",
        "nodes": [
            {"depth": 0, "role": "AXWindow", "title": "Architecture Plan"},
            {"depth": 1, "role": "AXStaticText", "value": "Text-only window capture works"}
        ]
    })
    .to_string();
    let cap_text = home.run(&["capture"], &text_window);
    assert_eq!(cap_text.code, 0, "stderr={}", cap_text.err);

    let webp = synthetic_webp_vp8l(320, 200);
    let img_payload = json!({
        "v": 1,
        "app": "SyntheticDesign",
        "bundle": "dev.synthetic.design",
        "window_title": "Architecture Canvas",
        "ax_text": "Architecture Canvas\nPaired appshot diagram layout",
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [
                {"t": "Architecture Canvas", "c": 1.0}
            ]
        },
        "image": {
            "mime_type": "image/webp",
            "data_base64": encode_base64(&webp),
            "original_width": 640,
            "original_height": 400
        }
    })
    .to_string();
    let denied = home.run(&["capture", "--image"], &img_payload);
    assert_eq!(denied.code, 1);
    assert_eq!(denied.first_json()["code"], "window_images_disabled");

    // Bad usage: `--images` on non-window or pause/resume exits 64.
    assert_eq!(
        home.run(&["source", "enable", "notes", "--images"], "")
            .code,
        64
    );
    assert_eq!(
        home.run(&["source", "pause", "window", "--images"], "")
            .code,
        64
    );

    // 2. Enable `window --images`: status reports it, paired capture succeeds.
    let enable_img = home.run(&["source", "enable", "window", "--images"], "");
    assert_eq!(enable_img.code, 0, "stderr={}", enable_img.err);
    assert_eq!(enable_img.first_json()["images"], true);
    let status_img = home.run(&["status"], "").first_json();
    assert_eq!(status_img["sources"][0]["images_enabled"], true);

    let cap_img = home.run(&["capture", "--image"], &img_payload);
    assert_eq!(cap_img.code, 0, "stderr={}", cap_img.err);
    let img_id = cap_img.first_json()["id"].as_str().unwrap().to_owned();

    // 3. `fatfish context` tags appshot-backed items with `[appshot]`, keeps text-only untagged.
    let ctx = home.run(&["context", "architecture", "--budget", "800"], "");
    assert_eq!(ctx.code, 0, "stderr={}", ctx.err);
    let appshot_lines: Vec<_> = ctx
        .out
        .lines()
        .filter(|l| l.contains("[appshot]"))
        .collect();
    let text_only_lines: Vec<_> = ctx
        .out
        .lines()
        .filter(|l| l.contains("Text-only window capture works"))
        .collect();
    assert_eq!(appshot_lines.len(), 1, "context output:\n{}", ctx.out);
    assert!(appshot_lines[0].contains("Architecture Canvas"));
    assert_eq!(text_only_lines.len(), 1, "context output:\n{}", ctx.out);
    assert!(!text_only_lines[0].contains("[appshot]"));

    // 4. `show --image`: 0700 views dir, 0600 file, Time Machine xattr, refuses existing/symlink --out.
    assert_eq!(
        home.run(&["show", "--id", &img_id, "--out", "/tmp/x.webp"], "")
            .code,
        64
    );
    let shown = home.run(&["show", "--id", &img_id, "--image"], "");
    assert_eq!(shown.code, 0, "stderr={}", shown.err);
    let view_path = PathBuf::from(shown.first_json()["image_path"].as_str().unwrap());
    assert!(view_path.starts_with(home.views_dir()));
    assert_eq!(
        fs::metadata(home.views_dir()).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::metadata(&view_path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&view_path).unwrap(), webp);
    #[cfg(target_os = "macos")]
    {
        assert!(has_backup_exclude_xattr(&home.views_dir()));
        assert!(has_backup_exclude_xattr(&view_path));
    }

    // Refuses clobbering an existing file on `--out`.
    let existing_out = home.0.join("keep-me.webp");
    fs::write(&existing_out, b"precious").unwrap();
    let clobber = home.run(
        &[
            "show",
            "--id",
            &img_id,
            "--image",
            "--out",
            existing_out.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(clobber.code, 1);
    assert_eq!(clobber.first_json()["code"], "view_exists");
    assert_eq!(fs::read(&existing_out).unwrap(), b"precious");

    // Refuses writing through a symlink on `--out`.
    let symlink_target = home.0.join("victim.txt");
    let symlink_out = home.0.join("link.webp");
    symlink(&symlink_target, &symlink_out).unwrap();
    let sym = home.run(
        &[
            "show",
            "--id",
            &img_id,
            "--image",
            "--out",
            symlink_out.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(sym.code, 1);
    assert_eq!(sym.first_json()["code"], "view_unsafe");
    assert!(!symlink_target.exists());

    // Fresh `--out` succeeds with 0600 permissions.
    let fresh_out = home.0.join("fresh.webp");
    let out_ok = home.run(
        &[
            "show",
            "--id",
            &img_id,
            "--image",
            "--out",
            fresh_out.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(out_ok.code, 0, "stderr={}", out_ok.err);
    assert_eq!(fs::metadata(&fresh_out).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&fresh_out).unwrap(), webp);

    // 5. Revoking pixels (`source disable window --images`) refuses pixels while keeping text-only!
    let dis = home.run(&["source", "disable", "window", "--images"], "");
    assert_eq!(dis.code, 0, "stderr={}", dis.err);
    assert_eq!(dis.first_json()["images"], false);
    assert_eq!(
        home.run(&["capture", "--image"], &img_payload).first_json()["code"],
        "window_images_disabled"
    );
    assert_eq!(home.run(&["capture"], &text_window).code, 0);

    // 6. `forget --id` deletes the observation AND atomically unlinks `views/<id>.webp`!
    assert!(view_path.exists());
    let forgot = home.run(&["forget", "--id", &img_id], "");
    assert_eq!(forgot.code, 0, "stderr={}", forgot.err);
    assert_eq!(forgot.first_json()["forgotten"], 1);
    assert!(
        !view_path.exists(),
        "forget must unlink materialized view {}",
        view_path.display()
    );

    // 7. 7-day image expiry vs 30-day text retention + view unlink on expiry.
    let exp_home = TempHome::new("expiry");
    let paths = Paths::under(&exp_home.home_dir()).unwrap();
    let day_ns: u64 = 86_400 * 1_000_000_000;
    let clock = Rc::new(ManualClock::new(1_760_000_000 * 1_000_000_000));
    Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&paths, clock.clone(), Duration::ZERO).unwrap();
    engine.set_window_images(true).unwrap();

    let prep = prepare_appshot(AppshotInput {
        app: "SyntheticCanvas".into(),
        bundle_id: "dev.synthetic.canvas".into(),
        window_title: "Sprint Roadmap".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Sprint Roadmap\nMilestone timeline stays 30 days".into()),
        ocr_text: None,
        reference: Some("expiry-shot-1".into()),
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/webp".into(),
            bytes: Zeroizing::new(webp),
            original_width: 640,
            original_height: 400,
            pixels_per_unit: 2.0,
            secure_rects: vec![],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    })
    .unwrap();
    let AppshotStore::Paired(exp_id) = engine.store_appshot(&prep, false).unwrap() else {
        panic!("expected paired store");
    };
    let view = engine
        .materialize_image(&exp_id, &paths.views, None)
        .unwrap();
    assert!(view.path.exists());
    assert!(
        engine
            .context("roadmap", &Brief::default())
            .unwrap()
            .contains("[appshot]")
    );
    drop(engine);

    // Advance 8 days -> image expires (7d cap), view unlinked, [appshot] tag gone, text stays!
    clock.advance(8 * day_ns);
    let reader = Reader::open(&paths, clock.clone(), Duration::ZERO).unwrap();
    assert!(
        !view.path.exists(),
        "7-day image expiry must unlink materialized view"
    );
    assert_eq!(
        reader.show_image(&exp_id).err().unwrap().code,
        "image_not_found"
    );
    let still_text = reader.show(&exp_id).unwrap();
    assert!(
        still_text
            .snippet
            .contains("Milestone timeline stays 30 days")
    );
    let ctx_after = reader.context("roadmap", &Brief::default()).unwrap();
    assert!(ctx_after.contains("Sprint Roadmap"));
    assert!(!ctx_after.contains("[appshot]"));
    drop(reader);

    // Advance another 23 days (31 days total) -> observation text expires too.
    clock.advance(23 * day_ns);
    let reader = Reader::open(&paths, clock, Duration::ZERO).unwrap();
    assert_eq!(reader.show(&exp_id).err().unwrap().code, "not_found");
    assert!(reader.recent(&Query::default()).unwrap().is_empty());
}

#[test]
fn security_and_edge_regressions() {
    use fatfish::appshot::{
        AppshotInput, ImageInput, MAX_OPAQUE_MASKS, MAX_PNG_BYTES, REDACT_RGBA, Rect,
        check_window_exclusion, encode_base64, encode_stripped_png, parse_capture_json,
        prepare_appshot,
    };
    use fatfish::engine::{AppshotStore, Ask, Engine, Paths, Reader, looks_secret};
    use fatfish::ids::Feeder;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;
    use std::time::Duration;
    use zeroize::Zeroizing;

    // Secret in secondary split pane (dropped by Window::parse) must be rejected BEFORE storage.
    let mut small_png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut small_png, 32, 32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&vec![120u8; 32 * 32 * 4]).unwrap();
    }
    let b64_small = encode_base64(&small_png);
    let split_pane_json = serde_json::json!({
        "v": 1,
        "app": "Visual Studio Code",
        "bundle": "com.microsoft.VSCode",
        "window_title": "main.rs — fatfish",
        "nodes": [
            {"depth": 0, "role": "AXWindow", "title": "main.rs — fatfish"},
            {"depth": 2, "role": "AXTextArea", "value": "fn main() { println!(\"benign primary pane with enough text to be larger than secondary split pane\"); }\n".repeat(4)},
            {"depth": 2, "role": "AXTextArea", "value": "GITHUB_TOKEN=ghp_1234567890abcdef1234567890abcdef1234\n"}
        ],
        "image": {
            "mime_type": "image/png",
            "data_base64": b64_small,
            "original_width": 32,
            "original_height": 32
        }
    });
    let Err(err) = parse_capture_json(split_pane_json.to_string().as_bytes()) else {
        panic!("secondary split pane secret must be rejected");
    };
    assert_eq!(err.code, "secret_detected");

    // 16-bit RGBA PNG must strip to 8-bit and redact exact coordinates without 2x offset shift.
    let (w16, h16) = (40u32, 20u32);
    let mut rgba16 = Vec::with_capacity((w16 * h16 * 8) as usize);
    for y in 0..h16 {
        for x in 0..w16 {
            let in_secret = (4..8).contains(&x) && (2..4).contains(&y);
            let (r, g, b, a): (u16, u16, u16, u16) = if in_secret {
                (0, 0xFEFE, 0, 0xFFFF)
            } else {
                (0x4040, 0x4040, 0x4040, 0xFFFF)
            };
            rgba16.extend_from_slice(&r.to_be_bytes());
            rgba16.extend_from_slice(&g.to_be_bytes());
            rgba16.extend_from_slice(&b.to_be_bytes());
            rgba16.extend_from_slice(&a.to_be_bytes());
        }
    }
    let mut png16 = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png16, w16, h16);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Sixteen);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&rgba16).unwrap();
    }
    let prep16 = prepare_appshot(AppshotInput {
        app: "Synthetic16".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "16-bit test".into(),
        private_mode: false,
        ax_text: Zeroizing::new("16-bit safe label".into()),
        ocr_text: None,
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(png16),
            original_width: w16,
            original_height: h16,
            pixels_per_unit: 1.0,
            secure_rects: vec![Rect {
                x: 4,
                y: 2,
                width: 4,
                height: 2,
            }],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    })
    .unwrap();
    let dec = png::Decoder::new(std::io::Cursor::new(prep16.image_bytes.as_slice()));
    let mut reader16 = dec.read_info().unwrap();
    let mut out16 = vec![0u8; reader16.output_buffer_size().unwrap()];
    let frame16 = reader16.next_frame(&mut out16).unwrap();
    assert_eq!(frame16.bit_depth, png::BitDepth::Eight);
    for px in out16[..frame16.buffer_size()].chunks_exact(4) {
        assert_ne!(px[1], 0xFE, "16-bit secret pixel leaked unredacted!");
    }
    let mask_off = (3 * w16 as usize + 5) * 4;
    assert_eq!(&out16[mask_off..mask_off + 4], &REDACT_RGBA);

    // Tor Browser, Safari "— Private", Brave "(Private)", and localized private titles.
    assert!(
        check_window_exclusion(
            "org.torproject.torbrowser",
            "DuckDuckGo — Tor Browser",
            false
        )
        .is_some()
    );
    assert!(check_window_exclusion("com.apple.Safari", "Docs — Private", false).is_some());
    assert!(check_window_exclusion("com.brave.Browser", "Page (Private)", false).is_some());
    assert!(check_window_exclusion("com.google.Chrome", "Docs - Modo Incógnito", false).is_some());
    assert!(
        check_window_exclusion("org.mozilla.firefox", "Page — Navigation Privée", false).is_some()
    );
    assert!(
        check_window_exclusion("com.google.Chrome", "Seite — Privates Surfen", false).is_some()
    );

    // Unpainted spoofed opaque_masks on <=1568px PNG must be rejected; >128 masks union-merge.
    let mut red_rgba = vec![0u8; 64 * 64 * 4];
    for px in red_rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[255, 0, 0, 255]);
    }
    let red_png = encode_stripped_png(&red_rgba, 64, 64).unwrap();
    let spoof = prepare_appshot(AppshotInput {
        app: "SpoofApp".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "Spoof".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Spoof test".into()),
        ocr_text: None,
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(red_png.clone()),
            original_width: 64,
            original_height: 64,
            pixels_per_unit: 1.0,
            secure_rects: vec![],
            opaque_masks: vec![Rect {
                x: 10,
                y: 10,
                width: 20,
                height: 20,
            }],
            tiled_dhash: None,
        },
    });
    assert_eq!(spoof.err().unwrap().code, "invalid_image");

    let many_rects: Vec<Rect> = (0..140u32)
        .map(|i| Rect {
            x: (i % 16) * 4,
            y: (i / 16) * 4,
            width: 2,
            height: 2,
        })
        .collect();
    let merged = prepare_appshot(AppshotInput {
        app: "ManyMasks".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "Many".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Many secure fields".into()),
        ocr_text: None,
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(red_png),
            original_width: 64,
            original_height: 64,
            pixels_per_unit: 1.0,
            secure_rects: many_rects,
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    })
    .unwrap();
    assert_eq!(merged.opaque_masks.len(), MAX_OPAQUE_MASKS);

    // >4 MiB PNG rejected in prepare_appshot up front.
    let huge_png = vec![0u8; MAX_PNG_BYTES + 1];
    let over = prepare_appshot(AppshotInput {
        app: "Huge".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "Huge".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Huge png".into()),
        ocr_text: None,
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(huge_png),
            original_width: 64,
            original_height: 64,
            pixels_per_unit: 1.0,
            secure_rects: vec![],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    });
    assert_eq!(over.err().unwrap().code, "invalid_image");

    // ax_text > 32 KiB rejected even when OCR is non-empty.
    let big_ax = prepare_appshot(AppshotInput {
        app: "BigAx".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "Big".into(),
        private_mode: false,
        ax_text: Zeroizing::new("a".repeat(32 * 1024 + 10)),
        ocr_text: Some(Zeroizing::new("tiny ocr".into())),
        reference: None,
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(small_png.clone()),
            original_width: 32,
            original_height: 32,
            pixels_per_unit: 1.0,
            secure_rects: vec![],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    });
    assert_eq!(big_ax.err().unwrap().code, "text_too_large");

    // OCR gutter line-numbered spaced .env & AWS ASIA tokens detected.
    assert!(looks_secret("12 API_KEY = supersecret99"));
    assert!(looks_secret("42: SECRET_TOKEN = abcdef1234567890"));
    assert!(looks_secret("aws_key=ASIA1234567890ABCDEF"));

    // source disable window must also revoke window_images so re-enabling window stays text-only.
    let consent_home = TempHome::new("consent-resurrect");
    let cpaths = Paths::under(&consent_home.home_dir()).unwrap();
    let clock = Rc::new(ManualClock::new(1_760_000_000 * 1_000_000_000));
    Engine::init(&cpaths, clock.clone(), Duration::ZERO).unwrap();
    let mut eng = Engine::open(&cpaths, clock.clone(), Duration::ZERO).unwrap();
    eng.set_window_images(true).unwrap();
    assert!(eng.window_images_enabled().unwrap());
    eng.set_source(Feeder::Window, Ask::Disable).unwrap();
    eng.set_source(Feeder::Window, Ask::Enable).unwrap();
    assert!(
        !eng.window_images_enabled().unwrap(),
        "re-enabling window without --images must not resurrect pixel consent"
    );

    // Symlinked / world-writable parent <cache> dir rejected with view_unsafe.
    eng.set_window_images(true).unwrap();
    let prep = prepare_appshot(AppshotInput {
        app: "SafeApp".into(),
        bundle_id: "dev.synthetic.app".into(),
        window_title: "Safe".into(),
        private_mode: false,
        ax_text: Zeroizing::new("Safe appshot text".into()),
        ocr_text: None,
        reference: Some("symlink-test".into()),
        pinned: false,
        image: ImageInput::Encoded {
            mime_type: "image/png".into(),
            bytes: Zeroizing::new(small_png),
            original_width: 32,
            original_height: 32,
            pixels_per_unit: 1.0,
            secure_rects: vec![],
            opaque_masks: vec![],
            tiled_dhash: None,
        },
    })
    .unwrap();
    let AppshotStore::Paired(obs_id) = eng.store_appshot(&prep, false).unwrap() else {
        panic!("expected paired store");
    };
    drop(eng);

    let world_dir = consent_home.home_dir().join("world_0777");
    std::fs::create_dir_all(&world_dir).unwrap();
    std::fs::set_permissions(&world_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let cache_parent = cpaths.views.parent().unwrap();
    let _ = std::fs::remove_dir_all(cache_parent);
    std::os::unix::fs::symlink(&world_dir, cache_parent).unwrap();

    let reader = Reader::open(&cpaths, clock, Duration::ZERO).unwrap();
    let sym_err = reader
        .materialize_image(&obs_id, &cpaths.views, None)
        .expect_err("symlinked parent cache dir must fail");
    assert_eq!(sym_err.code, "view_unsafe");
    assert!(
        !world_dir.join("views").exists(),
        "must never create views dir through symlinked cache parent"
    );
}

/// Wave 7A end-to-end integration tests:
/// 1. Raw-AX bigram dedup prevents sidebars dropped by `lens.rs` from leaking back via OCR,
///    and emits NO `## Visible screen text` heading when zero OCR lines survive.
/// 2. Canvas-only fixture (empty AX, text only in OCR) stores filtered OCR lines under
///    `## Visible screen text`, dropping icon-glyph junk (`"8Z:tL"`, `"D B <>"`) and `< 0.5`.
/// 3. Secret split across two OCR lines is caught by the no-separator join and drops BOTH
///    text and pixels (`secret_detected`).
/// 4. Missing `ocr` or `ocr.status != "ok"` (`"timeout"`, `"failed"`, `"too_large"`) stores
///    text-only with `"image": false, "image_dropped": "ocr_required"` (0 image bytes stored).
/// 5. Pre-supplied `tiled_dhash_base64` with stripped PNG skips `decode_png_rgba` and still
///    rejects PNGs carrying `eXIf` / `tEXt` / `iCCP` chunks.
#[test]
fn wave7a_structured_ocr_raw_ax_dedup_fail_closed_gate_and_fast_png() {
    use fatfish::appshot::{ParsedCapture, encode_stripped_png, parse_capture_payload};

    let home = TempHome::new("w7a-ocr");
    assert_eq!(home.run(&["init"], "").code, 0);
    assert_eq!(
        home.run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );

    let clean_webp = encode_base64(&synthetic_webp_vp8l(320, 200));

    // 1. Raw AX covers all visible text (including a Slack sidebar dropped by `lens.rs`!):
    //    stores image with NO `## Visible screen text` section and NEVER leaks sidebar text.
    let slack_payload = json!({
        "v": 1,
        "app": "Slack",
        "bundle": "com.tinyspeck.slackmacgap",
        "window_title": "general (Channel) - Acme - Slack",
        "nodes": [
            {"depth": 0, "role": "AXWindow", "title": "general (Channel) - Acme - Slack"},
            {"depth": 1, "role": "AXGroup"},
            {"depth": 2, "role": "AXWebArea", "title": "general (Channel) - Acme - Slack"},
            {"depth": 3, "role": "AXOutline", "description": "Channels and direct messages"},
            {"depth": 4, "role": "AXRow"},
            {"depth": 5, "role": "AXStaticText", "value": "Quarterly compensation review"},
            {"depth": 4, "role": "AXRow"},
            {"depth": 5, "role": "AXStaticText", "value": "Private hiring pipeline"},
            {"depth": 3, "role": "AXGroup"},
            {"depth": 4, "role": "AXHeading"},
            {"depth": 5, "role": "AXStaticText", "value": "general"},
            {"depth": 4, "role": "AXList"},
            {"depth": 5, "role": "AXGroup"},
            {"depth": 6, "role": "AXStaticText", "value": "Ada Lovelace"},
            {"depth": 6, "role": "AXStaticText", "value": "Ship the lens table today?"}
        ],
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [
                {"t": "Quarterly compensation review", "c": 1.0},
                {"t": "Quarterly compensation rev…", "c": 0.96},
                {"t": "Private hiring pipeline", "c": 1.0},
                {"t": "Ship the lens table today?", "c": 1.0},
                {"t": "8Z:tL", "c": 1.0},
                {"t": "D B <>", "c": 1.0},
                {"t": "Blurry ghost artifact", "c": 0.35}
            ]
        },
        "image": {
            "mime_type": "image/webp",
            "data_base64": clean_webp,
            "original_width": 640,
            "original_height": 400
        }
    })
    .to_string();
    let cap_slack = home.run(&["capture", "--image"], &slack_payload);
    assert_eq!(cap_slack.code, 0, "stderr={}", cap_slack.err);
    let slack_json = cap_slack.first_json();
    assert_eq!(slack_json["status"], "ok");
    assert_eq!(slack_json["image"], true);
    let slack_id = slack_json["id"].as_str().unwrap().to_owned();
    let shown_slack = home.run(&["show", "--id", &slack_id], "");
    assert_eq!(shown_slack.code, 0, "stderr={}", shown_slack.err);
    let slack_text = shown_slack.first_json()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        slack_text.contains("Ship the lens table today?"),
        "{slack_text}"
    );
    assert!(
        !slack_text.contains("## Visible screen text"),
        "expected no OCR section when raw AX covers all text: {slack_text}"
    );
    assert!(
        !slack_text.contains("Quarterly compensation") && !slack_text.contains("Private hiring"),
        "dropped sidebar must NEVER leak back via OCR: {slack_text}"
    );

    // 2. Canvas-only fixture (empty AX, text only in OCR) stores filtered OCR lines under
    //    `## Visible screen text`, dropping icon-glyph junk and low-confidence lines.
    let canvas_payload = json!({
        "v": 1,
        "app": "Figma",
        "bundle": "com.figma.Desktop",
        "window_title": "",
        "nodes": [],
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [
                {"t": "Keep Apple Pay above the card form", "c": 1.0},
                {"t": "8Z:tL", "c": 1.0},
                {"t": "D B <>", "c": 1.0},
                {"t": "Low confidence noise line", "c": 0.45},
                {"t": "Primary checkout button", "c": 0.92}
            ]
        },
        "image": {
            "mime_type": "image/webp",
            "data_base64": clean_webp,
            "original_width": 640,
            "original_height": 400
        }
    })
    .to_string();
    let cap_canvas = home.run(&["capture", "--image"], &canvas_payload);
    assert_eq!(cap_canvas.code, 0, "stderr={}", cap_canvas.err);
    let canvas_json = cap_canvas.first_json();
    assert_eq!(canvas_json["status"], "ok");
    assert_eq!(canvas_json["image"], true);
    let canvas_id = canvas_json["id"].as_str().unwrap().to_owned();
    let shown_canvas = home.run(&["show", "--id", &canvas_id], "");
    assert_eq!(shown_canvas.code, 0, "stderr={}", shown_canvas.err);
    assert_eq!(
        shown_canvas.first_json()["text"].as_str().unwrap(),
        "## Visible screen text\nKeep Apple Pay above the card form\nPrimary checkout button"
    );

    // 3. Secret split across two OCR lines drops BOTH text and pixels (`secret_detected`).
    let secret_home = TempHome::new("w7a-wrapped-secret");
    assert_eq!(secret_home.run(&["init"], "").code, 0);
    assert_eq!(
        secret_home
            .run(&["source", "enable", "window", "--images"], "")
            .code,
        0
    );
    for (label, line1, line2) in [
        (
            "prefix-split",
            "sk-ant-",
            "api03-AbCdEfGhIjKlMnOpQrStUvWx012345",
        ),
        (
            "token-split",
            "sk-ant-api03-",
            "AbCdEfGhIjKlMnOpQrStUvWx0123456789",
        ),
        (
            "openai-length-split",
            "sk-proj-AbCdEf",
            "GhIjKlMnOpQrStUvWx0123456789",
        ),
    ] {
        let wrapped_secret = json!({
            "v": 1,
            "app": "SyntheticTerm",
            "bundle": "dev.synthetic.term",
            "window_title": "Terminal",
            "ax_text": "Terminal\nBenign shell prompt",
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": [
                    {"t": line1, "c": 0.95},
                    {"t": line2, "c": 0.95}
                ]
            },
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp,
                "original_width": 640,
                "original_height": 400
            }
        })
        .to_string();
        let res = secret_home.run(&["capture", "--image"], &wrapped_secret);
        assert_eq!(res.code, 1, "{label}: wrapped OCR secret must fail closed");
        assert_eq!(res.first_json()["code"], "secret_detected", "{label}");
    }
    // Even partial OCR lines under `status: "timeout"` carrying a wrapped secret fail closed!
    let timeout_secret = json!({
        "v": 1,
        "app": "SyntheticTerm",
        "bundle": "dev.synthetic.term",
        "window_title": "Terminal",
        "ax_text": "Terminal\nBenign shell prompt",
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "timeout",
            "lines": [
                {"t": "sk-ant-", "c": 0.9},
                {"t": "api03-AbCdEfGhIjKlMnOpQrStUvWx012345", "c": 0.9}
            ]
        },
        "image": {
            "mime_type": "image/webp",
            "data_base64": clean_webp
        }
    })
    .to_string();
    let res = secret_home.run(&["capture", "--image"], &timeout_secret);
    assert_eq!(res.code, 1);
    assert_eq!(res.first_json()["code"], "secret_detected");
    assert!(
        secret_home.run(&["recent"], "").out.trim().is_empty(),
        "zero text or image rows must be stored after secret_detected"
    );

    // 4. Missing `ocr` (0.2.4 client) and `ocr.status != "ok"` (`timeout`, `failed`, `too_large`)
    //    store text-only with `"image": false, "image_dropped": "ocr_required"` and 0 image bytes.
    let missing_ocr = json!({
        "v": 1,
        "app": "SyntheticNotes",
        "bundle": "dev.synthetic.notes",
        "window_title": "Release checklist",
        "nodes": [
            {"depth": 0, "role": "AXWindow", "title": "Release checklist"},
            {"depth": 1, "role": "AXTextArea", "value": "Legacy client sent image without OCR"}
        ],
        "image": {
            "mime_type": "image/webp",
            "data_base64": clean_webp,
            "original_width": 640,
            "original_height": 400
        }
    })
    .to_string();
    let cap_missing = home.run(&["capture", "--image"], &missing_ocr);
    assert_eq!(cap_missing.code, 0, "stderr={}", cap_missing.err);
    let missing_json = cap_missing.first_json();
    assert_eq!(missing_json["status"], "ok");
    assert_eq!(missing_json["image"], false);
    assert_eq!(missing_json["image_dropped"], "ocr_required");
    let missing_id = missing_json["id"].as_str().unwrap().to_owned();
    let missing_text = home.run(&["show", "--id", &missing_id], "");
    assert!(
        missing_text.first_json()["text"]
            .as_str()
            .unwrap()
            .contains("Legacy client sent image without OCR")
    );
    let missing_img = home.run(&["show", "--id", &missing_id, "--image"], "");
    assert_eq!(missing_img.code, 1);
    assert_eq!(missing_img.first_json()["code"], "image_not_found");

    for status in ["timeout", "failed", "too_large"] {
        let non_ok_ocr = json!({
            "v": 1,
            "app": "SyntheticNotes",
            "bundle": "dev.synthetic.notes",
            "window_title": format!("OCR {status}"),
            "ax_text": format!("OCR {status}\nText survives when OCR reports {status}"),
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": status,
                "lines": []
            },
            "image": {
                "mime_type": "image/webp",
                "data_base64": clean_webp
            }
        })
        .to_string();
        let cap = home.run(&["capture", "--image"], &non_ok_ocr);
        assert_eq!(cap.code, 0, "status={status} stderr={}", cap.err);
        let j = cap.first_json();
        assert_eq!(j["status"], "ok", "status={status}");
        assert_eq!(j["image"], false, "status={status}");
        assert_eq!(j["image_dropped"], "ocr_required", "status={status}");
        let id = j["id"].as_str().unwrap();
        let no_img = home.run(&["show", "--id", id, "--image"], "");
        assert_eq!(no_img.code, 1, "status={status}");
        assert_eq!(
            no_img.first_json()["code"],
            "image_not_found",
            "status={status}"
        );
    }

    // 5. Pre-supplied `tiled_dhash_base64` with stripped PNG skips `decode_png_rgba` and still
    //    rejects PNGs carrying `eXIf` / `tEXt` / `iCCP` chunks.
    let rgba = vec![80u8; 64 * 48 * 4];
    let stripped_png = encode_stripped_png(&rgba, 64, 48).unwrap();
    let dhash = TiledDhash::from_rgba(&rgba, 64, 48).unwrap();
    let dhash_b64 = encode_base64(&dhash.to_bytes());

    let fast_payload = json!({
        "v": 1,
        "app": "SyntheticDesign",
        "bundle": "dev.synthetic.design",
        "window_title": "Fast Path",
        "ax_text": "Fast Path\nPre-hashed stripped PNG",
        "ocr": {
            "v": 1,
            "engine": "vn-text/3",
            "status": "ok",
            "lines": [{"t": "Fast Path", "c": 1.0}]
        },
        "image": {
            "mime_type": "image/png",
            "data_base64": encode_base64(&stripped_png),
            "width": 64,
            "height": 48,
            "original_width": 128,
            "original_height": 96,
            "pixels_per_unit": 2.0,
            "tiled_dhash_base64": dhash_b64
        }
    })
    .to_string();
    let ParsedCapture::Appshot(parsed_fast) =
        parse_capture_payload(fast_payload.as_bytes()).unwrap()
    else {
        panic!("expected Appshot");
    };
    let prep_fast = prepare_appshot(*parsed_fast).unwrap();
    assert_eq!((prep_fast.stored_width, prep_fast.stored_height), (64, 48));
    assert_eq!(prep_fast.tiled_dhash, Some(dhash));

    let cap_fast = home.run(&["capture", "--image"], &fast_payload);
    assert_eq!(cap_fast.code, 0, "stderr={}", cap_fast.err);
    assert_eq!(cap_fast.first_json()["image"], true);

    // Inject eXIf / tEXt / iCCP into the stripped PNG before IEND; fast path must reject all!
    let png_crc = |data: &[u8]| -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    };
    for chunk_tag in [b"eXIf", b"tEXt", b"iCCP"] {
        let meta = b"forbidden-metadata";
        let mut chunk = Vec::with_capacity(12 + meta.len());
        chunk.extend_from_slice(&(meta.len() as u32).to_be_bytes());
        chunk.extend_from_slice(chunk_tag);
        chunk.extend_from_slice(meta);
        chunk.extend_from_slice(&png_crc(&chunk[4..]).to_be_bytes());

        let mut dirty_png = Vec::with_capacity(stripped_png.len() + chunk.len());
        dirty_png.extend_from_slice(&stripped_png[..stripped_png.len() - 12]);
        dirty_png.extend_from_slice(&chunk);
        dirty_png.extend_from_slice(&stripped_png[stripped_png.len() - 12..]);

        let dirty_payload = json!({
            "v": 1,
            "app": "SyntheticDesign",
            "bundle": "dev.synthetic.design",
            "window_title": "Dirty PNG",
            "ax_text": "Dirty PNG\nShould reject metadata chunk",
            "ocr": {
                "v": 1,
                "engine": "vn-text/3",
                "status": "ok",
                "lines": []
            },
            "image": {
                "mime_type": "image/png",
                "data_base64": encode_base64(&dirty_png),
                "width": 64,
                "height": 48,
                "original_width": 64,
                "original_height": 48,
                "tiled_dhash_base64": dhash_b64
            }
        })
        .to_string();
        let res = home.run(&["capture", "--image"], &dirty_payload);
        assert_eq!(
            res.code,
            1,
            "chunk {:?} must fail",
            std::str::from_utf8(chunk_tag)
        );
        assert_eq!(
            res.first_json()["code"],
            "invalid_image",
            "chunk {:?}",
            std::str::from_utf8(chunk_tag)
        );
    }
}
