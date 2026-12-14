//! Align narration to nearby actions without assigning the same words to multiple steps.
use super::pairing::{GlobalEventIndex, WindowIdentity};
use super::screening::excerpt;
use super::steps::Candidate;
use super::visual::same_normalized_text;
use super::{
    LONG_UTTERANCE_MS, LONG_UTTERANCE_WORDS, SPEECH_AFTER_MS, SPEECH_BEFORE_MS, SPOKEN_LIMIT,
};
use crate::onboard::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotWordRow};
use crate::onboard::segment::Utterance;
use std::collections::{HashMap, HashSet};

#[inline]
pub(super) fn word_mid(w: &HotWordRow) -> i64 {
    let end = w.end_ms.max(w.start_ms);
    w.start_ms
        .saturating_add(end.saturating_sub(w.start_ms) / 2)
}

#[inline]
pub(super) fn is_long_utterance(u: &Utterance) -> bool {
    u.end_ms.saturating_sub(u.start_ms) > LONG_UTTERANCE_MS
        || u.word_indices.len() > LONG_UTTERANCE_WORDS
}

struct LongUtteranceIndex {
    /// Sorted by `(mid, orig_pos)`. Each entry is `(mid, orig_pos, word_idx_in_all_words)`.
    by_mid: Vec<(i64, usize, usize)>,
    /// True when `orig_pos` is already non-decreasing in `by_mid` (no overlapping midpoint inversion).
    pos_monotonic: bool,
}

/// Precomputed `O(log W)` midpoint index for long utterances.
///
/// `Utterance::word_indices` is sorted only by `start_ms`; overlapping or inverted word timestamps
/// can make midpoints non-monotonic. Sorting `(mid, orig_pos, word_idx)` once per long utterance
/// guarantees exact `O(log W + K)` slicing in original transcript order without quadratic scans.
pub(super) struct SpeechIndex {
    long_indices: HashMap<usize, LongUtteranceIndex>,
}

impl SpeechIndex {
    pub(super) fn build(speech: &[Utterance], all_words: &[HotWordRow]) -> Self {
        let mut long_indices = HashMap::new();
        for u in speech {
            if !is_long_utterance(u) {
                continue;
            }
            let mut by_mid = Vec::with_capacity(u.word_indices.len());
            let mut already_sorted = true;
            let mut prev_mid = i64::MIN;
            for (pos, &wi) in u.word_indices.iter().enumerate() {
                if let Some(w) = all_words.get(wi) {
                    let mid = word_mid(w);
                    if !by_mid.is_empty() && mid < prev_mid {
                        already_sorted = false;
                    }
                    prev_mid = mid;
                    by_mid.push((mid, pos, wi));
                }
            }
            if !already_sorted {
                by_mid.sort_unstable_by_key(|&(mid, pos, _)| (mid, pos));
            }
            let pos_monotonic = already_sorted || by_mid.windows(2).all(|w| w[0].1 <= w[1].1);
            long_indices.insert(
                u.index,
                LongUtteranceIndex {
                    by_mid,
                    pos_monotonic,
                },
            );
        }
        Self { long_indices }
    }

    pub(super) fn count_words_in_range(
        &self,
        u: &Utterance,
        lo: i64,
        hi: i64,
        all_words: &[HotWordRow],
    ) -> usize {
        if hi < lo {
            return 0;
        }
        if let Some(idx) = self.long_indices.get(&u.index) {
            let s = idx.by_mid.partition_point(|&(mid, _, _)| mid < lo);
            let e = idx.by_mid.partition_point(|&(mid, _, _)| mid <= hi);
            return e.saturating_sub(s);
        }
        u.word_indices
            .iter()
            .filter_map(|&wi| all_words.get(wi))
            .filter(|w| {
                let mid = word_mid(w);
                mid >= lo && mid <= hi
            })
            .count()
    }

