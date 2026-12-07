//! `fatfish feed-shell`: shell history feeder (zsh and bash).

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use fatfish::engine::looks_secret;
use serde_json::json;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::{DAYS, MAX_TEXT, clean, home, rfc3339};
use crate::{Cli, Fail};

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

impl Cli {
    pub(crate) fn feed_shell(&self, wait: Duration) -> Result<u8, Fail> {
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
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::feed::test_support::{now, texts};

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
}
