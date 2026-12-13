//! Deterministic ASR pass reconciliation for provisional (`pass < 2`) and settled (`pass >= 2`)
//! transcript words.
//!
//! Resolves overlapping provisional guesses against settled ASR words, deduplicates overlapping
//! repeated emissions of the same word, and preserves genuine spoken repeats and non-overlapping
//! provisional tails in `O(N log N)` worst-case time.
//!
//! Secret screening intentionally remains in `review` / `record`, not here.

use super::super::hot::HotWordRow;

/// First ASR pass level treated as settled (authoritative over provisional `pass < 2`).
const SETTLED_PASS: i64 = 2;

/// Maximum silence gap between consecutive settled words within a single settled phrase that
/// bridges deleted/hallucinated interior provisional words without merging across real pauses.
const SETTLED_BRIDGE_GAP_MS: i64 = 450;

/// Bounded lookback in the reconciled output for overlapping duplicate emissions so interleaved
/// timestamps stay `O(1)` per word and can never go quadratic.
const DEDUP_LOOKBACK: usize = 4;

/// Reconciles raw ASR transcript words deterministically into a clean, temporally sorted sequence.
///
/// - Drops empty/whitespace-only words, trims leading/trailing whitespace, and clamps inverted
///   intervals (`end_ms < start_ms`) to `end_ms = start_ms`.
/// - Replaces provisional (`pass < 2`) words covered by settled (`pass >= 2`) speech spans while
///   preserving non-overlapping provisional tails (and leading provisional words).
/// - Deduplicates overlapping repeated emissions of the same word (case- and edge-punctuation-
///   insensitive, Unicode-aware) while preserving genuine spoken repeats.
/// - Runs in `O(N log N)` worst-case time and is deterministic and idempotent.
pub fn reconcile_words(raw_words: &[HotWordRow]) -> Vec<HotWordRow> {
    reconcile_word_indices(raw_words)
        .into_iter()
        .map(|idx| {
            let mut w = raw_words[idx].clone();
            let trimmed = w.word.trim();
            if trimmed.len() != w.word.len() {
                w.word = trimmed.to_owned();
            }
            if w.end_ms < w.start_ms {
                w.end_ms = w.start_ms;
            }
            w
        })
        .collect()
}

/// Index-preserving core of [`reconcile_words`].
///
/// Returns indices into `raw_words` in non-decreasing `start_ms` order so callers such as
/// [`super::group_utterances`] can keep `Utterance::word_indices` valid against the caller's slice.
pub(super) fn reconcile_word_indices(raw_words: &[HotWordRow]) -> Vec<usize> {
    if raw_words.is_empty() {
        return Vec::new();
    }

    let mut order: Vec<usize> = raw_words
        .iter()
        .enumerate()
        .filter_map(|(i, w)| (!w.word.trim().is_empty()).then_some(i))
        .collect();
    if order.is_empty() {
        return Vec::new();
    }

    order.sort_by_key(|&i| {
        let w = &raw_words[i];
        (w.start_ms, effective_end(w), w.pass, w.seq, i)
    });

    // Build disjoint merged coverage spans for settled (`pass >= 2`) words using their actual
    // boundaries (no outer padding, so immediately adjacent unsettled tails are preserved).
    let mut settled_spans: Vec<(i64, i64)> = Vec::new();
    for &idx in &order {
        let w = &raw_words[idx];
        if w.pass < SETTLED_PASS {
            continue;
        }
        let s = w.start_ms;
        let e = effective_end(w);
        if let Some(last) = settled_spans.last_mut()
            && s <= last.1.saturating_add(SETTLED_BRIDGE_GAP_MS)
        {
            last.1 = last.1.max(e);
        } else {
            settled_spans.push((s, e));
        }
    }

    let mut kept: Vec<usize> = Vec::with_capacity(order.len());
    for idx in order {
        let cand = &raw_words[idx];
        let c_start = cand.start_ms;
        let c_end = effective_end(cand);

        if cand.pass < SETTLED_PASS && covered_by_settled(&settled_spans, c_start, c_end) {
            continue;
        }

        // Check a small bounded trailing window for overlapping duplicate emissions of the same
        // word. Checking overlap before string comparison avoids allocations on the common path.
        let lookback_start = kept.len().saturating_sub(DEDUP_LOOKBACK);
        let dup_pos = (lookback_start..kept.len())
            .rev()
            .find(|&pos| is_overlapping_duplicate(&raw_words[kept[pos]], cand));

        if let Some(mut pos) = dup_pos {
            if prefer_candidate(&raw_words[kept[pos]], cand) {
                kept[pos] = idx;
                // Maintain non-decreasing `start_ms` order across the bounded lookback window.
                while pos + 1 < kept.len()
                    && raw_words[kept[pos]].start_ms > raw_words[kept[pos + 1]].start_ms
                {
                    kept.swap(pos, pos + 1);
                    pos += 1;
                }
            }
            continue;
        }

        kept.push(idx);
    }

    kept
}

