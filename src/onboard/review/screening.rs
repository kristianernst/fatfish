//! Defensive filtering for retained text, including secrets split across OCR lines or words.
use super::interaction::is_secure_role;
use crate::onboard::contains_secret_anywhere;
use crate::onboard::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotWordRow};

use crate::appshot::redact::check_window_exclusion_with_app;
pub(super) use crate::onboard::contains_sensitive_text as has_secret_text;
use std::collections::HashMap;

// Inspecting an earlier draft must respect today's exclusions too. Keep this
// at the read boundary, so filtering a delta never rolls back its raw cursor.
impl HotFrameRow {
    pub fn shareable(&self) -> bool {
        !self.tainted && !frame_has_secret(self)
    }

    /// Repeated clicks often have identical AX/OCR text. Borrow the exact bytes
    /// for one bounded batch, but always check each frame's own window and metadata.
    pub fn retain_shareable(frames: &mut Vec<Self>) {
        let mut scanned = HashMap::new();
        for frame in frames.iter_mut() {
            if scanned.len() == super::MAX_CACHED_FRAMES {
                scanned.clear();
            }
            let text = frame.ax_diff.as_str();
            frame.tainted = frame.tainted
                || frame_metadata_has_secret(frame)
                || *scanned.entry(text).or_insert_with(|| has_secret_text(text));
        }
        frames.retain(|frame| !frame.tainted);
    }
}

impl HotEventRow {
    pub fn shareable(&self) -> bool {
        !crate::onboard::is_keystroke_event(&self.kind) && !event_has_secret(self)
    }
}

impl HotSceneRow {
    pub fn shareable(&self) -> bool {
        !has_secret_text(&self.lead_app)
            && !has_secret_text(&self.title)
            && !has_secret_text(&self.summary)
            && check_window_exclusion_with_app("", &self.lead_app, &self.title, false).is_none()
    }
}

impl HotWordRow {
    /// Resolve recognizer revisions and screen complete word windows before
    /// narrowing to one scene, so a boundary cannot reveal half a credential.
    pub fn for_review(raw: &[Self]) -> Vec<Self> {
        drop_secret_word_windows(crate::onboard::segment::reconcile_words(raw))
    }
}

pub(in crate::onboard) fn frame_has_secret(frame: &HotFrameRow) -> bool {
    frame_metadata_has_secret(frame) || has_secret_text(&frame.ax_diff)
}

fn frame_metadata_has_secret(frame: &HotFrameRow) -> bool {
    check_window_exclusion_with_app(&frame.bundle, &frame.app, &frame.window_title, false).is_some()
        || [
            &frame.trigger,
            &frame.app,
            &frame.bundle,
            &frame.window_title,
            &frame.url,
            &frame.dirty_rect_json,
        ]
        .iter()
        .any(|text| has_secret_text(text))
}

pub(super) fn event_has_secret(event: &HotEventRow) -> bool {
    if check_window_exclusion_with_app(&event.bundle, &event.app, &event.window_title, false)
        .is_some()
        || [
            &event.kind,
            &event.app,
            &event.bundle,
            &event.window_title,
            &event.url,
            &event.detail_json,
        ]
        .iter()
        .any(|text| has_secret_text(text))
    {
        return true;
    }
    let raw = event.detail_json.trim();
    !raw.is_empty()
        && raw != "{}"
        && serde_json::from_str(raw).is_ok_and(|value| event_detail_is_sensitive(&value))
}

/// Check every control, including nested siblings, both on admission and when
/// reading an older draft. Escaped whitespace only becomes visible after decoding.
pub(in crate::onboard) fn event_detail_is_sensitive(detail: &serde_json::Value) -> bool {
    use serde_json::Value;
    match detail {
        Value::Object(map) => map.iter().any(|(key, value)| {
            let role = matches!(
                key.as_str(),
                "role" | "ax_role" | "element_role" | "control_role" | "subrole" | "ax_subrole"
            );
            (role && value.as_str().is_some_and(is_secure_role)) || event_detail_is_sensitive(value)
        }),
        Value::Array(values) => values.iter().any(event_detail_is_sensitive),
        Value::String(text) => has_secret_text(text),
        Value::Number(_) | Value::Bool(_) | Value::Null => false,
    }
}

pub(super) fn excerpt(text: &str, limit: usize) -> String {
    if limit == 0 || text.trim().is_empty() {
        return String::new();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return String::new();
    }
    let flat = words.join(" ");
    let compact = flat.replace(' ', "");
    if has_secret_text(text) || contains_secret_anywhere(&[text, &flat, &compact]) {
        return String::new();
    }
    let char_count = flat.chars().count();
    if char_count <= limit {
        return flat;
    }
    let mut out: String = flat.chars().take(limit).collect();
    // Prefer breaking on a word boundary when near the limit so prose stays readable.
    if let Some(last_space) = out.rfind(' ') {
        let kept_chars = out[..last_space].chars().count();
        if kept_chars * 4 >= limit * 3 {
            out.truncate(last_space);
        }
    }
    while out.ends_with([' ', '·', '-', '—', ',', ';', ':']) {
        out.pop();
    }
    out.push('…');
    if contains_secret_anywhere(&[&out]) {
        return String::new();
    }
    out
}

pub(super) fn drop_secret_word_windows(words: Vec<HotWordRow>) -> Vec<HotWordRow> {
    let n = words.len();
    if n == 0 {
        return words;
    }
    let mut tainted = vec![false; n];
    let mut joined = String::new();
    let mut tight = String::new();
    for i in 0..n {
        // A recognizer can split the payload *after* a prefix that already
        // trips the detector. Screen the continuation even on a one-word hit.
        let already_sensitive = has_secret_text(&words[i].word);
        tainted[i] |= already_sensitive;
        let max_end = (i + 6).min(n);
        joined.clear();
        tight.clear();
        joined.push_str(&words[i].word);
        tight.push_str(&words[i].word);
        for j in (i + 1)..max_end {
            // Do not bridge across distinct utterances (>= 1200ms silence gap).
            if words[j].start_ms.saturating_sub(words[j - 1].end_ms) >= 1_200 {
                break;
            }
            joined.push(' ');
            joined.push_str(&words[j].word);
            tight.push_str(&words[j].word);
            if already_sensitive || contains_secret_anywhere(&[&joined, &tight]) {
                for slot in &mut tainted[i..=j] {
                    *slot = true;
                }
            }
        }
    }
    words
        .into_iter()
        .enumerate()
        .filter_map(|(i, w)| (!tainted[i]).then_some(w))
        .collect()
}