    pub(super) fn first_word_start_in_range(
        &self,
        u: &Utterance,
        lo: i64,
        hi: i64,
        all_words: &[HotWordRow],
    ) -> Option<i64> {
        if hi < lo {
            return None;
        }
        if let Some(idx) = self.long_indices.get(&u.index) {
            let s = idx.by_mid.partition_point(|&(mid, _, _)| mid < lo);
            let e = idx.by_mid.partition_point(|&(mid, _, _)| mid <= hi);
            let slice = idx.by_mid.get(s..e)?;
            if slice.is_empty() {
                return None;
            }
            let wi = if idx.pos_monotonic {
                slice[0].2
            } else {
                slice.iter().min_by_key(|&&(_, pos, _)| pos)?.2
            };
            return all_words.get(wi).map(|w| w.start_ms);
        }
        u.word_indices
            .iter()
            .filter_map(|&wi| all_words.get(wi))
            .find(|w| {
                let mid = word_mid(w);
                mid >= lo && mid <= hi
            })
            .map(|w| w.start_ms)
    }

    pub(super) fn slice_words_text(
        &self,
        u: &Utterance,
        lo: i64,
        hi: i64,
        all_words: &[HotWordRow],
        mut claimed: Option<&mut HashSet<i64>>,
    ) -> String {
        if hi < lo {
            return String::new();
        }
        let stop_chars = SPOKEN_LIMIT + 32;
        let mut buf = String::new();
        let mut buf_chars = 0usize;

        let mut push_word = |w: &HotWordRow, claimed: &mut Option<&mut HashSet<i64>>| -> bool {
            if let Some(set) = claimed.as_deref_mut()
                && !set.insert(w.seq)
            {
                return false;
            }
            if buf_chars <= stop_chars {
                let tok = w.word.trim();
                if !tok.is_empty() {
                    if !buf.is_empty() {
                        buf.push(' ');
                        buf_chars += 1;
                    }
                    buf.push_str(tok);
                    buf_chars += tok.chars().count();
                }
            }
            claimed.is_none() && buf_chars > stop_chars
        };

        if let Some(idx) = self.long_indices.get(&u.index) {
            let s = idx.by_mid.partition_point(|&(mid, _, _)| mid < lo);
            let e = idx.by_mid.partition_point(|&(mid, _, _)| mid <= hi);
            let slice = &idx.by_mid[s..e];
            if slice.is_empty() {
                return String::new();
            }
            if idx.pos_monotonic {
                for &(_, _, wi) in slice {
                    if let Some(w) = all_words.get(wi)
                        && push_word(w, &mut claimed)
                    {
                        break;
                    }
                }
            } else {
                let mut ordered: Vec<(usize, usize)> =
                    slice.iter().map(|&(_, pos, wi)| (pos, wi)).collect();
                ordered.sort_unstable_by_key(|&(pos, _)| pos);
                for (_, wi) in ordered {
                    if let Some(w) = all_words.get(wi)
                        && push_word(w, &mut claimed)
                    {
                        break;
                    }
                }
            }
        } else {
            for &wi in &u.word_indices {
                let Some(w) = all_words.get(wi) else {
                    continue;
                };
                let mid = word_mid(w);
                if mid >= lo && mid <= hi && push_word(w, &mut claimed) {
                    break;
                }
            }
        }

        excerpt(&buf, SPOKEN_LIMIT)
    }
}

