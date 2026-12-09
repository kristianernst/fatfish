//! `fatfish feed-shell`: shell history feeder (zsh and bash).

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fatfish::engine::Line;
#[cfg(test)]
use fatfish::engine::looks_secret;
use fatfish::ids::Feeder;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::{DAYS, FeedGate, MAX_TEXT, clean, home, rfc3339, utc_second};
use crate::{Cli, Fail};

/// Maximum shell history file size read into memory (16 MiB).
const MAX_HISTORY_BYTES: u64 = 16 * 1024 * 1024;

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

/// ASCII case-insensitive substring search (for lowercase ASCII needles) with zero allocation.
fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() {
        return false;
    }
    let first = needle[0];
    let first_upper = first.to_ascii_uppercase();
    let end = haystack.len() - needle.len();
    let mut i = 0;
    while i <= end {
        let b = haystack[i];
        if (b == first || b == first_upper)
            && haystack[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Shell-specific secret indicators like a telling word or CLI password flags.
/// The engine's `looks_secret` gate runs once inside `Line::with_captured`.
fn shell_sensitive(command: &str) -> bool {
    if command.is_ascii() {
        let bytes = command.as_bytes();
        if SENSITIVE
            .iter()
            .any(|word| contains_ascii_ci(bytes, word.as_bytes()))
        {
            return true;
        }
    } else {
        let lower = command.to_lowercase();
        if SENSITIVE.iter().any(|word| lower.contains(word)) {
            return true;
        }
    }
    let mut words = command.split_whitespace().peekable();
    while let Some(&word) = words.peek() {
        if word.eq_ignore_ascii_case("sudo")
            || word.eq_ignore_ascii_case("env")
            || word.eq_ignore_ascii_case("doas")
            || word.eq_ignore_ascii_case("command")
            || word.eq_ignore_ascii_case("nohup")
            || word.eq_ignore_ascii_case("time")
        {
            words.next();
            // Skip short flags on wrapper commands (e.g. `sudo -u root`, `env -i`).
            while let Some(&flag) = words.peek() {
                if flag.starts_with('-') {
                    words.next();
                    if matches!(flag, "-u" | "-g" | "-C") {
                        words.next();
                    }
                } else {
                    break;
                }
            }
            continue;
        }
        if word.contains('=') && !word.starts_with('=') && !word.starts_with('-') {
            words.next();
            continue;
        }
        break;
    }
    let Some(first) = words.next() else {
        return false;
    };
    let bin = first.rsplit('/').next().unwrap_or(first);
    if bin.eq_ignore_ascii_case("mysql") || bin.eq_ignore_ascii_case("mariadb") {
        words.any(|word| word.len() > 2 && word.starts_with("-p"))
    } else if bin.eq_ignore_ascii_case("sshpass") {
        words.any(|word| word == "-p" || (word.len() > 2 && word.starts_with("-p")))
    } else if bin.eq_ignore_ascii_case("redis-cli") {
        words.any(|word| word == "-a" || (word.len() > 2 && word.starts_with("-a")))
    } else if bin.eq_ignore_ascii_case("zip") {
        words.any(|word| word == "-P" || (word.len() > 2 && word.starts_with("-P")))
    } else if bin.eq_ignore_ascii_case("openssl") {
        words.any(|word| matches!(word, "-k" | "-pass") || word.starts_with("-pass"))
    } else {
        false
    }
}

/// The engine's secret gate (which also catches `scheme://user:pass@host` URLs),
/// plus shell-specific indicators like a telling word or CLI password flags.
#[cfg(test)]
fn sensitive_command(command: &str) -> bool {
    looks_secret(command) || shell_sensitive(command)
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
fn shell_lines(bytes: &[u8], locator: &str, now: OffsetDateTime) -> (Vec<Line>, usize) {
    let since = now
        .checked_sub(time::Duration::days(DAYS))
        .map_or(i64::MIN, OffsetDateTime::unix_timestamp);
    let commands = parse_history(bytes);
    let untimed = commands.iter().filter(|c| c.at.is_none()).count();
    let mut skip_untimed = untimed.saturating_sub(UNTIMED);
    let (mut lines, mut secret) = (Vec::new(), 0);
    let locator = (!locator.is_empty()).then_some(locator);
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
        if shell_sensitive(&text) {
            secret += 1;
            continue;
        }
        let stamp = at.map(rfc3339);
        let reference = short_hash(&[stamp.as_deref().unwrap_or(""), &text]);
        match Line::with_captured(
            Feeder::Shell,
            Zeroizing::new(text),
            Some(&reference),
            locator,
            at.map(utc_second),
        ) {
            Ok(line) => lines.push(line),
            Err(reject) if reject.code == "secret_detected" => secret += 1,
            Err(_) => {}
        }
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
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file()))
        .collect()
}

/// Reads a regular, non-symlink history file up to `max_bytes`.
fn read_history_file(path: &Path, max_bytes: u64) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| "read_failed")?;
    let meta = file.metadata().map_err(|_| "read_failed")?;
    if !meta.file_type().is_file() {
        return Err("read_failed");
    }
    if meta.len() > max_bytes {
        return Err("too_large");
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| "read_failed")?;
    if bytes.len() as u64 > max_bytes {
        return Err("too_large");
    }
    Ok(bytes)
}

