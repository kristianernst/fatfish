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
    let mut out = DeicticAlignment::default();
    if frames.is_empty() || utterances.is_empty() {
        return out;
    }

    let mut peak_candidates: BTreeMap<i64, f64> = BTreeMap::new();

    for utt in &utterances {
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

                let coincides_click_or_dwell = matches!(
                    frame.trigger.as_str(),
                    "click" | "before_click" | "after_click" | "dwell"
                ) || events.iter().any(|e| {
                    e.ts_ms.abs_diff(frame.ts_ms) <= 350
                        && matches!(e.kind.as_str(), "click" | "left_click" | "dwell")
                });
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
}
