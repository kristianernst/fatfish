//! Deterministic 1D-DP scene segmentation and English/Danish deictic speech-to-frame alignment.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contains_secret_anywhere;
use super::detector::{FrameSignature, signature_distance};
use super::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotStore, HotWordRow};

mod reconcile;
pub use reconcile::reconcile_words;

pub const MIN_SCENE_MS: i64 = 5_000;
pub const MAX_SCENE_MS: i64 = 90_000;
const TARGET_MIN_MS: i64 = 20_000;
const TARGET_MAX_MS: i64 = 60_000;
pub const UTTERANCE_GAP_MS: i64 = 1_200;
pub const DEICTIC_BEFORE_MS: i64 = 800;
pub const DEICTIC_AFTER_MS: i64 = 1_500;
/// Hard per-session ceiling on mandatory deictic peaks so long narrated sessions stay bounded.
pub const MAX_DEICTIC_PEAKS: usize = 12;
const SPLIT_COST: f64 = 2.8;

const DEICTIC_UNIGRAMS: &[&str] = &[
    "this", "here", "that", "these", "those", "denne", "der", "herovre", "herinde",
];
const DEICTIC_BIGRAMS: &[(&str, &str)] = &[
    ("that", "button"),
    ("look", "at"),
    ("right", "here"),
    ("over", "there"),
    ("this", "one"),
    ("this", "part"),
    ("den", "her"),
    ("se", "her"),
    ("lige", "her"),
    ("det", "her"),
];
const DISCOURSE_CUES: &[&str] = &[
    "next",
    "now",
    "finally",
    "switching",
    "moving",
    "second",
    "third",
    "næste",
    "nu",
    "til",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Utterance {
    pub index: usize,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub word_indices: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct DeicticAlignment {
    /// Per frame `seq` -> peak deictic score in `[0.0, 1.0]`.
    pub frame_scores: BTreeMap<i64, f64>,
    /// Mandatory peak frames for multi-word deictic cues or click/dwell-backed cues,
    /// capped at [`MAX_DEICTIC_PEAKS`]. Bare single-word cues on visual frames only boost
    /// `frame_scores`.
    pub deictic_peaks: BTreeSet<i64>,
}

#[derive(Clone, Debug)]
pub struct SegmentationResult {
    pub scenes: Vec<HotSceneRow>,
    pub frame_to_scene: BTreeMap<i64, i64>,
    pub utterances: Vec<Utterance>,
    pub deictic: DeicticAlignment,
}

/// Groups consecutive reconciled words separated by `< UTTERANCE_GAP_MS` (1200 ms) into
/// continuous utterances.
///
/// Reconciles overlapping provisional (`pass < 2`) and settled (`pass >= 2`) ASR words, drops
/// overlapping duplicate emissions while preserving genuine repeats and non-overlapping tails,
/// and keeps every entry in `word_indices` as a valid index into `words`.
pub fn group_utterances(words: &[HotWordRow]) -> Vec<Utterance> {
    let order = reconcile::reconcile_word_indices(words);
    group_utterances_from_order(words, &order)
}

/// Review already resolves revisions across the whole recording, then removes
/// unsafe spans. Re-running reconciliation on the gaps can lose another word.
pub(super) fn group_reconciled_words(words: &[HotWordRow]) -> Vec<Utterance> {
    let order: Vec<_> = (0..words.len()).collect();
    group_utterances_from_order(words, &order)
}

fn group_utterances_from_order(words: &[HotWordRow], order: &[usize]) -> Vec<Utterance> {
    if order.is_empty() {
        return Vec::new();
    }
    let mut utterances = Vec::new();
    let mut start_pos = 0usize;
    let mut cur_max_end = words[order[0]].end_ms.max(words[order[0]].start_ms);
    for pos in 1..=order.len() {
        let split = pos == order.len()
            || words[order[pos]].start_ms.saturating_sub(cur_max_end) >= UTTERANCE_GAP_MS;
        if split {
            let slice = &order[start_pos..pos];
            let text = slice
                .iter()
                .map(|&idx| words[idx].word.trim())
                .collect::<Vec<_>>()
                .join(" ");
            let start_ms = words[slice[0]].start_ms;
            let end_ms = slice
                .iter()
                .map(|&idx| words[idx].end_ms.max(words[idx].start_ms))
                .max()
                .unwrap_or(start_ms);
            utterances.push(Utterance {
                index: utterances.len(),
                start_ms,
                end_ms,
                text,
                word_indices: slice.to_vec(),
            });
            start_pos = pos;
            if pos < order.len() {
                cur_max_end = words[order[pos]].end_ms.max(words[order[pos]].start_ms);
            }
        } else {
            cur_max_end = cur_max_end.max(words[order[pos]].end_ms.max(words[order[pos]].start_ms));
        }
    }
    utterances
}

fn clean_token(word: &str) -> String {
    let base = word
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    for suffix in ["'s", "’s", "'re", "’re", "'ll", "’ll", "'ve", "’ve"] {
        if let Some(stem) = base.strip_suffix(suffix)
            && !stem.is_empty()
        {
            return stem.to_owned();
        }
    }
    base
}

/// Detects English & Danish deictic cues in transcript utterances and aligns `[-800 ms, +1500 ms]`
/// against click/dwell/visual frames using an asymmetric speech-action kernel.
///
/// Bare single-word cues (e.g. `this`, `that`, `here`, `der`) contribute a score boost in
/// `frame_scores` without becoming mandatory unless the frame coincides with a click or dwell.
/// Multi-word cues (`DEICTIC_BIGRAMS`) and click/dwell-backed cues are eligible for mandatory
/// `deictic_peaks`, capped at [`MAX_DEICTIC_PEAKS`] highest-scoring frames per session.
pub fn score_deictic_frames(
    frames: &[HotFrameRow],
    events: &[HotEventRow],
    words: &[HotWordRow],
) -> DeicticAlignment {
    let utterances = group_utterances(words);
    score_deictic_frames_with_utterances(frames, events, words, &utterances)
}

fn score_deictic_frames_with_utterances(
    frames: &[HotFrameRow],
    events: &[HotEventRow],
    words: &[HotWordRow],
    utterances: &[Utterance],
) -> DeicticAlignment {
    let mut out = DeicticAlignment::default();
    if frames.is_empty() || utterances.is_empty() {
        return out;
    }

    // Sort untainted frames and relevant events once so every cue/frame lookup is O(log N).
    let mut sorted_frames: Vec<&HotFrameRow> = frames.iter().filter(|f| !f.tainted).collect();
    sorted_frames.sort_by_key(|f| (f.ts_ms, f.seq));
    if sorted_frames.is_empty() {
        return out;
    }

    let mut near_event_ts: Vec<i64> = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "click" | "left_click" | "dwell" | "hover" | "select" | "focus"
            )
        })
        .map(|e| e.ts_ms)
        .collect();
    near_event_ts.sort_unstable();

    let mut click_dwell_ts: Vec<i64> = events
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "click" | "left_click" | "dwell"))
        .map(|e| e.ts_ms)
        .collect();
    click_dwell_ts.sort_unstable();

    let has_ts_within = |sorted: &[i64], ts: i64, radius: i64| -> bool {
        let lo = ts.saturating_sub(radius);
        let hi = ts.saturating_add(radius);
        let idx = sorted.partition_point(|&t| t < lo);
        sorted.get(idx).is_some_and(|&t| t <= hi)
    };

    let mut peak_candidates: BTreeMap<i64, f64> = BTreeMap::new();

    for utt in utterances {
        let tokens: Vec<(i64, String)> = utt
            .word_indices
            .iter()
            .map(|&wi| (words[wi].start_ms, clean_token(&words[wi].word)))
            .collect();

        // Collect all deictic cues in this utterance (bigrams prioritized over unigrams).
        // Tuple: (cue_ts_ms, cue_boost, is_multi_word).
        let mut cues: Vec<(i64, f64, bool)> = Vec::new();
        let mut i = 0usize;
        while i < tokens.len() {
            if i + 1 < tokens.len()
                && DEICTIC_BIGRAMS
                    .iter()
                    .any(|&(a, b)| tokens[i].1 == a && tokens[i + 1].1 == b)
            {
                cues.push((tokens[i].0, 1.0, true));
                i += 2;
                continue;
            }
            if DEICTIC_UNIGRAMS.contains(&tokens[i].1.as_str()) {
                cues.push((tokens[i].0, 0.90, false));
            }
            i += 1;
        }
        if cues.is_empty() {
            continue;
        }

        // Score candidate frames across cues in this utterance; only multi-word cues or
        // frames coinciding with a click/dwell qualify for mandatory peak status.
        let mut best_mandatory_for_utt: Option<(i64, f64, i64)> = None; // (seq, score, dist)
        for (cue_ts, cue_boost, is_multi_word) in cues {
            let win_lo = cue_ts.saturating_sub(DEICTIC_BEFORE_MS);
            let win_hi = cue_ts.saturating_add(DEICTIC_AFTER_MS);
            let start_idx = sorted_frames.partition_point(|f| f.ts_ms < win_lo);
            for &frame in &sorted_frames[start_idx..] {
                if frame.ts_ms > win_hi {
                    break;
                }
                // Action typically leads speech by ~180 ms; wider tail after speech to +1500 ms.
                let delta = (frame.ts_ms.saturating_sub(cue_ts.saturating_sub(180))) as f64;
                let sigma = if delta <= 0.0 { 420.0 } else { 750.0 };
                let kernel = (-0.5 * (delta / sigma).powi(2)).exp();
                let trigger_weight = match frame.trigger.as_str() {
                    "click" | "before_click" | "after_click" => 1.00,
                    "dwell" | "hover" => 0.88,
                    _ if frame.cursor_x.is_some() || !frame.ax_diff.is_empty() => 0.78,
                    _ => 0.62,
                };
                let near_event = has_ts_within(&near_event_ts, frame.ts_ms, 350);
                let bonus = if near_event { 0.15 } else { 0.0 };
                let score = (kernel * trigger_weight * cue_boost + bonus).clamp(0.0, 1.0);
                let entry = out.frame_scores.entry(frame.seq).or_insert(0.0);
                if score > *entry {
                    *entry = score;
                }

                let coincides_click_or_dwell =
                    matches!(
                        frame.trigger.as_str(),
                        "click" | "before_click" | "after_click" | "dwell"
                    ) || has_ts_within(&click_dwell_ts, frame.ts_ms, 350);
                if !is_multi_word && !coincides_click_or_dwell {
                    continue;
                }

                let abs_dist = frame.ts_ms.abs_diff(cue_ts) as i64;
                let is_better = match &best_mandatory_for_utt {
                    None => true,
                    Some((bseq, bscore, bdist)) => {
                        score > *bscore + 1e-9
                            || ((score - *bscore).abs() <= 1e-9
                                && (abs_dist < *bdist || (abs_dist == *bdist && frame.seq < *bseq)))
                    }
                };
                if is_better {
                    best_mandatory_for_utt = Some((frame.seq, score, abs_dist));
                }
            }
        }
        if let Some((peak_seq, score, _)) = best_mandatory_for_utt
            && score >= 0.35
        {
            let entry = peak_candidates.entry(peak_seq).or_insert(0.0);
            if score > *entry {
                *entry = score;
            }
        }
    }

    let mut ranked: Vec<(i64, f64)> = peak_candidates.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(MAX_DEICTIC_PEAKS);
    for (seq, _) in ranked {
        out.deictic_peaks.insert(seq);
    }
    out
}

