//! Structured Vision OCR wire contract, wrapped-token secret scanning, icon-glyph junk
//! filtering, and raw-AX bigram deduplication.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::engine::{Reject, looks_secret};

/// Supported wire version for structured `"ocr"` payloads.
pub const OCR_WIRE_VERSION: u8 = 1;
/// Hard upper bound on OCR lines accepted over the wire.
pub const MAX_OCR_WIRE_LINES: usize = 400;
/// Hard upper bound on raw UTF-8 text bytes across all OCR lines over the wire (`64 KiB`).
pub const MAX_OCR_WIRE_TEXT_BYTES: usize = 64 * 1024;
/// Maximum OCR lines retained after filtering and raw-AX deduplication.
pub const MAX_OCR_KEPT_LINES: usize = 200;
/// Maximum total UTF-8 bytes retained for `## Visible screen text` (`8 KiB`).
pub const MAX_OCR_KEPT_BYTES: usize = 8 * 1024;
/// Minimum finite Vision confidence score to keep an OCR line.
pub const MIN_OCR_CONFIDENCE: f32 = 0.5;
/// Maximum wire byte length for the OCR engine identifier.
const MAX_OCR_ENGINE_BYTES: usize = 128;

/// Completion status of on-device Vision OCR reported by the capture bridge.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrStatus {
    Ok,
    Timeout,
    Failed,
    TooLarge,
}

/// One recognized text line and its confidence score (`[0.0, 1.0]`).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OcrLine {
    pub t: String,
    pub c: f32,
}

impl Drop for OcrLine {
    fn drop(&mut self) {
        self.t.zeroize();
    }
}

/// Additive `"ocr"` wire object on `CaptureJson` (shared with Wave 7B / 7D).
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OcrPayload {
    pub v: u8,
    #[serde(default)]
    pub engine: String,
    pub status: OcrStatus,
    #[serde(default)]
    pub lines: Vec<OcrLine>,
}

impl OcrPayload {
    /// Enforces hard wire bounds (`v == 1`, `<= 400` lines, `<= 64 KiB` raw text bytes).
    pub fn validate(&self) -> Result<(), Reject> {
        if self.v != OCR_WIRE_VERSION {
            return Err(Reject::from("unsupported_version"));
        }
        if self.engine.len() > MAX_OCR_ENGINE_BYTES {
            return Err(Reject::from("invalid_json"));
        }
        validate_lines_bounds(&self.lines)
    }
}

fn validate_lines_bounds(lines: &[OcrLine]) -> Result<(), Reject> {
    if lines.len() > MAX_OCR_WIRE_LINES {
        return Err(Reject::from("text_too_large"));
    }
    let total_bytes = lines
        .iter()
        .try_fold(0usize, |acc, line| acc.checked_add(line.t.len()))
        .ok_or_else(|| Reject::from("text_too_large"))?;
    if total_bytes > MAX_OCR_WIRE_TEXT_BYTES {
        return Err(Reject::from("text_too_large"));
    }
    Ok(())
}

/// Fail-closed secret scan over structured OCR lines (Security Invariants #1 & #3).
///
/// Scans:
/// 1. Every individual line (`line.t`).
/// 2. All lines joined with `'\n'`.
/// 3. All lines joined with no separator (`""`) to catch secrets wrapped across line breaks
///    (plus trimmed no-separator join when any line has outer whitespace).
///
/// Any hit returns `Err(Reject::from("secret_detected"))`.
pub fn scan_lines_for_secrets(lines: &[OcrLine]) -> Result<(), Reject> {
    validate_lines_bounds(lines)?;
    if lines.is_empty() {
        return Ok(());
    }

    let mut raw_bytes = 0usize;
    let mut has_outer_ws = false;
    for line in lines {
        if looks_secret(&line.t) {
            return Err(Reject::from("secret_detected"));
        }
        raw_bytes += line.t.len();
        if line.t.trim().len() != line.t.len() {
            has_outer_ws = true;
        }
    }

    if lines.len() > 1 {
        let mut joined_nl = Zeroizing::new(String::with_capacity(raw_bytes + lines.len()));
        let mut joined_space = Zeroizing::new(String::with_capacity(raw_bytes + lines.len()));
        let mut joined_concat = Zeroizing::new(String::with_capacity(raw_bytes));
        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                joined_nl.push('\n');
                joined_space.push(' ');
            }
            joined_nl.push_str(&line.t);
            joined_space.push_str(&line.t);
            joined_concat.push_str(&line.t);
        }
        if looks_secret(&joined_nl) || looks_secret(&joined_space) || looks_secret(&joined_concat) {
            return Err(Reject::from("secret_detected"));
        }

        if has_outer_ws {
            let mut trimmed_concat = Zeroizing::new(String::with_capacity(raw_bytes));
            for line in lines {
                trimmed_concat.push_str(line.t.trim());
            }
            if looks_secret(&trimmed_concat) {
                return Err(Reject::from("secret_detected"));
            }
        }
    }

    Ok(())
}

