//! Compare retained OCR and Accessibility text, suppressing chrome and small recognition errors.
use super::screening::excerpt;
use super::{
    AX_DETAIL_LIMIT, MAX_FUZZY_COMPARISONS, MAX_OCR_COMPARE_LINES, MAX_REMOVED_LINES,
    MAX_VISIBLE_LINES, REMOVED_VISIBLE_LIMIT, VISIBLE_LIMIT,
};
use crate::onboard::compact::split_ax_and_ocr;
use crate::onboard::hot::HotFrameRow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Debug)]
struct OcrLineItem {
    raw: String,
    norm: String,
    norm_char_len: usize,
    tokens: Vec<String>,
    idx: usize,
    is_chrome_noise: bool,
    repeats_place: bool,
}

#[derive(Debug)]
pub(super) struct ParsedFrame {
    pub(super) has_ocr: bool,
    ocr_lines: Vec<OcrLineItem>,
    pub(super) ax_lines: Vec<String>,
    pub(super) dirty_ratio: f64,
}

/// Bounded frame parse cache using `Rc<ParsedFrame>` so long sessions never retain
/// every parsed frame in memory or deep-clone `ParsedFrame` during pairing and diffing.
pub(super) struct FrameCache {
    entries: HashMap<i64, (i64, u64, Rc<ParsedFrame>)>,
    tick: u64,
    max_entries: usize,
}

impl FrameCache {
    pub(super) fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(max_entries.min(256)),
            tick: 0,
            max_entries: max_entries.max(8),
        }
    }

    pub(super) fn evict_before(&mut self, cutoff_ts: i64) {
        self.entries.retain(|_, (ts_ms, _, _)| *ts_ms >= cutoff_ts);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn get_or_parse(&mut self, frame: &HotFrameRow) -> Rc<ParsedFrame> {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if let Some((_, last_used, parsed)) = self.entries.get_mut(&frame.seq) {
            *last_used = now;
            return Rc::clone(parsed);
        }
        if self.entries.len() >= self.max_entries {
            self.evict_oldest_quarter();
        }
        let parsed = Rc::new(build_parsed_frame(frame));
        self.entries
            .insert(frame.seq, (frame.ts_ms, now, Rc::clone(&parsed)));
        parsed
    }

    fn evict_oldest_quarter(&mut self) {
        let remove_count = (self.entries.len() / 4).max(1);
        let mut ages: Vec<(u64, i64)> = self
            .entries
            .iter()
            .map(|(&seq, &(_, used, _))| (used, seq))
            .collect();
        ages.select_nth_unstable(remove_count.saturating_sub(1));
        for &(_, seq) in &ages[..remove_count] {
            self.entries.remove(&seq);
        }
    }
}