pub(super) struct UncoveredNarration {
    pub(super) ts_ms: i64,
    pub(super) speech_lo: i64,
    pub(super) speech_hi: i64,
    pub(super) spoken_preview: String,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compute_speech_bounds(
    start_ts: i64,
    end_ts: i64,
    first_ev_idx: Option<usize>,
    last_ev_idx: Option<usize>,
    win: WindowIdentity<'_>,
    ev_index: &GlobalEventIndex,
    all_events: &[HotEventRow],
    scene: &HotSceneRow,
    scene_frames: &[&HotFrameRow],
) -> (i64, i64) {
    let end_ts = end_ts.max(start_ts);
    let scene_end = scene.end_ms.max(scene.start_ms);
    let mut lo = scene
        .start_ms
        .max(start_ts.saturating_sub(SPEECH_BEFORE_MS));
    let mut hi = scene_end.min(end_ts.saturating_add(SPEECH_AFTER_MS));

    // O(log E) clipping against adjacent pointer interactions and cross-window focus switches
    // within this scene (benign same-window focus notifications do not clip speech).
    if let Some(pf) = ev_index.prev_conflicting_focus(start_ts, first_ev_idx, win, all_events, lo) {
        lo = lo.max(pf);
    }
    if let Some(pi) = ev_index.prev_interaction_strict_in_scene(start_ts, scene.start_ms) {
        let mid = pi.saturating_add(start_ts.saturating_sub(pi) / 2);
        lo = lo.max(mid);
    }
    if let Some(nf) = ev_index.next_conflicting_focus(end_ts, last_ev_idx, win, all_events, hi) {
        hi = hi.min(nf.saturating_sub(1));
    }
    if let Some(ni) = ev_index.next_interaction_strict_in_scene(end_ts, scene_end) {
        let mid = end_ts.saturating_add(ni.saturating_sub(end_ts) / 2);
        hi = hi.min(mid);
    }

    // Also clip against conflicting-window frames when no focus event was recorded.
    if !win.app.is_empty() || !win.window_title.is_empty() {
        let split_lo = scene_frames.partition_point(|f| f.ts_ms < start_ts);
        for &f in scene_frames[..split_lo].iter().rev() {
            if f.ts_ms < lo {
                break;
            }
            if frame_conflicts_with_window(f, win.app, win.window_title) {
                lo = lo.max(f.ts_ms.saturating_add(1));
                break;
            }
        }
        let split_hi = scene_frames.partition_point(|f| f.ts_ms <= end_ts);
        for &f in &scene_frames[split_hi..] {
            if f.ts_ms > hi {
                break;
            }
            if frame_conflicts_with_window(f, win.app, win.window_title) {
                hi = hi.min(f.ts_ms.saturating_sub(1));
                break;
            }
        }
    }

    if hi < lo {
        (start_ts, end_ts)
    } else {
        (lo, hi)
    }
}

fn frame_conflicts_with_window(f: &HotFrameRow, app: &str, window_title: &str) -> bool {
    if !app.is_empty() && !f.app.trim().is_empty() && f.app.trim() != app {
        return true;
    }
    if !window_title.is_empty()
        && !f.window_title.trim().is_empty()
        && !same_normalized_text(f.window_title.trim(), window_title)
    {
        return true;
    }
    false
}

pub(super) fn preview_speech_in_bounds(
    start_ts: i64,
    end_ts: i64,
    lo: i64,
    hi: i64,
    scene_utterances: &[&Utterance],
    speech_index: &SpeechIndex,
    all_words: &[HotWordRow],
) -> String {
    if scene_utterances.is_empty() || hi < lo {
        return String::new();
    }
    // Utterances are sorted by start_ms and non-overlapping (end_ms is non-decreasing).
    let start = scene_utterances.partition_point(|u| u.end_ms < lo);
    let mut best_utt: Option<(u64, &Utterance)> = None;
    for &u in &scene_utterances[start..] {
        if u.start_ms > hi {
            break;
        }
        if !utterance_overlaps_bounds(u, lo, hi, speech_index, all_words) {
            continue;
        }
        let dist = utterance_distance_to_span(u, start_ts, end_ts);
        if best_utt.is_none_or(|(bd, _)| dist < bd) {
            best_utt = Some((dist, u));
        }
    }
    let Some((_, u)) = best_utt else {
        return String::new();
    };
    render_utterance_for_bounds(u, lo, hi, speech_index, all_words)
}

fn short_utterance_anchor(u: &Utterance) -> i64 {
    // Short utterance anchor (biased slightly toward start since speech follows clicks)
    // must fall inside the step's uncontested ownership window.
    let end = u.end_ms.max(u.start_ms);
    u.start_ms
        .saturating_add(end.saturating_sub(u.start_ms) / 3)
}

fn utterance_overlaps_bounds(
    u: &Utterance,
    lo: i64,
    hi: i64,
    speech_index: &SpeechIndex,
    all_words: &[HotWordRow],
) -> bool {
    if is_long_utterance(u) {
        u.end_ms >= lo
            && u.start_ms <= hi
            && speech_index.count_words_in_range(u, lo, hi, all_words) > 0
    } else {
        let anchor = short_utterance_anchor(u);
        anchor >= lo && anchor <= hi
    }
}

fn utterance_distance_to_span(u: &Utterance, start_at: i64, end_at: i64) -> u64 {
    // Humans typically speak ~250ms after clicking; use gentle asymmetric preference.
    let target_lo = start_at.saturating_add(250);
    let target_hi = end_at.max(start_at).saturating_add(250);
    if u.end_ms < target_lo {
        target_lo.abs_diff(u.end_ms)
    } else if u.start_ms > target_hi {
        u.start_ms.abs_diff(target_hi)
    } else {
        0
    }
}

fn render_utterance_for_bounds(
    u: &Utterance,
    lo: i64,
    hi: i64,
    speech_index: &SpeechIndex,
    all_words: &[HotWordRow],
) -> String {
    if !is_long_utterance(u) {
        return excerpt(&u.text, SPOKEN_LIMIT);
    }
    speech_index.slice_words_text(u, lo, hi, all_words, None)
}

/// Partition uncovered speech into separate chronological segments across the gaps left by
/// existing candidates (before, between, and after clicks) in a single linear sweep so long
/// uncovered narration on both sides of an action is preserved without quadratic scans.
pub(super) fn collect_uncovered_narration_segments(
    scene: &HotSceneRow,
    mut covered_spans: Vec<(i64, i64)>,
    has_other_candidates: bool,
    scene_utterances: &[&Utterance],
    speech_index: &SpeechIndex,
    all_words: &[HotWordRow],
) -> Vec<UncoveredNarration> {
    if scene_utterances.is_empty() {
        return Vec::new();
    }
    covered_spans.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::with_capacity(covered_spans.len());
    for (s, e) in covered_spans {
        if let Some(last) = merged.last_mut()
            && s <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }

    let mut gaps: Vec<(i64, i64)> = Vec::with_capacity(merged.len() + 1);
    if merged.is_empty() {
        gaps.push((i64::MIN, i64::MAX));
    } else {
        if merged[0].0 > i64::MIN {
            gaps.push((i64::MIN, merged[0].0.saturating_sub(1)));
        }
        for pair in merged.windows(2) {
            let lo = pair[0].1.saturating_add(1);
            let hi = pair[1].0.saturating_sub(1);
            if lo <= hi {
                gaps.push((lo, hi));
            }
        }
        if let Some(&(_, last_hi)) = merged.last()
            && last_hi < i64::MAX
        {
            gaps.push((last_hi.saturating_add(1), i64::MAX));
        }
    }
    if gaps.is_empty() {
        return Vec::new();
    }

    struct ActiveGap {
        gap_idx: usize,
        word_count: usize,
        anchor_ts: i64,
        span_lo: i64,
        span_hi: i64,
        preview: String,
        preview_chars: usize,
    }

    let mut out: Vec<UncoveredNarration> = Vec::new();
    let mut active: Option<ActiveGap> = None;
    let stop_preview_chars = SPOKEN_LIMIT + 32;

    let flush = |active: &mut Option<ActiveGap>, out: &mut Vec<UncoveredNarration>| {
        let Some(acc) = active.take() else {
            return;
        };
        if has_other_candidates && acc.word_count < 3 {
            return;
        }
        let spoken_preview = excerpt(&acc.preview, SPOKEN_LIMIT);
        if !spoken_preview.is_empty() {
            out.push(UncoveredNarration {
                ts_ms: acc.anchor_ts,
                speech_lo: acc.span_lo,
                speech_hi: acc.span_hi,
                spoken_preview,
            });
        }
    };

    let push_into = |active: &mut Option<ActiveGap>,
                     out: &mut Vec<UncoveredNarration>,
                     gap_idx: usize,
                     word_count: usize,
                     anchor_ts: i64,
                     seg_lo: i64,
                     seg_hi: i64,
                     text: &str| {
        if active.as_ref().is_some_and(|a| a.gap_idx != gap_idx) {
            flush(active, out);
        }
        let acc = active.get_or_insert_with(|| ActiveGap {
            gap_idx,
            word_count: 0,
            anchor_ts,
            span_lo: seg_lo,
            span_hi: seg_hi,
            preview: String::new(),
            preview_chars: 0,
        });
        acc.word_count += word_count;
        acc.span_lo = acc.span_lo.min(seg_lo);
        acc.span_hi = acc.span_hi.max(seg_hi);
        if acc.preview_chars <= stop_preview_chars && !text.is_empty() {
            if !acc.preview.is_empty() {
                acc.preview.push(' ');
                acc.preview_chars += 1;
            }
            acc.preview.push_str(text);
            acc.preview_chars += text.chars().count();
        }
    };

    let scene_end = scene.end_ms.max(scene.start_ms);
    let mut g = 0usize;

    for &u in scene_utterances {
        if !is_long_utterance(u) {
            let anchor = short_utterance_anchor(u);
            while g < gaps.len() && gaps[g].1 < anchor {
                g += 1;
            }
            if g >= gaps.len() {
                break;
            }
            if gaps[g].0 <= anchor {
                let seg_lo = anchor.min(u.start_ms.max(gaps[g].0));
                let seg_hi = anchor.max(u.end_ms.max(u.start_ms).min(gaps[g].1));
                let ts = u.start_ms.clamp(gaps[g].0, gaps[g].1);
                push_into(
                    &mut active,
                    &mut out,
                    g,
                    u.word_indices.len(),
                    ts,
                    seg_lo,
                    seg_hi,
                    &u.text,
                );
            }
        } else {
            let u_lo = u.start_ms.max(scene.start_ms);
            let u_hi = u.end_ms.max(u.start_ms).min(scene_end);
            if u_hi < u_lo {
                continue;
            }
            while g < gaps.len() && gaps[g].1 < u_lo {
                g += 1;
            }
            while g < gaps.len() && gaps[g].0 <= u_hi {
                let eff_lo = gaps[g].0.max(u_lo);
                let eff_hi = gaps[g].1.min(u_hi);
                let count = speech_index.count_words_in_range(u, eff_lo, eff_hi, all_words);
                if count > 0 {
                    let ts = speech_index
                        .first_word_start_in_range(u, eff_lo, eff_hi, all_words)
                        .unwrap_or(eff_lo)
                        .clamp(gaps[g].0, gaps[g].1);
                    let need_preview = active
                        .as_ref()
                        .filter(|a| a.gap_idx == g)
                        .is_none_or(|a| a.preview_chars <= stop_preview_chars);
                    let snippet = if need_preview {
                        speech_index.slice_words_text(u, eff_lo, eff_hi, all_words, None)
                    } else {
                        String::new()
                    };
                    push_into(
                        &mut active,
                        &mut out,
                        g,
                        count,
                        ts,
                        eff_lo,
                        eff_hi,
                        &snippet,
                    );
                }
                if gaps[g].1 >= u_hi {
                    break;
                }
                g += 1;
            }
        }
    }

    flush(&mut active, &mut out);
    out
}

pub(super) fn assign_speech_non_overlapping(
    chosen: &[Candidate],
    scene: &HotSceneRow,
    ev_index: &GlobalEventIndex,
    scene_utterances: &[&Utterance],
    speech_index: &SpeechIndex,
    all_words: &[HotWordRow],
) -> Vec<(String, &'static str)> {
    let n = chosen.len();
    if scene_utterances.is_empty() {
        return vec![(String::new(), "none"); n];
    }

    // Refine step speech intervals ONLY when adjacent chosen steps actually overlap,
    // preserving already-disjoint before/after uncovered narration spans intact.
    let mut bounds: Vec<(i64, i64)> = chosen.iter().map(|c| (c.speech_lo, c.speech_hi)).collect();
    for i in 1..n {
        if bounds[i - 1].1 >= bounds[i].0 {
            let prev_ts = chosen[i - 1].end_ts_ms;
            let cur_ts = chosen[i].ts_ms;
            if cur_ts > prev_ts {
                let mid = prev_ts.saturating_add(cur_ts.saturating_sub(prev_ts) / 2);
                bounds[i - 1].1 = bounds[i - 1].1.min(mid);
                bounds[i].0 = bounds[i].0.max(mid.saturating_add(1));
            } else {
                let mid = bounds[i]
                    .0
                    .saturating_add(bounds[i - 1].1.saturating_sub(bounds[i].0) / 2);
                bounds[i - 1].1 = mid;
                bounds[i].0 = mid.saturating_add(1);
            }
        }
    }

    let scene_end = scene.end_ms.max(scene.start_ms);
    let mut assigned: Vec<Vec<String>> = vec![Vec::new(); n];
    let mut claimed_word_seqs: HashSet<i64> = HashSet::new();

    for &utt in scene_utterances {
        if !is_long_utterance(utt) {
            let target_t = utt.start_ms.saturating_sub(250);

            // First try assigning atomically to at most ONE non-narration step, guarding against
            // a distant selected step stealing speech owned by a closer unselected click.
            let mut best_step: Option<(u64, usize)> = None;
            for (idx, cand) in chosen.iter().enumerate() {
                if cand.kind == "narration" {
                    continue;
                }
                let (lo, hi) = bounds[idx];
                if hi < lo || !utterance_overlaps_bounds(utt, lo, hi, speech_index, all_words) {
                    continue;
                }
                let dist = utterance_distance_to_span(utt, cand.ts_ms, cand.end_ts_ms);
                let nearest_other = ev_index.nearest_other_interaction_dist_in_scene(
                    target_t,
                    cand.ts_ms,
                    cand.end_ts_ms,
                    scene.start_ms,
                    scene_end,
                    |s, e| utterance_distance_to_span(utt, s, e),
                );
                if nearest_other.saturating_add(600) < dist {
                    continue;
                }
                if best_step.is_none_or(|(bd, _)| dist < bd) {
                    best_step = Some((dist, idx));
                }
            }

            // If no action/frame step claimed this short utterance, assign to a matching uncovered
            // narration step whose gap owns it.
            if best_step.is_none() {
                let anchor = short_utterance_anchor(utt);
                for (idx, cand) in chosen.iter().enumerate() {
                    if cand.kind != "narration" {
                        continue;
                    }
                    let (lo, hi) = bounds[idx];
                    if hi < lo || anchor < lo || anchor > hi {
                        continue;
                    }
                    let dist = utterance_distance_to_span(utt, lo, hi);
                    if best_step.is_none_or(|(bd, _)| dist < bd) {
                        best_step = Some((dist, idx));
                    }
                }
            }

            if let Some((_, winner)) = best_step {
                let text = excerpt(&utt.text, SPOKEN_LIMIT);
                if !text.is_empty() {
                    assigned[winner].push(text);
                }
            } else if n == 1 && chosen[0].kind == "narration" {
                let text = excerpt(&utt.text, SPOKEN_LIMIT);
                if !text.is_empty() {
                    assigned[0].push(text);
                }
            }
        } else {
            // Long continuous monologue: slice unclaimed words cleanly per step's [lo, hi]
            // in O(log W + K) via `SpeechIndex`.
            for (idx, &(lo, hi)) in bounds.iter().enumerate() {
                let eff_lo = lo.max(scene.start_ms);
                let eff_hi = hi.min(scene_end);
                if eff_hi < eff_lo || utt.end_ms < eff_lo || utt.start_ms > eff_hi {
                    continue;
                }
                let text = speech_index.slice_words_text(
                    utt,
                    eff_lo,
                    eff_hi,
                    all_words,
                    Some(&mut claimed_word_seqs),
                );
                if !text.is_empty() {
                    assigned[idx].push(text);
                }
            }
        }
    }

    assigned
        .into_iter()
        .map(|parts| {
            let joined = excerpt(&parts.join(" "), SPOKEN_LIMIT);
            if joined.is_empty() {
                (String::new(), "unattributed_in_scene")
            } else {
                (joined, "attributed")
            }
        })
        .collect()
}