/// Exact deterministic 1D dynamic programming scene segmentation.
/// Hard invariant: NEVER cuts strictly inside a continuous spoken utterance (consecutive words
/// with gap `< 1200 ms`), unless that single uninterrupted utterance itself exceeds `MAX_SCENE_MS`.
pub fn segment_timeline(
    frames: &[HotFrameRow],
    sigs: &BTreeMap<i64, FrameSignature>,
    events: &[HotEventRow],
    words: &[HotWordRow],
) -> SegmentationResult {
    let reconciled_order = reconcile::reconcile_word_indices(words);
    let utterances = group_utterances_from_order(words, &reconciled_order);
    let deictic = score_deictic_frames_with_utterances(frames, events, words, &utterances);

    let mut untainted: Vec<&HotFrameRow> = frames.iter().filter(|f| !f.tainted).collect();
    untainted.sort_by_key(|f| (f.ts_ms, f.seq));
    let sorted_words: Vec<&HotWordRow> = reconciled_order.iter().map(|&i| &words[i]).collect();

    // Collect actual activity timestamps so huge empty gaps (> MAX_SCENE_MS, e.g. clock jumps
    // or lid-close sleep) split into separate contiguous runs instead of expanding synthetic
    // empty 60-second scenes across the void.
    let mut activity_ts: Vec<i64> =
        Vec::with_capacity(untainted.len() + events.len() + sorted_words.len().saturating_mul(2));
    for f in &untainted {
        activity_ts.push(f.ts_ms);
    }
    for e in events {
        activity_ts.push(e.ts_ms);
    }
    for w in &sorted_words {
        activity_ts.push(w.start_ms);
        let w_end = w.end_ms.max(w.start_ms);
        if w_end.saturating_sub(w.start_ms) <= MAX_SCENE_MS {
            activity_ts.push(w_end);
        }
    }
    if activity_ts.is_empty() {
        return SegmentationResult {
            scenes: Vec::new(),
            frame_to_scene: BTreeMap::new(),
            utterances,
            deictic,
        };
    }
    activity_ts.sort_unstable();
    activity_ts.dedup();

    // Partition sorted activity timestamps into contiguous runs whenever consecutive items are
    // separated by > MAX_SCENE_MS of complete emptiness.
    let mut runs: Vec<(i64, i64)> = Vec::new();
    let mut run_start = activity_ts[0];
    let mut run_end = activity_ts[0];
    for &ts in &activity_ts[1..] {
        if ts.saturating_sub(run_end) > MAX_SCENE_MS {
            runs.push((run_start, run_end));
            run_start = ts;
        }
        run_end = ts;
    }
    runs.push((run_start, run_end));

    // Helper: strictly inside a continuous utterance (gap < 1200 ms between words)? O(log U).
    let inside_utterance = |t: i64| -> bool {
        let idx = utterances.partition_point(|u| u.start_ms < t);
        if idx == 0 {
            return false;
        }
        let u = &utterances[idx - 1];
        u.end_ms.saturating_sub(u.start_ms) <= MAX_SCENE_MS && u.start_ms < t && t < u.end_ms
    };

    // Collect candidate cut timestamps with deterministic boundary affinity scores.
    let mut all_cuts: BTreeMap<i64, f64> = BTreeMap::new();

    // Both utterance start (preceding silence boundary) and end pauses >= 1200 ms are natural cut points.
    for (idx, utt) in utterances.iter().enumerate() {
        let start_cut = utt.start_ms;
        if !inside_utterance(start_cut) {
            let lead_gap = if idx == 0 {
                start_cut.saturating_sub(activity_ts[0])
            } else {
                start_cut.saturating_sub(utterances[idx - 1].end_ms)
            };
            if lead_gap >= UTTERANCE_GAP_MS {
                let pause_bonus = 1.2 * ((lead_gap as f64) / 2_000.0).min(1.5);
                let discourse_bonus = utt
                    .text
                    .split_whitespace()
                    .next()
                    .map(clean_token)
                    .is_some_and(|tok| DISCOURSE_CUES.contains(&tok.as_str()));
                let score = pause_bonus + if discourse_bonus { 0.8 } else { 0.0 };
                let entry = all_cuts.entry(start_cut).or_insert(0.0);
                *entry = entry.max(score);
            }
        }
        let cut_t = utt.end_ms;
        if !inside_utterance(cut_t) {
            let pause_ms = utterances
                .get(idx + 1)
                .map(|next| next.start_ms.saturating_sub(utt.end_ms))
                .unwrap_or(UTTERANCE_GAP_MS);
            let pause_bonus = 1.2 * ((pause_ms as f64) / 2_000.0).min(1.5);
            let discourse_bonus = utterances
                .get(idx + 1)
                .and_then(|next| next.text.split_whitespace().next())
                .map(clean_token)
                .is_some_and(|tok| DISCOURSE_CUES.contains(&tok.as_str()));
            let score = pause_bonus + if discourse_bonus { 0.8 } else { 0.0 };
            let entry = all_cuts.entry(cut_t).or_insert(0.0);
            *entry = entry.max(score);
        }
    }

    // Frame app switches and large visual signature jumps (only when outside continuous speech).
    for pair in untainted.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let cut_t = b.ts_ms;
        if inside_utterance(cut_t) {
            continue;
        }
        let app_switch = !a.app.is_empty() && !b.app.is_empty() && a.app != b.app;
        let vis_dist = match (sigs.get(&a.seq), sigs.get(&b.seq)) {
            (Some(sa), Some(sb)) => signature_distance(sa, sb),
            _ => 0.0,
        };
        let mut affinity = 0.0;
        if app_switch {
            affinity += 3.0;
        }
        if vis_dist >= 0.15 {
            affinity += 2.5 * vis_dist;
        }
        if affinity > 0.0 {
            let entry = all_cuts.entry(cut_t).or_insert(0.0);
            *entry += affinity;
        }
    }

    // Add safety cuts ONLY on actual word timestamps inside single monologues > MAX_SCENE_MS
    // so DP stays feasible and a corrupted word duration never synthesizes unbounded cuts.
    for utt in &utterances {
        if utt.end_ms.saturating_sub(utt.start_ms) > MAX_SCENE_MS {
            let mut last_cut = utt.start_ms;
            for &wi in &utt.word_indices {
                let wt = words[wi].start_ms;
                if wt.saturating_sub(last_cut) >= TARGET_MAX_MS
                    && wt.saturating_add(MIN_SCENE_MS) < utt.end_ms
                {
                    all_cuts.entry(wt).or_insert(0.1);
                    last_cut = wt;
                }
            }
        }
    }

    // Run 1D DP independently on each contiguous activity run and assemble scenes.
    let mut scenes = Vec::new();
    let mut frame_to_scene = BTreeMap::new();
    let mut next_scene_id = 1i64;

    for (t_start, t_end) in runs {
        let run_lo = activity_ts.partition_point(|&t| t < t_start);
        let run_hi = activity_ts.partition_point(|&t| t <= t_end);
        let run_ts = &activity_ts[run_lo..run_hi];

        // Collect candidate cuts falling inside [t_start, t_end].
        let mut raw_cuts: BTreeMap<i64, f64> = BTreeMap::new();
        raw_cuts.insert(t_start, 0.0);
        raw_cuts.insert(t_end, 0.0);
        for (&ts, &score) in all_cuts.range(t_start..=t_end) {
            if ts > t_start && ts < t_end {
                raw_cuts.insert(ts, score);
            }
        }

        // Merge adjacent candidate cuts within 500 ms (keeping highest affinity, earliest tie-break).
        let mut cuts: Vec<(i64, f64)> = Vec::new();
        for (ts, score) in raw_cuts {
            if let Some(last) = cuts.last_mut()
                && ts != t_end
                && last.0 != t_start
                && ts.saturating_sub(last.0) < 500
            {
                if score > last.1 + 1e-9 {
                    *last = (ts, score);
                } else {
                    last.1 += score * 0.25;
                }
            } else {
                cuts.push((ts, score));
            }
        }
        if cuts.last().is_none_or(|&(t, _)| t != t_end) {
            cuts.push((t_end, 0.0));
        }

        // Split overly long active spans (> MAX_SCENE_MS) strictly on actual activity timestamps
        // inside (cur, next) — never synthesizing empty scenes across silence gaps.
        let mut expanded: Vec<(i64, f64)> = Vec::with_capacity(cuts.len());
        for pair in cuts.windows(2) {
            expanded.push(pair[0]);
            let mut cur = pair[0].0;
            let next = pair[1].0;
            while next.saturating_sub(cur) > MAX_SCENE_MS {
                let target = cur
                    .saturating_add(TARGET_MAX_MS)
                    .min(next.saturating_sub(MIN_SCENE_MS));
                if target <= cur || target >= next {
                    break;
                }
                let lo = run_ts.partition_point(|&t| t <= cur);
                let hi = run_ts.partition_point(|&t| t < next);
                if lo >= hi {
                    break;
                }
                let slice = &run_ts[lo..hi];
                let idx = slice.partition_point(|&t| t <= target);
                let chosen = slice[..idx]
                    .iter()
                    .rev()
                    .copied()
                    .find(|&t| !inside_utterance(t))
                    .or_else(|| slice[idx..].iter().copied().find(|&t| !inside_utterance(t)));
                let Some(mid) = chosen else {
                    break;
                };
                if mid <= cur || mid >= next {
                    break;
                }
                expanded.push((mid, 0.2));
                cur = mid;
            }
        }
        expanded.push(*cuts.last().expect("non-empty cuts"));
        cuts = expanded;

        // 1D Dynamic Programming over candidate cut indices 0..n, bounded to the MAX_SCENE_MS window.
        let n = cuts.len();
        let boundaries: Vec<i64> = if t_end.saturating_sub(t_start) <= MIN_SCENE_MS || n <= 2 {
            vec![t_start, t_end]
        } else {
            let mut dp = vec![f64::NEG_INFINITY; n];
            let mut parent = vec![0usize; n];
            dp[0] = 0.0;

            for j in 1..n {
                let lo =
                    cuts[..j].partition_point(|&(t, _)| cuts[j].0.saturating_sub(t) > MAX_SCENE_MS);
                for i in lo..j {
                    if !dp[i].is_finite() {
                        continue;
                    }
                    let dur = cuts[j].0.saturating_sub(cuts[i].0);
                    // Allow a final short tail only if it's the sole legal segment from start.
                    if dur < MIN_SCENE_MS && !(i == 0 && j == n - 1) {
                        continue;
                    }
                    if dur > MAX_SCENE_MS {
                        continue;
                    }
                    let dur_score = duration_score(dur);
                    let cut_bonus = if j + 1 < n {
                        cuts[j].1 - SPLIT_COST
                    } else {
                        0.0
                    };
                    let cand = dp[i] + dur_score + cut_bonus;
                    if cand > dp[j] + 1e-9 {
                        dp[j] = cand;
                        parent[j] = i;
                    }
                }
                // Fallback if no legal <= MAX_SCENE_MS predecessor existed.
                if !dp[j].is_finite() {
                    for i in (0..j).rev() {
                        if dp[i].is_finite() {
                            dp[j] = dp[i] - 5.0;
                            parent[j] = i;
                            break;
                        }
                    }
                }
            }

            let mut path = Vec::new();
            let mut cur = n - 1;
            while cur > 0 {
                path.push(cuts[cur].0);
                cur = parent[cur];
            }
            path.push(cuts[0].0);
            path.reverse();
            path
        };

        // Assemble scenes and map frames -> scene_id deterministically via binary search.
        for (idx, win) in boundaries.windows(2).enumerate() {
            let scene_id = next_scene_id;
            next_scene_id += 1;
            let s_start = win[0];
            let s_end = win[1];
            let is_last = idx + 1 == boundaries.len() - 1;

            let f_lo = untainted.partition_point(|f| f.ts_ms < s_start);
            let f_hi = if is_last {
                untainted.partition_point(|f| f.ts_ms <= s_end)
            } else {
                untainted.partition_point(|f| f.ts_ms < s_end)
            };
            let scene_frames = &untainted[f_lo..f_hi];
            for f in scene_frames {
                frame_to_scene.insert(f.seq, scene_id);
            }

            let w_lo = sorted_words.partition_point(|w| w.start_ms < s_start);
            let w_hi = if is_last {
                sorted_words.partition_point(|w| w.start_ms <= s_end)
            } else {
                sorted_words.partition_point(|w| w.start_ms < s_end)
            };
            let scene_words = &sorted_words[w_lo..w_hi];

            let lead_app = majority_app(scene_frames);
            let title = build_scene_title(scene_id, &lead_app, scene_frames, scene_words);
            let summary = build_scene_summary(scene_frames, scene_words);

            scenes.push(HotSceneRow {
                scene_id,
                start_ms: s_start,
                end_ms: s_end,
                lead_app,
                title,
                summary,
                frame_count: scene_frames.len() as i64,
                word_count: scene_words.len() as i64,
            });
        }
    }

    SegmentationResult {
        scenes,
        frame_to_scene,
        utterances,
        deictic,
    }
}

