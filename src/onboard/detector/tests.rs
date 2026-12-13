use zeroize::Zeroizing;

use super::*;
use crate::onboard::encode_stripped_png;

fn solid_rgba(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&color);
    }
    buf
}

fn fill_patch(rgba: &mut [u8], dims: (u32, u32), rect: (u32, u32, u32, u32), color: [u8; 4]) {
    let (w, h) = dims;
    let (x0, y0, rw, rh) = rect;
    for y in y0..(y0 + rh).min(h) {
        for x in x0..(x0 + rw).min(w) {
            let off = ((y * w + x) as usize) * 4;
            rgba[off..off + 4].copy_from_slice(&color);
        }
    }
}

fn make_ring_frame(ts_ms: i64, app: &str, title: &str, seed: u8) -> PngRingFrame {
    let (w, h) = (64u32, 48u32);
    let rgba = solid_rgba(w, h, [seed, seed.wrapping_add(40), 120, 255]);
    let png = encode_stripped_png(&rgba, w, h).unwrap();
    let sig = compute_signature(&rgba, w, h);
    PngRingFrame {
        ts_ms,
        width: w,
        height: h,
        app: app.to_owned(),
        bundle: format!("com.example.{}", app.to_lowercase()),
        window_title: title.to_owned(),
        url: String::new(),
        png,
        sig,
    }
}

#[test]
fn out_of_order_forced_frame_does_not_regress_last_kept_or_blink_history() {
    let (w, h) = (128u32, 128u32);
    let frame_a = solid_rgba(w, h, [30, 30, 35, 255]);
    let frame_b = solid_rgba(w, h, [200, 205, 210, 255]);
    let sig_a = compute_signature(&frame_a, w, h);
    let sig_b = compute_signature(&frame_b, w, h);

    let mut det = VisualDetector::new(true);
    assert!(
        det.evaluate(1_000, sig_a.clone(), w, h, 0.0, false)
            .should_keep()
    );
    assert!(
        det.evaluate(5_200, sig_b.clone(), w, h, 0.0, true)
            .should_keep()
    );

    // Delayed out-of-order `before_click` (ts=4800 < last_kept=5200): must keep with no future
    // dirty rect, and MUST NOT overwrite `last_kept` (5200) or `prev1` (5200).
    let delayed = det.evaluate(4_800, sig_a, w, h, 0.0, true);
    assert_eq!(
        delayed,
        DetectDecision::Keep {
            reason: "forced",
            dirty_rect: None,
        }
    );

    // Next static post-click frame identical to 5200 must still be dropped as static.
    assert_eq!(
        det.evaluate(5_500, sig_b.clone(), w, h, 0.0, false),
        DetectDecision::DropStatic
    );

    // Localized 2-frame blink oscillation after the out-of-order frame still gets filtered.
    let mut spin_b = frame_b.clone();
    fill_patch(&mut spin_b, (w, h), (32, 32, 16, 16), [40, 40, 40, 255]);
    let sig_spin = compute_signature(&spin_b, w, h);
    let _ = det.evaluate(5_700, sig_spin.clone(), w, h, 0.0, false);
    assert_eq!(
        det.evaluate(5_900, sig_b, w, h, 0.0, false),
        DetectDecision::DropBlinkOscillation
    );
    assert_eq!(
        det.evaluate(6_100, sig_spin, w, h, 0.0, false),
        DetectDecision::DropBlinkOscillation
    );
}