#[inline]
fn effective_end(w: &HotWordRow) -> i64 {
    w.end_ms.max(w.start_ms)
}

/// Checks whether a provisional word `[w_start, w_end]` is covered by any disjoint settled span.
///
/// Because settled spans are strictly disjoint and sorted, at most two spans starting at the first
/// `span_end >= w_start` need to be checked: if a third span also started `<= w_end`, the middle
/// span would be strictly contained in `w` and already return `true`.
fn covered_by_settled(settled_spans: &[(i64, i64)], w_start: i64, w_end: i64) -> bool {
    if settled_spans.is_empty() {
        return false;
    }
    let idx = settled_spans.partition_point(|&(_, span_end)| span_end < w_start);
    for &(s_start, s_end) in settled_spans.get(idx..).into_iter().flatten().take(2) {
        if s_start > w_end {
            break;
        }
        if is_covered_by_settled_span(w_start, w_end, s_start, s_end) {
            return true;
        }
    }
    false
}

fn is_covered_by_settled_span(w_start: i64, w_end: i64, s_start: i64, s_end: i64) -> bool {
    if w_end < s_start || w_start > s_end {
        return false;
    }
    let w_dur = i128::from(w_end) - i128::from(w_start);
    let s_dur = i128::from(s_end) - i128::from(s_start);
    match (w_dur == 0, s_dur == 0) {
        (true, true) => w_start == s_start,
        (true, false) => s_start <= w_start && w_start < s_end,
        (false, true) => w_start <= s_start && s_start < w_end,
        (false, false) => {
            let overlap = i128::from(w_end.min(s_end)) - i128::from(w_start.max(s_start));
            overlap > 0 && overlap * 3 >= w_dur.min(s_dur)
        }
    }
}

fn is_overlapping_duplicate(prev: &HotWordRow, cand: &HotWordRow) -> bool {
    let p_start = prev.start_ms;
    let p_end = effective_end(prev);
    let c_start = cand.start_ms;
    let c_end = effective_end(cand);

    if c_start > p_end || p_start > c_end {
        return false;
    }

    let p_dur = i128::from(p_end) - i128::from(p_start);
    let c_dur = i128::from(c_end) - i128::from(c_start);
    let overlaps = match (p_dur == 0, c_dur == 0) {
        (true, true) => p_start == c_start,
        (true, false) => c_start <= p_start && p_start < c_end,
        (false, true) => p_start <= c_start && c_start < p_end,
        (false, false) => {
            let overlap = i128::from(p_end.min(c_end)) - i128::from(p_start.max(c_start));
            if overlap <= 0 {
                false
            } else if prev.pass < SETTLED_PASS && cand.pass >= SETTLED_PASS {
                // Provisional leading-edge word overlapping its settled replacement.
                true
            } else {
                overlap * 2 >= p_dur.min(c_dur)
            }
        }
    };
    overlaps && same_word(&prev.word, &cand.word)
}

