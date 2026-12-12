//! Fast, zero-network on-device egress sanitizer for context leaving fatfish
//! (via `fatfish mcp`, `fatfish context --sanitize`, or `fatfish show --sanitize`).
//!
//! Performs three deterministic passes with std-only scanners (zero regex crate):
//! 1. Near-duplicate line collapsing (consecutive blank lines, consecutive duplicates,
//!    and long-line word-bigram Jaccard >= 0.78).
//! 2. Credential and token scrubbing (PEM private keys, cloud/API tokens, JWTs,
//!    HTTP `Bearer`/`Basic` auth, URL credentials, and key/value secret assignments).
//! 3. De-identification (local OS home paths `/Users/<name>` & `/home/<name>`,
//!    stable indexed emails `[EMAIL_1]`, non-loopback IPv4 addresses, Luhn-valid
//!    payment card numbers, and international phone numbers).

use std::collections::{HashMap, HashSet};

/// Result of running [`sanitize`] over outbound context text.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct SanitizedOutput {
    pub text: String,
    pub redactions: usize,
    pub deduplicated_lines: usize,
}

/// Runs the full deduplication, credential scrubbing, and de-identification pipeline.
pub fn sanitize(raw: &str) -> SanitizedOutput {
    sanitize_inner(raw, false)
}

/// Like [`sanitize`], but preserves `  image: <path> (...)` lines emitted by
/// `fatfish context --with-images` so materialized local view paths remain intact.
pub fn sanitize_context_brief(raw: &str) -> SanitizedOutput {
    sanitize_inner(raw, true)
}

fn sanitize_inner(raw: &str, preserve_image_lines: bool) -> SanitizedOutput {
    let normalized = raw.replace("\r\n", "\n");
    if preserve_image_lines && normalized.contains("\n  image: ") {
        return sanitize_preserving_image_lines(&normalized);
    }
    let (deduped, deduplicated_lines) = deduplicate_lines(&normalized);
    let (text, redactions) = scrub_and_deidentify(&deduped);
    SanitizedOutput {
        text,
        redactions,
        deduplicated_lines,
    }
}

fn sanitize_preserving_image_lines(normalized: &str) -> SanitizedOutput {
    let mut placeholders: Vec<(String, String)> = Vec::new();
    let mut masked = String::with_capacity(normalized.len());
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            masked.push('\n');
        }
        if line.starts_with("  image: ") {
            let token = format!("__FATFISH_IMAGE_LINE_{}__", placeholders.len());
            placeholders.push((token.clone(), line.to_owned()));
            masked.push_str(&token);
        } else {
            masked.push_str(line);
        }
    }
    let (deduped, deduplicated_lines) = deduplicate_lines(&masked);
    let (mut text, redactions) = scrub_and_deidentify(&deduped);
    for (token, original) in placeholders {
        text = text.replace(&token, &original);
    }
    SanitizedOutput {
        text,
        redactions,
        deduplicated_lines,
    }
}

fn scrub_and_deidentify(input: &str) -> (String, usize) {
    let mut text = input.to_owned();
    let mut redactions = 0usize;

    // 1. Secrets & credentials first so tokens are never partially rewritten as PII.
    redactions += redact_pem_private_keys(&mut text);
    redactions += redact_prefixed_tokens(&mut text);
    redactions += redact_jwts(&mut text);
    redactions += redact_http_auth(&mut text);
    redactions += redact_url_credentials(&mut text);
    redactions += redact_kv_secrets(&mut text);

    // 2. De-identification: OS home paths, emails, non-loopback IPs, cards, phones.
    redactions += redact_home_paths(&mut text);
    redactions += redact_emails(&mut text);
    redactions += redact_non_loopback_ips(&mut text);
    redactions += redact_luhn_cards(&mut text);
    redactions += redact_phones(&mut text);

    (text, redactions)
}

