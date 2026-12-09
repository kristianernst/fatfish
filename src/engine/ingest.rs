//! One ingest line (schema v1): `v`, `feeder`, `text`, and an
//! optional `ref` and `locator`, at the top level or inside `item`, not both.
//! A git, shell, transcript, codex or cursor line may also carry `captured` at
//! the top level: a backfilled item keeps the time it happened. A line
//! with `gap: true` and only `v` and `feeder` records a coverage gap.

use serde_json::{Map, Value};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::ids::Feeder;

const MAX_TEXT_BYTES: usize = 32 * 1024;

/// An agent item's own ref (commit SHA, note id) and repo basename, for display
/// only. It rides in the encrypted envelope, so forget and expire take it too.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Item {
    reference: Option<String>,
    locator: Option<String>,
}

/// Why a ref, locator or `captured` time is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Issue {
    TooLong,
    Empty,
    Control,
    Dots,
    Path,
    /// Not an RFC 3339 time in UTC (`Z`).
    Time,
    Future,
    /// Already past the text retention.
    Expired,
}

impl Issue {
    /// A ref (200 bytes) or, with `locator`, a locator (512 bytes, a basename).
    pub fn of(value: &str, locator: bool) -> Option<Self> {
        let path = value.contains(['/', '\\']);
        match value {
            _ if value.len() > if locator { 512 } else { 200 } => Some(Self::TooLong),
            "" => Some(Self::Empty),
            _ if value.contains(char::is_control) => Some(Self::Control),
            "." | ".." if locator => Some(Self::Dots),
            _ if locator && path => Some(Self::Path),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::TooLong => "field_too_long",
            _ => "field_invalid",
        }
    }
}

impl Item {
    /// Over a cap is refused, never truncated. Neither may be empty or hold a
    /// control character (C0, DEL, C1); a locator is a basename only.
    pub fn new(reference: Option<&str>, locator: Option<&str>) -> Result<Self, &'static str> {
        let issues = [
            reference.and_then(|r| Issue::of(r, false)),
            locator.and_then(|l| Issue::of(l, true)),
        ];
        if issues.contains(&Some(Issue::TooLong)) {
            return Err("field_too_long");
        }
        if let Some(issue) = issues.into_iter().flatten().next() {
            return Err(issue.code());
        }
        Ok(Self {
            reference: reference.map(str::to_owned),
            locator: locator.map(str::to_owned),
        })
    }

    pub fn reference(&self) -> Option<&str> {
        self.reference.as_deref()
    }

    pub fn locator(&self) -> Option<&str> {
        self.locator.as_deref()
    }

    pub(crate) fn json(&self) -> Option<Value> {
        let mut item = Map::new();
        if let Some(reference) = &self.reference {
            item.insert("ref".into(), reference.as_str().into());
        }
        if let Some(locator) = &self.locator {
            item.insert("locator".into(), locator.as_str().into());
        }
        (!item.is_empty()).then_some(item.into())
    }
}

/// Why a line was refused: its v1 code and, for `field_invalid` and
/// `field_too_long`, the field (`ref`, `item.locator`, `item`, ...) and why.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reject {
    pub code: &'static str,
    pub field: Option<(&'static str, Issue)>,
}

impl From<&'static str> for Reject {
    fn from(code: &'static str) -> Self {
        Self { code, field: None }
    }
}

/// An item to store, or a coverage gap for one feeder.
pub enum Ingested {
    Item(Line),
    Gap(Feeder),
}

#[derive(Eq, PartialEq)]
pub struct Line {
    pub(super) feeder: Feeder,
    pub(super) text: Zeroizing<String>,
    pub(super) item: Item,
    /// When a backfilled commit happened; the engine checks it against its clock.
    pub(super) captured: Option<OffsetDateTime>,
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("feeder", &self.feeder)
            .field("text_len", &self.text.len())
            .field("item", &self.item)
            .field("captured", &self.captured)
            .finish()
    }
}

