//! Synthetic benchmarks and unit tests for `/onboard`.
//! 100% synthetic inputs, deterministic clocks/buffers, zero network.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder};
use std::io::{Cursor, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use zeroize::Zeroizing;

use super::compact::{
    CommitOptions, commit_to_journal, select_keyframes_celf, show_committed_session,
    validate_task_brief_v1,
};
use super::detector::{
    DHASH_TILES, DetectDecision, HoldbackBuffer, PendingEvent, PendingFrame, PendingWord,
    PreClickRing, RingFrame, VisualDetector, compute_signature, tile_dhash_distance,
};
use super::hot::{
    HOLD_24H_MS, HotEventInsert, HotFrameInsert, HotFrameRow, HotMeta, HotStore, HotWordRow,
    ORPHAN_TTL_MS, export_view_png, onboard_root, shred_hot_session, sweep_expired_sessions,
};
use super::record::PipeRecorder;
use super::segment::{group_utterances, segment_timeline};
use super::session::{
    MAX_SESSION_DURATION_SECS, app_allowed, parse_duration_secs, start_session, status_session,
    stop_session,
};
use super::{base64_encode, encode_stripped_png, is_keystroke_event};
use crate::clock::ManualClock;
use crate::engine::{Ask, Brief, Engine, Line, Paths, Reader, Reads, Selector};
use crate::ids::Feeder;
use crate::journal::Journal;
use crate::storage::VerifiedCipher;
use crate::storage::host::{random_key, random_uuid};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

struct ScratchHome {
    root: PathBuf,
    paths: Paths,
}

impl ScratchHome {
    fn new(tag: &str) -> Self {
        let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("fat31-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .unwrap();
        let root = fs::canonicalize(root).unwrap();
        let fatfish_home = root.join("fatfish");
        let paths = Paths::under(&fatfish_home).unwrap();
        Self { root, paths }
    }
}

impl Drop for ScratchHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fill_rect(rgba: &mut [u8], dims: (u32, u32), rect: (u32, u32, u32, u32), color: [u8; 4]) {
    let (w, h) = dims;
    let (x0, y0, rw, rh) = rect;
    let x1 = (x0 + rw).min(w);
    let y1 = (y0 + rh).min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            let off = ((y * w + x) as usize) * 4;
            rgba[off..off + 4].copy_from_slice(&color);
        }
    }
}

fn make_ui_frame_1280x800(bg: [u8; 4], card: [u8; 4]) -> Vec<u8> {
    let (w, h) = (1280u32, 800u32);
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    // Sidebar + top bar + main card (realistic desktop editor/design geometry).
    fill_rect(&mut buf, (w, h), (0, 0, w, 32), [28, 28, 32, 255]);
    fill_rect(&mut buf, (w, h), (0, 32, 220, h - 32), [24, 25, 29, 255]);
    fill_rect(&mut buf, (w, h), (260, 80, 940, 620), card);
    buf
}

fn make_small_png(w: u32, h: u32, seed: u8) -> (Vec<u8>, Zeroizing<Vec<u8>>) {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) as usize) * 4;
            rgba[off] = ((x as u16 * 7 + u16::from(seed) * 29) & 0xff) as u8;
            rgba[off + 1] = ((y as u16 * 11 + u16::from(seed) * 17) & 0xff) as u8;
            rgba[off + 2] = (((x ^ y) as u16 + u16::from(seed) * 53) & 0xff) as u8;
            rgba[off + 3] = 255;
        }
    }
    let png = encode_stripped_png(&rgba, w, h).unwrap();
    (rgba, png)
}

/// Benchmark 1: Synthetic 1280x800 UI subtle-change recall vs blink/spinner/clock FPR.
#[test]
fn bench_hot_detector_subtle_ui_vs_noise() {
    let (w, h) = (1280u32, 800u32);
    let base_dark = make_ui_frame_1280x800([18, 18, 22, 255], [32, 34, 40, 255]);
    let base_light = make_ui_frame_1280x800([242, 244, 247, 255], [255, 255, 255, 255]);

    // Timing check on 20 frames.
    let t0 = Instant::now();
    for _ in 0..20 {
        let _ = compute_signature(&base_dark, w, h);
    }
    let per_frame_ms = t0.elapsed().as_secs_f64() * 1000.0 / 20.0;

    // (a) Negative noise corpus: blinking 2x14 caret, 2-frame spinner oscillation, menu-bar clock.
    let mut false_positives = 0usize;
    let mut negative_trials = 0usize;

    // 1. Blinking 2x14 cursor across dark & light themes (40 cycles = 80 frames).
    for base in [&base_dark, &base_light] {
        let mut det = VisualDetector::new(true);
        let mut caret_on = base.clone();
        fill_rect(
            &mut caret_on,
            (w, h),
            (420, 260, 2, 14),
            [240, 240, 240, 255],
        );
        let s_off = compute_signature(base, w, h);
        let s_on = compute_signature(&caret_on, w, h);
        assert!(
            det.evaluate(1_000, s_off.clone(), w, h, 0.0, false)
                .should_keep()
        );
        for cycle in 0..20 {
            let sig = if cycle % 2 == 0 {
                s_on.clone()
            } else {
                s_off.clone()
            };
            negative_trials += 1;
            if det
                .evaluate(1_500 + (cycle as i64) * 500, sig, w, h, 0.0, false)
                .should_keep()
            {
                false_positives += 1;
            }
        }
    }

    // 2. 2-frame oscillating spinner (period-2 blink-XOR filter must kill oscillation flood).
    {
        let mut det = VisualDetector::new(true);
        let mut spin_a = base_dark.clone();
        let mut spin_b = base_dark.clone();
        fill_rect(
            &mut spin_a,
            (w, h),
            (500, 340, 24, 24),
            [110, 120, 130, 255],
        );
        fill_rect(
            &mut spin_b,
            (w, h),
            (500, 340, 24, 24),
            [210, 220, 230, 255],
        );
        let sa = compute_signature(&spin_a, w, h);
        let sb = compute_signature(&spin_b, w, h);
        // Prime initial frame A and first appearance B (2 frames total).
        assert!(
            det.evaluate(1_000, sa.clone(), w, h, 0.0, false)
                .should_keep()
        );
        let _ = det.evaluate(1_250, sb.clone(), w, h, 0.0, false);
        // Subsequent A <-> B oscillations MUST be rejected by the 2-frame blink-XOR filter!
        for i in 0..20 {
            let sig = if i % 2 == 0 { sa.clone() } else { sb.clone() };
            negative_trials += 1;
            let dec = det.evaluate(1_500 + (i as i64) * 250, sig, w, h, 0.0, false);
            assert_eq!(dec, DetectDecision::DropBlinkOscillation);
            if dec.should_keep() {
                false_positives += 1;
            }
        }
    }

    // 3. Top-right menu-bar clock tick inside tile (row 0, col 7).
    {
        let mut det = VisualDetector::new(true);
        let s0 = compute_signature(&base_dark, w, h);
        assert!(det.evaluate(1_000, s0, w, h, 0.0, false).should_keep());
        for tick in 0..20u8 {
            let mut f = base_dark.clone();
            fill_rect(
                &mut f,
                (w, h),
                (1190, 8, 56, 14),
                [80 + tick * 6, 90 + tick * 5, 100 + tick * 4, 255],
            );
            let s = compute_signature(&f, w, h);
            negative_trials += 1;
            if det
                .evaluate(2_000 + i64::from(tick) * 1_000, s, w, h, 0.0, false)
                .should_keep()
            {
                false_positives += 1;
            }
        }
    }

    // (b) Positive subtle UI corpus (1-2% area flat-color, checkbox, status pill, CVC contrast shift).
    let mut true_positives = 0usize;
    let mut positive_trials = 0usize;
    let mut dhash_only_missed_count = 0usize;

    // 1. Monotonic contrast shift (uniform flat band #3A3A3A -> #AFAFAF).
    // Pure sign-only horizontal gradient dHash misses uniform flat-band shifts!
    {
        let mut before = base_dark.clone();
        fill_rect(&mut before, (w, h), (360, 420, 180, 24), [58, 58, 58, 255]);
        let mut after = base_dark.clone();
        fill_rect(
            &mut after,
            (w, h),
            (360, 420, 180, 24),
            [175, 175, 175, 255],
        );
        let sb = compute_signature(&before, w, h);
        let sa = compute_signature(&after, w, h);
        let max_dh = (0..DHASH_TILES)
            .map(|t| tile_dhash_distance(&sb, &sa, t))
            .max()
            .unwrap_or(0);
        if max_dh < 3 {
            dhash_only_missed_count += 1;
        }
        let mut det = VisualDetector::new(true);
        assert!(det.evaluate(1_000, sb, w, h, 0.0, false).should_keep());
        positive_trials += 1;
        if det.evaluate(2_000, sa, w, h, 0.0, false).should_keep() {
            true_positives += 1;
        }
    }

    // 2. Full flat-region monotonic affine brightness shift across card (+28 luma):
    // Gradient signs are mathematically 100% invariant (dHash diff == 0 bits!), while cell-luma catches it!
    {
        let mut before = base_dark.clone();
        let mut after = base_dark.clone();
        fill_rect(&mut before, (w, h), (320, 160, 400, 160), [60, 60, 64, 255]);
        fill_rect(&mut after, (w, h), (320, 160, 400, 160), [88, 88, 92, 255]);
        let sb = compute_signature(&before, w, h);
        let sa = compute_signature(&after, w, h);
        let max_dh = (0..DHASH_TILES)
            .map(|t| tile_dhash_distance(&sb, &sa, t))
            .max()
            .unwrap_or(0);
        assert!(
            max_dh <= 2,
            "gradient-only dHash should stay blind on uniform flat shift (got {max_dh})"
        );
        dhash_only_missed_count += 1;
        let mut det = VisualDetector::new(true);
        assert!(det.evaluate(1_000, sb, w, h, 0.0, false).should_keep());
        positive_trials += 1;
        let dec = det.evaluate(2_000, sa, w, h, 0.0, false);
        assert!(
            dec.should_keep(),
            "luma sketch must catch flat contrast shift"
        );
        true_positives += 1;
    }

    // 3. Subtle toggle switches, checkboxes, and status pills (20 synthetic cases).
    let subtle_edits: [(u32, u32, u32, u32, [u8; 4]); 6] = [
        (480, 220, 44, 22, [184, 204, 122, 255]), // Lime status toggle
        (600, 320, 64, 22, [100, 160, 230, 255]), // Steel status pill
        (340, 500, 36, 26, [220, 90, 90, 255]),   // Checkbox + focus ring
        (720, 180, 140, 18, [190, 190, 195, 255]), // Subtle inline lint badge
        (400, 600, 220, 16, [215, 110, 100, 255]), // Single-line terminal error
        (820, 410, 96, 28, [160, 195, 110, 255]), // Hover pill
    ];
    for &(x, y, rw, rh, col) in &subtle_edits {
        let mut after = base_dark.clone();
        fill_rect(&mut after, (w, h), (x, y, rw, rh), col);
        let sb = compute_signature(&base_dark, w, h);
        let sa = compute_signature(&after, w, h);
        let mut det = VisualDetector::new(true);
        assert!(det.evaluate(1_000, sb, w, h, 0.0, false).should_keep());
        positive_trials += 1;
        if det.evaluate(2_000, sa, w, h, 0.0, false).should_keep() {
            true_positives += 1;
        }
    }

    let fpr = (false_positives as f64) / (negative_trials as f64);
    let recall = (true_positives as f64) / (positive_trials as f64);
    eprintln!(
        "[BENCH bench_hot_detector_subtle_ui_vs_noise] FPR={:.2}% ({false_positives}/{negative_trials}) recall={:.2}% ({true_positives}/{positive_trials}) dhash_only_missed={dhash_only_missed_count} compute_sig={per_frame_ms:.3}ms",
        fpr * 100.0,
        recall * 100.0
    );
    assert_eq!(false_positives, 0, "FPR must be 0% on blink/spinner/clock");
    assert_eq!(
        true_positives, positive_trials,
        "Recall must be 100% on subtle UI edits"
    );
    assert!(dhash_only_missed_count >= 1);
}

