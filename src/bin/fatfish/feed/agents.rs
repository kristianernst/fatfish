//! Optional file-based transcripts. Only follow the named storage layouts,
//! never recursively scan a workspace or deserialize tool output as a turn.
use super::jsonl::{FileStat, JsonlReader, lstat_regular, open_regular_nofollow};
use super::{
    DAYS, MAX_TEXT, ParseCounts, check_window, clean, cut, format_assistant_reply, home,
    path_tag_hex, push_line, utc_second, window_start,
};
use fatfish::{
    engine::{Line, looks_secret},
    ids::Feeder,
};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::SystemTime,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub(super) enum Format {
    Chat,
    Tasks,
    Continue,
    Amp,
    Goose,
    Messages,
}
pub(super) struct Adapter {
    pub id: &'static str,
    label: &'static str,
    format: Format,
    pattern: &'static str,
}

macro_rules! adapter {
    ($id:literal,$name:literal,$format:ident,$pattern:literal) => {
        Adapter {
            id: $id,
            label: $name,
            format: Format::$format,
            pattern: $pattern,
        }
    };
}
pub(super) const ADAPTERS: &[Adapter] = &[
    adapter!("amp", "Amp", Amp, ".local/share/amp/threads/T-*.json"),
    adapter!(
        "cline",
        "Cline",
        Tasks,
        "globalStorage/saoudrizwan.claude-dev/tasks/*/ui_messages.json"
    ),
    adapter!(
        "continue",
        "Continue",
        Continue,
        ".continue/sessions/*.json"
    ),
    adapter!(
        "copilot",
        "Copilot",
        Chat,
        "workspaceStorage/*/chatSessions/*.json"
    ),
    adapter!("droid", "Droid", Messages, ".factory/sessions/*/*.jsonl"),
    adapter!(
        "goose",
        "Goose",
        Goose,
        ".local/share/goose/sessions/*.jsonl"
    ),
    adapter!(
        "kilo",
        "Kilo Code",
        Tasks,
        "globalStorage/kilocode.kilo-code/tasks/*/ui_messages.json"
    ),
    adapter!("pi", "Pi", Messages, ".pi/agent/sessions/*/*.jsonl"),
    adapter!(
        "roo",
        "Roo Code",
        Tasks,
        "globalStorage/rooveterinaryinc.roo-cline/tasks/*/ui_messages.json"
    ),
];

fn visit(dir: &Path, pattern: &str, emit: &mut impl FnMut(PathBuf, FileStat)) {
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    if let Some((part, rest)) = pattern.split_once('/') {
        if part == "*" {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    visit(&entry.path(), rest, emit);
                }
            }
        } else {
            visit(&dir.join(part), rest, emit);
        }
    } else if let Some((prefix, suffix)) = pattern.split_once('*') {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if name.starts_with(prefix)
                    && name.ends_with(suffix)
                    && name != "sessions.json"
                    && let Some(stat) = lstat_regular(&entry.path())
                {
                    emit(entry.path(), stat)
                }
            }
        }
    } else {
        let path = dir.join(pattern);
        if let Some(stat) = lstat_regular(&path) {
            emit(path, stat)
        }
    }
}

impl Adapter {
    pub fn discover(&self, start: SystemTime, mut emit: impl FnMut(PathBuf, FileStat)) {
        let Some(root) = home() else { return };
        let cutoff = start.checked_sub(std::time::Duration::from_secs(DAYS as u64 * 86400));
        let mut recent = |path, stat: FileStat| {
            if cutoff.is_none_or(|t| stat.modified_since(t)) {
                emit(path, stat)
            }
        };
        if matches!(self.format, Format::Chat | Format::Tasks) {
            let base = if cfg!(target_os = "macos") {
                "Library/Application Support"
            } else {
                ".config"
            };
            // Only existing, compatible extension records. No broad editor-library scan.
            for editor in [
                "Code",
                "Code - Insiders",
                "Code - OSS",
                "VSCodium",
                "VSCodium - Insiders",
                "Cursor",
                "Windsurf",
                "Windsurf - Next",
                "Kiro",
                "Positron",
                "Antigravity",
                "Trae",
                "Trae CN",
                "Void",
            ] {
                visit(
                    &root,
                    &format!("{base}/{editor}/User/{}", self.pattern),
                    &mut recent,
                )
            }
        } else {
            visit(&root, self.pattern, &mut recent)
        }
    }
}

fn timestamp(value: &Value) -> Option<OffsetDateTime> {
    if let Some(s) = value.as_str() {
        return OffsetDateTime::parse(s, &Rfc3339).ok();
    }
    let n = value.as_i64()?;
    OffsetDateTime::from_unix_timestamp(if n > 100_000_000_000 { n / 1000 } else { n }).ok()
}

