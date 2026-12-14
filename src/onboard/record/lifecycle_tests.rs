use std::fs::{self, DirBuilder};
use std::io::Cursor;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::*;
use crate::onboard::base64_encode;
use crate::onboard::hot::HotMeta;

static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

struct TempHot {
    root: PathBuf,
    store: HotStore,
}

impl TempHot {
    fn new(tag: &str) -> Self {
        let id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "fatfish-rec-life-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .unwrap();
        let key = [0xA5u8; 32];
        let store = HotStore::create(
            &root,
            &key,
            &HotMeta {
                session_uuid: "77777777-7777-4777-8777-777777777777".into(),
                slug: "rec-life".into(),
                mode: "synthetic".into(),
                status: "active".into(),
                created_at_ms: 1_000,
                hold_until_ms: None,
                repo_root: "/tmp/synthetic".into(),
                initial_guess_json: "{}".into(),
                draft_brief_md: String::new(),
                stopped_at_ms: None,
            },
        )
        .unwrap();
        Self { root, store }
    }
}

impl Drop for TempHot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn synth_png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            rgba[off] = ((x.wrapping_mul(5) + y.wrapping_mul(11)) as u8).wrapping_add(seed);
            rgba[off + 1] = ((x ^ y) as u8).wrapping_add(seed.wrapping_mul(3));
            rgba[off + 2] = seed.wrapping_add((x & 0xFF) as u8);
            rgba[off + 3] = 255;
        }
    }
    encode_stripped_png(&rgba, w, h).unwrap().to_vec()
}

fn ndjson(items: &[serde_json::Value]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

#[test]
fn protected_controls_and_split_secrets_never_enter_the_hot_store() {
    let env = TempHot::new("protected-content");
    let png = base64_encode(&synth_png(64, 64, 30));
    let stream = ndjson(&[
        json!({"type":"frame","ts_ms":1000,"trigger":"before_click","app":"Design",
            "ocr_text":"Use ghp_ 0123456789abcdefABCDEF here","png_b64":png}),
        json!({"type":"frame","ts_ms":5000,"trigger":"ghp_0123456789abcdefABCDEF",
            "app":"Design","force_keep":true,"png_b64":png}),
        json!({"type":"event","ts_ms":5500,"kind":"click","app":"Design",
            "detail":{"role":"AXButton","title":"Use ghp_ 0123456789abcdefABCDEF"}}),
        json!({"type":"event","ts_ms":6000,"kind":"click","app":"Design",
            "detail":{"target":{"role":"AXTextField"},"control":{"subrole":"AXSecureTextField"}}}),
        json!({"type":"event","ts_ms":6500,"kind":"click","app":"Design",
            "detail":{"role":"AXButton","title":"Continue to payment"}}),
        json!({"type":"stop","ts_ms":9500}),
    ]);
    let mut rec = PipeRecorder::new(&env.store, 2500);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert_eq!(stats.secret_drops, 4);
    assert!(env.store.frames(None, 0).unwrap().is_empty());
    let events = env.store.events(0).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].ts_ms, 6500);
}