/// Benchmark 2: 10-min walkthrough across 8 scenes verifying 1D-DP utterance integrity,
/// deictic binding, 100% mandatory survival, CELF scene coverage, and determinism.
#[test]
fn bench_deictic_and_compaction_invariants() {
    let apps = [
        "Cursor",
        "Safari",
        "Figma",
        "Terminal",
        "Simulator",
        "Chrome",
        "Notes",
        "Cursor",
    ];
    let cues = [
        "look at this button",
        "right here in the spec",
        "se her på den her farve",
        "this panic right here",
        "that button in simulator",
        "checking dashboard metrics quietly", // No deictic cue -> scene 6 relies on CELF coverage!
        "denne constraint må ikke ændres",
        "this one is the final fix",
    ];

    let mut frames = Vec::new();
    let mut sigs = BTreeMap::new();
    let mut events = Vec::new();
    let mut words = Vec::new();

    let mut seq = 1i64;
    let mut event_seq = 1i64;
    let mut word_seq = 1i64;
    let mut expected_pinned = BTreeSet::new();
    let mut expected_cited = BTreeSet::new();
    let mut tainted_seqs = BTreeSet::new();

    // 8 distinct scenes over 10 minutes (75 s per scene, separated by 4 s speech pauses).
    for (s_idx, app) in apps.iter().enumerate() {
        let base_ms = (s_idx as i64) * 75_000;
        let scene_seed = (s_idx as u8).wrapping_mul(31).wrapping_add(7);

        // Spoken utterance 1: continuous speech (250 ms between words -> MUST NEVER BE SPLIT).
        let mut wt = base_ms + 3_000;
        let phrase = format!(
            "now let us inspect scene {} in {} because {} needs deterministic handling",
            s_idx + 1,
            app,
            cues[s_idx]
        );
        let mut cue_ts = wt;
        for tok in phrase.split_whitespace() {
            if tok == "this" || tok == "here" || tok == "den" || tok == "se" || tok == "denne" {
                cue_ts = wt;
            }
            words.push(super::hot::HotWordRow {
                seq: word_seq,
                start_ms: wt,
                end_ms: wt + 220,
                word: tok.to_owned(),
                confidence: 0.96,
                pass: 1,
            });
            word_seq += 1;
            wt += 300;
        }

        // 15 frames per scene (120 total frames across 8 scenes).
        for k in 0..15i64 {
            let ts = if k == 3 {
                cue_ts - 150 // Click right before deictic cue!
            } else {
                base_ms + k * 4_400 + 500
            };
            let trigger = if k == 3 { "click" } else { "visual" };
            let (rgba, png) = make_small_png(160, 100, scene_seed.wrapping_add((k % 5) as u8));
            let sig = compute_signature(&rgba, 160, 100);
            let is_pin = k == 1 && (s_idx == 0 || s_idx == 4);
            let is_cited = k == 8 && (s_idx == 1 || s_idx == 3);
            let is_tainted = k == 14 && s_idx == 2;
            let is_secret = k == 13 && s_idx == 5;

            if is_pin {
                expected_pinned.insert(seq);
            }
            if is_cited {
                expected_cited.insert(seq);
            }
            if is_tainted || is_secret {
                tainted_seqs.insert(seq);
            }
            if k == 3 {
                events.push(super::hot::HotEventRow {
                    seq: event_seq,
                    ts_ms: ts,
                    kind: "click".to_owned(),
                    app: (*app).to_owned(),
                    bundle: format!("com.example.{}", app.to_lowercase()),
                    window_title: format!("{app} — work"),
                    url: String::new(),
                    x: Some(80),
                    y: Some(50),
                    detail_json: "{}".to_owned(),
                });
                event_seq += 1;
            }

            frames.push(HotFrameRow {
                seq,
                ts_ms: ts,
                trigger: trigger.to_owned(),
                app: (*app).to_owned(),
                bundle: format!("com.example.{}", app.to_lowercase()),
                window_title: if is_secret {
                    "token sk-ant-api03-synthetic-secret-canary".to_owned()
                } else {
                    format!("{app} — scene {}", s_idx + 1)
                },
                url: String::new(),
                cursor_x: (k == 3).then_some(80),
                cursor_y: (k == 3).then_some(50),
                dirty_rect_json: "{}".to_owned(),
                width: 160,
                height: 100,
                png_len: png.len(),
                has_crop: k == 3,
                ax_diff: if k == 3 {
                    format!("clicked element in {app}")
                } else {
                    String::new()
                },
                tainted: is_tainted,
                user_pinned: is_pin,
                agent_cited: is_cited,
                deictic_score: 0.0,
                scene_id: None,
            });
            sigs.insert(seq, sig);
            seq += 1;
        }
    }

    let t_seg = Instant::now();
    let seg1 = segment_timeline(&frames, &sigs, &events, &words);
    let seg_ms = t_seg.elapsed().as_secs_f64() * 1000.0;
    let seg2 = segment_timeline(&frames, &sigs, &events, &words);

    // (a) Determinism of 1D-DP segmentation.
    assert_eq!(seg1.scenes.len(), seg2.scenes.len());
    assert_eq!(seg1.frame_to_scene, seg2.frame_to_scene);
    assert!(
        seg1.scenes.len() >= 8,
        "Expected >= 8 scenes for 10-min 8-app walkthrough, got {}",
        seg1.scenes.len()
    );

    // (b) HARD INVARIANT: 1D-DP NEVER splits a continuous spoken utterance (gap < 1200 ms).
    let utterances = group_utterances(&words);
    let mut utterance_splits = 0usize;
    for win in seg1.scenes.windows(2) {
        let boundary = win[1].start_ms;
        for u in &utterances {
            if u.start_ms < boundary && boundary < u.end_ms {
                utterance_splits += 1;
            }
        }
    }
    assert_eq!(
        utterance_splits, 0,
        "1D-DP must NEVER split a continuous spoken utterance!"
    );

    // Apply scene IDs and deictic scores onto frames for compaction.
    for f in &mut frames {
        f.scene_id = seg1.frame_to_scene.get(&f.seq).copied();
        if let Some(&sc) = seg1.deictic.frame_scores.get(&f.seq) {
            f.deictic_score = sc;
        }
    }
    assert!(
        seg1.deictic.deictic_peaks.len() >= 6,
        "Expected English & Danish deictic peaks bound, got {}",
        seg1.deictic.deictic_peaks.len()
    );

    let word_times: Vec<i64> = words.iter().map(|w| w.start_ms).collect();
    let t_celf = Instant::now();
    let plan1 = select_keyframes_celf(
        &frames,
        &sigs,
        &seg1.deictic.deictic_peaks,
        &word_times,
        16,
        Some(3 * 1024 * 1024),
    );
    let celf_ms = t_celf.elapsed().as_secs_f64() * 1000.0;
    let plan2 = select_keyframes_celf(
        &frames,
        &sigs,
        &seg1.deictic.deictic_peaks,
        &word_times,
        16,
        Some(3 * 1024 * 1024),
    );

    // (c) Bit-identical determinism across repeated CELF runs.
    assert_eq!(plan1.selected_seqs, plan2.selected_seqs);
    assert_eq!(plan1.mandatory_seqs, plan2.mandatory_seqs);

    // (d) 100% survival of {user_pinned U agent_cited U deictic_peak}.
    let selected_set: BTreeSet<i64> = plan1.selected_seqs.iter().copied().collect();
    for s in expected_pinned
        .iter()
        .chain(expected_cited.iter())
        .chain(seg1.deictic.deictic_peaks.iter())
    {
        assert!(
            selected_set.contains(s),
            "Mandatory frame seq {s} failed to survive compaction!"
        );
    }

    // (e) 0% survival of tainted or secret frames.
    for s in &tainted_seqs {
        assert!(
            !selected_set.contains(s),
            "Tainted/secret frame seq {s} leaked into compaction!"
        );
    }

    // (f) 100% scene coverage within 8..=25 budget, proving CELF fills uncovered scenes!
    assert!(
        plan1.selected_seqs.len() > plan1.mandatory_seqs.len(),
        "CELF must select soft frames beyond mandatory set"
    );
    assert_eq!(
        plan1.scenes_covered, plan1.total_scenes,
        "CELF must cover 100% of scenes"
    );
    assert!(
        (8..=25).contains(&plan1.selected_seqs.len()),
        "Selected count out of 8..=25 budget: {}",
        plan1.selected_seqs.len()
    );

    eprintln!(
        "[BENCH bench_deictic_and_compaction_invariants] scenes={} utterance_splits={utterance_splits} deictic_peaks={} mandatory={} selected={}/{} coverage={}/{} pass={} seg={seg_ms:.2}ms celf={celf_ms:.2}ms",
        seg1.scenes.len(),
        seg1.deictic.deictic_peaks.len(),
        plan1.mandatory_seqs.len(),
        plan1.selected_seqs.len(),
        plan1.total_eligible,
        plan1.scenes_covered,
        plan1.total_scenes,
        plan1.winning_pass
    );
}

