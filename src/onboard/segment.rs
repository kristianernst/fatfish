//! Deterministic 1D-DP scene segmentation and English/Danish deictic speech-to-frame alignment.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contains_secret_anywhere;
use super::detector::{FrameSignature, signature_distance};
use super::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotStore, HotWordRow};

pub const MIN_SCENE_MS: i64 = 5_000;
pub const MAX_SCENE_MS: i64 = 90_000;
const TARGET_MIN_MS: i64 = 20_000;
const TARGET_MAX_MS: i64 = 60_000;
pub const UTTERANCE_GAP_MS: i64 = 1_200;
pub const DEICTIC_BEFORE_MS: i64 = 800;
pub const DEICTIC_AFTER_MS: i64 = 1_500;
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeicticBinding {
    pub utterance_index: usize,
    pub cue: String,
    pub cue_ts_ms: i64,
    pub peak_frame_seq: i64,
    pub score: f64,
}

#[derive(Clone, Debug, Default)]
pub struct DeicticAlignment {
    /// Per frame `seq` -> peak deictic score in `[0.0, 1.0]`.
    pub frame_scores: BTreeMap<i64, f64>,
    /// Frames that are the peak frame for at least one deictic utterance (100% compaction survival).
    pub deictic_peaks: BTreeSet<i64>,
    pub bindings: Vec<DeicticBinding>,
}

#[derive(Clone, Debug)]
pub struct SegmentationResult {
    pub scenes: Vec<HotSceneRow>,
    pub frame_to_scene: BTreeMap<i64, i64>,
    pub utterances: Vec<Utterance>,
    pub deictic: DeicticAlignment,
}