#[test]
fn live_omission_does_not_remove_simultaneous_click_or_speech_and_late_pixels_stay_out() {
    let png = base64_encode(&synth_png(64, 64, 10));
    for holdback in [0, 2500] {
        let env = TempHot::new(&format!("live-omit-{holdback}"));
        let frame = json!({"type":"frame","ts_ms":1050,"trigger":"click","app":"Design",
            "force_keep":true,"png_b64":png});
        let stream = ndjson(&[
            json!({"type":"transcript_word","start_ms":1000,"end_ms":1100,"word":"here","pass":2}),
            json!({"type":"event","ts_ms":1050,"kind":"click","app":"Design","x":20,"y":50}),
            frame.clone(),
            json!({"type":"taint","ts_ms":1050,"window_ms":0,"reason":"user_removed"}),
            frame,
            json!({"type":"stop","ts_ms":5500}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, holdback);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.taint_events, 1);
        assert!(env.store.frames(None, 0).unwrap().is_empty());
        assert_eq!(env.store.events(0).unwrap().len(), 1);
        assert_eq!(env.store.transcript_words(0).unwrap()[0].word, "here");
    }
}

#[test]
fn explicit_before_click_is_never_duplicated_and_kept_frames_never_clone_into_ring() {
    let env = TempHot::new("no-dup-explicit");
    let png_init = synth_png(320, 240, 10);
    let png_after = synth_png(320, 240, 180);
    let b_init = base64_encode(&png_init);
    let b_after = base64_encode(&png_after);

    let stream = ndjson(&[
        // Kept initial visual frame (NOT pushed into ring).
        json!({
            "type": "frame",
            "ts_ms": 1_000,
            "trigger": "visual",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Checkout",
            "png_b64": b_init,
        }),
        // Identical static visual frame dropped visually -> pushed into ring at 4800.
        json!({
            "type": "frame",
            "ts_ms": 4_800,
            "trigger": "visual",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Checkout",
            "png_b64": b_init,
        }),
        // Click event at 5000.
        json!({
            "type": "event",
            "ts_ms": 5_000,
            "kind": "click",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Checkout",
            "x": 160,
            "y": 120,
        }),
        // Explicit `before_click` with OCR from desktop capture at 4800.
        json!({
            "type": "frame",
            "ts_ms": 4_800,
            "trigger": "before_click",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Checkout",
            "cursor_x": 160,
            "cursor_y": 120,
            "ocr_text": "Submit Order",
            "force_keep": true,
            "png_b64": b_init,
        }),
        // `after_click` at 5220 must NOT duplicate the kept `before_click` at 4800.
        json!({
            "type": "frame",
            "ts_ms": 5_220,
            "trigger": "after_click",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Checkout",
            "cursor_x": 160,
            "cursor_y": 120,
            "ocr_text": "Order Confirmed",
            "force_keep": true,
            "png_b64": b_after,
        }),
        json!({"type": "stop", "ts_ms": 6_000}),
    ]);

    let mut rec = PipeRecorder::new(&env.store, 0);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert_eq!(stats.frames_dropped_visual, 1);
    assert_eq!(stats.frames_accepted, 3);
    assert_eq!(rec.ring.len(), 0);

    let frames = env.store.frames(None, 0).unwrap();
    assert_eq!(frames.len(), 3);
    let befores: Vec<_> = frames
        .iter()
        .filter(|f| f.trigger == "before_click")
        .collect();
    assert_eq!(befores.len(), 1, "before_click must not be duplicated");
    assert_eq!(befores[0].ts_ms, 4_800);
    assert!(befores[0].ax_diff.contains("Submit Order"));
}

#[test]
fn kept_baseline_frame_is_never_duplicated_as_before_click_with_or_without_click_event() {
    // Subcase A: explicit click event after already-kept visual frame (no dropped ring frame).
    {
        let env = TempHot::new("no-dup-kept-event");
        let b1 = base64_encode(&synth_png(200, 150, 20));
        let b2 = base64_encode(&synth_png(200, 150, 170));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Billing",
                "ocr_text": "Billing Plan",
                "force_keep": true,
                "png_b64": b1,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Billing",
                "x": 100,
                "y": 75,
            }),
            json!({
                "type": "frame",
                "ts_ms": 5_220,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Billing",
                "cursor_x": 100,
                "cursor_y": 75,
                "force_keep": true,
                "png_b64": b2,
            }),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.frames_accepted, 2);
        let frames = env.store.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|f| f.trigger != "before_click"));
    }

    // Subcase B: older CLI pipe without explicit click event, kept visual followed by click frame.
    {
        let env = TempHot::new("no-dup-kept-cli");
        let b1 = base64_encode(&synth_png(200, 150, 30));
        let b2 = base64_encode(&synth_png(200, 150, 190));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "Cursor",
                "window_title": "main.rs",
                "png_b64": b1,
                "force_keep": true,
            }),
            json!({
                "type": "frame",
                "ts_ms": 1_500,
                "trigger": "click",
                "app": "Cursor",
                "window_title": "main.rs",
                "cursor_x": 80,
                "cursor_y": 60,
                "png_b64": b2,
                "force_keep": true,
            }),
            json!({"type": "stop", "ts_ms": 2_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.frames_accepted, 2);
        let frames = env.store.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|f| f.trigger != "before_click"));
    }
}