fn deduplicate_lines(input: &str) -> (String, usize) {
    let mut kept: Vec<&str> = Vec::new();
    let mut seen_exact_long: HashSet<String> = HashSet::new();
    let mut seen_long_bigrams: Vec<HashSet<String>> = Vec::new();
    let mut dropped = 0usize;
    let mut last_non_empty = String::new();

    for line in input.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if kept.last().is_some_and(|prev| prev.trim().is_empty()) {
                dropped += 1;
                continue;
            }
            kept.push("");
            continue;
        }

        let structural = trimmed.starts_with('#')
            || trimmed.starts_with("```")
            || trimmed == "---"
            || trimmed.starts_with("__FATFISH_IMAGE_LINE_")
            || trimmed.chars().count() <= 3;

        let norm = normalize_line(trimmed);

        if !structural && norm == last_non_empty {
            dropped += 1;
            continue;
        }

        if !structural && norm.chars().count() >= 36 {
            if seen_exact_long.contains(&norm) {
                dropped += 1;
                continue;
            }
            let grams = word_bigrams(&norm);
            if grams.len() >= 4
                && seen_long_bigrams
                    .iter()
                    .any(|prev| jaccard(prev, &grams) >= 0.78)
            {
                dropped += 1;
                continue;
            }
            seen_exact_long.insert(norm.clone());
            if grams.len() >= 4 {
                seen_long_bigrams.push(grams);
            }
        }

        kept.push(line);
        last_non_empty = norm;
    }

    (kept.join("\n"), dropped)
}