/// Runs deterministic segmentation + deictic alignment and persists results back to `hot.db`.
pub fn segment_and_align(store: &HotStore) -> Result<SegmentationResult, String> {
    let frames = store.frames(None, 0)?;
    let sigs: BTreeMap<i64, FrameSignature> = store.frame_signatures()?.into_iter().collect();
    let events = store.events(0)?;
    let words = store.transcript_words(0)?;
    let result = segment_timeline(&frames, &sigs, &events, &words);
    let updates: Vec<(i64, Option<i64>, f64)> = frames
        .iter()
        .map(|f| {
            let sid = result.frame_to_scene.get(&f.seq).copied();
            let score = result
                .deictic
                .frame_scores
                .get(&f.seq)
                .copied()
                .unwrap_or(0.0);
            (f.seq, sid, score)
        })
        .collect();
    store.apply_segmentation(&result.scenes, &updates)?;
    Ok(result)
}

fn duration_score(dur_ms: i64) -> f64 {
    if (TARGET_MIN_MS..=TARGET_MAX_MS).contains(&dur_ms) {
        0.0
    } else if dur_ms < TARGET_MIN_MS {
        -3.0 * ((TARGET_MIN_MS - dur_ms) as f64) / ((TARGET_MIN_MS - MIN_SCENE_MS) as f64)
    } else {
        -1.5 * ((dur_ms - TARGET_MAX_MS) as f64) / ((MAX_SCENE_MS - TARGET_MAX_MS) as f64)
    }
}