#[test]
fn post_click_ambient_frames_never_become_before_click_and_true_pre_click_survives_burst() {
    // Subcase A: Only a post-click ambient frame exists in the ring -> must NOT become before_click.
    {
        let env = TempHot::new("no-postclick-mislabeled");
        let b_base = base64_encode(&synth_png(320, 240, 15));
        let b_after = base64_encode(&synth_png(320, 240, 200));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 4_500,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "png_b64": b_base,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "x": 150,
                "y": 100,
            }),
            // Static ambient frame captured AFTER the click (5100 >= 5000), dropped into ring.
            json!({
                "type": "frame",
                "ts_ms": 5_100,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "png_b64": b_base,
            }),
            json!({
                "type": "frame",
                "ts_ms": 5_250,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "cursor_x": 150,
                "cursor_y": 100,
                "png_b64": b_after,
            }),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.frames_dropped_visual, 1);
        assert_eq!(stats.frames_accepted, 2);
        let frames = env.store.frames(None, 0).unwrap();
        assert!(
            frames.iter().all(|f| f.trigger != "before_click"),
            "post-click ambient frame at 5100 must never be mislabeled as before_click: {frames:?}"
        );
    }

    // Subcase B: True dropped pre-click at 4300 (700ms before click 5000, even though delayed
    // after_click arrives at 5500 = 1200ms after 4300!) survives a burst of 5 post-click ambient
    // frames and is promoted once using the click event's cursor, never duplicated on a second
    // after_click for the same click.
    {
        let env = TempHot::new("true-preclick-survives-burst");
        let b_base = base64_encode(&synth_png(320, 240, 25));
        let b_after = base64_encode(&synth_png(320, 240, 215));
        let mut msgs = vec![
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "png_b64": b_base,
            }),
            // Dropped true pre-click frame at 4300 (700ms before click event 5000).
            json!({
                "type": "frame",
                "ts_ms": 4_300,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "png_b64": b_base,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "x": 140,
                "y": 90,
            }),
        ];
        // Burst of 5 post-click dropped ambient frames 5050..5250.
        for i in 0..5i64 {
            msgs.push(json!({
                "type": "frame",
                "ts_ms": 5_050 + i * 50,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Editor",
                "png_b64": b_base,
            }));
        }
        // Delayed after_click at 5500 (note: 5500 - 4300 = 1200 > 1000, but 5000 - 4300 = 700 <= 1000).
        msgs.push(json!({
            "type": "frame",
            "ts_ms": 5_500,
            "trigger": "after_click",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Editor",
            "cursor_x": 200,
            "cursor_y": 180,
            "png_b64": b_after,
        }));
        // Second after_click for the same click at 5600 must NOT emit a second before_click.
        msgs.push(json!({
            "type": "frame",
            "ts_ms": 5_600,
            "trigger": "after_click",
            "app": "App",
            "bundle": "com.example.app",
            "window_title": "Editor",
            "cursor_x": 200,
            "cursor_y": 180,
            "png_b64": b_after,
        }));
        msgs.push(json!({"type": "stop", "ts_ms": 6_000}));

        let stream = ndjson(&msgs);
        let mut rec = PipeRecorder::new(&env.store, 0);
        let _stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let frames = env.store.frames(None, 0).unwrap();
        let befores: Vec<_> = frames
            .iter()
            .filter(|f| f.trigger == "before_click")
            .collect();
        assert_eq!(befores.len(), 1);
        assert_eq!(befores[0].ts_ms, 4_300);
        assert_eq!(
            (befores[0].cursor_x, befores[0].cursor_y),
            (Some(140), Some(90))
        );
        assert!(befores[0].has_crop);
    }
}