/// Fail-closed secret scan over legacy flat `ocr_text`, catching both per-line and
/// line-wrap concatenated secrets.
pub fn scan_text_for_secrets(text: &str) -> Result<(), Reject> {
    if text.len() > MAX_OCR_WIRE_TEXT_BYTES {
        return Err(Reject::from("text_too_large"));
    }
    if looks_secret(text) {
        return Err(Reject::from("secret_detected"));
    }
    if text.contains('\n') {
        let mut concat = Zeroizing::new(String::with_capacity(text.len()));
        let mut trimmed_concat = Zeroizing::new(String::with_capacity(text.len()));
        let mut has_outer_ws = false;
        for line in text.lines() {
            if looks_secret(line) {
                return Err(Reject::from("secret_detected"));
            }
            concat.push_str(line);
            let trimmed = line.trim();
            if trimmed.len() != line.len() {
                has_outer_ws = true;
            }
            trimmed_concat.push_str(trimmed);
        }
        if looks_secret(&concat) || (has_outer_ws && looks_secret(&trimmed_concat)) {
            return Err(Reject::from("secret_detected"));
        }
    }
    Ok(())
}

/// Processes structured Vision OCR lines in strict order:
/// 1. Hard wire bounds (`<= 400` lines, `<= 64 KiB` raw text bytes) and fail-closed secret
///    scan on individual lines, newline-joined text, and no-separator concatenated text.
/// 2. Confidence (`>= 0.5`, finite) and icon-glyph junk filter (`>= 3` alnum chars,
///    `>= 50%` of non-whitespace chars alphanumeric, and at least one token with `>= 3`
///    alphanumeric chars).
/// 3. Normalized lowercase alphanumeric deduplication against `raw_ax_corpus` (built from
///    raw AX nodes BEFORE `lens.rs` drops sidebars/tabs/toolbars):
///    - Drops a final token cut by an ellipsis (`…` or `...`).
///    - For `>= 3` tokens: drops the line if `>= 80%` of its consecutive word bigrams occur
///      in the raw AX bigram set.
///    - For `1..=2` tokens: drops the line if all tokens occur in the raw AX token set.
/// 4. Caps surviving lines at `200` lines and `8 KiB` UTF-8 total; returns `Ok(None)` when
///    zero lines survive so no empty `## Visible screen text` heading is emitted.
pub fn process_ocr_lines(
    lines: &[OcrLine],
    raw_ax_corpus: &str,
) -> Result<Option<Zeroizing<String>>, Reject> {
    scan_lines_for_secrets(lines)?;
    if lines.is_empty() {
        return Ok(None);
    }

    let candidates: Vec<&str> = lines
        .iter()
        .filter(|line| passes_quality_filter(line))
        .map(|line| line.t.trim())
        .filter(|text| !text.is_empty())
        .collect();
    if candidates.is_empty() {
        return Ok(None);
    }

    let ax_words = tokenize_words(raw_ax_corpus);
    let ax_tokens: HashSet<&str> = ax_words.iter().map(String::as_str).collect();
    let ax_bigrams: HashSet<(&str, &str)> = ax_words
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect();

    let mut out = Zeroizing::new(String::new());
    let mut kept_lines = 0usize;

    for text in candidates {
        if is_covered_by_raw_ax(text, &ax_tokens, &ax_bigrams) {
            continue;
        }
        if kept_lines >= MAX_OCR_KEPT_LINES {
            break;
        }
        let sep = usize::from(!out.is_empty());
        if out.len() + sep + text.len() <= MAX_OCR_KEPT_BYTES {
            if sep == 1 {
                out.push('\n');
            }
            out.push_str(text);
            kept_lines += 1;
        } else if out.is_empty() {
            let mut end = MAX_OCR_KEPT_BYTES.min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            out.push_str(&text[..end]);
            break;
        } else {
            break;
        }
    }

    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

fn passes_quality_filter(line: &OcrLine) -> bool {
    if !line.c.is_finite() || line.c < MIN_OCR_CONFIDENCE {
        return false;
    }
    let mut alnum = 0usize;
    let mut non_ws = 0usize;
    let mut current_run = 0usize;
    let mut max_run = 0usize;
    for ch in line.t.chars() {
        if ch.is_alphanumeric() {
            alnum += 1;
            non_ws += 1;
            current_run += 1;
            if current_run > max_run {
                max_run = current_run;
            }
        } else {
            current_run = 0;
            if !ch.is_whitespace() {
                non_ws += 1;
            }
        }
    }
    alnum >= 3 && non_ws > 0 && alnum.saturating_mul(2) >= non_ws && max_run >= 3
}

fn tokenize_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn is_covered_by_raw_ax(
    line: &str,
    ax_tokens: &HashSet<&str>,
    ax_bigrams: &HashSet<(&str, &str)>,
) -> bool {
    if ax_tokens.is_empty() {
        return false;
    }
    let trimmed = line.trim_end();
    let cut_by_ellipsis = trimmed.ends_with('…') || trimmed.ends_with("...");
    let mut tokens = tokenize_words(trimmed);
    if cut_by_ellipsis {
        if tokens.len() > 1 {
            tokens.pop();
        } else if let Some(single) = tokens.first() {
            return ax_tokens.iter().any(|ax| ax.starts_with(single.as_str()));
        }
    }
    match tokens.len() {
        0 => false,
        1 | 2 => tokens.iter().all(|tok| ax_tokens.contains(tok.as_str())),
        n => {
            let total_bigrams = n - 1;
            let matched = tokens
                .windows(2)
                .filter(|w| ax_bigrams.contains(&(w[0].as_str(), w[1].as_str())))
                .count();
            matched.saturating_mul(5) >= total_bigrams.saturating_mul(4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: &str, c: f32) -> OcrLine {
        OcrLine { t: t.to_owned(), c }
    }

    #[test]
    fn wire_validation_enforces_version_line_count_and_byte_caps() {
        let ok = OcrPayload {
            v: 1,
            engine: "vn-text/3".into(),
            status: OcrStatus::Ok,
            lines: vec![line("Keep Apple Pay above the card form", 1.0)],
        };
        assert!(ok.validate().is_ok());

        let bad_v = OcrPayload { v: 2, ..ok.clone() };
        assert_eq!(
            bad_v.validate().err(),
            Some(Reject::from("unsupported_version"))
        );

        let too_many = OcrPayload {
            lines: (0..=MAX_OCR_WIRE_LINES)
                .map(|i| line(&format!("line {i}"), 1.0))
                .collect(),
            ..ok.clone()
        };
        assert_eq!(
            too_many.validate().err(),
            Some(Reject::from("text_too_large"))
        );

        let too_big = OcrPayload {
            lines: vec![line(&"a".repeat(MAX_OCR_WIRE_TEXT_BYTES + 1), 1.0)],
            ..ok
        };
        assert_eq!(
            too_big.validate().err(),
            Some(Reject::from("text_too_large"))
        );
    }

    #[test]
    fn secret_scan_catches_line_wrapped_and_low_confidence_secrets() {
        // Wrapped Anthropic key where neither line alone triggers `looks_secret`.
        let split_ant = vec![
            line("sk-ant-", 0.95),
            line("api03-AbCdEfGhIjKlMnOpQrStUvWx012345", 0.95),
        ];
        assert_eq!(
            process_ocr_lines(&split_ant, "").err(),
            Some(Reject::from("secret_detected"))
        );

        // Wrapped OpenAI project key where neither half reaches the 20-char length alone.
        let split_openai = vec![
            line("sk-proj-AbCdEf", 0.9),
            line("GhIjKlMnOpQrStUvWx012345", 0.2), // even low confidence must still fail closed!
        ];
        assert_eq!(
            process_ocr_lines(&split_openai, "").err(),
            Some(Reject::from("secret_detected"))
        );

        // Split with trailing whitespace on first line.
        let split_ws = vec![
            line("sk-ant-   ", 0.9),
            line("  api03-AbCdEfGhIjKlMnOpQrStUvWx012345", 0.9),
        ];
        assert_eq!(
            process_ocr_lines(&split_ws, "").err(),
            Some(Reject::from("secret_detected"))
        );

        // Split JWT across 3 lines.
        let split_jwt = vec![
            line("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.", 0.9),
            line("eyJzdWIiOiIxMjM0NTY3ODkwIn0.", 0.9),
            line("SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c", 0.9),
        ];
        assert_eq!(
            process_ocr_lines(&split_jwt, "").err(),
            Some(Reject::from("secret_detected"))
        );

        // Split HTTP Authorization Bearer across two lines.
        let split_bearer = vec![
            line("Authorization: Bearer", 0.9),
            line("AbCdEfGhIjKlMnOpQrStUvWx012345", 0.9),
        ];
        assert_eq!(
            process_ocr_lines(&split_bearer, "").err(),
            Some(Reject::from("secret_detected"))
        );
    }

    #[test]
    fn quality_filter_drops_icon_glyph_junk_and_low_confidence() {
        let lines = vec![
            line("8Z:tL", 1.0),
            line("D B <>", 1.0),
            line("10:42", 1.0),
            line("a.b.c", 1.0),
            line("### --- !!! abc", 1.0),
            line("Low confidence sentence here", 0.49),
            line("NaN confidence sentence here", f32::NAN),
            line("Infinite confidence sentence", f32::INFINITY),
            line("Keep Apple Pay above the card form", 0.5),
            line("Primary CTA #1E2430", 1.0),
        ];
        let out = process_ocr_lines(&lines, "").unwrap().unwrap();
        assert_eq!(
            out.as_str(),
            "Keep Apple Pay above the card form\nPrimary CTA #1E2430"
        );
    }

    #[test]
    fn raw_ax_bigram_dedup_drops_covered_lines_and_ellipsis_truncated_sidebar_entries() {
        let raw_ax = "\
            general (Channel) - Acme - Slack\n\
            Quarterly budget review sidebar\n\
            Ship the lens table today?\n\
            Settings\n\
            Documents\n";

        let lines = vec![
            // Exact match (5 tokens, 4/4 bigrams = 100% >= 80%) -> dropped
            line("Ship the lens table today?", 1.0),
            // Sidebar text covered by raw AX -> dropped
            line("Quarterly budget review sidebar", 1.0),
            // Truncated by unicode ellipsis: drops "sideb" -> ["quarterly", "budget", "review"] -> 2/2 bigrams -> dropped
            line("Quarterly budget review sideb…", 1.0),
            // Truncated by ASCII ellipsis -> dropped
            line("Quarterly budget rev...", 1.0),
            // 1-2 token match -> dropped
            line("Settings", 1.0),
            line("Acme Slack", 1.0),
            // Single token truncated by ellipsis matching AX prefix -> dropped
            line("Docum...", 1.0),
            // Genuinely new canvas annotation (not in raw AX) -> kept!
            line("Keep Apple Pay above the card form", 1.0),
        ];
        let out = process_ocr_lines(&lines, raw_ax).unwrap().unwrap();
        assert_eq!(out.as_str(), "Keep Apple Pay above the card form");

        // When every line is covered by raw AX, returns Ok(None).
        let all_covered = vec![
            line("Ship the lens table today?", 1.0),
            line("Quarterly budget review sideb…", 1.0),
        ];
        assert!(process_ocr_lines(&all_covered, raw_ax).unwrap().is_none());
    }

    #[test]
    fn bigram_threshold_is_strictly_80_percent() {
        let raw_ax = "alpha beta gamma delta epsilon zeta";
        // 6 tokens -> 5 bigrams: 4/5 = 80% matched -> DROPPED.
        // bigrams: (alpha,beta) Y, (beta,gamma) Y, (gamma,delta) Y, (delta,epsilon) Y, (epsilon,omega) N -> 4/5 = 80%.
        let at_80 = vec![line("alpha beta gamma delta epsilon omega", 1.0)];
        assert!(process_ocr_lines(&at_80, raw_ax).unwrap().is_none());

        // 6 tokens -> 5 bigrams: 3/5 = 60% matched -> KEPT.
        // bigrams: (alpha,beta) Y, (beta,gamma) Y, (gamma,delta) Y, (delta,foo) N, (foo,bar) N -> 3/5 = 60%.
        let at_60 = vec![line("alpha beta gamma delta foo bar", 1.0)];
        assert_eq!(
            process_ocr_lines(&at_60, raw_ax).unwrap().unwrap().as_str(),
            "alpha beta gamma delta foo bar"
        );
    }

    #[test]
    fn caps_output_at_200_lines_and_8_kib() {
        let many: Vec<OcrLine> = (0..300)
            .map(|i| line(&format!("Unique canvas item number {i:03}"), 1.0))
            .collect();
        let out = process_ocr_lines(&many, "").unwrap().unwrap();
        assert_eq!(out.lines().count(), MAX_OCR_KEPT_LINES);
        assert!(out.len() <= MAX_OCR_KEPT_BYTES);

        let long_lines: Vec<OcrLine> = (0..100)
            .map(|i| line(&format!("Row {i:03}: {}", "word ".repeat(30)), 1.0))
            .collect();
        let capped = process_ocr_lines(&long_lines, "").unwrap().unwrap();
        assert!(capped.len() <= MAX_OCR_KEPT_BYTES);
        assert!(capped.lines().count() < 100);
    }
}