impl Line {
    /// One stdin line; the error is its rejection code.
    pub fn parse(raw: &[u8]) -> Result<Ingested, Reject> {
        let Ok(Value::Object(mut line)) = serde_json::from_slice(raw) else {
            return Err("invalid_json".into());
        };
        if line.contains_key("gap") {
            return gap_line(line);
        }
        let item = match line.remove("item") {
            None => None,
            Some(Value::Object(item)) => Some(item),
            Some(_) => return Err("invalid_json".into()),
        };
        let known = |map: &Map<String, Value>, keys: &[&str]| {
            map.keys().all(|k| keys.contains(&k.as_str()))
        };
        let top = if item.is_some() {
            &["v", "feeder", "text", "captured"][..]
        } else {
            &["v", "feeder", "text", "captured", "ref", "locator"]
        };
        if !known(&line, top)
            || item
                .as_ref()
                .is_some_and(|item| !known(item, &["ref", "locator"]))
        {
            return Err("unknown_field".into());
        }
        if line.get("v") != Some(&Value::from(1)) {
            return Err("unsupported_version".into());
        }
        let Some(feeder) = line
            .get("feeder")
            .and_then(Value::as_str)
            .and_then(Feeder::parse)
        else {
            return Err("unknown_feeder".into());
        };
        // RFC 3339 in UTC, as the contract writes times; notes and windows are stored now.
        let captured = match line.get("captured") {
            None => None,
            Some(_) if matches!(feeder, Feeder::Note | Feeder::Window) => {
                return Err("unknown_field".into());
            }
            Some(Value::String(at)) => match OffsetDateTime::parse(at, &Rfc3339) {
                Ok(at_utc) if at.ends_with('Z') && at.as_bytes()[10] == b'T' => Some(at_utc),
                _ => {
                    return Err(Reject {
                        code: "field_invalid",
                        field: Some(("captured", Issue::Time)),
                    });
                }
            },
            Some(_) => return Err("invalid_json".into()),
        };
        let text = match line.remove("text") {
            Some(Value::String(text)) => Zeroizing::new(text),
            None => return Err("empty_text".into()),
            Some(_) => return Err("invalid_json".into()),
        };
        // An item holds at least one of ref and locator.
        if item.as_ref().is_some_and(Map::is_empty) {
            return Err(Reject {
                code: "field_invalid",
                field: Some(("item", Issue::Empty)),
            });
        }
        let fields = item.as_ref().unwrap_or(&line);
        let field = |name| match fields.get(name) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.as_str())),
            Some(_) => Err(Reject::from("invalid_json")),
        };
        let line =
            Self::new(feeder, text, field("ref")?, field("locator")?).map_err(|mut reject| {
                if item.is_some() {
                    reject.field = reject.field.map(|(name, issue)| match name {
                        "ref" => ("item.ref", issue),
                        "locator" => ("item.locator", issue),
                        other => (other, issue),
                    });
                }
                reject
            })?;
        Ok(Ingested::Item(Self { captured, ..line }))
    }

    /// A line from flags (`--feeder note --text`), checked like a stdin line.
    pub fn new(
        feeder: Feeder,
        text: Zeroizing<String>,
        reference: Option<&str>,
        locator: Option<&str>,
    ) -> Result<Self, Reject> {
        if text.is_empty() {
            return Err("empty_text".into());
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err("text_too_large".into());
        }
        if text.as_bytes().contains(&0) {
            return Err(Reject {
                code: "field_invalid",
                field: Some(("text", Issue::Control)),
            });
        }
        let item = Item::new(reference, locator).map_err(|code| {
            // The field Item::new refused, by the same rules.
            let fields = [("ref", reference, false), ("locator", locator, true)];
            let field = fields.into_iter().find_map(|(name, value, locator)| {
                let issue = Issue::of(value?, locator)?;
                (issue.code() == code).then_some((name, issue))
            });
            Reject { code, field }
        })?;
        if [Some(text.as_str()), reference, locator]
            .into_iter()
            .flatten()
            .any(looks_secret)
        {
            return Err("secret_detected".into());
        }
        Ok(Self {
            feeder,
            text,
            item,
            captured: None,
        })
    }

    /// A line from an in-process feeder with an optional UTC `captured` time,
    /// validated by the exact same rules and secret gate as `Line::parse` without
    /// a JSON round-trip.
    pub fn with_captured(
        feeder: Feeder,
        text: Zeroizing<String>,
        reference: Option<&str>,
        locator: Option<&str>,
        captured: Option<OffsetDateTime>,
    ) -> Result<Self, Reject> {
        if captured.is_some() && matches!(feeder, Feeder::Note | Feeder::Window) {
            return Err("unknown_field".into());
        }
        let line = Self::new(feeder, text, reference, locator)?;
        let captured = captured.map(|at| at.to_offset(UtcOffset::UTC));
        Ok(Self { captured, ..line })
    }

    pub fn feeder(&self) -> Feeder {
        self.feeder
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn reference(&self) -> Option<&str> {
        self.item.reference()
    }

    pub fn locator(&self) -> Option<&str> {
        self.item.locator()
    }

    pub fn captured(&self) -> Option<OffsetDateTime> {
        self.captured
    }

    /// Approximate serialized size for batch capacity reservation.
    pub(super) fn approx_bytes(&self) -> usize {
        self.text
            .len()
            .saturating_add(self.item.reference().map_or(0, str::len))
            .saturating_add(self.item.locator().map_or(0, str::len))
            .saturating_add(64)
    }
}

fn gap_line(mut line: Map<String, Value>) -> Result<Ingested, Reject> {
    if line.remove("gap") != Some(Value::Bool(true)) {
        return Err("invalid_json".into());
    }
    if line.keys().any(|key| key != "v" && key != "feeder") {
        return Err("unknown_field".into());
    }
    if line.get("v") != Some(&Value::from(1)) {
        return Err("unsupported_version".into());
    }
    // Shell, transcript and codex feeders record no gaps.
    match line
        .get("feeder")
        .and_then(Value::as_str)
        .and_then(Feeder::parse)
    {
        Some(feeder @ (Feeder::Git | Feeder::Note | Feeder::Window)) => Ok(Ingested::Gap(feeder)),
        _ => Err("unknown_feeder".into()),
    }
}