#[test]
fn png_ring_coalesces_same_interval_preserves_pre_click_across_ambient_burst_and_takes_by_value() {
    let mut ring = PngPreClickRing::new();
    let click_ts = 5_000i64;
    let same_interval = |a: &PngRingFrame, b: &PngRingFrame| {
        let lo = a.ts_ms.min(b.ts_ms);
        let hi = a.ts_ms.max(b.ts_ms);
        let crossed_click = click_ts > lo && click_ts <= hi;
        !crossed_click && a.app == b.app && a.window_title == b.window_title
    };

    // Pre-click dropped frames coalesce to the freshest pre-click slot (4800).
    ring.push_coalesced(make_ring_frame(4_600, "Code", "main.rs", 1), same_interval);
    ring.push_coalesced(make_ring_frame(4_800, "Code", "main.rs", 2), same_interval);
    assert_eq!(ring.len(), 1);

    // Burst of 6 post-click ambient frames (>= 5000) coalesces in-place without evicting 4800.
    for i in 0..6i64 {
        ring.push_coalesced(
            make_ring_frame(5_050 + i * 50, "Code", "main.rs", 10 + i as u8),
            same_interval,
        );
    }
    assert_eq!(ring.len(), 2);

    // Taking strictly before click_ts=5000 removes and returns 4800 without cloning PNG bytes.
    let mut taken = ring
        .take_before_click(|slot| slot.ts_ms < click_ts)
        .expect("pre-click slot must survive post-click ambient burst");
    assert_eq!(taken.ts_ms, 4_800);
    assert!(!taken.take_png().is_empty());
    assert_eq!(ring.len(), 1);

    // Second take before 5000 returns None (already consumed).
    assert!(
        ring.take_before_click(|slot| slot.ts_ms < click_ts)
            .is_none()
    );

    // Remaining post-click slot (5300) is removed cleanly by purge_range / clear.
    assert_eq!(ring.purge_range(5_200, 5_400), 1);
    assert_eq!(ring.len(), 0);
}

#[test]
fn holdback_synthetic_before_click_removal_transfers_pin_and_word_purge_keeps_frames() {
    let mut hb = HoldbackBuffer::new(2_500);
    let rgba = solid_rgba(32, 32, [60, 80, 100, 255]);
    let png = encode_stripped_png(&rgba, 32, 32).unwrap();
    let sig = compute_signature(&rgba, 32, 32);

    assert!(
        hb.push_frame(PendingFrame {
            ts_ms: 1_200,
            trigger: "before_click".into(),
            app: "Editor".into(),
            bundle: "com.example.editor".into(),
            window_title: "main.rs".into(),
            url: String::new(),
            cursor_x: Some(10),
            cursor_y: Some(10),
            dirty_rect_json: "{}".into(),
            width: 32,
            height: 32,
            png_bytes: png.clone(),
            crop_png_bytes: None,
            signature: sig.clone(),
            ax_diff: Zeroizing::new(String::new()),
            user_pinned: false,
        })
        .unwrap()
    );
    assert!(hb.pin_near(1_200));

    assert!(
        hb.push_frame(PendingFrame {
            ts_ms: 1_500,
            trigger: "visual".into(),
            app: "Editor".into(),
            bundle: "com.example.editor".into(),
            window_title: "main.rs".into(),
            url: String::new(),
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}".into(),
            width: 32,
            height: 32,
            png_bytes: png,
            crop_png_bytes: None,
            signature: sig,
            ax_diff: Zeroizing::new(String::new()),
            user_pinned: false,
        })
        .unwrap()
    );
    assert!(
        hb.push_event(PendingEvent {
            ts_ms: 1_550,
            kind: "click".into(),
            app: "Editor".into(),
            bundle: "com.example.editor".into(),
            window_title: "main.rs".into(),
            url: String::new(),
            x: Some(10),
            y: Some(10),
            detail_json: Zeroizing::new("{}".into()),
        })
        .unwrap()
    );
    assert!(
        hb.push_word(PendingWord {
            start_ms: 1_300,
            end_ms: 1_500,
            word: Zeroizing::new("payload".into()),
            confidence_bp: 9_500,
            pass: 1,
        })
        .unwrap()
    );
    assert!(
        hb.push_word(PendingWord {
            start_ms: 4_000,
            end_ms: 4_200,
            word: Zeroizing::new("safe".into()),
            confidence_bp: 9_500,
            pass: 1,
        })
        .unwrap()
    );

    assert_eq!(
        hb.remove_synthetic_before_click(1_200, "Editor", "com.example.editor", "main.rs", ""),
        Some(true)
    );
    assert_eq!(hb.word_spans_in(1_000, 3_000), vec![(1_300, 1_500)]);
    assert_eq!(hb.purge_words_range(1_000, 2_000), 1);

    let remaining = hb.drain_all();
    assert_eq!(remaining.len(), 3);
    assert!(matches!(remaining[0], PendingItem::Frame(ref f) if f.ts_ms == 1_500));
    assert!(matches!(remaining[1], PendingItem::Event(ref e) if e.ts_ms == 1_550));
    assert!(matches!(remaining[2], PendingItem::Word(ref w) if w.word.as_str() == "safe"));
}
