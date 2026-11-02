//! `fatfish feed-shell` and `fatfish feed-transcripts`: the last 30 days of
//! shell commands and of prompts typed to Claude Code, read from files on this
//! machine. Like feed-git, a re-run stores nothing new: each item is kept once,
//! by its ref. Anything that looks like it holds a secret is skipped here, not
//! sent.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use fatfish_spikes::engine::{Engine, looks_secret};
use fatfish_spikes::policy::clock::MonotonicClock;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Cli, Fail};

const DAYS: i64 = 30;
/// Lines per ingest call: 100 texts of at most 32 KiB stay under its 8 MiB cap.
const CHUNK: usize = 100;
const MAX_TEXT: usize = 32 * 1024;
/// A history without times keeps only its newest commands.
const UNTIMED: usize = 500;
/// Commands that say nothing about the work.
const TRIVIAL: &[&str] = &[
    "ls", "ll", "la", "l", "cd", "pwd", "clear", "exit", "history", "fg", "bg", "jobs",
];
/// Lowercase words that mark a command as likely to carry a secret.
const SENSITIVE: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "bearer",
    "credential",
    "private",
    "cookie",
];

#[derive(Debug, PartialEq)]
struct Command {
    at: Option<i64>,
    text: String,
}

/// zsh writes bytes 0x83..=0xa2 as 0x83 then the byte xor 0x20.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        match byte {
            0x83 => out.extend(iter.next().map(|b| b ^ 0x20)),
            _ => out.push(byte),
        }
    }
    out
}

/// zsh (plain or `: <start>:<elapsed>;<command>`, a trailing `\` continues it)
/// and bash (`#<start>` before a command when HISTTIMEFORMAT is set).
fn parse_history(bytes: &[u8]) -> Vec<Command> {
    let text = String::from_utf8_lossy(&unmetafy(bytes)).into_owned();
    let mut commands: Vec<Command> = Vec::new();
    let mut at = None;
    let mut open = false;
    for line in text.lines() {
        if open && let Some(last) = commands.last_mut() {
            last.text.push('\n');
            last.text.push_str(line);
            open = line.ends_with('\\');
            continue;
        }
        if let Some(digits) = line.strip_prefix('#')
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            at = digits.parse().ok();
            continue;
        }
        let (start, command) = match line
            .strip_prefix(": ")
            .and_then(|rest| rest.split_once(';'))
            .and_then(|(head, command)| Some((head.split(':').next()?.parse().ok()?, command)))
        {
            Some((start, command)) => (Some(start), command),
            None => (at.take(), line),
        };
        open = command.ends_with('\\');
        commands.push(Command {
            at: start,
            text: command.to_owned(),
        });
    }
    for command in &mut commands {
        if command.text.ends_with('\\') {
            command.text.pop();
        }
        command.text = command.text.replace("\\\n", "\n");
    }
    commands
}

fn trivial(command: &str) -> bool {
    let word = command.split_whitespace().next().unwrap_or("");
    word.is_empty() || TRIVIAL.contains(&word)
}

/// The engine's secret gate, plus what a shell line tends to hide a secret in:
/// a telling word, `user:pass@` in a URL, or a mysql password glued to `-p`.
fn sensitive_command(command: &str) -> bool {
    let lower = command.to_lowercase();
    let mysql = lower.starts_with("mysql") || lower.starts_with("mariadb");
    looks_secret(command)
        || SENSITIVE.iter().any(|word| lower.contains(word))
        || lower.split("://").skip(1).any(|rest| {
            let host = rest.split(['/', ' ']).next().unwrap_or("");
            host.contains('@') && host.split('@').next().is_some_and(|u| u.contains(':'))
        })
        || mysql
            && command
                .split_whitespace()
                .any(|word| word.len() > 2 && word.starts_with("-p"))
}

fn short_hash(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.replace_nanosecond(0)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_default()
}

/// Drop C0 controls but tab and newline, as feed-git does for a message.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\t' || *c == '\n')
        .collect()
}

fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Ingest lines for one history file, oldest first, and how many were skipped
/// as likely secrets.
fn shell_lines(bytes: &[u8], locator: &str, now: OffsetDateTime) -> (Vec<String>, usize) {
    let since = (now - time::Duration::days(DAYS)).unix_timestamp();
    let commands = parse_history(bytes);
    let untimed = commands.iter().filter(|c| c.at.is_none()).count();
    let mut skip_untimed = untimed.saturating_sub(UNTIMED);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for command in commands {
        if command.at.is_none() && skip_untimed > 0 {
            skip_untimed -= 1;
            continue;
        }
        let text = clean(command.text.trim());
        let at = command
            .at
            .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
        if trivial(&text)
            || text.len() > MAX_TEXT
            || at.is_some_and(|at| at.unix_timestamp() <= since || at > now)
        {
            continue;
        }
        if sensitive_command(&text) {
            secret += 1;
            continue;
        }
        let stamp = at.map(rfc3339);
        let reference = short_hash(&[stamp.as_deref().unwrap_or(""), &text]);
        let mut line = json!({"v": 1, "feeder": "shell", "text": text, "ref": reference,
            "locator": locator});
        if let Some(stamp) = stamp {
            line["captured"] = json!(stamp);
        }
        lines.push(line.to_string());
    }
    (lines, secret)
}