/// The plan's secret gate: such a line is rejected, never redacted.
pub fn looks_secret(text: &str) -> bool {
    if looks_secret_scan(text) {
        return true;
    }
    if !text.is_ascii() && text.chars().any(is_zero_width) {
        let stripped = Zeroizing::new(
            text.chars()
                .filter(|c| !is_zero_width(*c))
                .collect::<String>(),
        );
        return looks_secret_scan(&stripped);
    }
    false
}

fn is_zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    )
}

fn looks_secret_scan(text: &str) -> bool {
    let bytes = text.as_bytes();
    // Single-pass byte presence mask lets benign strings (refs, locators, plain prose)
    // skip pattern families whose mandatory trigger bytes are absent.
    let (
        mut has_under,
        mut has_dash,
        mut has_dot,
        mut has_upper_a,
        mut has_b,
        mut has_colon,
        mut has_eq,
        mut has_at,
    ) = (false, false, false, false, false, false, false, false);
    for &b in bytes {
        match b {
            b'_' => has_under = true,
            b'-' => has_dash = true,
            b'.' => has_dot = true,
            b'A' => has_upper_a = true,
            b'b' | b'B' => has_b = true,
            b':' => has_colon = true,
            b'=' => has_eq = true,
            b'@' => has_at = true,
            _ => {}
        }
    }
    let after = |prefix: &'static str| {
        text.match_indices(prefix)
            .map(move |(i, _)| i + prefix.len())
    };
    let after_bounded = |prefix: &'static str| {
        text.match_indices(prefix).filter_map(move |(i, _)| {
            (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()).then_some(i + prefix.len())
        })
    };
    let run = |from: usize, ok: fn(&u8) -> bool| bytes[from..].iter().take_while(|b| ok(b)).count();
    let key = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-';
    let b64url = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-';
    let google_tok = |b: &u8| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-');

    if has_under {
        const UNDER_PREFIXES: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
        if UNDER_PREFIXES
            .iter()
            .any(|prefix| after_bounded(prefix).any(|i| run(i, key) >= 1))
            || after_bounded("sk_live_").any(|i| run(i, key) >= 16)
            || after_bounded("rk_live_").any(|i| run(i, key) >= 16)
            || after_bounded("whsec_").any(|i| run(i, key) >= 16)
            || after_bounded("hf_").any(|i| run(i, u8::is_ascii_alphanumeric) >= 30)
            || after_bounded("dop_v1_").any(|i| run(i, u8::is_ascii_hexdigit) >= 32)
            || after_bounded("sbp_").any(|i| run(i, u8::is_ascii_hexdigit) >= 32)
            || after_bounded("shpat_").any(|i| run(i, u8::is_ascii_hexdigit) >= 24)
            || after_bounded("shpca_").any(|i| run(i, u8::is_ascii_hexdigit) >= 24)
            || after_bounded("npm_").any(|i| run(i, u8::is_ascii_alphanumeric) >= 12)
        {
            return true;
        }
    }

    if has_dash {
        const DASH_PREFIXES: &[&str] = &["sk-ant-", "xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"];
        let has_pem_private_key = after("-----BEGIN ").any(|i| {
            let rest = &text[i..];
            let end = rest
                .find("-----")
                .or_else(|| rest.find('\n'))
                .unwrap_or(rest.len());
            let label = &rest[..end];
            label
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ' || b == b'-')
                && label.contains("PRIVATE KEY")
        });
        if DASH_PREFIXES
            .iter()
            .any(|prefix| after_bounded(prefix).any(|i| run(i, key) >= 1))
            || after_bounded("sk-").any(|i| run(i, key) >= 20)
            || after_bounded("xapp-").any(|i| run(i, key) >= 16)
            || after_bounded("xoxe-").any(|i| run(i, key) >= 16)
            || (has_upper_a
                && after_bounded("AGE-SECRET-KEY-1")
                    .any(|i| run(i, |b| b.is_ascii_uppercase() || b.is_ascii_digit()) >= 30))
            || has_pem_private_key
            || after_bounded("glpat-").any(|i| run(i, key) >= 8)
            || after_bounded("pypi-").any(|i| run(i, key) >= 12)
            || has_cli_user_pass(text)
        {
            return true;
        }
    }

    if has_dot {
        let is_jwt = after("eyJ").any(|i| {
            let h = run(i, b64url);
            if h < 7 || bytes.get(i + h) != Some(&b'.') {
                return false;
            }
            let p_start = i + h + 1;
            let p = run(p_start, b64url);
            if p < 8 || bytes.get(p_start + p) != Some(&b'.') {
                return false;
            }
            let s_start = p_start + p + 1;
            run(s_start, b64url) >= 8
        });
        if is_jwt
            || after_bounded("ya29.").any(|i| run(i, google_tok) >= 20)
            || after_bounded("hvs.").any(|i| run(i, key) >= 20)
        {
            return true;
        }
    }

    if has_upper_a
        && (after_bounded("AKIA")
            .any(|i| run(i, |b| b.is_ascii_digit() || b.is_ascii_uppercase()) >= 16)
            || after_bounded("ASIA")
                .any(|i| run(i, |b| b.is_ascii_digit() || b.is_ascii_uppercase()) >= 16)
            || after_bounded("AIza").any(|i| run(i, key) >= 35))
    {
        return true;
    }

    (has_b && bytes.len() >= 26 && has_http_auth_secret(text))
        || (has_colon && has_at && has_url_credentials(text))
        || has_aws_secret_key(text)
        || ((has_colon || has_eq) && has_kv_secret(text))
}