fn normalize_line(trimmed: &str) -> String {
    let mut out = String::with_capacity(trimmed.len());
    for (idx, word) in trimmed.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for ch in word.chars() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

fn word_bigrams(normalized: &str) -> HashSet<String> {
    let words: Vec<&str> = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = HashSet::new();
    if words.len() < 2 {
        return out;
    }
    out.reserve(words.len() - 1);
    for pair in words.windows(2) {
        out.insert(format!("{} {}", pair[0], pair[1]));
    }
    out
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn is_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn is_google_tok_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

fn run_len(bytes: &[u8], start: usize, pred: fn(u8) -> bool) -> usize {
    bytes[start..].iter().take_while(|&&b| pred(b)).count()
}

fn redact_pem_private_keys(text: &mut String) -> usize {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut count = 0usize;

    while let Some(rel) = text[cursor..].find("-----BEGIN ") {
        let start = cursor + rel;
        let label_start = start + "-----BEGIN ".len();
        let rest = &text[label_start..];
        let Some(end_header_rel) = rest.find("-----") else {
            out.push_str(&text[cursor..label_start]);
            cursor = label_start;
            continue;
        };
        let label = &rest[..end_header_rel];
        let valid_label = !label.is_empty()
            && label.contains("PRIVATE KEY")
            && label
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ' || b == b'-');
        if !valid_label {
            let next = label_start + end_header_rel + 5;
            out.push_str(&text[cursor..next]);
            cursor = next;
            continue;
        }
        let end_marker = format!("-----END {label}-----");
        let after_header = label_start + end_header_rel + 5;
        let block_end = text[after_header..]
            .find(&end_marker)
            .map(|r| after_header + r + end_marker.len())
            .unwrap_or_else(|| {
                text[after_header..]
                    .find('\n')
                    .map_or(text.len(), |r| after_header + r)
            });
        out.push_str(&text[cursor..start]);
        out.push_str("[REDACTED_KEY]");
        cursor = block_end;
        count += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

struct TokenRule {
    prefix: &'static str,
    min_tail: usize,
    pred: fn(u8) -> bool,
}

const TOKEN_RULES: &[TokenRule] = &[
    TokenRule {
        prefix: "github_pat_",
        min_tail: 12,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "ghp_",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "gho_",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "ghu_",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "ghs_",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "ghr_",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "sk-ant-",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "sk-proj-",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "sk-svcacct-",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "sk-",
        min_tail: 20,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "sk_live_",
        min_tail: 16,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "rk_live_",
        min_tail: 16,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "whsec_",
        min_tail: 16,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxa-",
        min_tail: 10,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxb-",
        min_tail: 10,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxp-",
        min_tail: 10,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxr-",
        min_tail: 10,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxs-",
        min_tail: 10,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xapp-",
        min_tail: 16,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "xoxe-",
        min_tail: 16,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "hf_",
        min_tail: 20,
        pred: |b| b.is_ascii_alphanumeric(),
    },
    TokenRule {
        prefix: "dop_v1_",
        min_tail: 32,
        pred: |b| b.is_ascii_hexdigit(),
    },
    TokenRule {
        prefix: "sbp_",
        min_tail: 32,
        pred: |b| b.is_ascii_hexdigit(),
    },
    TokenRule {
        prefix: "shpat_",
        min_tail: 24,
        pred: |b| b.is_ascii_hexdigit(),
    },
    TokenRule {
        prefix: "shpca_",
        min_tail: 24,
        pred: |b| b.is_ascii_hexdigit(),
    },
    TokenRule {
        prefix: "npm_",
        min_tail: 12,
        pred: |b| b.is_ascii_alphanumeric(),
    },
    TokenRule {
        prefix: "AKIA",
        min_tail: 16,
        pred: |b| b.is_ascii_uppercase() || b.is_ascii_digit(),
    },
    TokenRule {
        prefix: "ASIA",
        min_tail: 16,
        pred: |b| b.is_ascii_uppercase() || b.is_ascii_digit(),
    },
    TokenRule {
        prefix: "AIza",
        min_tail: 30,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "AGE-SECRET-KEY-1",
        min_tail: 30,
        pred: |b| b.is_ascii_uppercase() || b.is_ascii_digit(),
    },
    TokenRule {
        prefix: "glpat-",
        min_tail: 8,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "pypi-",
        min_tail: 12,
        pred: is_key_byte,
    },
    TokenRule {
        prefix: "ya29.",
        min_tail: 20,
        pred: is_google_tok_byte,
    },
    TokenRule {
        prefix: "hvs.",
        min_tail: 20,
        pred: is_key_byte,
    },
];

fn redact_prefixed_tokens(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        let left_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if left_ok && let Some(end) = match_prefixed_token(bytes, i) {
            out.push_str(&text[cursor..i]);
            out.push_str("[REDACTED_SECRET]");
            cursor = end;
            i = end;
            count += 1;
            continue;
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_prefixed_token(bytes: &[u8], i: usize) -> Option<usize> {
    let slice = &bytes[i..];
    for rule in TOKEN_RULES {
        if slice.starts_with(rule.prefix.as_bytes()) {
            let tail_start = i + rule.prefix.len();
            let tail = run_len(bytes, tail_start, rule.pred);
            if tail >= rule.min_tail {
                return Some(tail_start + tail);
            }
        }
    }
    None
}

fn redact_jwts(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i + 3 < bytes.len() {
        if bytes[i..].starts_with(b"eyJ")
            && (i == 0 || !is_key_byte(bytes[i - 1]))
            && let Some(end) = match_jwt(bytes, i)
        {
            out.push_str(&text[cursor..i]);
            out.push_str("[REDACTED_TOKEN]");
            cursor = end;
            i = end;
            count += 1;
            continue;
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_jwt(bytes: &[u8], start: usize) -> Option<usize> {
    let h = run_len(bytes, start + 3, is_key_byte);
    if h < 7 {
        return None;
    }
    let dot1 = start + 3 + h;
    if bytes.get(dot1) != Some(&b'.') {
        return None;
    }
    let p_start = dot1 + 1;
    let p = run_len(bytes, p_start, is_key_byte);
    if p < 8 {
        return None;
    }
    let dot2 = p_start + p;
    if bytes.get(dot2) != Some(&b'.') {
        return None;
    }
    let s_start = dot2 + 1;
    let s = run_len(bytes, s_start, is_key_byte);
    if s < 8 {
        return None;
    }
    let end = s_start + s;
    if bytes.get(end).is_some_and(|&b| is_key_byte(b)) {
        return None;
    }
    Some(end)
}

fn redact_http_auth(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        let scheme_len = if bytes[i..].len() >= 6 && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
        {
            Some(6usize)
        } else if bytes[i..].len() >= 5 && bytes[i..i + 5].eq_ignore_ascii_case(b"basic") {
            Some(5usize)
        } else {
            None
        };
        if let Some(len) = scheme_len
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i + len;
            let ws_start = j;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j > ws_start {
                let tok_start = j;
                let tok_len = run_len(bytes, tok_start, is_token_byte);
                let tok = &text[tok_start..tok_start + tok_len];
                if tok_len >= 16
                    && !tok.starts_with("[REDACTED_")
                    && (tok.bytes().any(|b| b.is_ascii_digit())
                        || tok.bytes().any(|b| !b.is_ascii_alphanumeric())
                        || !is_camel_word(tok))
                {
                    out.push_str(&text[cursor..tok_start]);
                    out.push_str("[REDACTED_TOKEN]");
                    cursor = tok_start + tok_len;
                    i = cursor;
                    count += 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn is_camel_word(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    if !bytes.iter().all(u8::is_ascii_alphabetic) {
        return false;
    }
    let has_upper = bytes.iter().any(u8::is_ascii_uppercase);
    let has_lower = bytes.iter().any(u8::is_ascii_lowercase);
    has_upper && has_lower
}

fn redact_url_credentials(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut search_from = 0usize;
    let mut count = 0usize;

    while let Some(rel) = text[search_from..].find("://") {
        let idx = search_from + rel;
        let mut s = idx;
        while s > 0
            && (bytes[s - 1].is_ascii_alphanumeric() || matches!(bytes[s - 1], b'+' | b'-' | b'.'))
        {
            s -= 1;
        }
        let after_scheme = idx + 3;
        search_from = after_scheme;
        let scheme = &bytes[s..idx];
        if scheme.len() < 2 || !scheme[0].is_ascii_alphabetic() {
            continue;
        }
        let after = &text[after_scheme..];
        let auth_end = after
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '/' | '?' | '#' | '"' | '\'' | '>' | ')' | ']' | ',' | ';'
                    )
            })
            .unwrap_or(after.len());
        let authority = &after[..auth_end];
        let Some(at_rel) = authority.rfind('@') else {
            continue;
        };
        let userinfo = &authority[..at_rel];
        let host = &authority[at_rel + 1..];
        if host.is_empty() || host.starts_with('@') {
            continue;
        }
        let Some(colon_rel) = userinfo.find(':') else {
            continue;
        };
        let pass = &userinfo[colon_rel + 1..];
        if pass.is_empty()
            || pass.starts_with('$')
            || pass.starts_with("[REDACTED_")
            || (pass.starts_with('<') && pass.ends_with('>'))
        {
            continue;
        }
        let pass_start = after_scheme + colon_rel + 1;
        let pass_end = after_scheme + at_rel;
        out.push_str(&text[cursor..pass_start]);
        out.push_str("[REDACTED_SECRET]");
        cursor = pass_end;
        search_from = pass_end + 1;
        count += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

const SECRET_KEYS: &[&str] = &[
    "aws_secret_access_key",
    "client_secret",
    "client-secret",
    "access_token",
    "access-token",
    "private_key",
    "private-key",
    "secret_key",
    "secret-key",
    "auth_token",
    "auth-token",
    "api_key",
    "api-key",
    "apikey",
    "password",
    "passwd",
];

fn redact_kv_secrets(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        let left_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if left_ok && let Some(key_len) = match_secret_key(bytes, i) {
            let mut j = i + key_len;
            // Optional closing quote around JSON key name (e.g. `"api_key": "..."`).
            if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                j += 1;
            }
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b':' | b'=') {
                j += 1;
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                }
                let quote = if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                    let q = bytes[j];
                    j += 1;
                    Some(q)
                } else {
                    None
                };
                let val_start = j;
                while j < bytes.len() {
                    let b = bytes[j];
                    if b.is_ascii_whitespace()
                        || matches!(b, b'"' | b'\'' | b'`' | b',' | b';' | b')' | b'}' | b']')
                    {
                        break;
                    }
                    j += 1;
                }
                let val_end = j;
                let val = &text[val_start..val_end];
                let is_placeholder = val.starts_with('$')
                    || val.starts_with("[REDACTED_")
                    || (val.starts_with('<') && val.ends_with('>'));
                if val.len() >= 8
                    && !is_placeholder
                    && quote
                        .is_none_or(|q| bytes.get(val_end) == Some(&q) || val_end == bytes.len())
                {
                    out.push_str(&text[cursor..val_start]);
                    out.push_str("[REDACTED_SECRET]");
                    cursor = val_end;
                    i = val_end;
                    count += 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_secret_key(bytes: &[u8], i: usize) -> Option<usize> {
    let slice = &bytes[i..];
    for key in SECRET_KEYS {
        let len = key.len();
        if slice.len() >= len && slice[..len].eq_ignore_ascii_case(key.as_bytes()) {
            let right_ok = slice
                .get(len)
                .is_none_or(|&b| !b.is_ascii_alphanumeric() && b != b'_');
            if right_ok {
                return Some(len);
            }
        }
    }
    None
}

fn redact_home_paths(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        let prefix_len = if bytes[i..].starts_with(b"/Users/") {
            Some(7usize)
        } else if bytes[i..].starts_with(b"/home/") {
            Some(6usize)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let left_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if left_ok {
                let user_start = i + plen;
                let user_len = run_len(bytes, user_start, |b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
                });
                let user_end = user_start + user_len;
                let right_ok = user_len > 0
                    && bytes
                        .get(user_end)
                        .is_none_or(|&b| b == b'/' || !b.is_ascii_alphanumeric());
                if right_ok {
                    out.push_str(&text[cursor..i]);
                    out.push('~');
                    cursor = user_end;
                    i = user_end;
                    count += 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn is_email_local(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn redact_emails(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'@' {
            let mut local_start = i;
            while local_start > 0 && is_email_local(bytes[local_start - 1]) {
                local_start -= 1;
            }
            let mut dom_end = i + 1;
            while dom_end < bytes.len() && is_email_domain(bytes[dom_end]) {
                dom_end += 1;
            }
            // Trim trailing dots/hyphens from punctuation like `alice@example.com.`.
            while dom_end > i + 1 && matches!(bytes[dom_end - 1], b'.' | b'-') {
                dom_end -= 1;
            }
            let local = &text[local_start..i];
            let domain = &text[i + 1..dom_end];
            if !local.is_empty()
                && !local.starts_with('.')
                && !local.ends_with('.')
                && let Some((_, tld)) = domain.rsplit_once('.')
                && tld.len() >= 2
                && tld.bytes().all(|b| b.is_ascii_alphabetic())
                && domain.len() > tld.len() + 1
                && !domain.starts_with('.')
                && !domain.starts_with('-')
                && matches
                    .last()
                    .is_none_or(|&(_, prev_end)| local_start >= prev_end)
            {
                matches.push((local_start, dom_end));
                i = dom_end;
                continue;
            }
        }
        i += 1;
    }

    if matches.is_empty() {
        return 0;
    }

    let mut mapping: HashMap<String, String> = HashMap::new();
    let mut next_index = 1usize;
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end) in &matches {
        let key = text[*start..*end].to_ascii_lowercase();
        let placeholder = mapping.entry(key).or_insert_with(|| {
            let tag = format!("[EMAIL_{next_index}]");
            next_index += 1;
            tag
        });
        out.push_str(&text[cursor..*start]);
        out.push_str(placeholder);
        cursor = *end;
    }
    out.push_str(&text[cursor..]);
    *text = out;
    matches.len()
}

fn redact_non_loopback_ips(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.'))
            && let Some((end, octets)) = match_ipv4(bytes, i)
        {
            let loopback_or_zero = octets[0] == 127 || octets == [0, 0, 0, 0];
            if !loopback_or_zero {
                out.push_str(&text[cursor..i]);
                out.push_str("[REDACTED_IP]");
                cursor = end;
                count += 1;
            }
            i = end;
            continue;
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_ipv4(bytes: &[u8], start: usize) -> Option<(usize, [u8; 4])> {
    let mut pos = start;
    let mut octets = [0u8; 4];
    for (idx, slot) in octets.iter_mut().enumerate() {
        if idx > 0 {
            if bytes.get(pos) != Some(&b'.') {
                return None;
            }
            pos += 1;
        }
        let d_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - d_start < 3 {
            pos += 1;
        }
        if pos == d_start || bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        let val: u16 = std::str::from_utf8(&bytes[d_start..pos])
            .ok()?
            .parse()
            .ok()?;
        if val > 255 {
            return None;
        }
        *slot = val as u8;
    }
    if bytes
        .get(pos)
        .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'.')
    {
        return None;
    }
    Some((pos, octets))
}

fn redact_luhn_cards(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && let Some(end) = match_luhn_card(bytes, i)
        {
            out.push_str(&text[cursor..i]);
            out.push_str("[REDACTED_CARD]");
            cursor = end;
            i = end;
            count += 1;
            continue;
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_luhn_card(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    let mut digits: Vec<u8> = Vec::with_capacity(20);
    let mut prev_sep = false;

    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_digit() {
            digits.push(b - b'0');
            prev_sep = false;
            pos += 1;
            if digits.len() > 19 {
                return None;
            }
        } else if (b == b' ' || b == b'-') && !prev_sep {
            // Only consume separator if another digit immediately follows.
            if bytes.get(pos + 1).is_some_and(u8::is_ascii_digit) {
                prev_sep = true;
                pos += 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }

    if !(13..=19).contains(&digits.len()) {
        return None;
    }
    if bytes.get(pos).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }
    passes_luhn(&digits).then_some(pos)
}

fn passes_luhn(digits: &[u8]) -> bool {
    let mut sum = 0u32;
    for (idx, &d) in digits.iter().rev().enumerate() {
        let v = if idx % 2 == 1 {
            let dbl = d * 2;
            if dbl > 9 { dbl - 9 } else { dbl }
        } else {
            d
        };
        sum += u32::from(v);
    }
    sum > 0 && sum.is_multiple_of(10)
}

fn redact_phones(text: &mut String) -> usize {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut i = 0usize;
    let mut count = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'+'
            && (i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'/' | b'.' | b'_' | b'-')))
            && let Some(end) = match_intl_phone(bytes, i)
        {
            out.push_str(&text[cursor..i]);
            out.push_str("[REDACTED_PHONE]");
            cursor = end;
            i = end;
            count += 1;
            continue;
        }
        i += 1;
    }

    if count > 0 {
        out.push_str(&text[cursor..]);
        *text = out;
    }
    count
}

fn match_intl_phone(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 1;
    let first = *bytes.get(pos)?;
    if !(b'1'..=b'9').contains(&first) {
        return None;
    }
    pos += 1;
    let mut cc_digits = 1usize;
    while cc_digits < 3 && bytes.get(pos).is_some_and(u8::is_ascii_digit) {
        pos += 1;
        cc_digits += 1;
    }

    let mut total_digits = cc_digits;
    let mut groups = 0usize;
    while groups < 5 {
        let save = pos;
        if bytes
            .get(pos)
            .is_some_and(|&b| matches!(b, b' ' | b'\t' | b'.' | b'-'))
        {
            pos += 1;
        }
        let has_open_paren = bytes.get(pos) == Some(&b'(');
        if has_open_paren {
            pos += 1;
        }
        let d_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - d_start < 4 {
            pos += 1;
        }
        let d_len = pos - d_start;
        if !(2..=4).contains(&d_len) {
            pos = save;
            break;
        }
        if has_open_paren {
            if bytes.get(pos) == Some(&b')') {
                pos += 1;
            } else {
                pos = save;
                break;
            }
        }
        total_digits += d_len;
        groups += 1;
    }

    if groups < 2 || !(8..=15).contains(&total_digits) {
        return None;
    }
    if bytes.get(pos).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }
    Some(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_exact_and_near_duplicate_lines() {
        let raw = "\
# Heading\n\n\n\
The build failed because the token refresh helper returned expired claims.\n\
The build failed because the token refresh helper returned expired claims\n\
The build failed because the token refresh helper returned expired claims!\n\
Keeping this distinct line about database migrations intact.\n\
short\n\
short\n";
        let out = sanitize(raw);
        assert!(out.deduplicated_lines >= 4, "out={out:?}");
        assert_eq!(
            out.text
                .lines()
                .filter(|l| l.contains("token refresh helper"))
                .count(),
            1
        );
        assert!(out.text.contains("database migrations intact"));
        assert_eq!(out.text.lines().filter(|l| *l == "short").count(), 1);
    }

    #[test]
    fn scrubs_secrets_and_tokens() {
        let pem =
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let gh = format!("{}{}", "ghp_", "0123456789abcdefABCDEF");
        let ant = format!("{}{}", "sk-ant-", "api03-abcdefgh12345678");
        let url = "postgres://admin:superSecretPass99@db.internal:5432/prod";
        let kv = "api_key = \"super_secret_value_1234\"";
        let auth = "Authorization: Bearer tok_9876543210abcdef12345";
        let raw = format!("{pem}\n{jwt}\n{gh}\n{ant}\n{url}\n{kv}\n{auth}");
        let out = sanitize(&raw);

        assert!(!out.text.contains("MIIEowIBAAKCAQEA"));
        assert!(
            !out.text
                .contains("SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c")
        );
        assert!(!out.text.contains(&gh));
        assert!(!out.text.contains(&ant));
        assert!(!out.text.contains("superSecretPass99"));
        assert!(!out.text.contains("super_secret_value_1234"));
        assert!(!out.text.contains("tok_9876543210abcdef12345"));
        assert!(out.text.contains("[REDACTED_KEY]"));
        assert!(out.text.contains("[REDACTED_TOKEN]"));
        assert!(out.text.contains("[REDACTED_SECRET]"));
        assert!(
            out.text
                .contains("postgres://admin:[REDACTED_SECRET]@db.internal:5432/prod")
        );
        assert!(out.redactions >= 7, "redactions={}", out.redactions);
    }

    #[test]
    fn deidentifies_paths_emails_ips_cards_and_phones_while_preserving_localhost() {
        let raw = "\
Repo at /Users/alice/dev/fatfish and /home/bob/work\n\
Contact Alice@Example.com and bob@corp.io (again: alice@example.com)\n\
Dev http://127.0.0.1:8080 and 0.0.0.0 vs prod 10.24.8.19\n\
Card 4532-0151-1283-0366 and phone +45 12 34 56 78 and +1 (415) 555-2671\n";
        let out = sanitize(raw);

        assert!(out.text.contains("~/dev/fatfish"), "{}", out.text);
        assert!(out.text.contains("~/work"), "{}", out.text);
        assert!(!out.text.contains("alice"));
        assert!(!out.text.contains("bob"));
        assert!(out.text.contains("[EMAIL_1]"), "{}", out.text);
        assert!(out.text.contains("[EMAIL_2]"), "{}", out.text);
        assert_eq!(out.text.matches("[EMAIL_1]").count(), 2);
        assert!(out.text.contains("127.0.0.1:8080"), "{}", out.text);
        assert!(out.text.contains("0.0.0.0"), "{}", out.text);
        assert!(out.text.contains("[REDACTED_IP]"), "{}", out.text);
        assert!(!out.text.contains("10.24.8.19"));
        assert!(out.text.contains("[REDACTED_CARD]"), "{}", out.text);
        assert!(!out.text.contains("4532"));
        assert_eq!(out.text.matches("[REDACTED_PHONE]").count(), 2);
        assert!(!out.text.contains("555-2671"));
    }

    #[test]
    fn sanitize_context_brief_preserves_materialized_image_paths() {
        let raw = concat!(
            "fatfish context for: ui (1 item)\n",
            "- [window chrome] Email alice@example.com at /Users/alice/dev/app\n",
            "  image: /Users/alice/.cache/fatfish/views/id-1.png (800x600, image/png, expires in 15m)\n",
        );
        let out = sanitize_context_brief(raw);
        assert!(out.text.contains("[EMAIL_1]"));
        assert!(out.text.contains("~/dev/app"));
        assert!(
            out.text
                .contains("  image: /Users/alice/.cache/fatfish/views/id-1.png"),
            "{}",
            out.text
        );
    }
}