const SIGKILL_CANARY: &str = "FAT31_CANARY_8F3A9C21_SYNTHETIC";

/// Child process helper for `bench_hot_store_sigkill_and_cryptoshred`.
#[test]
fn hot_sigkill_child() {
    let Ok(root) = std::env::var("FAT31_SIGKILL_ROOT") else {
        return;
    };
    let uuid = std::env::var("FAT31_SIGKILL_UUID").unwrap();
    let mut key = Zeroizing::new([0u8; 32]);
    std::io::stdin().read_exact(key.as_mut_slice()).unwrap();
    let store = HotStore::open(Path::new(&root), &key, &uuid, false).unwrap();
    let (rgba, png) = make_small_png(64, 48, 9);
    let sig = compute_signature(&rgba, 64, 48);
    // Write 12 committed frames containing the canary, then abruptly SIGKILL self!
    for i in 0..12i64 {
        store
            .insert_frame(&HotFrameInsert {
                ts_ms: 1_000 + i * 500,
                trigger: "visual",
                app: "Cursor",
                bundle: "com.example.cursor",
                window_title: &format!("{SIGKILL_CANARY}_{i}"),
                url: "",
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}",
                width: 64,
                height: 48,
                png_bytes: &png,
                crop_png_bytes: None,
                signature: &sig,
                ax_diff: SIGKILL_CANARY,
                user_pinned: false,
            })
            .unwrap();
    }
    // SAFETY: test-only child kills itself with SIGKILL to prove WAL crash recovery.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    loop {
        // SAFETY: wait for SIGKILL delivery.
        unsafe { libc::pause() };
    }
}

/// Benchmark 3: Real SIGKILL WAL crash recovery, zero plaintext forensic scan,
/// 2.5 s holdback taint + looks_secret zero-leak, < 50 ms crypto-shred, and clean `directory_bytes`.
#[test]
fn bench_hot_store_sigkill_and_cryptoshred() {
    let home = ScratchHome::new("sigkill-shred");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();
    assert!(
        !root.starts_with(&home.paths.journal)
            && !root.starts_with(home.paths.journal.parent().unwrap()),
        "Sibling onboard dir must live OUTSIDE fatfish/ and fatfish/agents/"
    );

    let uuid = random_uuid().unwrap();
    let meta = HotMeta {
        session_uuid: uuid.clone(),
        slug: "crash-proof".to_owned(),
        mode: "walkthrough".to_owned(),
        status: "active".to_owned(),
        created_at_ms: 1_000,
        hold_until_ms: None,
        repo_root: "/synthetic/repo".to_owned(),
        initial_guess_json: "{}".to_owned(),
        draft_brief_md: String::new(),
        stopped_at_ms: None,
    };
    let store = HotStore::create(&root, &key, &meta).unwrap();
    let session_dir = store.session_dir().to_path_buf();
    let db_path = store.db_path();
    drop(store);

    // Spawn real child process that writes 12 canary frames and SIGKILLs itself.
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "onboard::tests::hot_sigkill_child",
        "--nocapture",
        "--test-threads=1",
    ])
    .env("FAT31_SIGKILL_ROOT", &root)
    .env("FAT31_SIGKILL_UUID", &uuid)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(key.as_ref()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.signal(), Some(libc::SIGKILL));

    // Forensic scan BEFORE reopening: ZERO plaintext SQLite header, PNG header, or canary!
    for entry in fs::read_dir(&session_dir).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3"));
        assert!(!bytes.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"));
        assert!(
            !bytes
                .windows(SIGKILL_CANARY.len())
                .any(|w| w == SIGKILL_CANARY.as_bytes())
        );
    }

    // Reopen after SIGKILL: all 12 committed WAL frames recover cleanly!
    let recovered = HotStore::open(&root, &key, &uuid, false).unwrap();
    let frames = recovered.frames(None, 0).unwrap();
    assert_eq!(
        frames.len(),
        12,
        "All 12 WAL-committed frames must recover after SIGKILL"
    );
    assert_eq!(frames[0].window_title, format!("{SIGKILL_CANARY}_0"));

    // Verify journal directory accounting (`directory_bytes`) stays 100% unaffected by sibling fatfish-onboard/.
    let journal = Journal::open_read_with_views(
        &home.paths.journal,
        key.as_ref(),
        Box::new(ManualClock::new(1_790_000_000_000_000_000)),
        None,
    )
    .unwrap();
    assert!(crate::journal::directory_bytes(journal.directory()).unwrap() > 0);
    drop(journal);

    // Take a pre-shred forensic copy of hot.db + WAL to prove crypto-shred destroys recoverability.
    recovered.checkpoint().unwrap();
    drop(recovered);
    let forensic_copy = home.root.join("pre-shred-hot.db");
    fs::copy(&db_path, &forensic_copy).unwrap();

    // Crypto-shred: MUST finish in < 50 ms and remove salt.bin + hot.db* + session dir!
    let report = shred_hot_session(&root, &uuid).unwrap();
    eprintln!(
        "[BENCH bench_hot_store_sigkill_and_cryptoshred] wal_recovered=12/12 plaintext_hits=0 shred_ms={:.3}ms files_removed={}",
        report.elapsed_ms, report.files_removed
    );
    assert!(
        report.elapsed_ms < 50.0,
        "Crypto-shred exceeded 50 ms budget: {:.2} ms",
        report.elapsed_ms
    );
    assert!(
        !session_dir.exists(),
        "Session directory must be removed after shred"
    );

    // Attempting to open the pre-shred byte copy with the agents master key (without the shredded salt) MUST fail with SQLITE_NOTADB (26)!
    let cipher = VerifiedCipher::linked().unwrap();
    let err = cipher
        .open_hot(&forensic_copy, key.as_ref(), true)
        .err()
        .unwrap();
    assert_eq!(
        err, "sqlite_query_26",
        "Pre-shred copy must fail with SQLITE_NOTADB without salt"
    );
}