/// Catches case-insensitive `Bearer` and `Basic` auth tokens separated by one or more
/// spaces/tabs, while avoiding benign prose referencing camelCase identifiers.
fn has_http_auth_secret(text: &str) -> bool {
    let bytes = text.as_bytes();
    let is_token_byte = |b: u8| {
        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
    };
    let mut i = 0;
    while i < bytes.len() {
        let scheme = if bytes[i..].len() >= 6 && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer") {
            Some((6usize, true))
        } else if bytes[i..].len() >= 5 && bytes[i..i + 5].eq_ignore_ascii_case(b"basic") {
            Some((5usize, false))
        } else {
            None
        };
        if let Some((len, is_bearer)) = scheme
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i + len;
            let ws_start = j;
            while j < bytes.len() {
                if matches!(bytes[j], b' ' | b'\t') {
                    j += 1;
                } else if bytes[j..].starts_with("\u{00A0}".as_bytes()) {
                    j += 2;
                } else {
                    break;
                }
            }
            if j > ws_start {
                let tok_start = j;
                while j < bytes.len() && is_token_byte(bytes[j]) {
                    j += 1;
                }
                let tok = &text[tok_start..j];
                if tok.len() >= 20 {
                    let in_auth_header = preceded_by_authorization_header(text, i);
                    let has_digit = tok.bytes().any(|b| b.is_ascii_digit());
                    if is_bearer {
                        let has_punct = tok.bytes().any(|b| !b.is_ascii_alphanumeric());
                        if in_auth_header || has_digit || has_punct || !is_camel_identifier(tok) {
                            return true;
                        }
                    } else {
                        let has_b64_sym = tok.bytes().any(|b| matches!(b, b'+' | b'/' | b'='));
                        if in_auth_header || has_digit || has_b64_sym {
                            return true;
                        }
                    }
                }
            }
            i += len;
            continue;
        }
        i += 1;
    }
    false
}

fn preceded_by_authorization_header(text: &str, scheme_idx: usize) -> bool {
    let line_start = text[..scheme_idx].rfind('\n').map_or(0, |p| p + 1);
    let prefix = text[line_start..scheme_idx].trim_end_matches([' ', '\t', '"', '\'']);
    let Some(before_colon) = prefix.strip_suffix(':') else {
        return false;
    };
    let header_name = before_colon.trim_end_matches([' ', '\t', '"', '\'']);
    header_name
        .get(header_name.len().saturating_sub(13)..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case("authorization"))
        && (header_name.len() == 13
            || !header_name.as_bytes()[header_name.len() - 14].is_ascii_alphanumeric())
}

/// True for pure-letter camelCase or PascalCase code identifiers like
/// `authenticationMiddlewareHandlerFactory`, so prose after `Bearer` is not flagged.
fn is_camel_identifier(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    if !bytes.iter().all(u8::is_ascii_alphabetic) {
        return false;
    }
    let has_upper = bytes.iter().any(u8::is_ascii_uppercase);
    let has_lower = bytes.iter().any(u8::is_ascii_lowercase);
    if !has_upper || !has_lower {
        return false;
    }
    let mut lower_run = 0usize;
    let mut saw_upper = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if b.is_ascii_uppercase() {
            // Consecutive capitals or trailing capital look token-like, not camelCase.
            if idx + 1 >= bytes.len() || !bytes[idx + 1].is_ascii_lowercase() {
                return false;
            }
            if saw_upper && lower_run < 2 {
                return false;
            }
            saw_upper = true;
            lower_run = 0;
        } else {
            lower_run += 1;
        }
    }
    lower_run >= 2
}

/// Catches `scheme://user:password@host` URLs (including empty-user `redis://:pass@host`).
fn has_url_credentials(text: &str) -> bool {
    let bytes = text.as_bytes();
    for (idx, _) in text.match_indices("://") {
        let mut s = idx;
        while s > 0
            && (bytes[s - 1].is_ascii_alphanumeric() || matches!(bytes[s - 1], b'+' | b'-' | b'.'))
        {
            s -= 1;
        }
        let scheme = &bytes[s..idx];
        if scheme.len() < 2 || !scheme[0].is_ascii_alphabetic() {
            continue;
        }
        let after = &text[idx + 3..];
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
        let Some((userinfo, host)) = authority.rsplit_once('@') else {
            continue;
        };
        if host.is_empty() || host.starts_with('@') {
            continue;
        }
        let Some((_user, pass)) = userinfo.split_once(':') else {
            continue;
        };
        if pass.is_empty() || is_env_var_ref(pass) || (pass.starts_with('<') && pass.ends_with('>'))
        {
            continue;
        }
        return true;
    }
    false
}