/// Groups consecutive words separated by `< UTTERANCE_GAP_MS` (1200 ms) into continuous utterances.
/// Defensively sorts words by `(start_ms, end_ms, seq)` and computes `end_ms = max(end_ms)`.
pub fn group_utterances(words: &[HotWordRow]) -> Vec<Utterance> {
    if words.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..words.len()).collect();
    order.sort_by_key(|&i| (words[i].start_ms, words[i].end_ms, words[i].seq));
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
                .map(|&idx| words[idx].word.as_str())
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
/// against click/dwell/visual frames using Carbon's asymmetric speech-action kernel.
pub fn score_deictic_frames(
    frames: &[HotFrameRow],
    events: &[HotEventRow],
    words: &[HotWordRow],
) -> DeicticAlignment {
    let utterances = group_utterances(words);
    let mut out = DeicticAlignment::default();
    if frames.is_empty() || utterances.is_empty() {
        return out;
    }

    for utt in &utterances {
        let tokens: Vec<(i64, String)> = utt
            .word_indices
            .iter()
            .map(|&wi| (words[wi].start_ms, clean_token(&words[wi].word)))
            .collect();

        // Collect all deictic cues in this utterance (bigrams prioritized over unigrams).
        let mut cues: Vec<(i64, String, f64)> = Vec::new();
        let mut i = 0usize;
        while i < tokens.len() {
            if i + 1 < tokens.len()
                && DEICTIC_BIGRAMS
                    .iter()
                    .any(|&(a, b)| tokens[i].1 == a && tokens[i + 1].1 == b)
            {
                cues.push((
                    tokens[i].0,
                    format!("{} {}", tokens[i].1, tokens[i + 1].1),
                    1.0,
                ));
                i += 2;
                continue;
            }
            if DEICTIC_UNIGRAMS.contains(&tokens[i].1.as_str()) {
                cues.push((tokens[i].0, tokens[i].1.clone(), 0.90));
            }
            i += 1;
        }
        if cues.is_empty() {
            continue;
        }

        // Score candidate frames across cues in this utterance; track peak frame per utterance.
        let mut best_for_utt: Option<(i64, f64, i64, String, i64)> = None; // (seq, score, dist, cue, cue_ts)
        for (cue_ts, cue_text, cue_boost) in cues {
            let win_lo = cue_ts - DEICTIC_BEFORE_MS;
            let win_hi = cue_ts + DEICTIC_AFTER_MS;
            for frame in frames {
                if frame.tainted || frame.ts_ms < win_lo || frame.ts_ms > win_hi {
                    continue;
                }
                // Action typically leads speech by ~180 ms; wider tail after speech to +1500 ms.
                let delta = (frame.ts_ms - (cue_ts - 180)) as f64;
                let sigma = if delta <= 0.0 { 420.0 } else { 750.0 };
                let kernel = (-0.5 * (delta / sigma).powi(2)).exp();
                let trigger_weight = match frame.trigger.as_str() {
                    "click" | "before_click" | "after_click" => 1.00,
                    "dwell" | "hover" => 0.88,
                    _ if frame.cursor_x.is_some() || !frame.ax_diff.is_empty() => 0.78,
                    _ => 0.62,
                };
                let near_event = events.iter().any(|e| {
                    e.ts_ms.abs_diff(frame.ts_ms) <= 350
                        && matches!(
                            e.kind.as_str(),
                            "click" | "left_click" | "dwell" | "hover" | "select" | "focus"
                        )
                });
                let bonus = if near_event { 0.15 } else { 0.0 };
                let score = (kernel * trigger_weight * cue_boost + bonus).clamp(0.0, 1.0);
                let entry = out.frame_scores.entry(frame.seq).or_insert(0.0);
                if score > *entry {
                    *entry = score;
                }
                let abs_dist = frame.ts_ms.abs_diff(cue_ts) as i64;
                let is_better = match &best_for_utt {
                    None => true,
                    Some((bseq, bscore, bdist, _, _)) => {
                        score > *bscore + 1e-9
                            || ((score - *bscore).abs() <= 1e-9
                                && (abs_dist < *bdist || (abs_dist == *bdist && frame.seq < *bseq)))
                    }
                };
                if is_better {
                    best_for_utt = Some((frame.seq, score, abs_dist, cue_text.clone(), cue_ts));
                }
            }
        }
        if let Some((peak_seq, score, _, cue, cue_ts)) = best_for_utt
            && score >= 0.35
        {
            out.deictic_peaks.insert(peak_seq);
            out.bindings.push(DeicticBinding {
                utterance_index: utt.index,
                cue,
                cue_ts_ms: cue_ts,
                peak_frame_seq: peak_seq,
                score,
            });
        }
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
    let utterances = group_utterances(words);
    let deictic = score_deictic_frames(frames, events, words);

    let mut untainted: Vec<&HotFrameRow> = frames.iter().filter(|f| !f.tainted).collect();
    untainted.sort_by_key(|f| (f.ts_ms, f.seq));
    let t_start = untainted
        .iter()
        .map(|f| f.ts_ms)
        .chain(words.iter().map(|w| w.start_ms))
        .chain(events.iter().map(|e| e.ts_ms))
        .min();
    let t_end = untainted
        .iter()
        .map(|f| f.ts_ms)
        .chain(words.iter().map(|w| w.end_ms))
        .chain(events.iter().map(|e| e.ts_ms))
        .max();

    let (Some(t_start), Some(t_end)) = (t_start, t_end) else {
        return SegmentationResult {
            scenes: Vec::new(),
            frame_to_scene: BTreeMap::new(),
            utterances,
            deictic,
        };
    };

    // Helper: strictly inside a continuous utterance (gap < 1200 ms between words)?
    let inside_utterance = |t: i64| -> bool {
        utterances
            .iter()
            .any(|u| u.end_ms - u.start_ms <= MAX_SCENE_MS && u.start_ms < t && t < u.end_ms)
    };

    // Collect candidate cut timestamps with deterministic boundary affinity scores.
    let mut raw_cuts: BTreeMap<i64, f64> = BTreeMap::new();
    raw_cuts.insert(t_start, 0.0);
    raw_cuts.insert(t_end, 0.0);

    // Both utterance start (preceding silence boundary) and end pauses >= 1200 ms are natural cut points.
    for (idx, utt) in utterances.iter().enumerate() {
        let start_cut = utt.start_ms;
        if start_cut > t_start && start_cut < t_end && !inside_utterance(start_cut) {
            let lead_gap = if idx == 0 {
                start_cut.saturating_sub(t_start)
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
                let entry = raw_cuts.entry(start_cut).or_insert(0.0);
                *entry = entry.max(score);
            }
        }
        let cut_t = utt.end_ms;
        if cut_t <= t_start || cut_t >= t_end || inside_utterance(cut_t) {
            continue;
        }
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
        let entry = raw_cuts.entry(cut_t).or_insert(0.0);
        *entry = entry.max(score);
    }

    // Frame app switches and large visual signature jumps (only when outside continuous speech).
    for pair in untainted.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let cut_t = b.ts_ms;
        if cut_t <= t_start || cut_t >= t_end || inside_utterance(cut_t) {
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
            let entry = raw_cuts.entry(cut_t).or_insert(0.0);
            *entry += affinity;
        }
    }

    // Add safety cuts ONLY inside single monologues > MAX_SCENE_MS so DP always stays feasible.
    for utt in &utterances {
        if utt.end_ms - utt.start_ms > MAX_SCENE_MS {
            let mut cur = utt.start_ms + TARGET_MAX_MS;
            while cur + MIN_SCENE_MS < utt.end_ms {
                raw_cuts.entry(cur).or_insert(0.1);
                cur += TARGET_MAX_MS;
            }
        }
    }

    // Merge adjacent candidate cuts within 500 ms (keeping highest affinity, earliest tie-break).
    let mut cuts: Vec<(i64, f64)> = Vec::new();
    for (ts, score) in raw_cuts {
        if let Some(last) = cuts.last_mut()
            && ts != t_end
            && last.0 != t_start
            && ts - last.0 < 500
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

    // Ensure no consecutive pair exceeds MAX_SCENE_MS if legal silence exists in between.
    let mut expanded: Vec<(i64, f64)> = Vec::with_capacity(cuts.len());
    for pair in cuts.windows(2) {
        expanded.push(pair[0]);
        let mut cur = pair[0].0;
        let next = pair[1].0;
        while next - cur > MAX_SCENE_MS {
            let mid = (cur + TARGET_MAX_MS).min(next - MIN_SCENE_MS);
            if mid <= cur || mid >= next {
                break;
            }
            if !inside_utterance(mid) {
                expanded.push((mid, 0.2));
            }
            cur = mid;
        }
    }
    expanded.push(*cuts.last().expect("non-empty cuts"));
    cuts = expanded;

    // 1D Dynamic Programming over candidate cut indices 0..m.
    let n = cuts.len();
    let boundaries: Vec<i64> = if t_end - t_start <= MIN_SCENE_MS || n <= 2 {
        vec![t_start, t_end]
    } else {
        let mut dp = vec![f64::NEG_INFINITY; n];
        let mut parent = vec![0usize; n];
        dp[0] = 0.0;

        for j in 1..n {
            for i in 0..j {
                if !dp[i].is_finite() {
                    continue;
                }
                let dur = cuts[j].0 - cuts[i].0;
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
            // Fallback if no legal <= MAX_SCENE_MS predecessor existed (e.g. giant gap without cut).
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

    // Assemble scenes and map frames -> scene_id deterministically.
    let mut scenes = Vec::new();
    let mut frame_to_scene = BTreeMap::new();
    for (idx, win) in boundaries.windows(2).enumerate() {
        let scene_id = (idx as i64) + 1;
        let s_start = win[0];
        let s_end = win[1];
        let is_last = idx + 1 == boundaries.len() - 1;

        let scene_frames: Vec<&HotFrameRow> = untainted
            .iter()
            .copied()
            .filter(|f| {
                f.ts_ms >= s_start
                    && (if is_last {
                        f.ts_ms <= s_end
                    } else {
                        f.ts_ms < s_end
                    })
            })
            .collect();
        for f in &scene_frames {
            frame_to_scene.insert(f.seq, scene_id);
        }

        let scene_words: Vec<&HotWordRow> = words
            .iter()
            .filter(|w| {
                w.start_ms >= s_start
                    && (if is_last {
                        w.start_ms <= s_end
                    } else {
                        w.start_ms < s_end
                    })
            })
            .collect();

        let lead_app = majority_app(&scene_frames);
        let title = build_scene_title(scene_id, &lead_app, &scene_frames, &scene_words);
        let summary = build_scene_summary(&scene_frames, &scene_words);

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
    store.replace_scenes(&result.scenes)?;
    for f in &frames {
        let sid = result.frame_to_scene.get(&f.seq).copied();
        let score = result
            .deictic
            .frame_scores
            .get(&f.seq)
            .copied()
            .unwrap_or(0.0);
        store.update_frame_scene_and_deictic(f.seq, sid, score)?;
    }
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
    if let Some(title) = frames
        .iter()
        .map(|f| f.window_title.trim())
        .find(|t| !t.is_empty())
    {
        let short: String = title.chars().take(48).collect();
        return format!("{lead_app} — {short}");
    }
    if !words.is_empty() {
        let head = words
            .iter()
            .take(8)
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let collapsed: String = words.iter().take(8).map(|w| w.word.as_str()).collect();
        if !contains_secret_anywhere(&[&head, &collapsed]) {
            return format!("{lead_app} — {head}");
        }
    }
    format!("Scene {scene_id} ({lead_app})")
}

fn build_scene_summary(frames: &[&HotFrameRow], words: &[&HotWordRow]) -> String {
    let mut parts = Vec::new();
    if !words.is_empty() {
        let joined = words
            .iter()
            .take(40)
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let collapsed: String = words.iter().take(40).map(|w| w.word.as_str()).collect();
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