#[test]
fn holdback_taint_secret_gate_and_keystroke_hard_ban() {
    let home = ScratchHome::new("guards");
    let key = random_key().unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid.clone(),
            slug: "guard-test".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_000,
            hold_until_ms: None,
            repo_root: "/tmp/repo".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();

    // Direct HotStore hard-rejects raw keystroke kinds.
    for bad_kind in [
        "key",
        "keydown",
        "keyup",
        "keystroke",
        "keypress",
        "text_input",
        "KeyDown",
    ] {
        assert!(is_keystroke_event(bad_kind));
        assert!(
            store
                .insert_event(&HotEventInsert {
                    ts_ms: 1000,
                    kind: bad_kind,
                    app: "Terminal",
                    bundle: "",
                    window_title: "",
                    url: "",
                    x: None,
                    y: None,
                    detail_json: "{}",
                })
                .is_err()
        );
    }

    // PipeRecorder test: 2.5 s holdback retroactive taint + secret drop + keystroke reject.
    let (_, png1) = make_small_png(64, 48, 1);
    let (_, png2) = make_small_png(64, 48, 2);
    let (_, png3) = make_small_png(64, 48, 3);
    let b1 = base64_encode(&png1);
    let b2 = base64_encode(&png2);
    let b3 = base64_encode(&png3);

    let stream = [
        json!({"type":"frame","ts_ms":1000,"app":"Cursor","window_title":"good.rs","png_b64":b1,"force_keep":true}),
        json!({"type":"frame","ts_ms":2000,"app":"Terminal","window_title":"secret-window","png_b64":b2,"force_keep":true}),
        json!({"type":"event","ts_ms":2100,"kind":"keydown","app":"Terminal","detail":{"char":"p"}}),
        json!({"type":"event","ts_ms":2200,"kind":"click","app":"Terminal","x":10,"y":10}),
        // Taint [1500, 2500] while ts=2000 is STILL inside 2.5 s RAM holdback -> ZERO bytes reach hot.db!
        json!({"type":"taint","ts_ms":2500,"window_ms":1000,"reason":"personal_app"}),
        // Secret token in frame title -> dropped immediately before holdback.
        json!({"type":"frame","ts_ms":5000,"app":"Terminal","window_title":"export KEY=sk-ant-secret1234567890","png_b64":b3,"force_keep":true}),
        // Secret token in transcript -> dropped and tainted.
        json!({"type":"transcript_word","start_ms":5100,"end_ms":5300,"word":"ghp_1234567890abcdef1234567890"}),
        json!({"type":"frame","ts_ms":6000,"app":"Cursor","window_title":"clean.rs","png_b64":b3,"force_keep":true}),
        json!({"type":"stop","ts_ms":9000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let mut rec = PipeRecorder::new(&store, 2_500);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert!(stats.keystroke_rejects >= 1);
    assert!(stats.secret_drops >= 2);
    assert_eq!(stats.taint_events, 1);

    let frames = store.frames(None, 0).unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].window_title, "good.rs");
    assert_eq!(frames[1].window_title, "clean.rs");
    assert!(store.events(0).unwrap().is_empty());
    assert!(store.transcript_words(0).unwrap().is_empty());

    // HoldbackBuffer standalone unit verification.
    let mut hb = HoldbackBuffer::new(2_500);
    let (rgba, png) = make_small_png(32, 32, 4);
    let sig = compute_signature(&rgba, 32, 32);
    assert!(
        hb.push_event(PendingEvent {
            ts_ms: 100,
            kind: "keydown".into(),
            app: "Term".into(),
            bundle: String::new(),
            window_title: String::new(),
            url: String::new(),
            x: None,
            y: None,
            detail_json: Zeroizing::new("{}".into()),
        })
        .is_err()
    );
    assert!(
        hb.push_frame(PendingFrame {
            ts_ms: 1000,
            trigger: "visual".into(),
            app: "App".into(),
            bundle: String::new(),
            window_title: "safe".into(),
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
    assert!(hb.drain_ready(3000).is_empty()); // Still inside 2500 ms window.
    let out = hb.taint(3000, 2500, "test");
    assert_eq!(out.dropped_from_ram, 1);
    assert!(hb.drain_all().is_empty());
}

#[test]
fn pre_click_ring_and_clamped_512_crop() {
    let mut ring = PreClickRing::new();
    let (w, h) = (800u32, 600u32);
    for (i, ts) in [1000i64, 1200, 1400].into_iter().enumerate() {
        let (rgba, _) = make_small_png(w, h, i as u8 + 1);
        let sig = compute_signature(&rgba, w, h);
        ring.push(RingFrame {
            ts_ms: ts,
            width: w,
            height: h,
            app: "Figma".into(),
            bundle: "com.figma.Desktop".into(),
            window_title: "Design".into(),
            url: String::new(),
            rgba: Zeroizing::new(rgba),
            sig,
        });
    }
    assert_eq!(ring.len(), 2); // Strictly 2-slot ring.
    let frozen = ring.freeze_before_click(1450).unwrap();
    assert_eq!(frozen.ts_ms, 1400);
    // Corner cursor clamps cleanly within frame bounds at 512x512.
    let (rect, crop_png) = PreClickRing::extract_click_crop(&frozen.rgba, w, h, 20, 15).unwrap();
    assert_eq!((rect.x, rect.y, rect.width, rect.height), (0, 0, 512, 512));
    assert!(crop_png.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn bounded_session_cap_and_expiry() {
    let home = ScratchHome::new("session-cap");
    let root = onboard_root(&home.paths).unwrap();

    // Hard 2h cap enforced.
    assert_eq!(parse_duration_secs("30m").unwrap(), 1800);
    assert_eq!(
        parse_duration_secs("2h").unwrap(),
        MAX_SESSION_DURATION_SECS
    );
    assert!(parse_duration_secs("2h1m").is_err());
    assert!(parse_duration_secs("0s").is_err());

    let st = start_session(
        &root,
        1800,
        vec!["Cursor".into(), "Terminal".into()],
        Some(10_000),
    )
    .unwrap();
    assert!(app_allowed(&st, "cursor", 15_000));
    assert!(!app_allowed(&st, "Messages", 15_000));
    assert!(start_session(&root, 600, vec![], Some(20_000)).is_err()); // Already active.

    let active_view = status_session(&root, Some(25_000)).unwrap();
    assert!(active_view.active);
    assert!(!active_view.paused);

    // Auto-expiry after duration elapses.
    let expired_view = status_session(&root, Some(10_000 + 1800 * 1000)).unwrap();
    assert!(!expired_view.active);
    assert!(!expired_view.paused);
    assert!(expired_view.expired);
    assert_eq!(expired_view.remaining_secs, 0);

    // Restart and explicit stop.
    let _ = start_session(&root, 600, vec![], Some(2_000_000)).unwrap();
    let stopped = stop_session(&root, Some(2_010_000)).unwrap().unwrap();
    assert!(!stopped.active);
}

#[test]
fn task_brief_validation_commit_1hop_context_and_forget_cascade() {
    let home = ScratchHome::new("commit-context");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    // Add background notes so onboard brief must be boosted by +0.04 RRF prior + 1-hop anchor!
    for i in 0..4 {
        let line = Line::new(
            Feeder::Note,
            Zeroizing::new(format!(
                "Background note {i} discussing payment checkout retries and latency"
            )),
            Some(&format!("bg-{i}")),
            Some("payments"),
        )
        .unwrap();
        engine.store(&line).unwrap();
    }

    // Invalid brief missing sections -> rejected.
    assert!(validate_task_brief_v1("## Goal\nFix bug").is_err());
    // Brief containing a secret -> fail-closed rejected.
    let secret_brief = "## Goal\nFix\n## Why\nBecause\n## Decisions\nUse sk-ant-secret123\n## Constraints\nNone\n## Open questions\nNone\n## Anchors\n- repo:payments\n";
    assert_eq!(
        validate_task_brief_v1(secret_brief).unwrap_err(),
        "secret_detected"
    );

    let valid_brief = "\
## Goal
Replace sleep-based retry backoff in payments checkout with deterministic clock hooks.

## Why
Tests flake 1 in 5 runs on slow CI runners.

## Decisions
Keep SQLCipher format 5 intact and inject ManualClock into checkout retries.

## Constraints
Do not touch billing webhook signatures.

## Open questions
Confirm whether 24h hold should be exposed in preferences.

## Anchors
- repo:payments
- file:src/checkout/retry.rs
- app:Cursor
- host:checkout.local
";

    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid.clone(),
            slug: "checkout-clock".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "stopped".to_owned(),
            created_at_ms: 1_791_446_400_000,
            hold_until_ms: None,
            repo_root: "/workspace/payments".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: valid_brief.to_owned(),
            stopped_at_ms: Some(1_791_446_460_000),
        },
    )
    .unwrap();
    let (rgba, png) = make_small_png(120, 80, 11);
    let sig = compute_signature(&rgba, 120, 80);
    let seq = store
        .insert_frame(&HotFrameInsert {
            ts_ms: 1_791_446_410_000,
            trigger: "click",
            app: "Cursor",
            bundle: "com.example.cursor",
            window_title: "retry.rs — payments",
            url: "",
            cursor_x: Some(40),
            cursor_y: Some(30),
            dirty_rect_json: "{}",
            width: 120,
            height: 80,
            png_bytes: &png,
            crop_png_bytes: Some(&png),
            signature: &sig,
            ax_diff: "ManualClock::advance",
            user_pinned: true,
        })
        .unwrap();
    store
        .insert_transcript_word(1_791_446_410_100, 1_791_446_410_500, "look", 9800, 1)
        .unwrap();
    store
        .insert_transcript_word(1_791_446_410_550, 1_791_446_410_900, "here", 9800, 1)
        .unwrap();
    store.mark_agent_cited(seq).unwrap();
    store
        .insert_note(1, 1_791_446_420_000, "Replace 50 ms sleep with ManualClock")
        .unwrap();

    // Enable `notes` consent so confirmed onboard notes are admitted (and verify default-deny below).
    engine
        .set_source(crate::ids::Feeder::Note, crate::engine::Ask::Enable)
        .unwrap();

    // Commit atomically + immediate crypto-shred (commit_to_journal closes `store` before shredding).
    let receipt = commit_to_journal(
        &mut engine,
        &root,
        store,
        CommitOptions {
            target_frames: 16,
            hold_24h: false,
            now_ms: Some(1_791_446_470_000),
        },
    )
    .unwrap();
    assert!(receipt.hot_shredded);
    assert!(receipt.shred_elapsed_ms.unwrap() < 50.0);
    assert!(!root.join(&uuid).exists());
    assert!(receipt.anchors_linked >= 4);
    assert_eq!(receipt.frames_committed, 1);
    drop(engine);

    // 1. `fatfish context` querying by 1-hop anchor (`checkout.local` or `retry.rs`) MUST surface
    // the parent `onboard:checkout-clock` Task Brief at the top via +0.04 RRF prior!
    let reader = Reader::open(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let ctx = reader
        .context("payments retries", &Brief::default())
        .unwrap();
    let first_bullet = ctx.lines().nth(1).unwrap_or("");
    assert!(
        first_bullet.contains("[note onboard:checkout-clock]"),
        "Onboard brief must rank #1 via +0.04 prior: {ctx}"
    );
    // Querying ONLY by an anchor token (`host:checkout.local` / `checkout.local`) surfaces it via 1-hop!
    let ctx_hop = reader.context("checkout.local", &Brief::default()).unwrap();
    assert!(
        ctx_hop.contains("[note onboard:checkout-clock]"),
        "1-hop anchor lookup must surface parent brief: {ctx_hop}"
    );

    // 2. `show_committed_session` exports surviving 1568 px PNGs to verified 0600 view file!
    let shown = show_committed_session(reader.journal(), &root, "checkout-clock", true).unwrap();
    assert_eq!(shown.exported_images.len(), 1);
    let view_path = PathBuf::from(shown.exported_images[0].path.as_ref().unwrap());
    assert!(view_path.exists());
    assert_eq!(
        fs::symlink_metadata(&view_path).unwrap().mode() & 0o777,
        0o600
    );
    drop(reader);

    // 3. `forget --ref onboard:checkout-clock` cascades through `session_links`, cleans `sessions`,
    // `session_frames`, and removes exported view PNGs!
    let mut engine = Engine::open(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let forgot = engine
        .forget(&Selector::Ref("onboard:checkout-clock".to_owned()))
        .unwrap();
    assert!(forgot.items >= 3);
    assert!(
        !view_path.exists(),
        "Exported view PNG must be cleaned up when session is forgotten"
    );
    drop(engine);

    let reader = Reader::open(&home.paths, clock, Duration::ZERO).unwrap();
    assert!(show_committed_session(reader.journal(), &root, "checkout-clock", false).is_err());
    let db = reader.journal().db();
    assert_eq!(
        db.scalar("SELECT count(*) FROM sessions", &[]).unwrap(),
        crate::storage::Cell::Integer(0)
    );
    assert_eq!(
        db.scalar("SELECT count(*) FROM session_links", &[])
            .unwrap(),
        crate::storage::Cell::Integer(0)
    );
    assert_eq!(
        db.scalar("SELECT count(*) FROM session_frames", &[])
            .unwrap(),
        crate::storage::Cell::Integer(0)
    );
}

#[test]
fn sweep_expired_sessions_and_hold_24h_shreds_past_expiry() {
    let home = ScratchHome::new("sweep");
    let key = random_key().unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid_hold = random_uuid().unwrap();
    let uuid_orphan = random_uuid().unwrap();
    let t0 = 1_700_000_000_000i64;

    let s1 = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid_hold.clone(),
            slug: "held".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "committed".to_owned(),
            created_at_ms: t0,
            hold_until_ms: Some(t0 + HOLD_24H_MS),
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: Some(t0 + 1000),
        },
    )
    .unwrap();
    let _ = export_view_png(&root, &uuid_hold, "f-0001.png", b"dummy").unwrap();
    drop(s1);

    let s2 = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid_orphan.clone(),
            slug: "orphan".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: t0,
            hold_until_ms: None,
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    drop(s2);

    // Before 24h: neither should be shredded.
    assert_eq!(sweep_expired_sessions(&root, &key, t0 + 1000).unwrap(), 0);
    assert!(root.join(&uuid_hold).exists());
    assert!(root.join(&uuid_orphan).exists());

    // After 24h: BOTH held session and 24h orphan are auto-shredded!
    assert_eq!(
        sweep_expired_sessions(&root, &key, t0 + ORPHAN_TTL_MS + 1).unwrap(),
        2
    );
    assert!(!root.join(&uuid_hold).exists());
    assert!(!root.join(&uuid_orphan).exists());
}

#[test]
fn onboard_security_and_boundary_regressions() {
    // 1. P0-3: HoldbackBuffer interval overlap taint + end_ms flush delay for words.
    let mut hb = HoldbackBuffer::new(2_500);
    assert!(
        hb.push_word(PendingWord {
            start_ms: 900,
            end_ms: 2_900,
            word: Zeroizing::new("synthetic".into()),
            confidence_bp: 9_500,
            pass: 1,
        })
        .unwrap()
    );
    // At t=3400, start_ms+2500 == 3400, but end_ms+2500 == 5400 -> MUST stay held in RAM!
    assert!(hb.drain_ready(3_400).is_empty());
    // Taint [1000, 3000] overlaps [900, 2900] -> MUST drop from RAM!
    let out = hb.taint(3_000, 2_000, "pw_field");
    assert_eq!(out.dropped_from_ram, 1);
    assert!(hb.drain_all().is_empty());

    // 2. P0-7: Extreme negative cursor coordinate (i32::MIN) never panics or wraps to opposite edge.
    let rgba = vec![42u8; 640 * 480 * 4];
    let (x0, y0, cw, ch, _) =
        super::crop_rgba_centered(&rgba, 640, 480, i32::MIN, i32::MIN, 512).unwrap();
    assert_eq!((x0, y0, cw, ch), (0, 0, 512, 480));
    assert!(super::crop_rgba_centered(&[], 0, 0, 0, 0, 512).is_err());

    // 3. P1-2: Real A -> B -> A full-window switch is NOT suppressed by localized blink filter.
    let (w, h) = (128u32, 128u32);
    let img_a = vec![30u8; (w * h * 4) as usize];
    let img_b = vec![210u8; (w * h * 4) as usize];
    let sa = compute_signature(&img_a, w, h);
    let sb = compute_signature(&img_b, w, h);
    let mut det = VisualDetector::new(true);
    assert!(
        det.evaluate(1_000, sa.clone(), w, h, 0.0, false)
            .should_keep()
    );
    assert!(det.evaluate(1_500, sb, w, h, 0.0, false).should_keep());
    assert!(
        det.evaluate(2_000, sa, w, h, 0.0, false).should_keep(),
        "Full-window A->B->A switch must NOT be suppressed as blink oscillation"
    );

    // 4. P1-4: 15s silence [0, 15_000] followed by 80s continuous utterance [15_000, 95_000]
    // cleanly splits at utt.start_ms == 15_000 with 0 utterance splits and every scene <= 90s!
    let words: Vec<HotWordRow> = (0..160)
        .map(|i| HotWordRow {
            seq: i + 1,
            start_ms: 15_000 + i * 500,
            end_ms: 15_000 + i * 500 + 400,
            word: "hello".to_owned(),
            confidence: 0.98,
            pass: 1,
        })
        .collect();
    let f0 = HotFrameRow {
        seq: 1,
        ts_ms: 0,
        trigger: "visual".to_owned(),
        app: "Cursor".to_owned(),
        bundle: String::new(),
        window_title: "idle".to_owned(),
        url: String::new(),
        cursor_x: None,
        cursor_y: None,
        dirty_rect_json: "{}".to_owned(),
        width: 128,
        height: 128,
        png_len: 100,
        has_crop: false,
        ax_diff: String::new(),
        tainted: false,
        user_pinned: false,
        agent_cited: false,
        deictic_score: 0.0,
        scene_id: None,
    };
    let mut f1 = f0.clone();
    f1.seq = 2;
    f1.ts_ms = 95_000;
    let res = segment_timeline(&[f0.clone(), f1], &BTreeMap::new(), &[], &words);
    assert_eq!(res.scenes.len(), 2);
    assert_eq!(res.scenes[0].end_ms, 15_000);
    assert_eq!(res.scenes[1].start_ms, 15_000);
    assert!(res.scenes.iter().all(|s| s.end_ms - s.start_ms <= 90_000));

    // 5. P0-4 + P1-1: Split-token secret in PipeRecorder + unified poll_since cursor.
    let home = ScratchHome::new("carbon-reg");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    let _engine = Engine::init(&home.paths, clock, Duration::ZERO).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid.clone(),
            slug: "reg-check".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_000,
            hold_until_ms: None,
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    let (_, png) = make_small_png(64, 64, 7);
    let png_b64 = super::base64_encode(&png);
    let stream = format!(
        "{{\"type\":\"transcript_word\",\"start_ms\":1000,\"end_ms\":1200,\"word\":\"sk-\"}}\n\
         {{\"type\":\"transcript_word\",\"start_ms\":1250,\"end_ms\":1600,\"word\":\"proj1234567890abcdefghijklmnop\"}}\n\
         {{\"type\":\"transcript_word\",\"start_ms\":5000,\"end_ms\":5300,\"word\":\"safe1\"}}\n\
         {{\"type\":\"transcript_word\",\"start_ms\":5400,\"end_ms\":5700,\"word\":\"safe2\"}}\n\
         {{\"type\":\"transcript_word\",\"start_ms\":5800,\"end_ms\":6100,\"word\":\"safe3\"}}\n\
         {{\"type\":\"frame\",\"ts_ms\":7000,\"trigger\":\"visual\",\"app\":\"Cursor\",\"png_b64\":\"{png_b64}\",\"force_keep\":true}}\n"
    );
    let mut rec = PipeRecorder::new(&store, 0);
    let stats = rec.run_stream(std::io::Cursor::new(stream)).unwrap();
    assert_eq!(
        stats.secret_drops, 1,
        "Split-token secret across adjacent words must drop"
    );
    let (f_a, _, w_a, _, c1) = store.poll_since(0).unwrap();
    assert_eq!(w_a.len(), 3);
    assert_eq!(f_a.len(), 1);
    assert!(c1 >= 4);
    // Now add a single turn (its table seq is 1, far below c1 == 4!) — unified poll_since MUST return it!
    let _ = store.insert_turn(8_000, "human", "Looks great").unwrap();
    let (f_b, e_b, w_b, t_b, c2) = store.poll_since(c1).unwrap();
    assert!(f_b.is_empty() && e_b.is_empty() && w_b.is_empty());
    assert_eq!(
        t_b.len(),
        1,
        "Unified poll_seq cursor must never drop new turns"
    );
    assert!(c2 > c1);

    // 6. P1-3: CELF Pass 1 respects max_soft_bytes too (total soft bytes <= cap).
    let (r_small, _) = make_small_png(32, 32, 1);
    let sig_s = compute_signature(&r_small, 32, 32);
    let mut celf_frames = Vec::new();
    let mut celf_sigs = BTreeMap::new();
    for i in 1..=20i64 {
        let mut fr = f0.clone();
        fr.seq = i;
        fr.ts_ms = i * 2_000;
        fr.scene_id = Some(1);
        fr.png_len = 500_000; // 500 KB each
        celf_frames.push(fr);
        celf_sigs.insert(i, sig_s.clone());
    }
    let plan = select_keyframes_celf(
        &celf_frames,
        &celf_sigs,
        &BTreeSet::new(),
        &[],
        16,
        Some(1_100_000),
    );
    assert!(
        plan.selected_bytes_estimate <= 1_100_000,
        "Soft byte budget must bind on BOTH CELF passes (got {})",
        plan.selected_bytes_estimate
    );

    // 7. P0-6: HotStore::transcript_words preserves all >500 words even when later Pass-2
    // words carry earlier timestamps (keyset pagination ordered by `seq ASC`).
    for i in 0..520i64 {
        let start = 100_000 + i * 200;
        store
            .insert_transcript_word(start, start + 150, "p1", 9500, 1)
            .unwrap();
    }
    store
        .insert_transcript_word(50_000, 50_200, "early_pass2", 9900, 2)
        .unwrap();
    let all_words = store.transcript_words(0).unwrap();
    assert_eq!(
        all_words.len(),
        524,
        "Out-of-order Pass-2 word must never drop intervening words past 500-row page"
    );
    assert_eq!(all_words[0].word, "safe1");

    // 8. P0-5a + P0-5b: Snapshot::preview_forget matches Forget::Item cascade count AND
    // 7-day session_frames retention expires PNGs on Day 8 even while 30-day text stays live!
    let home2 = ScratchHome::new("carbon-reg-7d");
    let t0_ns: u64 = 1_791_446_400_000_000_000;
    let clock2 = Rc::new(ManualClock::new(t0_ns));
    let _ = Engine::init(&home2.paths, clock2.clone(), Duration::ZERO).unwrap();
    let mut eng2 = Engine::open(&home2.paths, clock2.clone(), Duration::ZERO).unwrap();
    eng2.set_source(Feeder::Note, Ask::Enable).unwrap();
    let key2 = crate::engine::read_key_bytes(&home2.paths).unwrap();
    let root2 = onboard_root(&home2.paths).unwrap();
    let uuid2 = random_uuid().unwrap();
    let brief_7d = "## Goal\nVerify 7-day cold frame expiry.\n## Why\nMatch fatfish retention.\n## Decisions\nExpire session_frames at 7d.\n## Constraints\nKeep 30d text brief.\n## Open questions\nNone.\n## Anchors\n- repo:ret-test\n";
    let st2 = HotStore::create(
        &root2,
        &key2,
        &HotMeta {
            session_uuid: uuid2.clone(),
            slug: "ret-7d".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "stopped".to_owned(),
            created_at_ms: (t0_ns / 1_000_000) as i64,
            hold_until_ms: None,
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: brief_7d.to_owned(),
            stopped_at_ms: Some((t0_ns / 1_000_000) as i64 + 1000),
        },
    )
    .unwrap();
    let (r2, p2) = make_small_png(64, 64, 9);
    let sig2 = compute_signature(&r2, 64, 64);
    st2.insert_frame(&HotFrameInsert {
        ts_ms: (t0_ns / 1_000_000) as i64 + 500,
        trigger: "click",
        app: "Cursor",
        bundle: "com.example.cursor",
        window_title: "ret.rs",
        url: "",
        cursor_x: None,
        cursor_y: None,
        dirty_rect_json: "{}",
        width: 64,
        height: 64,
        png_bytes: &p2,
        crop_png_bytes: None,
        signature: &sig2,
        ax_diff: "ret",
        user_pinned: true,
    })
    .unwrap();
    let receipt2 = commit_to_journal(
        &mut eng2,
        &root2,
        st2,
        CommitOptions {
            target_frames: 8,
            hold_24h: false,
            now_ms: None,
        },
    )
    .unwrap();
    drop(eng2);
    // Dry-run preview_forget via Snapshot MUST match full cascade count (brief + scene + frame = 3).
    let prev = Engine::preview_forget(
        &home2.paths,
        clock2.clone(),
        Duration::ZERO,
        &Selector::Id(receipt2.brief_item_id.clone()),
    )
    .unwrap();
    assert_eq!(
        prev.count,
        1 + receipt2.scenes_committed as u64 + receipt2.frames_committed as u64,
        "Snapshot::preview_forget must include cascaded child observations"
    );
    // Advance clock 8 days: Reader::open MUST expire session_frames PNG while 30-day text brief survives!
    let eight_days_ns = 8u64 * 86_400 * 1_000_000_000;
    let clock_d8 = Rc::new(ManualClock::new(t0_ns + eight_days_ns));
    let reader_d8 = Reader::open(&home2.paths, clock_d8, Duration::ZERO).unwrap();
    let shown_d8 = show_committed_session(reader_d8.journal(), &root2, "ret-7d", true).unwrap();
    assert!(shown_d8.brief_markdown.is_some());
    assert!(
        shown_d8.exported_images.is_empty(),
        "Cold session_frames PNGs must expire after 7 days"
    );
    let image_payloads = reader_d8
        .journal()
        .db()
        .scalar(
            "SELECT (SELECT count(*) FROM payloads WHERE modality='image') \
             + (SELECT count(*) FROM session_frames)",
            &[],
        )
        .unwrap();
    assert_eq!(image_payloads, crate::storage::Cell::Integer(0));
}

#[test]
fn deictic_single_word_demotion_and_budget_cap_end_to_end() {
    let mut frames = Vec::new();
    let mut sigs = BTreeMap::new();
    let mut events = Vec::new();
    let mut words = Vec::new();
    let mut wseq = 1i64;
    let mut eseq = 1i64;

    // 20 scenes, 2 frames per scene:
    // - Scenes 0..10: bare single-word cues ("this"/"that"/"here"/"der") on visual-only frames
    //   -> must boost deictic_score without becoming mandatory.
    // - Scenes 10..20: multi-word cues ("right here") + click/dwell-backed single-word cues
    //   -> qualify as mandatory, capped by MAX_DEICTIC_PEAKS and target / 2 in CELF.
    let bare_words = ["this", "that", "here", "der"];
    for s in 0..20i64 {
        let base_ms = s * 30_000;
        let seq_a = s * 2 + 1;
        let seq_b = s * 2 + 2;
        let (rgba_a, png_a) = make_small_png(128, 80, (s * 7 + 1) as u8);
        let (rgba_b, png_b) = make_small_png(128, 80, (s * 7 + 4) as u8);
        sigs.insert(seq_a, compute_signature(&rgba_a, 128, 80));
        sigs.insert(seq_b, compute_signature(&rgba_b, 128, 80));

        let cue_trigger = if s >= 15 {
            "click"
        } else if s >= 12 {
            "dwell"
        } else {
            "visual"
        };
        if s >= 15 {
            events.push(super::hot::HotEventRow {
                seq: eseq,
                ts_ms: base_ms + 5_000,
                kind: "click".to_owned(),
                app: "Code".to_owned(),
                bundle: "com.microsoft.VSCode".to_owned(),
                window_title: format!("scene-{s}"),
                url: String::new(),
                x: Some(50),
                y: Some(50),
                detail_json: "{}".to_owned(),
            });
            eseq += 1;
        }
        frames.push(HotFrameRow {
            seq: seq_a,
            ts_ms: base_ms + 5_000,
            trigger: cue_trigger.to_owned(),
            app: format!("App{}", s % 5),
            bundle: "com.example.app".to_owned(),
            window_title: format!("scene-{s}-a"),
            url: String::new(),
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}".to_owned(),
            width: 128,
            height: 80,
            png_len: png_a.len(),
            has_crop: false,
            ax_diff: String::new(),
            tainted: false,
            user_pinned: false,
            agent_cited: false,
            deictic_score: 0.0,
            scene_id: None,
        });
        frames.push(HotFrameRow {
            seq: seq_b,
            ts_ms: base_ms + 20_000,
            trigger: "visual".to_owned(),
            app: format!("App{}", s % 5),
            bundle: "com.example.app".to_owned(),
            window_title: format!("scene-{s}-b"),
            url: String::new(),
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}".to_owned(),
            width: 128,
            height: 80,
            png_len: png_b.len(),
            has_crop: false,
            ax_diff: String::new(),
            tainted: false,
            user_pinned: false,
            agent_cited: false,
            deictic_score: 0.0,
            scene_id: None,
        });

        if s < 10 {
            let tok = bare_words[(s as usize) % bare_words.len()];
            words.push(HotWordRow {
                seq: wseq,
                start_ms: base_ms + 5_150,
                end_ms: base_ms + 5_400,
                word: tok.to_owned(),
                confidence: 0.96,
                pass: 1,
            });
            wseq += 1;
        } else if s < 12 {
            // Multi-word cue on visual-only frame -> mandatory.
            words.push(HotWordRow {
                seq: wseq,
                start_ms: base_ms + 5_100,
                end_ms: base_ms + 5_300,
                word: "right".to_owned(),
                confidence: 0.96,
                pass: 1,
            });
            wseq += 1;
            words.push(HotWordRow {
                seq: wseq,
                start_ms: base_ms + 5_350,
                end_ms: base_ms + 5_600,
                word: "here".to_owned(),
                confidence: 0.96,
                pass: 1,
            });
            wseq += 1;
        } else {
            // Single-word cue coinciding with dwell (s=12..15) or click (s=15..20) -> mandatory.
            words.push(HotWordRow {
                seq: wseq,
                start_ms: base_ms + 5_150,
                end_ms: base_ms + 5_400,
                word: "this".to_owned(),
                confidence: 0.96,
                pass: 1,
            });
            wseq += 1;
        }
    }

    let seg = segment_timeline(&frames, &sigs, &events, &words);
    // Bare single-word visual frames (scenes 0..10) get score boosts, NOT mandatory peaks.
    for s in 0..10i64 {
        let seq_a = s * 2 + 1;
        assert!(
            seg.deictic.frame_scores.get(&seq_a).copied().unwrap_or(0.0) > 0.35,
            "bare single-word cue seq {seq_a} must retain score boost"
        );
        assert!(
            !seg.deictic.deictic_peaks.contains(&seq_a),
            "bare single-word cue seq {seq_a} must not be mandatory"
        );
    }
    // All 10 multi-word / click / dwell cues (scenes 10..20) enter deictic_peaks (<= MAX_DEICTIC_PEAKS=12).
    assert_eq!(seg.deictic.deictic_peaks.len(), 10);

    for f in &mut frames {
        f.scene_id = seg.frame_to_scene.get(&f.seq).copied();
        if let Some(&sc) = seg.deictic.frame_scores.get(&f.seq) {
            f.deictic_score = sc;
        }
    }
    let word_times: Vec<i64> = words.iter().map(|w| w.start_ms).collect();
    // With target=16, CELF caps mandatory deictic frames at 8 (= target / 2) and never blows budget!
    let plan = select_keyframes_celf(
        &frames,
        &sigs,
        &seg.deictic.deictic_peaks,
        &word_times,
        16,
        Some(3 * 1024 * 1024),
    );
    assert_eq!(plan.mandatory_seqs.len(), 8);
    assert_eq!(plan.selected_seqs.len(), 16);
    assert_ne!(plan.winning_pass, "mandatory_only");
}

#[test]
fn sweep_respects_creation_grace_and_never_shreds_on_transient_or_key_errors() {
    use std::fs::DirBuilder;
    use std::os::unix::fs::DirBuilderExt;

    let home = ScratchHome::new("sweep-safe");
    let key = random_key().unwrap();
    let wrong_key = random_key().unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let t0 = 1_700_000_000_000i64;

    // 1. Fresh valid session created via staged atomic create.
    let valid_uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: valid_uuid.clone(),
            slug: "held-valid".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "committed".to_owned(),
            created_at_ms: t0,
            hold_until_ms: Some(t0 + HOLD_24H_MS),
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    drop(store);

    // 2. Simulate an in-flight/fresh incomplete UUID directory without salt.bin (< 60s grace).
    let fresh_incomplete = random_uuid().unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(root.join(&fresh_incomplete))
        .unwrap();

    // Sweep MUST NOT shred the brand-new incomplete dir inside the 60s grace window.
    assert_eq!(sweep_expired_sessions(&root, &key, t0 + 1_000).unwrap(), 0);
    assert!(
        root.join(&fresh_incomplete).exists(),
        "brand-new incomplete dir within grace window must not be shredded"
    );

    // Sweep with wrong key (SQLITE_NOTADB) MUST NOT shred a valid session even if dir mtime is old.
    assert_eq!(
        sweep_expired_sessions(&root, &wrong_key, t0 + ORPHAN_TTL_MS * 2).unwrap(),
        0
    );
    assert!(
        root.join(&valid_uuid).exists(),
        "transient or wrong-key open failure must never shred a valid session"
    );
}

#[test]
fn session_stop_recovers_corrupt_state_status_is_readonly_and_cap_is_monotonic() {
    use std::os::unix::fs::PermissionsExt;

    let home = ScratchHome::new("sess-recover");
    let root = onboard_root(&home.paths).unwrap();

    // 1. Start session, then mark directory read-only and verify expired status_session succeeds.
    let _s = start_session(&root, 600, vec![], Some(10_000)).unwrap();
    let state_file = root.join("session-state.json");
    fs::set_permissions(&state_file, fs::Permissions::from_mode(0o400)).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    let expired_view = status_session(&root, Some(10_000 + 601 * 1000)).unwrap();
    assert!(!expired_view.active);
    assert!(expired_view.expired);
    assert_eq!(expired_view.remaining_secs, 0);
    // Restore perms for cleanup and next assertions.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&state_file, fs::Permissions::from_mode(0o600)).unwrap();

    // 2. Wall-clock rollback never inflates remaining_secs past duration_secs, and monotonic
    // expiry ends the session even if wall clock jumped backward.
    let mut state = start_session(&root, 600, vec![], Some(700_000)).unwrap();
    state.started_mono_ms = Some(100_000);
    assert_eq!(
        super::session::session_remaining_ms(&state, 1_000, Some(100_000)),
        600_000,
        "backward wall clock jump must clamp remaining time to duration_secs"
    );
    assert_eq!(
        super::session::session_remaining_ms(&state, 1_000, Some(100_000 + 600_000)),
        0,
        "monotonic expiry must end session even when wall clock moved backward"
    );

    // 3. Corrupt session-state.json is cleanly removed by stop_session so start_session recovers.
    fs::write(&state_file, b"{corrupt json").unwrap();
    assert_eq!(
        super::session::load_state(&root).unwrap_err(),
        "session_state_corrupt"
    );
    assert!(stop_session(&root, Some(710_000)).unwrap().is_none());
    assert!(!state_file.exists());
    let recovered = start_session(&root, 300, vec![], Some(720_000)).unwrap();
    assert!(recovered.active);
}

#[test]
fn recorder_and_compactor_enforce_window_exclusions_and_detector_purge() {
    let home = ScratchHome::new("excl-purge");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&home.paths, clock, Duration::ZERO).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();

    // VisualDetector::purge_range clears tainted signature so next identical frame is treated fresh.
    let (rgba1, png1) = make_small_png(64, 48, 33);
    let sig1 = compute_signature(&rgba1, 64, 48);
    let mut det = VisualDetector::new(true);
    assert!(
        det.evaluate(1_000, sig1.clone(), 64, 48, 0.0, false)
            .should_keep()
    );
    assert!(
        !det.evaluate(1_500, sig1.clone(), 64, 48, 0.0, false)
            .should_keep()
    );
    det.purge_range(500, 2_000);
    assert!(
        det.evaluate(3_000, sig1.clone(), 64, 48, 0.0, false)
            .should_keep(),
        "after purge_range, VisualDetector must hold no tainted last_kept reference"
    );

    // PipeRecorder drops excluded password manager frames & events via check_window_exclusion_with_app.
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid.clone(),
            slug: "excl-rec".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_000,
            hold_until_ms: None,
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    let b1 = base64_encode(&png1);
    let stream = [
        json!({"type":"frame","ts_ms":1000,"app":"1Password","bundle":"com.1password.1password","window_title":"Vault","png_b64":b1,"force_keep":true}),
        json!({"type":"event","ts_ms":1100,"kind":"click","app":"Safari","bundle":"com.apple.Safari","window_title":"Bank — Private Browsing"}),
        json!({"type":"frame","ts_ms":2000,"app":"Cursor","bundle":"com.todesktop.230313mzl4w4u92","window_title":"main.rs","png_b64":b1,"force_keep":true}),
        json!({"type":"stop","ts_ms":3000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let mut rec = PipeRecorder::new(&store, 0);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert_eq!(stats.secret_drops, 2);
    assert_eq!(store.frames(None, 0).unwrap().len(), 1);
    assert!(store.events(0).unwrap().is_empty());

    // Compactor refuses excluded window frame if injected directly into hot.db.
    let brief = "\
## Goal
Test compactor exclusion enforcement.
## Why
Defense in depth.
## Decisions
Enforce Layer 1 exclusion during prepare_keyframes.
## Constraints
None.
## Open questions
None.
## Anchors
- repo:excl
";
    store.set_draft_brief(brief).unwrap();
    store
        .insert_frame(&HotFrameInsert {
            ts_ms: 4_000,
            trigger: "click",
            app: "1Password",
            bundle: "com.1password.1password",
            window_title: "Vault",
            url: "",
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}",
            width: 64,
            height: 48,
            png_bytes: &png1,
            crop_png_bytes: None,
            signature: &sig1,
            ax_diff: "",
            user_pinned: true,
        })
        .unwrap();
    let err = commit_to_journal(&mut engine, &root, store, CommitOptions::default()).unwrap_err();
    assert_eq!(err, "excluded_window_refused");
}

#[test]
fn keyframe_ocr_folds_filters_junk_gates_secrets_and_compacts_cleanly() {
    use super::compact::{extract_ocr_text, split_ax_and_ocr};

    let home = ScratchHome::new("onboard-ocr");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();

    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid.clone(),
            slug: "ocr-walkthrough".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_791_446_400_000,
            hold_until_ms: None,
            repo_root: "/workspace/checkout".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();

    let (_, png1) = make_small_png(128, 96, 11);
    let (_, png2) = make_small_png(128, 96, 77);
    let (_, png3) = make_small_png(128, 96, 143);
    let (_, png4) = make_small_png(128, 96, 199);
    let (_, png5) = make_small_png(128, 96, 231);
    let b1 = base64_encode(&png1);
    let b2 = base64_encode(&png2);
    let b3 = base64_encode(&png3);
    let b4 = base64_encode(&png4);
    let b5 = base64_encode(&png5);

    let stream = [
        // 1. Keyframe with clean OCR mixed with icon-glyph junk -> junk filtered, folded under heading.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_401_000i64,
            "trigger": "click",
            "app": "Figma",
            "bundle": "com.figma.Desktop",
            "window_title": "Checkout Flow",
            "png_b64": b1,
            "ocr_text": "8Z:tL\nD B <>\nKeep Apple Pay above the card form\n10:42\nPrimary CTA #1E2430",
            "force_keep": true,
            "user_pinned": true,
        }),
        // 2. Keyframe whose ONLY secret is a wrapped secret below a label in `ocr_text` -> ENTIRE frame dropped!
        // Placed cleanly outside the 2 s taint window of the clean frames so those frames test OCR folding.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_410_000i64,
            "trigger": "click",
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "window_title": "clean-shell",
            "png_b64": b2,
            "ocr_text": "API key\nsk-proj-AbCdEf\nGhIjKlMnOpQrStUvWx012345",
            "force_keep": true,
        }),
        // 3. Keyframe with BOTH `ax_diff` and `ocr_text` -> covered line deduplicated, unique OCR folded cleanly.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_420_000i64,
            "trigger": "click",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "checkout.rs",
            "png_b64": b3,
            "ax_diff": "Ship the lens table today?",
            "ocr_text": "Ship the lens table today?\nD B <>\nCheckout retry budget equals 3",
            "force_keep": true,
            "user_pinned": true,
        }),
        // 4. Frame with junk-only `ocr_text` -> no empty `## Visible screen text` heading!
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_425_000i64,
            "trigger": "visual",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "junk-only.rs",
            "png_b64": b4,
            "ocr_text": "8Z:tL\nD B <>\n10:42",
            "force_keep": false,
        }),
        // 5. Frame with omitted `ocr_text` -> backward-compatible clean `ax_diff`.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_430_000i64,
            "trigger": "visual",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "plain.rs",
            "png_b64": b5,
            "force_keep": false,
        }),
        json!({"type": "stop", "ts_ms": 1_791_446_440_000i64}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");

    let mut rec = PipeRecorder::new(&store, 0);
    let stats = rec.run_stream(Cursor::new(stream.as_bytes())).unwrap();
    assert_eq!(
        stats.secret_drops, 1,
        "wrapped OCR secret must drop entire frame"
    );
    assert_eq!(stats.frames_accepted, 4);

    let frames = store.frames(None, 0).unwrap();
    assert_eq!(frames.len(), 4);
    assert!(
        frames.iter().all(|f| f.window_title != "clean-shell"),
        "frame with secret in ocr_text must have zero rows and zero pixels stored"
    );

    // Frame 1: pure OCR folded into ax_diff without icon-glyph junk.
    let f1 = frames
        .iter()
        .find(|f| f.window_title == "Checkout Flow")
        .unwrap();
    assert_eq!(
        f1.ax_diff,
        "## Visible screen text\nKeep Apple Pay above the card form\nPrimary CTA #1E2430"
    );
    assert_eq!(
        extract_ocr_text(&f1.ax_diff),
        Some("Keep Apple Pay above the card form\nPrimary CTA #1E2430")
    );
    assert_eq!(
        split_ax_and_ocr(&f1.ax_diff),
        (
            "",
            Some("Keep Apple Pay above the card form\nPrimary CTA #1E2430")
        )
    );

    // Frame 3: AX + OCR combined cleanly with AX-covered line deduplicated.
    let f3 = frames
        .iter()
        .find(|f| f.window_title == "checkout.rs")
        .unwrap();
    assert_eq!(
        f3.ax_diff,
        "Ship the lens table today?\n\n## Visible screen text\nCheckout retry budget equals 3"
    );
    assert_eq!(
        split_ax_and_ocr(&f3.ax_diff),
        (
            "Ship the lens table today?",
            Some("Checkout retry budget equals 3")
        )
    );

    // Frame 4 (junk-only) and Frame 5 (no ocr_text): clean ax_diff, zero empty heading.
    let f4 = frames
        .iter()
        .find(|f| f.window_title == "junk-only.rs")
        .unwrap();
    assert!(f4.ax_diff.is_empty());
    assert_eq!(extract_ocr_text(&f4.ax_diff), None);

    let f5 = frames
        .iter()
        .find(|f| f.window_title == "plain.rs")
        .unwrap();
    assert!(f5.ax_diff.is_empty());
    assert_eq!(extract_ocr_text(&f5.ax_diff), None);

    // Commit to cold journal and verify `## Visible screen text` flows cleanly into compacted notes
    // and surfaces via `Reader::context`.
    let brief = "\
## Goal
Keep Apple Pay button order intact during checkout refresh.

## Why
Design walkthrough clarified CTA hierarchy.

## Decisions
Preserve primary CTA placement and retry budget.

## Constraints
Do not touch payment webhook signing.

## Open questions
None.

## Anchors
- repo:checkout
- app:Figma
";
    store.set_draft_brief(brief).unwrap();
    let receipt = commit_to_journal(
        &mut engine,
        &root,
        store,
        CommitOptions {
            target_frames: 16,
            hold_24h: false,
            now_ms: Some(1_791_446_420_000),
        },
    )
    .unwrap();
    assert!(receipt.frames_committed >= 2);
    drop(engine);

    let reader = Reader::open(&home.paths, clock, Duration::ZERO).unwrap();
    let ws = crate::ids::WorkspaceId::parse("agents").unwrap();
    let frame_note_id = match reader
        .journal()
        .db()
        .scalar(
            "SELECT item_id FROM session_frames WHERE session_id=?1 AND seq=?2",
            &[
                crate::storage::Param::Text(&uuid),
                crate::storage::Param::Integer(f1.seq),
            ],
        )
        .unwrap()
    {
        crate::storage::Cell::Text(id) => id,
        other => panic!("expected frame item_id, got {other:?}"),
    };
    let rec = reader.journal().item(&ws, &frame_note_id).unwrap().unwrap();
    let note_body = rec.text.as_deref().unwrap();
    assert!(
        note_body.contains(
            "\n\n## Visible screen text\nKeep Apple Pay above the card form\nPrimary CTA #1E2430"
        ),
        "compacted keyframe note must preserve ## Visible screen text cleanly: {note_body}"
    );
    assert!(
        !note_body.contains("Diff: ## Visible screen text"),
        "must not prefix ## Visible screen text with Diff: {note_body}"
    );
    assert!(!note_body.contains("8Z:tL"));
    assert!(!note_body.contains("D B <>"));

    // Querying by a phrase that ONLY existed in keyframe OCR surfaces the compacted keyframe & brief!
    let ctx = reader
        .context("Primary CTA #1E2430", &Brief::default())
        .unwrap();
    assert!(
        ctx.contains("Primary CTA #1E2430") || ctx.contains("[note onboard:ocr-walkthrough]"),
        "OCR text folded into compacted keyframe note must be recallable via context: {ctx}"
    );
}