/// Catches `-u user:pass`, `--user user:pass`, and `--user=user:pass` CLI credentials.
fn has_cli_user_pass(text: &str) -> bool {
    if !text.contains("-u") {
        return false;
    }
    for line in text.lines() {
        if !line.contains("-u") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (idx, &tok) in tokens.iter().enumerate() {
            let candidate = if tok == "-u" || tok == "--user" {
                tokens.get(idx + 1).copied()
            } else {
                tok.strip_prefix("--user=")
            };
            let Some(raw) = candidate else {
                continue;
            };
            let trimmed = raw.trim_matches(|c| matches!(c, '"' | '\''));
            let Some((user, pass)) = trimmed.split_once(':') else {
                continue;
            };
            if user.is_empty()
                || pass.len() < 6
                || user == pass
                || pass.bytes().all(|b| b.is_ascii_digit())
                || is_env_var_ref(pass)
            {
                continue;
            }
            if is_secret_kv_value(pass, false, '=') {
                return true;
            }
        }
    }
    false
}

/// Catches 40-char AWS secret access key shapes (and 40..=44 base64 secret tokens)
/// without flagging normal filesystem paths or CamelCase module paths.
fn has_aws_secret_key(text: &str) -> bool {
    if text.len() < 40 {
        return false;
    }
    for line in text.lines() {
        if line.len() < 40 {
            continue;
        }
        let mut has_context: Option<bool> = None;
        for raw in line.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}'
                )
        }) {
            let tok = raw.rsplit_once('=').map_or(raw, |(_, v)| v);
            let tok = tok.trim_matches(|c| matches!(c, '"' | '\''));
            if !(40..=44).contains(&tok.len()) {
                continue;
            }
            if tok.starts_with('/') || tok.ends_with('/') || tok.contains("//") {
                continue;
            }
            let body = tok.trim_end_matches('=');
            if tok.len() - body.len() > 2 {
                continue;
            }
            if !body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
            {
                continue;
            }
            let has_upper = body.bytes().any(|b| b.is_ascii_uppercase());
            let has_lower = body.bytes().any(|b| b.is_ascii_lowercase());
            let has_digit = body.bytes().any(|b| b.is_ascii_digit());
            let has_plus = body.bytes().any(|b| b == b'+');
            let has_slash = body.bytes().any(|b| b == b'/');
            if !(has_upper && has_lower && has_digit && (has_plus || has_slash)) {
                continue;
            }
            let mut seen = [false; 128];
            let mut unique = 0usize;
            for b in body.bytes() {
                if !seen[b as usize] {
                    seen[b as usize] = true;
                    unique += 1;
                }
            }
            if unique < 18 {
                continue;
            }
            if has_plus
                || *has_context.get_or_insert_with(|| {
                    let lower = line.to_ascii_lowercase();
                    lower.contains("aws") || lower.contains("secret")
                })
                || has_random_case_segment(body)
            {
                return true;
            }
        }
    }
    false
}

/// Distinguishes high-entropy base64 segments (e.g. `wJalrXUtnFEMI`, `bPxRfiCY...`)
/// from structured CamelCase path segments (e.g. `ServiceV2/Handlers/AuthControllerV3`).
fn has_random_case_segment(body: &str) -> bool {
    body.split('/').any(|seg| {
        let bytes = seg.as_bytes();
        let has_lower = bytes.iter().any(u8::is_ascii_lowercase);
        let has_consec_upper = bytes
            .windows(2)
            .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase());
        let has_isolated_lower = bytes.windows(3).any(|w| {
            (w[0].is_ascii_uppercase() || w[0].is_ascii_digit())
                && w[1].is_ascii_lowercase()
                && (w[2].is_ascii_uppercase() || w[2].is_ascii_digit())
        });
        (has_lower && has_consec_upper) || has_isolated_lower
    })
}

/// Catches `.env`, shell, YAML, JSON, and TOML key-value secret assignments
/// (`KEY=secret`, `password: secret`, `"api_key": "..."`, `aws_secret_access_key = ...`).
fn has_kv_secret(text: &str) -> bool {
    for line in text.lines() {
        let bytes = line.as_bytes();
        for (sep_idx, &sep_byte) in bytes.iter().enumerate() {
            if sep_byte != b'=' && sep_byte != b':' {
                continue;
            }
            if sep_byte == b'=' {
                let prev = sep_idx.checked_sub(1).map(|p| bytes[p]);
                let next = bytes.get(sep_idx + 1).copied();
                if matches!(prev, Some(b'=' | b'!' | b'<' | b'>'))
                    || matches!(next, Some(b'=' | b'>'))
                {
                    continue;
                }
            } else {
                let prev = sep_idx.checked_sub(1).map(|p| bytes[p]);
                let next = bytes.get(sep_idx + 1).copied();
                if prev == Some(b':') || next == Some(b':') || bytes[sep_idx..].starts_with(b"://")
                {
                    continue;
                }
            }
            let Some(raw_key) = extract_key_before(line, sep_idx) else {
                continue;
            };
            let sep = sep_byte as char;
            if !is_secret_kv_name(raw_key, sep) {
                continue;
            }
            let rhs = line[sep_idx + 1..].trim_start_matches([' ', '\t']);
            let (val, quoted, rest) = extract_value_after(rhs);
            if sep == ':' && !quoted && !unquoted_colon_value_looks_secret(val, rest) {
                continue;
            }
            if is_secret_kv_value(val, quoted, sep) {
                return true;
            }
        }
    }
    false
}