/// The prompt a person typed, from one Claude Code transcript line. Tool
/// results, subagent turns, slash-command echoes and compact summaries are
/// not prompts.
fn prompt(entry: &Value) -> Option<String> {
    let flag = |key| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
    if entry.get("type")?.as_str()? != "user"
        || flag("isSidechain")
        || flag("isMeta")
        || flag("isCompactSummary")
        || entry.get("toolUseResult").is_some()
    {
        return None;
    }
    let content = entry.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            if blocks
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) != Some("text"))
            {
                return None;
            }
            let texts: Vec<&str> = blocks
                .iter()
                .filter_map(|b| b.get("text")?.as_str())
                .collect();
            texts.join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || text.starts_with('<') || text.starts_with("[Request interrupted") {
        return None;
    }
    Some(clean(cut(text, MAX_TEXT)))
}

/// Ingest lines for one transcript file, and how many prompts were skipped as
/// likely secrets. `fallback` names the project when a line has no `cwd`.
fn transcript_lines(bytes: &[u8], fallback: &str, now: OffsetDateTime) -> (Vec<String>, usize) {
    let since = now - time::Duration::days(DAYS);
    let (mut lines, mut secret) = (Vec::new(), 0);
    for raw in bytes.split(|b| *b == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(raw) else {
            continue;
        };
        let Some(text) = prompt(&entry) else {
            continue;
        };
        let Some(uuid) = entry.get("uuid").and_then(Value::as_str) else {
            continue;
        };
        let Some(at) = entry
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        else {
            continue;
        };
        if at <= since || at > now {
            continue;
        }
        if looks_secret(&text) {
            secret += 1;
            continue;
        }
        let locator = entry
            .get("cwd")
            .and_then(Value::as_str)
            .and_then(|cwd| Path::new(cwd).file_name()?.to_str())
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.to_owned());
        lines.push(
            json!({"v": 1, "feeder": "transcript", "text": text, "ref": cut(uuid, 200),
                "locator": locator, "captured": rfc3339(at.to_offset(time::UtcOffset::UTC))})
            .to_string(),
        );
    }
    (lines, secret)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `$HISTFILE`, else `~/.zsh_history` and `~/.bash_history`, those that exist.
fn history_files() -> Vec<PathBuf> {
    if let Some(file) = std::env::var_os("HISTFILE") {
        return vec![PathBuf::from(file)];
    }
    let Some(home) = home() else {
        return Vec::new();
    };
    [".zsh_history", ".bash_history"]
        .into_iter()
        .map(|name| home.join(name))
        .filter(|path| path.is_file())
        .collect()
}

/// `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
fn transcripts_dir() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => Some(PathBuf::from(dir).join("projects")),
        None => Some(home()?.join(".claude").join("projects")),
    }
}

/// `*.jsonl` one level under each project folder, changed in the last 30 days.
/// Subagent transcripts sit deeper and are left out.
fn transcript_files(root: &Path) -> Vec<(PathBuf, String)> {
    let since = SystemTime::now() - Duration::from_secs(DAYS as u64 * 86_400);
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return files;
    };
    for project in projects.flatten() {
        let name = clean(&project.file_name().to_string_lossy());
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at >= since);
            if recent && path.extension().is_some_and(|e| e == "jsonl") && path.is_file() {
                files.push((path, name.clone()));
            }
        }
    }
    files.sort();
    files
}