fn plain(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "text")
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

struct Session<'a> {
    adapter: &'a Adapter,
    tag: String,
    now: OffsetDateTime,
    fallback: Option<OffsetDateTime>,
    lines: Vec<Line>,
    counts: ParseCounts,
}
impl Session<'_> {
    fn turn(&mut self, idx: usize, role: &str, text: &str, at: Option<OffsetDateTime>) {
        let Some(at) = at else { return };
        if !matches!(role, "user" | "assistant")
            || !check_window(at, window_start(self.now), self.now, &mut self.counts)
        {
            return;
        }
        let text = clean(text.trim());
        if text.is_empty() {
            return;
        }
        if looks_secret(&text) {
            self.counts.secrets += 1;
            return;
        }
        let mut reference = format!("{}:{}:{idx}", self.adapter.id, self.tag);
        let body = if role == "assistant" {
            reference.push_str(":r");
            let Some(reply) = format_assistant_reply(self.adapter.label, &text) else {
                return;
            };
            reply
        } else {
            cut(&text, MAX_TEXT).to_owned()
        };
        push_line(
            &mut self.lines,
            &mut self.counts,
            Line::with_captured(
                Feeder::Transcript,
                Zeroizing::new(body),
                Some(&reference),
                Some(self.adapter.label),
                Some(utc_second(at)),
            ),
        );
    }

    fn record(&mut self, i: usize, v: &Value) {
        match self.adapter.format {
            Format::Tasks => {
                if v["type"] != "say" || v["partial"] == true {
                    return;
                }
                let role = match v["say"].as_str() {
                    Some("task" | "user_feedback") => "user",
                    Some("text") => "assistant",
                    _ => return,
                };
                if let Some(text) = v["text"].as_str() {
                    self.turn(i, role, text, timestamp(&v["ts"]))
                }
            }
            Format::Chat => {
                let at = timestamp(&v["timestamp"]).or(self.fallback);
                if let Some(s) = v["message"]["text"].as_str() {
                    self.turn(i, "user", s, at)
                }
                let response = v["response"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p.get("kind").is_none() || p["kind"] == "markdownContent")
                    .filter_map(|p| {
                        p.as_str()
                            .or_else(|| p["value"].as_str())
                            .or_else(|| p["content"]["value"].as_str())
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                self.turn(i, "assistant", &response, at);
            }
            format => {
                let msg = match format {
                    Format::Messages if v["type"] != "message" => return,
                    Format::Messages | Format::Continue => &v["message"],
                    _ => v,
                };
                let Some(role @ ("user" | "assistant")) = msg["role"].as_str() else {
                    return;
                };
                let at = timestamp(&v["timestamp"])
                    .or_else(|| timestamp(&msg["timestamp"]))
                    .or_else(|| timestamp(&msg["created"]))
                    .or(self.fallback);
                self.turn(i, role, &plain(&msg["content"]), at);
            }
        }
    }
}

pub(super) fn parse_file(
    adapter: &Adapter,
    path: &Path,
    now: OffsetDateTime,
    reader: &mut JsonlReader,
) -> std::io::Result<(Vec<Line>, ParseCounts, FileStat)> {
    let (mut file, stat) = open_regular_nofollow(path)?;
    let mut session = Session {
        adapter,
        tag: path_tag_hex(path),
        now,
        fallback: None,
        lines: Vec::new(),
        counts: ParseCounts::default(),
    };
    if matches!(adapter.format, Format::Messages | Format::Goose) {
        let mut i = 0;
        let outcome = reader.stream_file(&mut file, stat.size, 0, None, true, |bytes| {
            i += 1;
            match serde_json::from_slice(bytes) {
                Ok(v) => session.record(i, &v),
                Err(_) => session.counts.rejected += 1,
            }
            ControlFlow::Continue(())
        })?;
        session.counts.rejected += outcome.oversized_lines;
    } else {
        const LIMIT: u64 = 8 * 1024 * 1024;
        if stat.size > LIMIT {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let doc: Value = serde_json::from_slice(&bytes)?;
        session.fallback = timestamp(&doc["creationDate"])
            .or_else(|| timestamp(&doc["created"]))
            .or(stat.mtime_odt());
        let rows = match adapter.format {
            Format::Tasks => &doc,
            Format::Continue => &doc["history"],
            Format::Chat => &doc["requests"],
            Format::Amp => &doc["messages"],
            _ => unreachable!(),
        };
        for (i, row) in rows.as_array().into_iter().flatten().enumerate() {
            session.record(i, row)
        }
    }
    Ok((session.lines, session.counts, stat))
}