fn extract_key_before(line: &str, sep_idx: usize) -> Option<&str> {
    let left = line[..sep_idx].trim_end_matches([' ', '\t']);
    if left.is_empty() {
        return None;
    }
    let bytes = left.as_bytes();
    let last = *bytes.last()?;
    if last == b'"' || last == b'\'' {
        let inner = &left[..left.len() - 1];
        let open = inner.rfind(last as char)?;
        let key = &inner[open + 1..];
        return is_valid_key_token(key).then_some(key);
    }
    let mut start = left.len();
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            start -= 1;
        } else {
            break;
        }
    }
    let key = &left[start..];
    is_valid_key_token(key).then_some(key)
}

fn is_valid_key_token(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn extract_value_after(rhs: &str) -> (&str, bool, &str) {
    let bytes = rhs.as_bytes();
    if let Some(&quote) = bytes.first().filter(|b| matches!(b, b'"' | b'\'')) {
        let mut i = 1;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                return (&rhs[1..i], true, &rhs[i + 1..]);
            }
            i += 1;
        }
        return (&rhs[1..], true, "");
    }
    if rhs.starts_with("${")
        && let Some(close) = rhs.find('}')
    {
        return (&rhs[..=close], false, &rhs[close + 1..]);
    }
    if rhs.starts_with("$(")
        && let Some(close) = rhs.find(')')
    {
        return (&rhs[..=close], false, &rhs[close + 1..]);
    }
    if let Some(close_ch) = match bytes.first() {
        Some(b'{') => Some('}'),
        Some(b'[') => Some(']'),
        _ => None,
    } && let Some(close) = rhs.find(close_ch)
        && !rhs[..close].contains(char::is_whitespace)
    {
        return (&rhs[..=close], false, &rhs[close + 1..]);
    }
    let end = rhs
        .find(|c: char| c.is_whitespace() || matches!(c, '#' | ',' | ';' | '}' | ']'))
        .unwrap_or(rhs.len());
    (&rhs[..end], false, &rhs[end..])
}

/// For unquoted `key: value`, distinguishes YAML/config values (`password: hunter2hunter2`)
/// from natural-language prose (`password: authentication failed when rotating`).
fn unquoted_colon_value_looks_secret(val: &str, rest: &str) -> bool {
    let trailing = rest.trim_start_matches([' ', '\t']);
    let at_value_end = trailing.is_empty() || trailing.starts_with(['#', ',', ';', '}', ']']);
    if at_value_end {
        return true;
    }
    val.bytes().any(|b| {
        b.is_ascii_digit()
            || matches!(
                b,
                b'_' | b'-' | b'$' | b'!' | b'@' | b'%' | b'^' | b'&' | b'*' | b'+' | b'/' | b'='
            )
    })
}

fn is_secret_kv_name(raw_name: &str, sep: char) -> bool {
    // Bare `KEY=...` matches all-caps env style only, avoiding prose/JSON `"key": "..."`.
    if raw_name == "KEY" && sep == '=' {
        return true;
    }
    let normalized: String = raw_name
        .bytes()
        .map(|b| {
            if b == b'-' {
                '_'
            } else {
                (b as char).to_ascii_uppercase()
            }
        })
        .collect();
    if matches!(
        normalized.as_str(),
        "PGPASSWORD"
            | "MYSQL_PWD"
            | "DATABASE_URL"
            | "REDIS_URL"
            | "MONGO_URI"
            | "MONGODB_URI"
            | "SECRETKEY"
            | "PRIVATEKEY"
            | "AUTHTOKEN"
            | "ACCESSKEY"
            | "APISECRET"
            | "CLIENTSECRET"
    ) {
        return true;
    }
    let segs: Vec<&str> = normalized.split('_').filter(|s| !s.is_empty()).collect();
    if segs.iter().any(|seg| {
        matches!(
            *seg,
            "SECRET"
                | "PASSWORD"
                | "PASSWD"
                | "PWD"
                | "TOKEN"
                | "APIKEY"
                | "PASSPHRASE"
                | "CREDENTIAL"
                | "CREDENTIALS"
                | "BEARER"
        )
    }) {
        return true;
    }
    if segs.len() >= 2 && segs.contains(&"PASS") {
        return true;
    }
    if normalized.ends_with("_KEY")
        && segs.iter().any(|seg| {
            matches!(
                *seg,
                "API"
                    | "ACCESS"
                    | "PRIVATE"
                    | "SIGNING"
                    | "MASTER"
                    | "ENCRYPTION"
                    | "AUTH"
                    | "JWT"
                    | "OPENAI"
                    | "ANTHROPIC"
                    | "STRIPE"
                    | "GITHUB"
                    | "AWS"
                    | "SSH"
                    | "GPG"
                    | "PGP"
                    | "CLIENT"
                    | "WEBHOOK"
                    | "SESSION"
                    | "SERVICE"
                    | "DEPLOY"
                    | "LICENSE"
                    | "CLOUDFLARE"
                    | "GEMINI"
                    | "HF"
            )
        })
    {
        return true;
    }
    false
}