impl Cli {
    pub(super) fn feed_shell(&self, wait: Duration) -> Result<u8, Fail> {
        let files = match self.args.words.is_empty() {
            true => history_files(),
            false => self.args.words.iter().map(PathBuf::from).collect(),
        };
        if files.is_empty() {
            eprintln!("No shell history found. Pass a history file, for example ~/.zsh_history");
            return Ok(1);
        }
        let now = OffsetDateTime::now_utc();
        let (mut lines, mut secret) = (Vec::new(), 0);
        for file in &files {
            let Ok(bytes) = fs::read(file) else {
                eprintln!("feed-shell: could not read {}", file.display());
                return Ok(1);
            };
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let locator = clean(name.trim_start_matches('.'));
            let (more, skipped) = shell_lines(&bytes, &locator, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed(&lines, secret, "command", wait)
    }

    pub(super) fn feed_transcripts(&self, wait: Duration) -> Result<u8, Fail> {
        let root = match self.args.words.as_slice() {
            [] => transcripts_dir(),
            [dir] => Some(PathBuf::from(dir)),
            _ => {
                return Err(Fail::Usage(
                    "feed-transcripts takes at most one folder. See fatfish feed-transcripts --help"
                        .into(),
                ));
            }
        };
        let Some(root) = root.filter(|root| root.is_dir()) else {
            eprintln!(
                "No Claude Code transcripts found. Pass the folder, for example ~/.claude/projects"
            );
            return Ok(1);
        };
        let now = OffsetDateTime::now_utc();
        let (mut lines, mut secret) = (Vec::new(), 0);
        for (file, project) in transcript_files(&root) {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let (more, skipped) = transcript_lines(&bytes, &project, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed(&lines, secret, "prompt", wait)
    }

    /// Chunks of 100 through one engine. Exit 1 when a line was rejected; an
    /// engine error stops the run with its exit.
    fn feed(
        &self,
        lines: &[String],
        secret: usize,
        what: &str,
        wait: Duration,
    ) -> Result<u8, Fail> {
        if secret > 0 {
            let s = if secret == 1 { "" } else { "s" };
            eprintln!("Skipped {secret} {what}{s} that may hold a secret.");
        }
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        let mut statuses = Vec::new();
        for chunk in lines.chunks(CHUNK) {
            match engine.ingest(chunk.join("\n").as_bytes()) {
                Ok(more) => statuses.extend(more),
                Err(error) => return Ok(self.fail(Fail::Engine(error))),
            }
        }
        self.report(&statuses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-10-14T12:00:00Z", &Rfc3339).unwrap()
    }

    fn texts(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                serde_json::from_str::<Value>(l).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn reads_zsh_extended_and_bash_timed_history() {
        let zsh = b": 1791972000:0;cargo test -p fatfish\n: 1791972060:2;echo one \\\ntwo\nplain\n";
        assert_eq!(
            parse_history(zsh),
            [
                Command {
                    at: Some(1_791_972_000),
                    text: "cargo test -p fatfish".into()
                },
                Command {
                    at: Some(1_791_972_060),
                    text: "echo one \ntwo".into()
                },
                Command {
                    at: None,
                    text: "plain".into()
                },
            ]
        );
        let bash = b"#1791972000\nmake build\ngit status\n";
        assert_eq!(
            parse_history(bash),
            [
                Command {
                    at: Some(1_791_972_000),
                    text: "make build".into()
                },
                Command {
                    at: None,
                    text: "git status".into()
                },
            ]
        );
        assert_eq!(
            unmetafy(&[b'a', 0x83, 0xa3 ^ 0x20, b'b']),
            [b'a', 0xa3, b'b']
        );
    }

    #[test]
    fn skips_secrets_trivia_and_old_commands() {
        let history = b": 1791972000:0;cargo build --release\n\
: 1791972001:0;ls\n\
: 1791972002:0;export GITHUB_TOKEN=abc\n\
: 1791972003:0;curl https://bob:hunter2@example.com/x\n\
: 1791972004:0;mysql -u root -phunter2\n\
: 1791972005:0;echo sk-ant-abc\n\
: 1700000000:0;old work\n\
: 1791972006:0;gh pr view 12\n";
        let (lines, secret) = shell_lines(history, "zsh_history", now());
        assert_eq!(texts(&lines), ["cargo build --release", "gh pr view 12"]);
        assert_eq!(secret, 4);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["captured"], "2026-10-14T10:00:00Z");
        assert_eq!(first["locator"], "zsh_history");
        let (again, _) = shell_lines(history, "zsh_history", now());
        assert_eq!(lines, again, "same refs on a re-run");
    }

    #[test]
    fn untimed_history_keeps_its_newest_500() {
        let history: String = (0..600).map(|i| format!("make step{i}\n")).collect();
        let (lines, _) = shell_lines(history.as_bytes(), "bash_history", now());
        assert_eq!(lines.len(), 500);
        assert_eq!(texts(&lines)[0], "make step100");
        assert!(!lines[0].contains("captured"));
    }

    #[test]
    fn keeps_typed_prompts_only() {
        let user = |extra: &str, content: &str| {
            format!(
                r#"{{"type":"user","uuid":"u-{n}","timestamp":"2026-10-14T09:00:00.123Z","cwd":"/home/k/src/widgets","message":{{"role":"user","content":{content}}}{extra}}}"#,
                n = content.len()
            )
        };
        let file = [
            user("", r#""Fix the flaky auth refresh test""#),
            user("", r#"[{"type":"text","text":"Then open a PR"}]"#),
            user("", r#"[{"type":"tool_result","tool_use_id":"t","content":"ok"}]"#),
            user(r#","isSidechain":true"#, r#""subagent brief""#),
            user(r#","isMeta":true"#, r#""meta""#),
            user("", r#""<command-name>/clear</command-name>""#),
            user("", r#""use key sk-ant-abc123""#),
            r#"{"type":"assistant","uuid":"a","timestamp":"2026-10-14T09:00:00Z","message":{"role":"assistant","content":"Done"}}"#.into(),
            "not json".into(),
        ]
        .join("\n");
        let (lines, secret) = transcript_lines(file.as_bytes(), "-home-k-src-widgets", now());
        assert_eq!(
            texts(&lines),
            ["Fix the flaky auth refresh test", "Then open a PR"]
        );
        assert_eq!(secret, 1);
        let first: Value = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(first["locator"], "widgets");
        assert_eq!(first["captured"], "2026-10-14T09:00:00Z");
        assert_eq!(first["feeder"], "transcript");
    }
}