fn build_parsed_frame(frame: &HotFrameRow) -> ParsedFrame {
    let (ax_only, ocr_opt) = split_ax_and_ocr(&frame.ax_diff);
    let app_norm = normalize_line_key(&frame.app);
    let title_norm = normalize_line_key(&frame.window_title);

    let mut ocr_lines = Vec::new();
    if let Some(ocr) = ocr_opt {
        for (idx, line) in ocr.lines().enumerate() {
            if ocr_lines.len() >= MAX_OCR_COMPARE_LINES {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = normalize_line_key(trimmed);
            if norm.is_empty() {
                continue;
            }
            let norm_char_len = norm.chars().count();
            let tokens = tokenize_alnum(&norm);
            let is_chrome_noise = classify_chrome_noise(trimmed, &tokens);
            let repeats_place = (!app_norm.is_empty() && norm == app_norm)
                || (!title_norm.is_empty() && norm == title_norm);
            ocr_lines.push(OcrLineItem {
                raw: trimmed.to_owned(),
                norm,
                norm_char_len,
                tokens,
                idx,
                is_chrome_noise,
                repeats_place,
            });
        }
    }

    let ax_lines: Vec<String> = ax_only
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(32)
        .map(str::to_owned)
        .collect();

    ParsedFrame {
        has_ocr: !ocr_lines.is_empty(),
        ocr_lines,
        ax_lines,
        dirty_ratio: dirty_area_ratio(frame),
    }
}

fn dirty_area_ratio(frame: &HotFrameRow) -> f64 {
    let raw = frame.dirty_rect_json.trim();
    if raw.is_empty() || raw == "{}" || frame.width == 0 || frame.height == 0 {
        return 0.0;
    }
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return 0.0;
    };
    let rw = map
        .get("width")
        .or_else(|| map.get("w"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let rh = map
        .get("height")
        .or_else(|| map.get("h"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let total = u64::from(frame.width).saturating_mul(u64::from(frame.height));
    if total == 0 {
        return 0.0;
    }
    (rw.saturating_mul(rh) as f64 / total as f64).clamp(0.0, 1.0)
}

pub(super) fn normalize_line_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (idx, word) in raw.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for ch in word.chars() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '…'))
        .trim()
        .to_owned()
}

pub(super) fn same_normalized_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

pub(super) fn normalize_page_url(url: &str) -> &str {
    let trimmed = url.trim();
    trimmed
        .split('#')
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches('/')
}

fn tokenize_alnum(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn classify_chrome_noise(raw: &str, tokens: &[String]) -> bool {
    let trimmed = raw.trim();
    let alnum_count = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum_count < 2 {
        return true;
    }
    if looks_like_clock(trimmed) || looks_like_date_clock(trimmed) {
        return true;
    }
    // Pure battery percentage or lone counter badge ("87%", "42").
    if let Some(num) = trimmed.strip_suffix('%')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Relative timestamps ("2m ago", "5 min ago", "just now").
    if lower == "just now"
        || (lower.ends_with(" ago")
            && tokens.len() <= 3
            && tokens
                .first()
                .is_some_and(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit())))
    {
        return true;
    }
    // Editor status bar chrome ("Ln 42, Col 18", "UTF-8", "Spaces: 4").
    if matches!(
        lower.as_str(),
        "utf-8" | "utf-16" | "lf" | "crlf" | "spaces: 2" | "spaces: 4" | "tab size: 4"
    ) {
        return true;
    }
    if (lower.starts_with("ln ") || lower.starts_with("line "))
        && lower.contains("col ")
        && tokens.len() <= 4
    {
        return true;
    }
    // Standard macOS / IDE menu bar strip ("File Edit View Window Help").
    if tokens.len() >= 3
        && tokens.iter().all(|tok| {
            matches!(
                tok.as_str(),
                "file"
                    | "edit"
                    | "view"
                    | "selection"
                    | "go"
                    | "run"
                    | "terminal"
                    | "window"
                    | "help"
                    | "format"
                    | "insert"
                    | "history"
                    | "bookmarks"
                    | "profiles"
                    | "tab"
                    | "tools"
                    | "navigate"
                    | "code"
                    | "refactor"
                    | "build"
                    | "debug"
                    | "shell"
                    | "find"
                    | "develop"
            )
        })
    {
        return true;
    }
    false
}

fn looks_like_clock(s: &str) -> bool {
    let stripped = s
        .trim()
        .strip_suffix(" AM")
        .or_else(|| s.trim().strip_suffix(" PM"))
        .or_else(|| s.trim().strip_suffix(" am"))
        .or_else(|| s.trim().strip_suffix(" pm"))
        .unwrap_or(s.trim());
    let parts: Vec<&str> = stripped.split(':').collect();
    if !(parts.len() == 2 || parts.len() == 3) {
        return false;
    }
    let h_ok = (1..=2).contains(&parts[0].len()) && parts[0].bytes().all(|b| b.is_ascii_digit());
    let m_ok = parts[1].len() == 2 && parts[1].bytes().all(|b| b.is_ascii_digit());
    let s_ok = parts
        .get(2)
        .is_none_or(|sec| sec.len() == 2 && sec.bytes().all(|b| b.is_ascii_digit()));
    h_ok && m_ok && s_ok
}

fn looks_like_date_clock(s: &str) -> bool {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 2 || parts.len() > 5 {
        return false;
    }
    let has_clock = parts.iter().any(|p| looks_like_clock(p));
    if !has_clock {
        return false;
    }
    parts.iter().all(|p| {
        looks_like_clock(p)
            || matches!(
                p.to_ascii_lowercase().as_str(),
                "am" | "pm"
                    | "mon"
                    | "tue"
                    | "wed"
                    | "thu"
                    | "fri"
                    | "sat"
                    | "sun"
                    | "jan"
                    | "feb"
                    | "mar"
                    | "apr"
                    | "may"
                    | "jun"
                    | "jul"
                    | "aug"
                    | "sep"
                    | "oct"
                    | "nov"
                    | "dec"
            )
            || ((1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Returns true iff `a` and `b` are within Damerau-Levenshtein distance 1 WITHOUT collapsing
/// digit-to-digit value changes (e.g. `"error 500"` vs `"error 502"` stays distinct, while
/// `"check0ut"` vs `"checkout"` is recognized as single-character OCR jitter).
fn ocr_jitter_dist_leq_1(a: &str, na: usize, b: &str, nb: usize) -> bool {
    if a == b {
        return true;
    }
    if na.abs_diff(nb) > 1 {
        return false;
    }
    if na == nb {
        let mut diffs = [(0usize, '\0', '\0'); 2];
        let mut count = 0usize;
        for (i, (ca, cb)) in a.chars().zip(b.chars()).enumerate() {
            if ca != cb {
                if count >= 2 {
                    return false;
                }
                diffs[count] = (i, ca, cb);
                count += 1;
            }
        }
        if count == 1 {
            let (_, ca, cb) = diffs[0];
            // Never conflate two different numeric values ("500" vs "502").
            return !(ca.is_ascii_digit() && cb.is_ascii_digit());
        }
        return count == 2
            && diffs[0].0 + 1 == diffs[1].0
            && diffs[0].1 == diffs[1].2
            && diffs[1].1 == diffs[0].2
            && !(diffs[0].1.is_ascii_digit() && diffs[1].1.is_ascii_digit());
    }
    let (short_str, short_len, long_str) = if na < nb { (a, na, b) } else { (b, nb, a) };
    let mut si = short_str.chars().peekable();
    let mut li = long_str.chars();
    let mut skipped_char = None;
    while let Some(&sc) = si.peek() {
        let Some(lc) = li.next() else {
            return false;
        };
        if sc == lc {
            si.next();
        } else if skipped_char.is_some() {
            return false;
        } else {
            skipped_char = Some(lc);
        }
    }
    let extra = skipped_char.or_else(|| li.next());
    // Do not treat an extra/dropped digit as OCR jitter unless the line is long prose.
    !extra.is_some_and(|c| c.is_ascii_digit() && short_len < 16)
}

fn line_present_in(
    item: &OcrLineItem,
    other_lines: &[OcrLineItem],
    other_norm_set: &HashSet<&str>,
) -> bool {
    if other_norm_set.contains(item.norm.as_str()) {
        return true;
    }
    let len = item.norm_char_len;
    if len < 6 {
        return false;
    }
    let mut checked = 0usize;
    for candidate in other_lines {
        if checked >= MAX_FUZZY_COMPARISONS {
            break;
        }
        let clen = candidate.norm_char_len;
        if clen < 6 || clen.abs_diff(len) > 4 {
            continue;
        }
        checked += 1;
        if clen.abs_diff(len) <= 1 && ocr_jitter_dist_leq_1(&item.norm, len, &candidate.norm, clen)
        {
            return true;
        }
        if item.tokens.len() >= 4 && candidate.tokens.len() >= 4 {
            let shared = item
                .tokens
                .iter()
                .filter(|tok| candidate.tokens.iter().any(|c| c == *tok))
                .count();
            let union = item.tokens.len() + candidate.tokens.len() - shared;
            if union > 0 && shared.saturating_mul(20) >= union.saturating_mul(17) {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Debug, Default)]
pub(super) struct VisualSummary {
    pub(super) visible: String,
    pub(super) removed_visible: String,
    pub(super) ax_detail: String,
    pub(super) visible_status: &'static str,
    pub(super) new_line_count: usize,
    pub(super) has_high_signal_line: bool,
    pub(super) corroborates_context: bool,
}

pub(super) fn summarize_visual_evidence(
    before: Option<&ParsedFrame>,
    after: Option<&ParsedFrame>,
    has_any_frame: bool,
    context_tokens: &HashSet<String>,
) -> VisualSummary {
    let mut out = VisualSummary {
        visible_status: "no_frames",
        ..VisualSummary::default()
    };

    let Some(after_pf) = after else {
        out.visible_status = if has_any_frame {
            "no_after_frame"
        } else {
            "no_frames"
        };
        return out;
    };

    let ax_diff_lines = diff_ax_lines(before, after_pf);
    let ax_summary = if ax_diff_lines.is_empty() {
        String::new()
    } else {
        excerpt(&ax_diff_lines.join(" · "), AX_DETAIL_LIMIT)
    };

    if after_pf.has_ocr {
        if let Some(before_pf) = before.filter(|b| b.has_ocr) {
            let before_set: HashSet<&str> = before_pf
                .ocr_lines
                .iter()
                .map(|l| l.norm.as_str())
                .collect();
            let after_set: HashSet<&str> =
                after_pf.ocr_lines.iter().map(|l| l.norm.as_str()).collect();

            let mut seen_added = HashSet::new();
            let added: Vec<&OcrLineItem> = after_pf
                .ocr_lines
                .iter()
                .filter(|l| {
                    !line_present_in(l, &before_pf.ocr_lines, &before_set)
                        && seen_added.insert(l.norm.as_str())
                })
                .collect();

            let mut seen_removed = HashSet::new();
            let removed: Vec<&OcrLineItem> = before_pf
                .ocr_lines
                .iter()
                .filter(|l| {
                    !line_present_in(l, &after_pf.ocr_lines, &after_set)
                        && seen_removed.insert(l.norm.as_str())
                })
                .collect();

            let non_chrome_added: Vec<&OcrLineItem> = added
                .iter()
                .copied()
                .filter(|l| !l.is_chrome_noise)
                .collect();
            let non_chrome_removed: Vec<&OcrLineItem> = removed
                .iter()
                .copied()
                .filter(|l| !l.is_chrome_noise)
                .collect();

            if !non_chrome_added.is_empty() {
                let (text, high_sig, corrob) = pick_salient_lines(
                    &non_chrome_added,
                    MAX_VISIBLE_LINES,
                    VISIBLE_LIMIT,
                    context_tokens,
                );
                let (rem_text, _, _) = pick_salient_lines(
                    &non_chrome_removed,
                    MAX_REMOVED_LINES,
                    REMOVED_VISIBLE_LIMIT,
                    context_tokens,
                );
                out.visible = text;
                out.removed_visible = rem_text;
                out.ax_detail = ax_summary;
                out.visible_status = if out.visible.is_empty() {
                    "unchanged"
                } else {
                    "diff"
                };
                out.new_line_count = non_chrome_added.len();
                out.has_high_signal_line = high_sig;
                out.corroborates_context = corrob;
            } else if !non_chrome_removed.is_empty() {
                let (rem_text, high_sig, corrob) = pick_salient_lines(
                    &non_chrome_removed,
                    MAX_REMOVED_LINES,
                    REMOVED_VISIBLE_LIMIT,
                    context_tokens,
                );
                out.removed_visible = rem_text;
                out.ax_detail = ax_summary;
                out.visible_status = if out.removed_visible.is_empty() {
                    "unchanged"
                } else {
                    "cleared"
                };
                out.has_high_signal_line = high_sig;
                out.corroborates_context = corrob;
            } else if !ax_summary.is_empty() {
                out.visible = excerpt(&ax_diff_lines.join(" · "), VISIBLE_LIMIT);
                out.visible_status = if out.visible.is_empty() {
                    "unchanged"
                } else {
                    "ax_only"
                };
                out.new_line_count = ax_diff_lines.len();
            } else {
                out.visible_status = "unchanged";
            }
            return out;
        }

        // Snapshot (after has OCR, no comparable before OCR baseline).
        let mut seen = HashSet::new();
        let unique: Vec<&OcrLineItem> = after_pf
            .ocr_lines
            .iter()
            .filter(|l| seen.insert(l.norm.as_str()))
            .collect();
        let non_chrome: Vec<&OcrLineItem> = unique
            .iter()
            .copied()
            .filter(|l| !l.is_chrome_noise)
            .collect();
        let pool = if non_chrome.is_empty() {
            &unique
        } else {
            &non_chrome
        };
        let (text, high_sig, corrob) =
            pick_salient_lines(pool, MAX_VISIBLE_LINES, VISIBLE_LIMIT, context_tokens);
        out.visible = text;
        out.ax_detail = ax_summary;
        out.visible_status = if out.visible.is_empty() {
            "missing_ocr"
        } else {
            "snapshot"
        };
        out.new_line_count = pool.len();
        out.has_high_signal_line = high_sig;
        out.corroborates_context = corrob;
        return out;
    }

    // No OCR on after frame: fall back to AX_only diff if available, else report missing_ocr honestly.
    if !ax_summary.is_empty() {
        out.visible = excerpt(&ax_diff_lines.join(" · "), VISIBLE_LIMIT);
        out.visible_status = if out.visible.is_empty() {
            "missing_ocr"
        } else {
            "ax_only"
        };
        out.new_line_count = ax_diff_lines.len();
    } else {
        out.visible_status = "missing_ocr";
    }
    out
}

fn diff_ax_lines(before: Option<&ParsedFrame>, after: &ParsedFrame) -> Vec<String> {
    if after.ax_lines.is_empty() {
        return Vec::new();
    }
    let before_set: HashSet<String> = before
        .map(|b| b.ax_lines.iter().map(|l| normalize_line_key(l)).collect())
        .unwrap_or_default();
    let mut seen = HashSet::new();
    after
        .ax_lines
        .iter()
        .filter(|l| {
            let k = normalize_line_key(l);
            !k.is_empty() && !before_set.contains(&k) && seen.insert(k)
        })
        .take(3)
        .cloned()
        .collect()
}

fn pick_salient_lines(
    lines: &[&OcrLineItem],
    max_lines: usize,
    char_limit: usize,
    context_tokens: &HashSet<String>,
) -> (String, bool, bool) {
    if lines.is_empty() {
        return (String::new(), false, false);
    }
    let mut scored: Vec<(i32, usize, bool, bool, &OcrLineItem)> = lines
        .iter()
        .map(|&item| {
            let mut score = 0i32;
            if item.is_chrome_noise {
                score -= 50;
            }
            if item.repeats_place {
                score -= 20;
            }
            let overlap = item
                .tokens
                .iter()
                .filter(|t| t.chars().count() >= 3 && context_tokens.contains(t.as_str()))
                .count();
            let corroborates = overlap > 0;
            score += (overlap.min(3) as i32) * 25;

            let high_signal = is_high_signal_line(&item.tokens);
            if high_signal {
                score += 18;
            }
            let char_len = item.raw.chars().count();
            if item.tokens.len() >= 2 && (8..=100).contains(&char_len) {
                score += 10;
            } else if char_len > 140 {
                score -= 5;
            }
            (score, item.idx, high_signal, corroborates, item)
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.truncate(max_lines);
    // Restore top-to-bottom reading order among selected salient lines.
    scored.sort_by_key(|entry| entry.1);

    let any_high = scored.iter().any(|e| e.2);
    let any_corrob = scored.iter().any(|e| e.3);
    let joined = scored
        .iter()
        .map(|e| e.4.raw.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    (excerpt(&joined, char_limit), any_high, any_corrob)
}

fn is_high_signal_line(tokens: &[String]) -> bool {
    tokens.iter().any(|tok| {
        matches!(
            tok.as_str(),
            "error"
                | "failed"
                | "fail"
                | "failure"
                | "panic"
                | "panicked"
                | "warning"
                | "warn"
                | "denied"
                | "refused"
                | "invalid"
                | "timeout"
                | "blocked"
                | "missing"
                | "required"
                | "saved"
                | "confirmed"
                | "applied"
                | "selected"
                | "enabled"
                | "disabled"
                | "available"
                | "success"
                | "completed"
                | "alert"
                | "total"
                | "status"
                | "exception"
                | "fejl"
                | "gemt"
                | "valgt"
        )
    })
}

pub(super) fn meaningful_tokens(text: &str) -> HashSet<String> {
    tokenize_alnum(text)
        .into_iter()
        .filter(|tok| {
            tok.chars().count() >= 3
                && !matches!(
                    tok.as_str(),
                    "the"
                        | "and"
                        | "for"
                        | "that"
                        | "this"
                        | "here"
                        | "there"
                        | "with"
                        | "from"
                        | "into"
                        | "onto"
                        | "have"
                        | "has"
                        | "was"
                        | "were"
                        | "are"
                        | "not"
                        | "but"
                        | "you"
                        | "your"
                        | "just"
                        | "now"
                        | "then"
                        | "when"
                        | "what"
                        | "where"
                        | "look"
                        | "click"
                        | "clicked"
                        | "button"
                        | "den"
                        | "det"
                        | "her"
                        | "der"
                        | "med"
                        | "som"
                        | "ikke"
                        | "denne"
                )
        })
        .collect()
}