/// True for unexpanded shell variable references like `$API_KEY`, `${DB_PASS}`, or `$(...)`.
fn is_env_var_ref(val: &str) -> bool {
    if let Some(inner) = val.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        return !inner.is_empty()
            && inner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    }
    if val.starts_with("$(") && val.ends_with(')') {
        return true;
    }
    if let Some(rest) = val.strip_prefix('$') {
        return !rest.is_empty()
            && (rest.as_bytes()[0].is_ascii_uppercase() || rest.as_bytes()[0] == b'_')
            && rest
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    }
    false
}

/// True for unquoted code call expressions such as `os.getenv("API_KEY")` or `get_secret()`.
fn looks_like_code_call(val: &str) -> bool {
    let Some(body) = val.strip_suffix(')') else {
        return false;
    };
    let Some((callee, args)) = body.split_once('(') else {
        return false;
    };
    if callee.is_empty()
        || !callee.as_bytes()[0].is_ascii_alphabetic() && callee.as_bytes()[0] != b'_'
        || !callee
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    {
        return false;
    }
    let args = args.trim();
    if args.is_empty() || callee.contains('.') {
        return true;
    }
    (args.starts_with('"') && args.ends_with('"'))
        || (args.starts_with('\'') && args.ends_with('\''))
        || (args.as_bytes()[0].is_ascii_alphabetic()
            && args
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.')))
}

fn is_secret_kv_value(val: &str, quoted: bool, sep: char) -> bool {
    if val.len() < 6 {
        return false;
    }
    let first = val.as_bytes()[0];
    if val.bytes().all(|b| b == first) {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "changeme"
            | "placeholder"
            | "redacted"
            | "example"
            | "undefined"
            | "default"
            | "disabled"
            | "enabled"
            | "replace_me"
            | "insert_here"
            | "your_key"
            | "your_token"
            | "your_secret"
            | "your_password"
    ) {
        return false;
    }
    if !quoted {
        if is_env_var_ref(val)
            || (val.starts_with('<') && val.ends_with('>'))
            || (val.starts_with('{') && val.ends_with('}'))
            || (val.starts_with('[') && val.ends_with(']'))
            || val.contains("::")
            || val.contains("->")
            || looks_like_code_call(val)
            || val.starts_with("process.env.")
            || val.starts_with("std.env.")
            || val.starts_with("self.")
            || val.starts_with("this.")
            || val.starts_with("config.")
            || val.starts_with("settings.")
        {
            return false;
        }
        if sep == ':'
            && (matches!(
                lower.as_str(),
                "string"
                    | "number"
                    | "boolean"
                    | "object"
                    | "bigint"
                    | "symbol"
                    | "required"
                    | "optional"
                    | "unknown"
                    | "missing"
                    | "invalid"
                    | "not_set"
            ) || (val.contains('<') && val.ends_with('>')))
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
#[path = "tests/ingest_batch.rs"]
mod batch_tests;

#[cfg(test)]
mod tests {
    use zeroize::Zeroizing;

    use super::{Issue, Line, looks_secret};
    use crate::ids::Feeder;

    #[test]
    fn looks_secret_catches_github_user_refresh_and_bearer_tokens() {
        assert!(looks_secret("token ghu_1234567890abcdef"));
        assert!(looks_secret("refresh ghr_1234567890abcdef"));
        assert!(looks_secret("Authorization: Bearer abcdefghij0123456789"));
        assert!(looks_secret(
            "Authorization: bearer abcdefghij0123456789xyz"
        ));
        // Below 20-byte non-whitespace threshold stays allowed.
        assert!(!looks_secret("Authorization: Bearer 1234567890123456789"));
        assert!(!looks_secret("Authorization: bearer short token here"));
        assert!(!looks_secret("The Bearer of good news arrived today"));
    }

    #[test]
    fn looks_secret_matches_secret_probe_corpus() {
        let must_reject = [
            ["FAKE openai project key sk", "-proj-AbCdEfGhIjKlMnOpQrStUvWx_yz0123456789-AbCdEfGhIjKlMnOpQrStUvWx"].concat(),
            ["FAKE openai svc key sk", "-svcacct-AbCdEfGhIjKl_MnOpQrStUvWxyz0123456789ABCDEFG"].concat(),
            ["FAKE legacy openai key sk", "-AbCdEfGhIjKlMnOpQrStUvWxyz0123456789ABCDEFGHIJKL"].concat(),
            ["FAKE stripe sk_live", "_FAKEFAKEFAKEFAKEFAKEFAKE00"].concat(),
            ["FAKE hf token hf", "_FAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKEFA"].concat(),
            ["FAKE slack app xapp", "-1-A0000000000-0000000000000-fakefakefakefakefakefakefakefakefakefakefakefakefakefakefakefake"].concat(),
            "FAKE Authorization: Bearer  FAKEFAKEFAKEFAKEFAKEFAKEFAKE (two spaces)".to_owned(),
            "FAKE Authorization: Basic RkFLRVVTRVI6RkFLRVBBU1NXT1JERkFLRQ==".to_owned(),
            "FAKE password: hunter2hunter2hunter2".to_owned(),
            "FAKE aws secret wJalrXUtnFEMI/K7MDENG/bPxRfiCYFAKEFAKEKEY".to_owned(),
            "FAKE curl -u fakeuser:FAKEPASSWORDfake1234 https://example.invalid".to_owned(),
            ["FAKE google oauth ya29", ".a0FAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKE"].concat(),
            "FAKE db url postgres://fakeuser:FAKEPASSWORD1234@db.example.invalid:5432/app".to_owned(),
        ];
        for sample in &must_reject {
            assert!(
                looks_secret(sample),
                "expected secret_detected for: {sample}"
            );
        }

        let must_allow = [
            "benign: compare the highs_and_lows table with last week",
            "benign: he laughs_ a lot in the meeting notes",
            "benign: use the Bearer authenticationMiddlewareHandlerFactory class here",
        ];
        for sample in must_allow {
            assert!(
                !looks_secret(sample),
                "false positive on benign line: {sample}"
            );
        }
    }

    #[test]
    fn looks_secret_catches_expanded_credentials_and_avoids_benign_code() {
        let secrets = [
            ["sk", "-admin-AbCdEfGhIjKlMnOpQrStUvWx0123456789"].concat(),
            ["sk", "-org-AbCdEfGhIjKlMnOpQrStUvWx0123456789"].concat(),
            ["rk_live", "_FAKEFAKEFAKEFAKEFAKEFAKE00"].concat(),
            ["whsec", "_FAKEFAKEFAKEFAKEFAKEFAKE00"].concat(),
            ["xoxe", "-1-FAKEFAKEFAKEFAKEFAKEFAKE"].concat(),
            "-----BEGIN PKCS8 PRIVATE KEY-----".to_owned(),
            "-----BEGIN ED25519 PRIVATE KEY-----".to_owned(),
            "PGPASSWORD=fake_pg_secret_99".to_owned(),
            "MYSQL_PWD=fake_mysql_secret_99".to_owned(),
            "DATABASE_URL=postgres://fakeuser:fakepass@db.example.invalid/app".to_owned(),
            "DATABASE_URL=fake_connection_secret_value".to_owned(),
            "redis://:fake_redis_secret@127.0.0.1:6379/0".to_owned(),
            r#"{"api_key": "fake_json_secret_value_123"}"#.to_owned(),
            r#"aws_secret_access_key = "fake_toml_secret_value_123""#.to_owned(),
            "PASSWORD=$up3rS3cret!".to_owned(),
            "PASSWORD=my(secret)pass".to_owned(),
            "PASSWORD=(hunter2)pass!".to_owned(),
            "PASSWORD=$2b$10$fakefakefakefakefakefakefake".to_owned(),
            r#"docker run -e API_TOKEN="my fake secret value""#.to_owned(),
            "Authorization:\tBearer\tFAKEFAKEFAKEFAKEFAKEFAKEFAKE".to_owned(),
            ["sk", "-\u{200B}proj-AbCdEfGhIjKlMnOpQrStUvWx0123456789"].concat(),
        ];
        for sample in &secrets {
            assert!(looks_secret(sample), "missed secret sample: {sample}");
        }

        let benign = [
            "throughs_ and coughs_ in notes",
            "task-manager-configuration-file",
            "disk-partition-manager-config",
            "let password: String = String::new();",
            "secret: usize,",
            "token: Option<String>",
            "API_KEY = os.getenv(\"API_KEY\")",
            "API_KEY=$MY_API_KEY",
            "API_KEY=${MY_API_KEY}",
            "API_KEY=$(vault read secret/app)",
            "docker run -u 1000:1000 alpine",
            "docker run -u nobody:nobody alpine",
            "https://alice@example.invalid/repo",
            "Error: password: authentication failed when rotating",
            "-----BEGIN PUBLIC KEY-----",
            "The ghs_ prefix is documented here",
        ];
        for sample in benign {
            assert!(!looks_secret(sample), "false positive on: {sample}");
        }
    }

    #[test]
    fn line_new_and_parse_reject_embedded_nul_bytes() {
        let err = Line::new(
            Feeder::Note,
            Zeroizing::new("hello\0world".to_owned()),
            None,
            None,
        )
        .expect_err("embedded NUL must be rejected");
        assert_eq!(err.code, "field_invalid");
        assert_eq!(err.field, Some(("text", Issue::Control)));

        let raw = br#"{"v":1,"feeder":"note","text":"hello\u0000world","item":{"locator":"repo"}}"#;
        let parsed_err = Line::parse(raw)
            .err()
            .expect("JSON NUL text must be rejected");
        assert_eq!(parsed_err.code, "field_invalid");
        assert_eq!(parsed_err.field, Some(("text", Issue::Control)));
    }
}