#[test]
fn scope_focus_and_dimension_guards_prevent_cross_window_or_wrong_cursor_crops() {
    let png_small = synth_png(320, 240, 40);
    let png_large = synth_png(640, 480, 190);
    let b_small = base64_encode(&png_small);
    let b_large = base64_encode(&png_large);

    // 1. Cross-app, cross-window, cross-URL, and focus-boundary ring frames must NEVER be promoted.
    let cases = [
        (
            "cross-app",
            ("Safari", "com.apple.Safari", "Docs", "https://docs.test/a"),
            ("Terminal", "com.apple.Terminal", "shell", ""),
            false,
        ),
        (
            "cross-window",
            ("Safari", "com.apple.Safari", "Inbox", ""),
            ("Safari", "com.apple.Safari", "Billing", ""),
            false,
        ),
        (
            "cross-url",
            (
                "Safari",
                "com.apple.Safari",
                "Portal",
                "https://portal.test/a",
            ),
            (
                "Safari",
                "com.apple.Safari",
                "Portal",
                "https://portal.test/b",
            ),
            false,
        ),
        (
            "focus-boundary",
            ("Safari", "com.apple.Safari", "Docs", ""),
            ("Safari", "com.apple.Safari", "Docs", ""),
            true,
        ),
    ];

    for (tag, ring_scope, click_scope, insert_focus) in cases {
        let env = TempHot::new(tag);
        let mut msgs = vec![
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": ring_scope.0,
                "bundle": ring_scope.1,
                "window_title": ring_scope.2,
                "url": ring_scope.3,
                "png_b64": b_small,
            }),
            // Static dropped ring frame in ring_scope at 4800.
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": ring_scope.0,
                "bundle": ring_scope.1,
                "window_title": ring_scope.2,
                "url": ring_scope.3,
                "png_b64": b_small,
            }),
        ];
        if insert_focus {
            msgs.push(json!({
                "type": "event",
                "ts_ms": 4_900,
                "kind": "focus",
                "app": click_scope.0,
                "bundle": click_scope.1,
                "window_title": click_scope.2,
                "url": click_scope.3,
            }));
        }
        msgs.push(json!({
            "type": "event",
            "ts_ms": 5_000,
            "kind": "click",
            "app": click_scope.0,
            "bundle": click_scope.1,
            "window_title": click_scope.2,
            "url": click_scope.3,
            "x": 120,
            "y": 90,
        }));
        msgs.push(json!({
            "type": "frame",
            "ts_ms": 5_200,
            "trigger": "after_click",
            "app": click_scope.0,
            "bundle": click_scope.1,
            "window_title": click_scope.2,
            "url": click_scope.3,
            "cursor_x": 120,
            "cursor_y": 90,
            "png_b64": b_small,
        }));
        msgs.push(json!({"type": "stop", "ts_ms": 6_000}));

        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(ndjson(&msgs).as_bytes()))
            .unwrap();
        let frames = env.store.frames(None, 0).unwrap();
        assert!(
            frames.iter().all(|f| f.trigger != "before_click"),
            "case {tag} must not promote mismatched ring frame as before_click: {frames:?}"
        );
    }

    // 2. Resized window (320x240 ring -> 640x480 after_click): promotes before_click WITHOUT
    // cropping at mismatched 640x480 cursor coordinates.
    {
        let env = TempHot::new("resized-no-wrong-crop");
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Canvas",
                "png_b64": b_small,
            }),
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Canvas",
                "png_b64": b_small,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Canvas",
                "x": 500,
                "y": 400,
            }),
            json!({
                "type": "frame",
                "ts_ms": 5_200,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Canvas",
                "cursor_x": 500,
                "cursor_y": 400,
                "png_b64": b_large,
            }),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let frames = env.store.frames(None, 0).unwrap();
        let before = frames
            .iter()
            .find(|f| f.trigger == "before_click")
            .expect("same-window resized frame still retained as uncropped before_click");
        assert!(!before.has_crop);
        assert_eq!((before.cursor_x, before.cursor_y), (None, None));
    }

    // 3. Click-triggered window retitle ("Inbox" -> "Message #1"): click event carries pre-click
    // title "Inbox", so ring frame "Inbox" matches the event scope and IS promoted cleanly.
    {
        let env = TempHot::new("retitle-matches-event-scope");
        let b_after = base64_encode(&synth_png(320, 240, 210));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "Mail",
                "bundle": "com.example.mail",
                "window_title": "Inbox",
                "png_b64": b_small,
            }),
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": "Mail",
                "bundle": "com.example.mail",
                "window_title": "Inbox",
                "png_b64": b_small,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "Mail",
                "bundle": "com.example.mail",
                "window_title": "Inbox",
                "x": 120,
                "y": 80,
            }),
            json!({
                "type": "frame",
                "ts_ms": 5_200,
                "trigger": "after_click",
                "app": "Mail",
                "bundle": "com.example.mail",
                "window_title": "Message #1",
                "cursor_x": 120,
                "cursor_y": 80,
                "png_b64": b_after,
            }),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let frames = env.store.frames(None, 0).unwrap();
        let before = frames
            .iter()
            .find(|f| f.trigger == "before_click")
            .expect("ring frame matching pre-click event title must be promoted across retitle");
        assert_eq!(before.ts_ms, 4_800);
        assert_eq!(before.window_title, "Inbox");
        assert!(before.has_crop);
    }
}