fn majority_app(frames: &[&HotFrameRow]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in frames {
        if !f.app.is_empty() {
            *counts.entry(f.app.as_str()).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(app, _)| app.to_owned())
        .unwrap_or_else(|| "Unknown".to_owned())
}

fn build_scene_title(
    scene_id: i64,
    lead_app: &str,
    frames: &[&HotFrameRow],
    words: &[&HotWordRow],
) -> String {
    let safe_app = if contains_secret_anywhere(&[lead_app]) {
        "Unknown"
    } else {
        lead_app
    };
    if let Some(title) = frames
        .iter()
        .map(|f| f.window_title.trim())
        .find(|t| !t.is_empty() && !contains_secret_anywhere(&[t]))
    {
        let short: String = title.chars().take(48).collect();
        return format!("{safe_app} — {short}");
    }
    if !words.is_empty() {
        let head = words
            .iter()
            .take(8)
            .map(|w| w.word.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let collapsed: String = words.iter().take(8).map(|w| w.word.trim()).collect();
        if !contains_secret_anywhere(&[&head, &collapsed]) {
            return format!("{safe_app} — {head}");
        }
    }
    format!("Scene {scene_id} ({safe_app})")
}

fn build_scene_summary(frames: &[&HotFrameRow], words: &[&HotWordRow]) -> String {
    let mut parts = Vec::new();
    if !words.is_empty() {
        let joined = words
            .iter()
            .take(40)
            .map(|w| w.word.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let collapsed: String = words.iter().take(40).map(|w| w.word.trim()).collect();
        if !contains_secret_anywhere(&[&joined, &collapsed]) {
            parts.push(joined);
        }
    }
    let ax_snippets: Vec<&str> = frames
        .iter()
        .map(|f| f.ax_diff.trim())
        .filter(|s| !s.is_empty() && !contains_secret_anywhere(&[s]))
        .take(3)
        .collect();
    if !ax_snippets.is_empty() {
        parts.push(format!("UI: {}", ax_snippets.join("; ")));
    }
    if parts.is_empty() {
        format!("{} frames captured", frames.len())
    } else {
        parts.join(" | ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_frame(seq: i64, ts_ms: i64, trigger: &str) -> HotFrameRow {
        HotFrameRow {
            seq,
            ts_ms,
            trigger: trigger.to_owned(),
            app: "Code".to_owned(),
            bundle: "com.microsoft.VSCode".to_owned(),
            window_title: format!("file-{seq}.rs"),
            url: String::new(),
            cursor_x: None,
            cursor_y: None,
            dirty_rect_json: "{}".to_owned(),
            width: 1280,
            height: 800,
            png_len: 40_000,
            has_crop: false,
            ax_diff: String::new(),
            tainted: false,
            user_pinned: false,
            agent_cited: false,
            deictic_score: 0.0,
            scene_id: Some(1),
        }
    }

    fn mk_word(seq: i64, start_ms: i64, word: &str) -> HotWordRow {
        HotWordRow {
            seq,
            start_ms,
            end_ms: start_ms + 200,
            word: word.to_owned(),
            confidence: 0.96,
            pass: 1,
        }
    }

    fn mk_event(seq: i64, ts_ms: i64, kind: &str) -> HotEventRow {
        HotEventRow {
            seq,
            ts_ms,
            kind: kind.to_owned(),
            app: "Code".to_owned(),
            bundle: "com.microsoft.VSCode".to_owned(),
            window_title: String::new(),
            url: String::new(),
            x: Some(100),
            y: Some(100),
            detail_json: "{}".to_owned(),
        }
    }

    #[test]
    fn bare_single_word_cues_boost_score_without_becoming_mandatory() {
        // Bare unigrams ("this", "that", "here", "der") near visual-only frames must boost
        // frame_scores without entering deictic_peaks.
        let frames = vec![
            mk_frame(1, 5_000, "visual"),
            mk_frame(2, 15_000, "visual"),
            mk_frame(3, 25_000, "visual"),
            mk_frame(4, 35_000, "visual"),
        ];
        let words = vec![
            mk_word(1, 5_100, "this"),
            mk_word(2, 15_100, "that"),
            mk_word(3, 25_100, "here"),
            mk_word(4, 35_100, "der"),
        ];
        // Even a non-click/dwell event (focus) must not promote a bare single-word cue.
        let events = vec![mk_event(1, 5_050, "focus")];

        let align = score_deictic_frames(&frames, &events, &words);
        for seq in 1..=4 {
            assert!(
                align.frame_scores.get(&seq).copied().unwrap_or(0.0) > 0.35,
                "bare single-word cue should still boost frame_scores for seq {seq}"
            );
        }
        assert!(
            align.deictic_peaks.is_empty(),
            "bare single-word cues on visual frames must not become mandatory: {:?}",
            align.deictic_peaks
        );
    }

    #[test]
    fn multi_word_cues_and_click_or_dwell_frames_stay_mandatory() {
        let frames = vec![
            // Utterance 1: multi-word bigram "right here" on a visual frame -> mandatory.
            mk_frame(1, 5_000, "visual"),
            // Utterance 2: single-word "this" on a click frame -> mandatory.
            mk_frame(2, 15_000, "click"),
            // Utterance 3: single-word "here" on a dwell frame -> mandatory.
            mk_frame(3, 25_000, "dwell"),
            // Utterance 4: single-word "that" on a visual frame with nearby click event -> mandatory.
            mk_frame(4, 35_000, "visual"),
            // Utterance 5: single-word "this" on a visual frame with no click/dwell -> boost only.
            mk_frame(5, 45_000, "visual"),
        ];
        let words = vec![
            mk_word(1, 5_100, "right"),
            mk_word(2, 5_350, "here"),
            mk_word(3, 15_100, "this"),
            mk_word(4, 25_100, "here"),
            mk_word(5, 35_100, "that"),
            mk_word(6, 45_100, "this"),
        ];
        let events = vec![mk_event(1, 35_100, "click")];

        let align = score_deictic_frames(&frames, &events, &words);
        assert_eq!(
            align.deictic_peaks,
            BTreeSet::from([1, 2, 3, 4]),
            "multi-word cues and click/dwell-backed cues must remain mandatory"
        );
        assert!(align.frame_scores.get(&5).copied().unwrap_or(0.0) > 0.35);
    }

    #[test]
    fn session_deictic_peaks_are_capped_at_max_deictic_peaks() {
        let mut frames = Vec::new();
        let mut words = Vec::new();
        let mut wseq = 1i64;
        for i in 1..=30i64 {
            let ts = i * 10_000;
            // Make later frames click-triggered so their scores strictly exceed visual frames.
            let trigger = if i > 18 { "click" } else { "visual" };
            frames.push(mk_frame(i, ts, trigger));
            words.push(mk_word(wseq, ts + 150, "right"));
            wseq += 1;
            words.push(mk_word(wseq, ts + 400, "here"));
            wseq += 1;
        }

        let align = score_deictic_frames(&frames, &[], &words);
        assert_eq!(align.deictic_peaks.len(), MAX_DEICTIC_PEAKS);
        // The 12 highest-scoring click frames (19..=30) must win the cap deterministically.
        let expected: BTreeSet<i64> = (19..=30).collect();
        assert_eq!(align.deictic_peaks, expected);
    }

    #[test]
    fn ten_day_and_epoch_timestamp_jumps_finish_fast_with_bounded_scenes() {
        let ten_days_ms: i64 = 10 * 86_400 * 1_000;
        let frames_10d = vec![
            mk_frame(1, 1_000, "visual"),
            mk_frame(2, 1_000 + ten_days_ms, "visual"),
        ];
        // Best of 5 runs avoids single-slice OS preemption flakes under parallel `cargo test`
        // while still failing loudly if O((dt/60s)^2) gap expansion ever regresses (~700 ms debug).
        let mut best_10d = std::time::Duration::MAX;
        let mut res_10d = segment_timeline(&frames_10d, &BTreeMap::new(), &[], &[]);
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            res_10d = segment_timeline(&frames_10d, &BTreeMap::new(), &[], &[]);
            best_10d = best_10d.min(t0.elapsed());
        }
        assert!(
            best_10d < std::time::Duration::from_millis(5),
            "10-day timestamp jump best-of-5 took {best_10d:?} (expected < 5 ms)"
        );
        assert_eq!(res_10d.scenes.len(), 2);
        assert_eq!(res_10d.frame_to_scene.get(&1), Some(&1));
        assert_eq!(res_10d.frame_to_scene.get(&2), Some(&2));
        assert!(res_10d.scenes.iter().all(|s| s.frame_count == 1));

        // Epoch jump (0 -> 2026 epoch ms) must also stay bounded and sub-millisecond.
        let frames_epoch = vec![
            mk_frame(1, 0, "visual"),
            mk_frame(2, 1_796_000_000_000, "click"),
        ];
        let mut best_epoch = std::time::Duration::MAX;
        let mut res_epoch = segment_timeline(&frames_epoch, &BTreeMap::new(), &[], &[]);
        for _ in 0..5 {
            let t1 = std::time::Instant::now();
            res_epoch = segment_timeline(&frames_epoch, &BTreeMap::new(), &[], &[]);
            best_epoch = best_epoch.min(t1.elapsed());
        }
        assert!(
            best_epoch < std::time::Duration::from_millis(5),
            "epoch timestamp jump best-of-5 took {best_epoch:?} (expected < 5 ms)"
        );
        assert_eq!(res_epoch.scenes.len(), 2);
        assert_eq!(res_epoch.frame_to_scene.get(&1), Some(&1));
        assert_eq!(res_epoch.frame_to_scene.get(&2), Some(&2));

        // Corrupted single word spanning 10 days must not synthesize unbounded monologue cuts.
        let bad_word = HotWordRow {
            seq: 1,
            start_ms: 1_000,
            end_ms: 1_000 + ten_days_ms,
            word: "hello".to_owned(),
            confidence: 0.9,
            pass: 1,
        };
        let mut best_word = std::time::Duration::MAX;
        let bad_words = std::slice::from_ref(&bad_word);
        let mut res_word = segment_timeline(&frames_10d, &BTreeMap::new(), &[], bad_words);
        for _ in 0..5 {
            let t2 = std::time::Instant::now();
            res_word = segment_timeline(&frames_10d, &BTreeMap::new(), &[], bad_words);
            best_word = best_word.min(t2.elapsed());
        }
        assert!(
            best_word < std::time::Duration::from_millis(5),
            "10-day word span best-of-5 took {best_word:?} (expected < 5 ms)"
        );
        assert!(res_word.scenes.len() <= 2);
    }

    #[test]
    fn scene_title_skips_secret_window_titles() {
        let mut f_secret = mk_frame(1, 1_000, "visual");
        f_secret.window_title = "export KEY=sk-ant-secret1234567890".to_owned();
        let mut f_clean = mk_frame(2, 2_000, "visual");
        f_clean.window_title = "safe.rs".to_owned();
        let res = segment_timeline(&[f_secret, f_clean], &BTreeMap::new(), &[], &[]);
        assert_eq!(res.scenes.len(), 1);
        assert_eq!(res.scenes[0].title, "Code — safe.rs");
    }

    #[test]
    fn group_utterances_reconciles_passes_preserves_indices_and_keeps_repeats_and_tail() {
        let words = vec![
            HotWordRow {
                seq: 1,
                start_ms: 1_000,
                end_ms: 1_250,
                word: "apple".to_owned(),
                confidence: 0.70,
                pass: 1,
            },
            HotWordRow {
                seq: 2,
                start_ms: 1_270,
                end_ms: 1_500,
                word: "pie".to_owned(),
                confidence: 0.65,
                pass: 1,
            },
            HotWordRow {
                seq: 3,
                start_ms: 1_015,
                end_ms: 1_265,
                word: " Apple ".to_owned(),
                confidence: 0.98,
                pass: 2,
            },
            HotWordRow {
                seq: 4,
                start_ms: 1_285,
                end_ms: 1_520,
                word: "Pay".to_owned(),
                confidence: 0.98,
                pass: 2,
            },
            // Immediate unsettled pass-1 tail in the same utterance.
            HotWordRow {
                seq: 5,
                start_ms: 1_560,
                end_ms: 1_780,
                word: "now".to_owned(),
                confidence: 0.85,
                pass: 1,
            },
            // Second utterance after >= 1200 ms pause with a genuine spoken repeat.
            HotWordRow {
                seq: 6,
                start_ms: 3_200,
                end_ms: 3_330,
                word: "no".to_owned(),
                confidence: 0.96,
                pass: 2,
            },
            HotWordRow {
                seq: 7,
                start_ms: 3_350,
                end_ms: 3_480,
                word: "no".to_owned(),
                confidence: 0.96,
                pass: 2,
            },
        ];

        let utts = group_utterances(&words);
        assert_eq!(utts.len(), 2);
        assert_eq!(utts[0].text, "Apple Pay now");
        assert_eq!(utts[0].start_ms, 1_015);
        assert_eq!(utts[0].end_ms, 1_780);
        // word_indices must index directly into the caller's `words` slice.
        assert_eq!(utts[0].word_indices, vec![2, 3, 4]);
        assert_eq!(words[utts[0].word_indices[0]].word.trim(), "Apple");
        assert_eq!(words[utts[0].word_indices[2]].word.trim(), "now");

        assert_eq!(utts[1].text, "no no");
        assert_eq!(utts[1].word_indices, vec![5, 6]);
    }

    #[test]
    fn segmentation_and_deictic_alignment_use_reconciled_words() {
        let mut f1 = mk_frame(1, 5_000, "visual");
        f1.window_title.clear();
        let mut f2 = mk_frame(2, 20_000, "visual");
        f2.window_title.clear();

        let words = vec![
            // Frame 1: pass 1 misheard "right there" / interleaved pass 2 fixes it to "right here".
            HotWordRow {
                seq: 1,
                start_ms: 5_100,
                end_ms: 5_300,
                word: "right".to_owned(),
                confidence: 0.70,
                pass: 1,
            },
            HotWordRow {
                seq: 2,
                start_ms: 5_320,
                end_ms: 5_520,
                word: "there".to_owned(),
                confidence: 0.65,
                pass: 1,
            },
            HotWordRow {
                seq: 3,
                start_ms: 5_110,
                end_ms: 5_310,
                word: "right".to_owned(),
                confidence: 0.98,
                pass: 2,
            },
            HotWordRow {
                seq: 4,
                start_ms: 5_330,
                end_ms: 5_540,
                word: "here".to_owned(),
                confidence: 0.98,
                pass: 2,
            },
            // Frame 2: pass 1 hallucinated deictic cue "right here" that pass 2 corrected to "write hear".
            HotWordRow {
                seq: 5,
                start_ms: 20_100,
                end_ms: 20_300,
                word: "right".to_owned(),
                confidence: 0.60,
                pass: 1,
            },
            HotWordRow {
                seq: 6,
                start_ms: 20_320,
                end_ms: 20_520,
                word: "here".to_owned(),
                confidence: 0.60,
                pass: 1,
            },
            HotWordRow {
                seq: 7,
                start_ms: 20_110,
                end_ms: 20_310,
                word: "write".to_owned(),
                confidence: 0.97,
                pass: 2,
            },
            HotWordRow {
                seq: 8,
                start_ms: 20_330,
                end_ms: 20_540,
                word: "hear".to_owned(),
                confidence: 0.97,
                pass: 2,
            },
        ];

        let res = segment_timeline(&[f1, f2], &BTreeMap::new(), &[], &words);
        // Frame 1 gets the recovered "right here" mandatory peak; frame 2 does NOT trigger on
        // the superseded pass-1 hallucination.
        assert_eq!(res.deictic.deictic_peaks, BTreeSet::from([1]));
        assert!(
            !res.deictic.frame_scores.contains_key(&2),
            "superseded pass-1 deictic cue must not boost frame 2: {:?}",
            res.deictic.frame_scores
        );

        let total_scene_words: i64 = res.scenes.iter().map(|s| s.word_count).sum();
        assert_eq!(
            total_scene_words, 4,
            "scene word_count must exclude superseded pass-1 words"
        );
        let combined_summary: String = res
            .scenes
            .iter()
            .map(|s| s.summary.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            combined_summary.contains("right here"),
            "{combined_summary}"
        );
        assert!(
            combined_summary.contains("write hear"),
            "{combined_summary}"
        );
        assert!(
            !combined_summary.contains("there") && !combined_summary.contains("right right"),
            "superseded pass-1 words leaked into scene summary: {combined_summary}"
        );
    }
}