#[test]
fn compactor_defense_in_depth_rejects_wrapped_secret_in_hot_ax_diff_ocr() {
    let home = ScratchHome::new("ocr-compact-secret");
    let clock = Rc::new(ManualClock::new(1_791_446_400_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let mut engine = Engine::open(&home.paths, clock, Duration::ZERO).unwrap();
    engine.set_source(Feeder::Note, Ask::Enable).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();

    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid,
            slug: "ocr-secret-defense".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "stopped".to_owned(),
            created_at_ms: 1_000,
            hold_until_ms: None,
            repo_root: "/tmp/r".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: "\
## Goal
Defense in depth check.
## Why
Verify compactor catches wrapped OCR secrets.
## Decisions
Scan folded OCR in prepare_keyframes.
## Constraints
None.
## Open questions
None.
## Anchors
- repo:r
"
            .to_owned(),
            stopped_at_ms: Some(5_000),
        },
    )
    .unwrap();
    let (rgba, png) = make_small_png(64, 48, 21);
    let sig = compute_signature(&rgba, 64, 48);
    store
        .insert_frame(&HotFrameInsert {
            ts_ms: 2_000,
            trigger: "click",
            app: "Terminal",
            bundle: "com.apple.Terminal",
            window_title: "shell",
            url: "",
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}",
            width: 64,
            height: 48,
            png_bytes: &png,
            crop_png_bytes: None,
            signature: &sig,
            ax_diff: "## Visible screen text\nAPI key\nsk-proj-AbCdEf\nGhIjKlMnOpQrStUvWx012345",
            user_pinned: true,
        })
        .unwrap();
    let err = commit_to_journal(&mut engine, &root, store, CommitOptions::default()).unwrap_err();
    assert_eq!(err, "secret_detected");
}