#[test]
fn delayed_and_out_of_order_before_click_and_after_click_reconcile_cleanly() {
    // Verify both the buffered picture and a picture that has already reached
    // disk before the corresponding OCR arrives.
    for holdback in [2_500, 0] {
        let env = TempHot::new(&format!("ooo-before-replaces-synth-{holdback}"));
        let b_pre = base64_encode(&synth_png(320, 240, 12));
        let b_post = base64_encode(&synth_png(320, 240, 220));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "png_b64": b_pre,
            }),
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "png_b64": b_pre,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "x": 100,
                "y": 100,
            }),
            // `after_click` arrives BEFORE delayed explicit `before_click`.
            json!({
                "type": "frame",
                "ts_ms": 5_200,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "cursor_x": 100,
                "cursor_y": 100,
                "png_b64": b_post,
            }),
            // Pin hits the buffered synthetic before_click at 4800.
            json!({"type": "pin", "ts_ms": 4_800}),
            // Delayed explicit `before_click` with OCR arrives while holdback still buffers 4800.
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "before_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "cursor_x": 100,
                "cursor_y": 100,
                "ocr_text": "Confirm Delete",
                "force_keep": true,
                "png_b64": b_pre,
            }),
            // Subsequent static frame identical to post-click 5200 must still be dropped visually.
            json!({
                "type": "frame",
                "ts_ms": 5_500,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Main",
                "png_b64": b_post,
            }),
            json!({"type": "stop", "ts_ms": 9_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, holdback);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.frames_dropped_visual, 2);
        let frames = env.store.frames(None, 0).unwrap();
        let befores: Vec<_> = frames
            .iter()
            .filter(|f| f.trigger == "before_click")
            .collect();
        assert_eq!(
            befores.len(),
            1,
            "delayed explicit before_click must replace buffered synthetic before_click"
        );
        assert_eq!(befores[0].ts_ms, 4_800);
        assert!(befores[0].ax_diff.contains("Confirm Delete"));
        assert!(
            befores[0].user_pinned,
            "pin must transfer to replaced frame"
        );
    }

    // Subcase B: Out-of-order `after_click`s across two clicks never steal the earlier click's
    // pre-click ring frame.
    {
        let env = TempHot::new("ooo-after-clicks");
        let b_a = base64_encode(&synth_png(240, 180, 15));
        let b_b = base64_encode(&synth_png(240, 180, 115));
        let b_c = base64_encode(&synth_png(240, 180, 215));
        let stream = ndjson(&[
            json!({
                "type": "frame",
                "ts_ms": 1_000,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "png_b64": b_a,
            }),
            // Pre-click #1 dropped frame at 4800.
            json!({
                "type": "frame",
                "ts_ms": 4_800,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "png_b64": b_a,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_000,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "x": 50,
                "y": 50,
            }),
            // Pre-click #2 dropped frame at 5400 (between click #1 and click #2).
            json!({
                "type": "frame",
                "ts_ms": 5_400,
                "trigger": "visual",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "png_b64": b_a,
            }),
            json!({
                "type": "event",
                "ts_ms": 5_500,
                "kind": "click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "x": 180,
                "y": 120,
            }),
            // Click #2's after_click (5700) arrives FIRST -> must take 5400, NOT 4800.
            json!({
                "type": "frame",
                "ts_ms": 5_700,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "cursor_x": 180,
                "cursor_y": 120,
                "png_b64": b_c,
            }),
            // Click #1's delayed after_click (5200) arrives SECOND -> must take 4800!
            json!({
                "type": "frame",
                "ts_ms": 5_200,
                "trigger": "after_click",
                "app": "App",
                "bundle": "com.example.app",
                "window_title": "Doc",
                "cursor_x": 50,
                "cursor_y": 50,
                "png_b64": b_b,
            }),
            json!({"type": "stop", "ts_ms": 8_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let frames = env.store.frames(None, 0).unwrap();
        let mut before_ts: Vec<(i64, Option<i32>, Option<i32>)> = frames
            .iter()
            .filter(|f| f.trigger == "before_click")
            .map(|f| (f.ts_ms, f.cursor_x, f.cursor_y))
            .collect();
        before_ts.sort_by_key(|t| t.0);
        assert_eq!(
            before_ts,
            vec![(4_800, Some(50), Some(50)), (5_400, Some(180), Some(120))]
        );
    }
}

#[test]
fn pause_and_taint_invariants_clear_preclick_state_and_block_delayed_tainted_frames() {
    // Pause clears ring & click tracking so pre-pause frames cannot attach to post-resume clicks.
    {
        let env = TempHot::new("pause-clears-ring");
        let b_pre = base64_encode(&synth_png(200, 150, 33));
        let b_post = base64_encode(&synth_png(200, 150, 200));
        let stream = ndjson(&[
            json!({"type": "frame", "ts_ms": 1_000, "app": "App", "png_b64": b_pre}),
            json!({"type": "frame", "ts_ms": 4_800, "app": "App", "png_b64": b_pre}),
            json!({"type": "pause"}),
            json!({"type": "frame", "ts_ms": 4_900, "app": "App", "png_b64": b_post}),
            json!({"type": "resume"}),
            json!({
                "type": "frame",
                "ts_ms": 5_100,
                "trigger": "click",
                "app": "App",
                "cursor_x": 100,
                "cursor_y": 75,
                "png_b64": b_post,
            }),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.paused_drops, 1);
        let frames = env.store.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|f| f.trigger != "before_click"));
    }

    // Delayed frame arriving inside an already-recorded taint window must never enter ring or DB.
    {
        let env = TempHot::new("delayed-tainted-frame");
        let b1 = base64_encode(&synth_png(128, 96, 44));
        let b2 = base64_encode(&synth_png(128, 96, 177));
        let stream = ndjson(&[
            json!({"type": "frame", "ts_ms": 1_000, "app": "App", "png_b64": b1}),
            json!({"type": "taint", "ts_ms": 3_000, "window_ms": 1_500, "reason": "secure_field"}),
            // Delayed frame at 2000 falls inside [1500, 3000] taint window.
            json!({"type": "frame", "ts_ms": 2_000, "app": "App", "png_b64": b2, "force_keep": true}),
            json!({"type": "frame", "ts_ms": 4_000, "app": "App", "png_b64": b2, "force_keep": true}),
            json!({"type": "stop", "ts_ms": 5_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 2_500);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(stats.taint_events, 1);
        let frames = env.store.frames(None, 0).unwrap();
        let ts_list: Vec<i64> = frames.iter().map(|f| f.ts_ms).collect();
        assert_eq!(ts_list, vec![1_000, 4_000]);
    }
}

#[test]
fn speech_continuation_drops_immediate_payload_after_secret_and_respects_gap_and_hard_bound() {
    // 1. Prompt scenario: synthetic `sk-ant-api03` at 1000..1150 followed by payload at 1200..1400
    //    and a second payload chunk at 1500..1700. A clean frame at 1600 survives, and speech
    //    after a >=1200ms silence pause survives.
    {
        let env = TempHot::new("speech-continuation-gap");
        let b_clean = base64_encode(&synth_png(64, 48, 55));
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 1_000, "end_ms": 1_150, "word": "sk-ant-api03", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 1_200, "end_ms": 1_400, "word": "SyntheticPayload987654", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 1_500, "end_ms": 1_700, "word": "TrailingChunkXYZ", "pass": 1}),
            json!({"type": "frame", "ts_ms": 1_600, "app": "Cursor", "window_title": "clean.rs", "png_b64": b_clean, "force_keep": true}),
            // Pause >= 1200ms (3000 - 1700 = 1300ms): normal speech resumes cleanly.
            json!({"type": "transcript_word", "start_ms": 3_000, "end_ms": 3_200, "word": "normal_after_pause", "pass": 1}),
            json!({"type": "stop", "ts_ms": 5_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 2_500);
        let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert!(stats.secret_drops >= 3);
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["normal_after_pause"]);
        let frames = env.store.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].window_title, "clean.rs");
    }

    // 2. Bounded forward drop: uninterrupted 300ms-spaced speech after secret stops dropping once
    //    past SPEECH_FORWARD_DROP_MAX_MS (4000ms after trigger_end_ms=1150 -> hard_end=5150).
    {
        let env = TempHot::new("speech-continuation-bounded");
        let mut msgs = vec![json!({
            "type": "transcript_word",
            "start_ms": 1_000,
            "end_ms": 1_150,
            "word": "sk-ant-api03",
            "pass": 1,
        })];
        for i in 0..20i64 {
            let s = 1_200 + i * 300;
            msgs.push(json!({
                "type": "transcript_word",
                "start_ms": s,
                "end_ms": s + 200,
                "word": format!("tok{i}"),
                "pass": 1,
            }));
        }
        msgs.push(json!({"type": "stop", "ts_ms": 10_000}));

        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(ndjson(&msgs).as_bytes()))
            .unwrap();
        let stored = env.store.transcript_words(0).unwrap();
        assert!(
            stored.iter().all(|w| w.start_ms > 5_150),
            "no word within the bounded forward drop window may leak: {stored:?}"
        );
        assert!(
            stored.iter().any(|w| w.word == "tok14"),
            "continuous speech past hard bound must resume cleanly: {stored:?}"
        );
    }
}