impl Cli {
    pub(crate) fn feed_shell(&self, wait: Duration) -> Result<u8, Fail> {
        if let FeedGate::Done(code) = self.open_admitted_feed(Feeder::Shell, wait)? {
            return Ok(code);
        }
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
            let bytes = match read_history_file(file, MAX_HISTORY_BYTES) {
                Ok(bytes) => bytes,
                Err("too_large") => {
                    eprintln!(
                        "feed-shell: {} exceeds {MAX_HISTORY_BYTES} byte limit",
                        file.display()
                    );
                    return Ok(1);
                }
                Err(_) => {
                    eprintln!("feed-shell: could not read {}", file.display());
                    return Ok(1);
                }
            };
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let locator = clean(name.trim_start_matches('.'));
            let (more, skipped) = shell_lines(&bytes, &locator, now);
            lines.extend(more);
            secret += skipped;
        }
        self.feed(lines, secret, "command", wait)
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T10:00:00Z"
        );
        assert_eq!(lines[0].locator(), Some("zsh_history"));
        let (again, _) = shell_lines(history, "zsh_history", now());
        assert_eq!(lines, again, "same refs on a re-run");
    }

    #[test]
    fn untimed_history_keeps_its_newest_500() {
        let history: String = (0..600).map(|i| format!("make step{i}\n")).collect();
        let (lines, _) = shell_lines(history.as_bytes(), "bash_history", now());
        assert_eq!(lines.len(), 500);
        assert_eq!(texts(&lines)[0], "make step100");
        assert!(lines[0].captured().is_none());
    }

    #[test]
    fn shell_lines_handles_extreme_clock_without_panic() {
        let history = b": 1791972000:0;cargo test\n";
        let (lines, skipped) = shell_lines(history, "zsh_history", OffsetDateTime::UNIX_EPOCH);
        assert!(lines.is_empty());
        assert_eq!(skipped, 0);
    }

    #[test]
    fn sensitive_command_catches_wrapped_password_flags() {
        assert!(sensitive_command("sudo mysql -u root -phunter2"));
        assert!(sensitive_command("env FOO=1 mariadb -u root -phunter2"));
        assert!(sensitive_command("redis-cli -a supersecret"));
        assert!(sensitive_command("sshpass -p supersecret rsync a b"));
        assert!(sensitive_command("zip -P supersecret out.zip file"));
        assert!(sensitive_command("openssl enc -aes-256-cbc -k supersecret"));
        assert!(!sensitive_command("sudo cargo build --release"));
    }

    #[test]
    fn read_history_file_enforces_size_limit_and_refuses_symlinks() {
        let dir = std::env::temp_dir().join(format!("fatfish-shell-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let regular = dir.join("hist");
        fs::write(&regular, b"cargo test\n").unwrap();
        assert_eq!(
            read_history_file(&regular, 64).unwrap().as_slice(),
            b"cargo test\n"
        );
        assert_eq!(read_history_file(&regular, 4).err(), Some("too_large"));

        let link = dir.join("hist-link");
        std::os::unix::fs::symlink(&regular, &link).unwrap();
        assert_eq!(read_history_file(&link, 64).err(), Some("read_failed"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn feed_shell_refuses_disabled_source_before_touching_history_files() {
        use std::cell::Cell;
        use std::rc::Rc;

        use fatfish::clock::ManualClock;
        use fatfish::engine::{Ask, Engine, Paths};

        let dir =
            std::env::temp_dir().join(format!("fatfish-shell-consent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = Paths::under(&dir).unwrap();
        let clock = Rc::new(ManualClock::new(0));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();

        // Pass a nonexistent history path: pre-consent refusal must exit 1 for disabled/paused
        // without trying to open or complain about the missing file.
        let missing = dir.join("does-not-exist-history");
        let args = crate::Args::parse(&[
            "feed-shell".into(),
            missing.to_string_lossy().into_owned(),
            "--json".into(),
        ])
        .ok()
        .unwrap();
        let cli = Cli {
            args,
            json: true,
            paths: Some(Paths::under(&dir).unwrap()),
            stored: Cell::new(0),
        };
        assert_eq!(cli.feed_shell(Duration::ZERO).ok(), Some(1));

        let mut engine = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        engine.set_source(Feeder::Shell, Ask::Enable).unwrap();
        engine.set_source(Feeder::Shell, Ask::Pause).unwrap();
        drop(engine);
        assert_eq!(cli.feed_shell(Duration::ZERO).ok(), Some(1));

        let _ = fs::remove_dir_all(&dir);
    }
}