#[test]
fn onboard_recorder_drops_wrapped_secret_separated_by_filtered_junk_or_ax_line() {
    let home = ScratchHome::new("onboard-ocr-postfilter");
    let clock = Rc::new(ManualClock::new(1_791_446_500_000_000_000));
    Engine::init(&home.paths, clock.clone(), Duration::ZERO).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid,
            slug: "ocr-postfilter".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_791_446_500_000,
            hold_until_ms: None,
            repo_root: "/workspace/checkout".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    let (_, png1) = make_small_png(128, 96, 33);
    let (_, png2) = make_small_png(128, 96, 99);
    let b1 = base64_encode(&png1);
    let b2 = base64_encode(&png2);
    let stream = [
        // Junk middle line removed by OCR filter leaves wrapped secret halves adjacent.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_501_000i64,
            "trigger": "click",
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "window_title": "clean-shell",
            "png_b64": b1,
            "ocr_text": "sk-proj-AbCdEf\nD B <>\nGhIjKlMnOpQrStUvWx012345",
            "force_keep": true,
        }),
        // AX-covered middle line removed by OCR dedup leaves wrapped secret halves adjacent.
        json!({
            "type": "frame",
            "ts_ms": 1_791_446_502_000i64,
            "trigger": "click",
            "app": "Cursor",
            "bundle": "com.todesktop.230313mzl4w4u92",
            "window_title": "clean.rs",
            "png_b64": b2,
            "ax_diff": "Quarterly budget review sidebar",
            "ocr_text": "sk-proj-AbCdEf\nQuarterly budget review sidebar\nGhIjKlMnOpQrStUvWx012345",
            "force_keep": true,
        }),
    ];
    let ndjson = stream
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut rec = PipeRecorder::new(&store, 0);
    let stats = rec.run_stream(Cursor::new(ndjson.as_bytes())).unwrap();
    assert_eq!(stats.secret_drops, 2);
    assert_eq!(stats.frames_accepted, 0);
    assert!(store.frames(None, 0).unwrap().is_empty());
}