fn prefer_candidate(cur: &HotWordRow, cand: &HotWordRow) -> bool {
    if cand.pass != cur.pass {
        return cand.pass > cur.pass;
    }
    match (cur.confidence.is_finite(), cand.confidence.is_finite()) {
        (false, true) => return true,
        (true, false) => return false,
        (true, true) => {
            if cand.confidence > cur.confidence + 1e-6 {
                return true;
            }
            if cur.confidence > cand.confidence + 1e-6 {
                return false;
            }
        }
        (false, false) => {}
    }
    let cur_dur = i128::from(effective_end(cur)) - i128::from(cur.start_ms);
    let cand_dur = i128::from(effective_end(cand)) - i128::from(cand.start_ms);
    cur_dur == 0 && cand_dur > 0
}

fn strip_edge_punctuation(word: &str) -> &str {
    const EDGE_PUNCT: &[char] = &[
        '.', ',', '!', '?', ';', ':', '"', '\'', '“', '”', '‘', '’', '(', ')', '[', ']',
    ];
    let trimmed = word.trim();
    let stripped = trimmed.trim_matches(EDGE_PUNCT);
    if stripped.is_empty() {
        trimmed
    } else {
        stripped
    }
}

fn same_word(a: &str, b: &str) -> bool {
    let a = strip_edge_punctuation(a);
    let b = strip_edge_punctuation(b);
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(
        seq: i64,
        start_ms: i64,
        end_ms: i64,
        text: &str,
        confidence: f64,
        pass: i64,
    ) -> HotWordRow {
        HotWordRow {
            seq,
            start_ms,
            end_ms,
            word: text.to_owned(),
            confidence,
            pass,
        }
    }

    fn texts(words: &[HotWordRow]) -> Vec<&str> {
        words.iter().map(|w| w.word.as_str()).collect()
    }

    #[test]
    fn settled_replaces_overlapping_provisional_with_drift_and_keeps_tail() {
        let raw = vec![
            word(1, 1_800, 2_050, "apple", 0.70, 1),
            word(2, 2_080, 2_320, "pie", 0.68, 1),
            word(3, 2_350, 2_600, "on", 0.80, 1),
            word(4, 1_815, 2_070, "Apple", 0.98, 2),
            word(5, 2_090, 2_340, "Pay", 0.98, 2),
            word(6, 2_360, 2_620, "on", 0.97, 2),
            word(7, 2_640, 2_900, "top", 0.97, 2),
            // Unsettled tail after a pause.
            word(8, 4_400, 4_700, "please", 0.85, 1),
        ];
        let out = reconcile_words(&raw);
        assert_eq!(texts(&out), vec!["Apple", "Pay", "on", "top", "please"]);
        // Idempotent and permutation-invariant.
        assert_eq!(texts(&reconcile_words(&out)), texts(&out));
        let mut rev = raw.clone();
        rev.reverse();
        assert_eq!(texts(&reconcile_words(&rev)), texts(&out));
    }

    #[test]
    fn preserves_immediate_nonoverlapping_provisional_head_and_tail() {
        // Unsettled pass-1 words only 40-50 ms before/after a settled phrase must NOT be eaten.
        let raw = vec![
            word(1, 700, 950, "first", 0.85, 1),
            word(2, 1_000, 1_200, "open", 0.96, 2),
            word(3, 1_240, 1_500, "settings", 0.96, 2),
            word(4, 1_540, 1_780, "now", 0.84, 1),
            word(5, 1_820, 2_060, "please", 0.83, 1),
        ];
        let out = reconcile_words(&raw);
        assert_eq!(
            texts(&out),
            vec!["first", "open", "settings", "now", "please"]
        );
    }

    #[test]
    fn preserves_tail_with_minor_boundary_bleed_and_touching_edges() {
        // Touching edge (end == next.start) and minor 20 ms boundary bleed (< 33%) keep tail.
        let touching = vec![
            word(1, 1_000, 1_200, "click", 0.97, 2),
            word(2, 1_200, 1_450, "next", 0.85, 1),
        ];
        assert_eq!(texts(&reconcile_words(&touching)), vec!["click", "next"]);

        let bled = vec![
            word(1, 1_000, 1_200, "open", 0.96, 2),
            word(2, 1_240, 1_520, "settings", 0.96, 2),
            word(3, 1_500, 1_750, "now", 0.85, 1), // 20 ms / 250 ms = 8% bleed
        ];
        assert_eq!(
            texts(&reconcile_words(&bled)),
            vec!["open", "settings", "now"]
        );
    }

    #[test]
    fn handles_merges_splits_and_deleted_interior_provisional_fillers() {
        // Pass 2 merges "web site" -> "website", splits "checkout" -> "check out",
        // and drops hallucinated interior "uh".
        let raw = vec![
            word(1, 1_000, 1_180, "web", 0.70, 1),
            word(2, 1_200, 1_400, "site", 0.70, 1),
            word(3, 1_010, 1_410, "website", 0.97, 2),
            word(4, 1_450, 1_620, "uh", 0.55, 1),
            word(5, 1_700, 2_150, "checkout", 0.75, 1),
            word(6, 1_710, 1_910, "check", 0.96, 2),
            word(7, 1_930, 2_160, "out", 0.96, 2),
        ];
        let out = reconcile_words(&raw);
        assert_eq!(texts(&out), vec!["website", "check", "out"]);
    }

    #[test]
    fn preserves_genuine_spoken_repeats_across_fast_touching_and_mixed_passes() {
        // Fast spoken repeats (150 ms start-to-start, 20 ms gap) in pass 2 and pass 1.
        let fast_p2 = vec![
            word(1, 1_000, 1_130, "no", 0.96, 2),
            word(2, 1_150, 1_280, "no", 0.96, 2),
        ];
        assert_eq!(texts(&reconcile_words(&fast_p2)), vec!["no", "no"]);

        let fast_p1 = vec![
            word(1, 1_000, 1_130, "go", 0.90, 1),
            word(2, 1_140, 1_270, "go", 0.90, 1),
            word(3, 1_280, 1_410, "go", 0.90, 1),
        ];
        assert_eq!(texts(&reconcile_words(&fast_p1)), vec!["go", "go", "go"]);

        // Touching and slight 10 ms boundary bleed genuine repeats.
        let touching = vec![
            word(1, 1_000, 1_150, "very", 0.95, 2),
            word(2, 1_150, 1_300, "very", 0.95, 2),
            word(3, 2_000, 2_160, "wait", 0.95, 2),
            word(4, 2_150, 2_310, "wait", 0.95, 2),
        ];
        assert_eq!(
            texts(&reconcile_words(&touching)),
            vec!["very", "very", "wait", "wait"]
        );

        // Genuine repeat where first word settled (pass 2) and second is unsettled tail (pass 1).
        let mixed_repeat = vec![
            word(1, 1_000, 1_150, "no", 0.70, 1),
            word(2, 1_010, 1_160, "no", 0.97, 2),
            word(3, 1_200, 1_350, "no", 0.88, 1),
        ];
        assert_eq!(texts(&reconcile_words(&mixed_repeat)), vec!["no", "no"]);
        assert_eq!(reconcile_words(&mixed_repeat)[0].pass, 2);
        assert_eq!(reconcile_words(&mixed_repeat)[1].pass, 1);

        // Genuine repeat where both words have both pass 1 and pass 2 emissions.
        let dual_repeat = vec![
            word(1, 1_000, 1_180, "that", 0.72, 1),
            word(2, 1_010, 1_190, "that", 0.96, 2),
            word(3, 1_210, 1_390, "that", 0.74, 1),
            word(4, 1_220, 1_400, "that", 0.97, 2),
        ];
        let out = reconcile_words(&dual_repeat);
        assert_eq!(texts(&out), vec!["that", "that"]);
        assert!(out.iter().all(|w| w.pass == 2));
    }

    #[test]
    fn deduplicates_overlapping_same_word_emissions_and_picks_better_candidate() {
        let raw = vec![
            // Same pass overlapping duplicate (higher confidence wins).
            word(1, 1_000, 1_250, "submit", 0.80, 2),
            word(2, 1_030, 1_270, "Submit,", 0.97, 2),
            // Danish Unicode case folding duplicate.
            word(3, 2_000, 2_250, "æble", 0.75, 1),
            word(4, 2_020, 2_260, "Æble.", 0.93, 1),
            // Leading-edge provisional word shifted with only 20% overlap against same pass-2 word.
            word(5, 3_000, 3_150, "apple", 0.70, 1),
            word(6, 3_120, 3_320, "Apple", 0.96, 2),
            // Interleaved duplicate with same start_ms stays sorted and preserves order.
            word(7, 4_000, 4_200, "alpha", 0.70, 1),
            word(8, 4_000, 4_200, "beta", 0.90, 1),
            word(9, 4_000, 4_200, "alpha", 0.95, 1),
        ];
        let out = reconcile_words(&raw);
        assert_eq!(
            texts(&out),
            vec!["Submit,", "Æble.", "Apple", "alpha", "beta"]
        );
        assert_eq!(out[0].seq, 2);
        assert_eq!(out[1].seq, 4);
        assert_eq!(out[2].seq, 6);
        assert_eq!(out[3].seq, 9);
        assert_eq!(out[4].seq, 8);
    }

    #[test]
    fn handles_legacy_pass1_only_empty_whitespace_inverted_zero_duration_and_nan() {
        let raw = vec![
            word(1, 1_000, 1_200, "   ", 0.95, 1),
            word(2, 1_000, 1_000, "ok", f64::NAN, 1),
            word(3, 1_000, 1_180, " ok ", 0.92, 1),
            // Inverted end_ms < start_ms near i64::MAX must clamp without overflow.
            word(4, i64::MAX - 100, i64::MAX - 200, "edge", 0.95, 2),
            // Pass <= 0 (legacy/unusual) treated as provisional and kept when uncovered.
            word(5, 2_000, 2_200, "legacy", 0.90, 0),
        ];
        let out = reconcile_words(&raw);
        assert_eq!(texts(&out), vec!["ok", "legacy", "edge"]);
        assert_eq!(out[0].seq, 3);
        assert_eq!(out[0].end_ms, 1_180);
        assert_eq!(out[2].start_ms, i64::MAX - 100);
        assert_eq!(out[2].end_ms, i64::MAX - 100);
    }

    #[test]
    fn preserves_distinct_words_at_identical_timestamps_in_same_pass() {
        // Legacy callers/tests may emit distinct tokens with coarse equal timestamps.
        let raw = vec![
            word(1, 1_000, 1_200, "look", 0.95, 1),
            word(2, 1_000, 1_200, "here", 0.95, 1),
        ];
        assert_eq!(texts(&reconcile_words(&raw)), vec!["look", "here"]);
    }

    #[test]
    fn scales_linearithmically_on_large_and_adversarial_inputs() {
        let mut raw = Vec::with_capacity(40_000);
        let mut seq = 1i64;
        // 10,000 normal overlapping pass-1 + pass-2 pairs (20,000 rows).
        for i in 0..10_000i64 {
            let s = i * 300;
            raw.push(word(seq, s, s + 200, "draft", 0.70, 1));
            seq += 1;
            raw.push(word(seq, s + 10, s + 210, "settled", 0.96, 2));
            seq += 1;
        }
        // 5,000 adversarial giant pass-1 words spanning all settled spans.
        for _ in 0..5_000 {
            raw.push(word(seq, 0, 4_000_000, "giant", 0.60, 1));
            seq += 1;
        }
        // 5,000 adversarial identical-timestamp same-pass distinct words.
        for i in 0..5_000i64 {
            raw.push(word(seq, 5_000_000, 5_000_200, &format!("tok{i}"), 0.90, 1));
            seq += 1;
        }

        let t0 = std::time::Instant::now();
        let out = reconcile_words(&raw);
        let elapsed = t0.elapsed();

        assert_eq!(out.len(), 15_000);
        assert!(out.iter().all(|w| w.word != "draft" && w.word != "giant"));
        assert!(
            out.windows(2).all(|w| w[0].start_ms <= w[1].start_ms),
            "reconciled words must remain sorted by start_ms"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "30k adversarial reconciliation took too long: {elapsed:?}"
        );
    }
}