#[test]
fn late_pass2_revisions_never_leak_payload_and_scrub_earlier_pass1_continuations() {
    // Subcase A: Pass 1 triggers secret + forward-drops payload; later Pass 2 revises prefix to
    // a benign word alongside the payload -> both late Pass 2 words MUST be dropped.
    {
        let env = TempHot::new("pass2-after-pass1-trigger");
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 1_000, "end_ms": 1_150, "word": "sk-ant-api03", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 1_200, "end_ms": 1_400, "word": "SecretPayload42", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 4_000, "end_ms": 4_200, "word": "safe_later", "pass": 1}),
            // Late Pass 2 revision arrives after safe_later with misheard prefix + real payload.
            json!({"type": "transcript_word", "start_ms": 1_010, "end_ms": 1_160, "word": "ask", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 1_210, "end_ms": 1_410, "word": "SecretPayload42", "pass": 2}),
            json!({"type": "stop", "ts_ms": 6_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 2_500);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["safe_later"]);
    }

    // Subcase B: Pass 1 mishears prefix (so Pass 1 payload enters holdback OR commits to hot.db),
    // then late Pass 2 triggers secret -> MUST scrub already-buffered AND already-committed Pass 1
    // continuation words while keeping post-pause safe speech!
    for holdback_ms in [2_500i64, 0i64] {
        let env = TempHot::new(&format!("pass2-scrubs-pass1-hb{holdback_ms}"));
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 1_000, "end_ms": 1_150, "word": "ask", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 1_200, "end_ms": 1_400, "word": "SecretPayloadA", "pass": 1}),
            json!({"type": "event", "ts_ms": 1_350, "kind": "click", "app": "Design", "x": 20, "y": 45}),
            json!({"type": "transcript_word", "start_ms": 1_450, "end_ms": 1_650, "word": "SecretPayloadB", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 4_000, "end_ms": 4_200, "word": "safe_after_pause", "pass": 1}),
            // Late Pass 2 reveals the real secret prefix and payload.
            json!({"type": "transcript_word", "start_ms": 1_005, "end_ms": 1_155, "word": "sk-ant-api03", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 1_210, "end_ms": 1_410, "word": "SecretPayloadA", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 1_460, "end_ms": 1_660, "word": "SecretPayloadB", "pass": 2}),
            json!({"type": "stop", "ts_ms": 7_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, holdback_ms);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        assert_eq!(
            env.store
                .events(0)
                .unwrap()
                .iter()
                .map(|e| e.ts_ms)
                .collect::<Vec<_>>(),
            [1_350],
            "a late speech-only correction erased a valid click with holdback {holdback_ms}"
        );
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(
            words,
            vec!["safe_after_pause"],
            "holdback_ms={holdback_ms} leaked Pass-1/Pass-2 continuation words"
        );
    }

    // Subcase C: Late Pass-2 split secret (across 2 words) arriving AFTER an intervening later
    // Pass-1 utterance must not suffer negative rolling window math or lose retrospective taint.
    {
        let env = TempHot::new("pass2-split-after-later-pass1");
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 1_000, "end_ms": 1_150, "word": "first_draft", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 1_200, "end_ms": 1_400, "word": "second_draft", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 5_000, "end_ms": 5_200, "word": "later_safe", "pass": 1}),
            // Late Pass 2 emits a 2-word split secret + trailing payload for the 1000..1650 span.
            json!({"type": "transcript_word", "start_ms": 1_005, "end_ms": 1_155, "word": "sk-", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 1_205, "end_ms": 1_405, "word": "ant-api03", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 1_450, "end_ms": 1_650, "word": "TrailingSecret", "pass": 2}),
            json!({"type": "stop", "ts_ms": 8_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["later_safe"]);
    }
}

