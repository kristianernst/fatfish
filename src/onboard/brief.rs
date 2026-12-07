//! Task Brief v1 validation and anchor extraction.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contains_secret_anywhere;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParsedBrief {
    pub raw_markdown: String,
    pub anchors: Vec<String>,
}

pub const MAX_BRIEF_BYTES: usize = 32 * 1024;

/// Validates Task Brief v1 structure and enforces fail-closed `looks_secret` screening
/// and `Line::new`'s 32 KiB note size ceiling.
/// Required non-empty sections: `Goal`, `Why`, `Decisions`, `Constraints`/`Do not touch`,
/// `Open questions`, `Anchors`.
pub fn validate_task_brief_v1(markdown: &str) -> Result<ParsedBrief, String> {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return Err("brief_empty".into());
    }
    if trimmed.len() > MAX_BRIEF_BYTES {
        return Err("brief_too_large".into());
    }
    if contains_secret_anywhere(&[trimmed]) {
        return Err("secret_detected".into());
    }

    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in trimmed.lines() {
        let s = line.trim();
        if let Some(heading) = parse_section_heading(s) {
            current = Some(heading.clone());
            sections.entry(heading).or_default();
        } else if let Some(ref cur) = current
            && !s.is_empty()
        {
            sections.entry(cur.clone()).or_default().push(s.to_owned());
        }
    }

    let has_non_empty = |key: &str| {
        sections
            .get(key)
            .is_some_and(|lines| lines.iter().any(|l| !l.trim().is_empty()))
    };
    let missing = [
        ("goal", has_non_empty("goal")),
        ("why", has_non_empty("why")),
        ("decisions", has_non_empty("decisions")),
        (
            "constraints",
            has_non_empty("constraints") || has_non_empty("do not touch"),
        ),
        ("open questions", has_non_empty("open questions")),
        ("anchors", has_non_empty("anchors")),
    ];
    for (name, ok) in missing {
        if !ok {
            return Err(format!("brief_missing_section:{name}"));
        }
    }

    let mut anchors = BTreeSet::new();
    if let Some(lines) = sections.get("anchors") {
        for line in lines {
            for token in extract_anchors(line) {
                anchors.insert(token);
            }
        }
    }
    for token in extract_anchors(trimmed) {
        anchors.insert(token);
    }

    Ok(ParsedBrief {
        raw_markdown: trimmed.to_owned(),
        anchors: anchors.into_iter().collect(),
    })
}

fn parse_section_heading(line: &str) -> Option<String> {
    let stripped = if let Some(rest) = line.strip_prefix('#') {
        rest.trim_start_matches('#').trim()
    } else if let Some(rest) = line.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
        rest.trim()
    } else {
        return None;
    };
    let normalized = stripped.trim_end_matches(':').trim().to_ascii_lowercase();
    match normalized.as_str() {
        "goal" | "why" | "decisions" | "constraints" | "do not touch" | "open questions"
        | "anchors" => Some(normalized),
        s if s.starts_with("constraints") || s.starts_with("do not touch") => {
            Some("constraints".to_owned())
        }
        s if s.starts_with("open question") => Some("open questions".to_owned()),
        _ => None,
    }
}

fn extract_anchors(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let tok = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'' | '*' | '-'
            )
        });
        for prefix in ["repo:", "file:", "app:", "host:"] {
            if let Some(val) = tok.strip_prefix(prefix)
                && !val.is_empty()
                && val.len() <= 200
            {
                out.push(format!("{prefix}{val}"));
            }
        }
    }
    out
}