#[test]
fn onboard_ocr_secret_hit_taints_and_purges_neighboring_frames() {
    let home = ScratchHome::new("onboard-ocr-taint");
    let clock = Rc::new(ManualClock::new(1_791_446_550_000_000_000));
    Engine::init(&home.paths, clock, Duration::ZERO).unwrap();
    let key = crate::engine::read_key_bytes(&home.paths).unwrap();
    let root = onboard_root(&home.paths).unwrap();
    let uuid = random_uuid().unwrap();
    let store = HotStore::create(
        &root,
        &key,
        &HotMeta {
            session_uuid: uuid,
            slug: "ocr-taint".to_owned(),
            mode: "walkthrough".to_owned(),
            status: "active".to_owned(),
            created_at_ms: 1_791_446_550_000,
            hold_until_ms: None,
            repo_root: "/workspace/checkout".to_owned(),
            initial_guess_json: "{}".to_owned(),
            draft_brief_md: String::new(),
            stopped_at_ms: None,
        },
    )
    .unwrap();
    let (_, png1) = make_small_png(128, 96, 17);
    let (_, png2) = make_small_png(128, 96, 71);
    let (_, png3) = make_small_png(128, 96, 113);
    let b1 = base64_encode(&png1);
    let b2 = base64_encode(&png2);
    let b3 = base64_encode(&png3);
    let stream = [
        // Safe frame well before the taint window: MUST survive.
        json!({
            "type": "frame",
            "ts_ms": 1_000i64,
            "trigger": "click",
            "app": "Browser",
            "bundle": "com.apple.Safari",
            "window_title": "Docs",
            "png_b64": b1,
            "force_keep": true,
        }),
        // Un-OCR'd neighbor frame 500 ms before the OCR secret hit: MUST be purged by taint.
        json!({
            "type": "frame",
            "ts_ms": 10_000i64,
            "trigger": "visual",
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "window_title": "shell",
            "png_b64": b2,
            "force_keep": true,
        }),
        // Keyframe OCR catches a secret at 10_500 ms: drops frame AND triggers taint purge.
        json!({
            "type": "frame",
            "ts_ms": 10_500i64,
            "trigger": "click",
            "app": "Terminal",
            "bundle": "com.apple.Terminal",
            "window_title": "shell",
            "png_b64": b3,
            "ocr_text": "sk-proj-AbCdEfGhIjKlMnOpQrStUvWx0123456789",
            "force_keep": true,
        }),
        json!({"type": "stop", "ts_ms": 20_000i64}),
    ];
    let ndjson = stream
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut rec = PipeRecorder::new(&store, 0);
    let stats = rec.run_stream(Cursor::new(ndjson.as_bytes())).unwrap();
    assert_eq!(stats.secret_drops, 1);
    assert!(
        stats.taint_events >= 1,
        "OCR secret must trigger taint purge"
    );
    let kept = store.frames(None, 0).unwrap();
    assert_eq!(
        kept.len(),
        1,
        "only the distant 1_000 ms frame should remain; 10_000 ms neighbor must be purged: {kept:?}"
    );
    assert_eq!(kept[0].ts_ms, 1_000);
}