#[test]
fn delayed_normal_words_in_tainted_spans_are_blocked_and_spelled_secrets_are_caught() {
    // 1. Delayed normal word overlapping an explicit taint window OR speech taint window is dropped;
    //    a late secret overlapping the right edge of an explicit taint STILL arms forward drop!
    {
        let env = TempHot::new("delayed-tainted-words");
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 500, "end_ms": 700, "word": "before_taint", "pass": 2}),
            json!({"type": "taint", "ts_ms": 2_500, "window_ms": 1_000, "reason": "secure_field"}),
            // Advance clock past holdback.
            json!({"type": "transcript_word", "start_ms": 6_000, "end_ms": 6_200, "word": "after_safe", "pass": 2}),
            // Delayed normal word inside [1500, 2500] explicit taint must be dropped.
            json!({"type": "transcript_word", "start_ms": 1_800, "end_ms": 2_000, "word": "delayed_normal", "pass": 2}),
            // Late secret word straddling the right edge of [1500, 2500] at 2400..2600 MUST still
            // arm bounded forward drop so immediate payload at 2650..2850 cannot leak!
            json!({"type": "transcript_word", "start_ms": 2_400, "end_ms": 2_600, "word": "sk-ant-api03", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 2_650, "end_ms": 2_850, "word": "edge_payload", "pass": 2}),
            // Delayed normal word arriving inside that speech continuation window (2700..2900).
            json!({"type": "transcript_word", "start_ms": 2_700, "end_ms": 2_900, "word": "delayed_in_speech_taint", "pass": 1}),
            json!({"type": "stop", "ts_ms": 9_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 2_500);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["before_taint", "after_safe"]);
    }

    // 2. Spelled-out secret across > 6 tokens after benign words triggers + forward-drops payload.
    {
        let env = TempHot::new("spelled-out-secret");
        let tokens = [
            "my",
            "key",
            "is",
            "s",
            "k",
            "-",
            "a",
            "n",
            "t",
            "-",
            "a",
            "p",
            "i",
            "0",
            "3",
            "tail_secret_999",
        ];
        let mut msgs: Vec<serde_json::Value> = tokens
            .iter()
            .enumerate()
            .map(|(i, tok)| {
                let s = 1_000 + (i as i64) * 150;
                json!({
                    "type": "transcript_word",
                    "start_ms": s,
                    "end_ms": s + 100,
                    "word": tok,
                    "pass": 1,
                })
            })
            .collect();
        msgs.push(json!({
            "type": "transcript_word",
            "start_ms": 6_000,
            "end_ms": 6_200,
            "word": "clean_after",
            "pass": 1,
        }));
        msgs.push(json!({"type": "stop", "ts_ms": 7_000}));

        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(ndjson(&msgs).as_bytes()))
            .unwrap();
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["clean_after"]);
    }

    // 3. Embedded NUL or intra-word whitespace secret + inverted-timestamp payload word.
    {
        let env = TempHot::new("nul-and-inverted-payload");
        let stream = ndjson(&[
            json!({"type": "transcript_word", "start_ms": 1_000, "end_ms": 1_150, "word": "label sk- ant-api03", "pass": 1}),
            // Inverted end_ms < start_ms payload immediately after trigger must still be dropped.
            json!({"type": "transcript_word", "start_ms": 1_300, "end_ms": 1_200, "word": "InvertedPayload", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 4_000, "end_ms": 4_200, "word": "safe_between", "pass": 1}),
            json!({"type": "transcript_word", "start_ms": 7_000, "end_ms": 7_150, "word": "sk-\u{0000}ant-api03", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 7_200, "end_ms": 7_400, "word": "NulFollowupPayload", "pass": 2}),
            json!({"type": "transcript_word", "start_ms": 9_500, "end_ms": 9_700, "word": "safe_end", "pass": 2}),
            json!({"type": "stop", "ts_ms": 10_000}),
        ]);
        let mut rec = PipeRecorder::new(&env.store, 0);
        rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
        let words: Vec<String> = env
            .store
            .transcript_words(0)
            .unwrap()
            .into_iter()
            .map(|w| w.word)
            .collect();
        assert_eq!(words, vec!["safe_between", "safe_end"]);
    }
}

#[test]
fn legacy_cli_pipe_without_explicit_click_events_promotes_once_and_never_duplicates() {
    let env = TempHot::new("legacy-cli-once");
    let b_base = base64_encode(&synth_png(320, 240, 14));
    let b_click1 = base64_encode(&synth_png(320, 240, 120));
    let b_click2 = base64_encode(&synth_png(320, 240, 220));

    let stream = ndjson(&[
        // Initial visual frame (kept).
        json!({"type": "frame", "ts_ms": 1_000, "app": "Code", "png_b64": b_base}),
        // Static visual frame (dropped visually -> pushed into ring at 1500).
        json!({"type": "frame", "ts_ms": 1_500, "app": "Code", "png_b64": b_base}),
        // First click frame without explicit event -> promotes 1500 once with crop.
        json!({
            "type": "frame",
            "ts_ms": 2_000,
            "trigger": "click",
            "app": "Code",
            "cursor_x": 160,
            "cursor_y": 120,
            "png_b64": b_click1,
        }),
        // Second click frame 200ms later with no new dropped frame -> must NOT duplicate 1500.
        json!({
            "type": "frame",
            "ts_ms": 2_200,
            "trigger": "click",
            "app": "Code",
            "cursor_x": 180,
            "cursor_y": 130,
            "png_b64": b_click2,
        }),
        json!({"type": "stop", "ts_ms": 3_000}),
    ]);

    let mut rec = PipeRecorder::new(&env.store, 0);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert_eq!(stats.frames_dropped_visual, 1);
    assert_eq!(stats.frames_accepted, 4); // visual@1000 + before_click@1500 + click@2000 + click@2200
    let frames = env.store.frames(None, 0).unwrap();
    let befores: Vec<_> = frames
        .iter()
        .filter(|f| f.trigger == "before_click")
        .collect();
    assert_eq!(befores.len(), 1);
    assert_eq!(befores[0].ts_ms, 1_500);
    assert!(befores[0].has_crop);
}
