//! Shell histories. Additional formats require an explicit file or HISTFILE.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fatfish::engine::Line;
#[cfg(test)]
use fatfish::engine::looks_secret;
use fatfish::ids::Feeder;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::cache::{CacheEntry, CacheKey, FLAG_FUTURE, SLOT_SHELL, StatCache};
use super::jsonl::{FileStat, lstat_regular};
use super::{
    FeedGate, MAX_TEXT, ParseCounts, check_window, clean, home, push_line, rfc3339, short_hash,
    utc_second, window_start,
};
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

/// Single-pass unescape for fish's pseudo-YAML `cmd:` field (`\\` -> `\`, `\n` -> newline).
fn unescape_fish(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parses fish shell history (`- cmd: ...`, `  when: <unix>`, ignoring `  paths:` blocks).
fn parse_fish_history(bytes: &[u8]) -> Vec<Command> {
    let text = String::from_utf8_lossy(bytes);
    let mut commands: Vec<Command> = Vec::new();
    let mut in_paths = false;
    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line
            .strip_prefix("- cmd: ")
            .or_else(|| (line == "- cmd:").then_some(""))
        {
            in_paths = false;
            commands.push(Command {
                at: None,
                text: unescape_fish(rest),
            });
            continue;
        }
        if line.starts_with("  paths:") || line.trim() == "paths:" {
            in_paths = true;
            continue;
        }
        if in_paths {
            if line.starts_with(' ') || line.starts_with('\t') {
                continue;
            }
            in_paths = false;
        }
        if let Some(when_str) = line.strip_prefix("  when:")
            && let Some(last) = commands.last_mut()
        {
            last.at = when_str.trim().parse::<i64>().ok();
        }
    }
    commands
}

fn looks_like_fish_history(bytes: &[u8], locator: &str) -> bool {
    if locator == "fish_history" {
        return true;
    }
    for line in bytes.split(|&b| b == b'\n') {
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        return trimmed.starts_with(b"- cmd:");
    }
    false
}

/// Additional formats are selected by filename only. Do not treat arbitrary
/// .history files or binary shell databases as a new default source.
fn explicit_history(bytes: &[u8], name: &str) -> Option<Vec<Command>> {
    let powershell = name.ends_with("_history.txt");
    if !powershell && !matches!(name, "history.txt" | "history" | "ash_history") {
        return None;
    }
    let Ok(input) = std::str::from_utf8(bytes) else {
        return Some(Vec::new());
    };
    if input.contains('\0') {
        return Some(Vec::new());
    }
    // A generic HISTFILE named .history may also be bash or zsh.
    if name == "history" && !input.lines().any(|line| line.starts_with("#+")) {
        return None;
    }
    let mut commands = Vec::new();
    let mut pending = String::new();
    let mut at = None;
    for line in input.trim_start_matches('\u{feff}').lines() {
        if name == "history"
            && let Some(marker) = line.strip_prefix("#+")
            && let Ok(seconds) = marker.trim().parse::<i64>()
        {
            at = Some(seconds);
            continue;
        }
        if powershell && line.bytes().rev().take_while(|b| *b == b'`').count() % 2 == 1 {
            pending.push_str(&line[..line.len() - 1]);
            pending.push('\n');
            continue;
        }
        pending.push_str(line);
        let mut text = std::mem::take(&mut pending);
        if name == "history.txt" {
            text = text.replace("<\\n>", "\n");
        }
        commands.push(Command {
            at: at.take(),
            text,
        });
    }
    Some(commands)
}

fn parse_shell_bytes(bytes: &[u8], locator: &str, now: OffsetDateTime) -> (Vec<Line>, ParseCounts) {
    let since = window_start(now);
    let commands = if let Some(commands) = explicit_history(bytes, locator) {
        commands
    } else if looks_like_fish_history(bytes, locator) {
        parse_fish_history(bytes)
    } else {
        parse_history(bytes)
    };
    let untimed = commands.iter().filter(|c| c.at.is_none()).count();
    let mut skip_untimed = untimed.saturating_sub(UNTIMED);
    let mut lines = Vec::new();
    let mut counts = ParseCounts::default();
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
        if trivial(&text) || text.len() > MAX_TEXT {
            continue;
        }
        if let Some(at) = at
            && !check_window(at, since, now, &mut counts)
        {
            continue;
        }
        if shell_sensitive(&text) {
            counts.secrets += 1;
            continue;
        }
        let stamp = at.map(rfc3339);
        let reference = short_hash(&[stamp.as_deref().unwrap_or(""), &text]);
        push_line(
            &mut lines,
            &mut counts,
            Line::with_captured(
                Feeder::Shell,
                Zeroizing::new(text),
                Some(&reference),
                locator,
                at.map(utc_second),
            ),
        );
    }
    (lines, counts)
}

#[cfg(test)]
fn shell_lines(bytes: &[u8], locator: &str, now: OffsetDateTime) -> (Vec<Line>, usize) {
    let (lines, counts) = parse_shell_bytes(bytes, locator, now);
    (lines, counts.secrets)
}

/// `$XDG_DATA_HOME/fish/fish_history` (when absolute), else `$HOME/.local/share/fish/fish_history`.
fn fish_history_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(".local").join("share")))?;
    Some(base.join("fish").join("fish_history"))
}

/// `$HISTFILE`, else `~/.zsh_history` and `~/.bash_history`, plus fish history when present.
fn history_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(file) = std::env::var_os("HISTFILE").filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(file));
    } else if let Some(home) = home() {
        for name in [".zsh_history", ".bash_history"] {
            let path = home.join(name);
            if lstat_regular(&path).is_some() {
                out.push(path);
            }
        }
    }
    if let Some(fish) = fish_history_path()
        && lstat_regular(&fish).is_some()
        && !out.contains(&fish)
    {
        out.push(fish);
    }
    out
}

/// Discovers default shell history files (zsh, bash, fish) via `lstat`, refusing symlinks.
pub(super) fn discover_files() -> Vec<(PathBuf, FileStat)> {
    let mut out = Vec::new();
    for path in history_files() {
        if let Some(stat) = lstat_regular(&path) {
            out.push((path, stat));
        }
    }
    out
}

/// Reads a regular, non-symlink history file up to `max_bytes` and returns `(bytes, stat)`.
fn read_history_file_with_stat(
    path: &Path,
    max_bytes: u64,
) -> Result<(Zeroizing<Vec<u8>>, FileStat), &'static str> {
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
    let stat = FileStat::from_meta(&meta);
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| "read_failed")?;
    if bytes.len() as u64 > max_bytes {
        return Err("too_large");
    }
    Ok((bytes, stat))
}

#[cfg(test)]
fn read_history_file(path: &Path, max_bytes: u64) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    read_history_file_with_stat(path, max_bytes).map(|(bytes, _)| bytes)
}

pub(super) struct ShellFileResult {
    pub lines: Vec<Line>,
    pub counts: ParseCounts,
    pub stat: FileStat,
}

/// Reads and parses a single shell history file (zsh, bash, or fish) from offset 0.
pub(super) fn parse_file(
    path: &Path,
    now: OffsetDateTime,
) -> Result<ShellFileResult, &'static str> {
    let (bytes, stat) = read_history_file_with_stat(path, MAX_HISTORY_BYTES)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let locator = clean(name.trim_start_matches('.'));
    let (lines, counts) = parse_shell_bytes(&bytes, &locator, now);
    Ok(ShellFileResult {
        lines,
        counts,
        stat,
    })
}

pub(super) fn build_cache_entry(
    key: &CacheKey,
    path_tag: [u8; 16],
    stat: &FileStat,
    counts: &ParseCounts,
) -> CacheEntry {
    CacheEntry {
        path_tag,
        stat_tag: key.stat_tag(stat),
        offset: 0,
        counter: 0,
        flags: if counts.saw_future { FLAG_FUTURE } else { 0 },
        tail_tag: [0u8; 8],
    }
}

impl Cli {
    pub(crate) fn feed_shell(&self, wait: Duration) -> Result<u8, Fail> {
        let token = match self.open_admitted_feed(Feeder::Shell, wait)? {
            FeedGate::Ready(token) => token,
            FeedGate::Done(code) => return Ok(code),
        };
        let files = match self.args.words.is_empty() {
            true => history_files(),
            false => self.args.words.iter().map(PathBuf::from).collect(),
        };
        if files.is_empty() {
            eprintln!("No shell history found. Pass a history file, for example ~/.zsh_history");
            return Ok(1);
        }
        let no_cache = self.args.has("--no-cache");
        let paths = self.paths.as_ref().expect("feed paths");
        let cache_key = (!no_cache).then(|| CacheKey::derive(paths).ok()).flatten();
        let mut cache = cache_key
            .as_ref()
            .map(|k| StatCache::load(paths, k, &token).0);

        let sweep_start = SystemTime::now();
        let now = OffsetDateTime::now_utc();
        let mut lines = Vec::new();
        let mut counts = ParseCounts::default();
        let mut updates = Vec::new();
        for file in &files {
            if let (Some(c), Some(k)) = (cache.as_ref(), cache_key.as_ref())
                && let Some(stat) = lstat_regular(file)
            {
                let pt = k.path_tag(SLOT_SHELL, file);
                let st = k.stat_tag(&stat);
                if c.is_clean(&pt, &st, &stat, sweep_start) {
                    continue;
                }
            }
            let res = match parse_file(file, now) {
                Ok(res) => res,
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
            if let Some(k) = cache_key.as_ref() {
                let pt = k.path_tag(SLOT_SHELL, file);
                updates.push(build_cache_entry(k, pt, &res.stat, &res.counts));
            }
            lines.extend(res.lines);
            counts.add(res.counts);
        }
        self.feed_with_cache(
            lines,
            counts,
            "command",
            wait,
            cache.as_mut(),
            cache_key.as_ref(),
            &token,
            updates,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::test_support::{now, texts};
    use std::fs;

    #[test]
    fn explicit_shell_formats_keep_multiline_secrets_together() {
        let (ps, skipped) = shell_lines(
            b"Get-Item `\r\nfoo\r\nSet-Thing -Password `\r\nhidden\r\n",
            "ConsoleHost_history.txt",
            now(),
        );
        assert_eq!(texts(&ps), ["Get-Item \nfoo"]);
        assert_eq!(skipped, 1);
        let (nu, _) = shell_lines(b"echo foo<\\n>echo bar\n", "history.txt", now());
        assert_eq!(texts(&nu), ["echo foo\necho bar"]);
        let (tcsh, _) = shell_lines(
            b"#+1791972000\ncargo test\n#+1700000000\necho stale\n",
            "history",
            now(),
        );
        assert_eq!(texts(&tcsh), ["cargo test"]);
        assert!(tcsh[0].captured().is_some());
        assert_eq!(
            texts(&shell_lines(b"make check\n", "ash_history", now()).0),
            ["make check"]
        );
        assert!(
            shell_lines(b"binary\0data", "history.txt", now())
                .0
                .is_empty()
        );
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

    #[test]
    fn parses_fish_history_unescapes_ignores_paths_and_filters_secrets() {
        let fish = b"- cmd: cargo test --workspace\n  when: 1791972000\n  paths:\n    - /tmp/a\n    - /tmp/b\n\
- cmd: echo line1\\nline2 \\\\ literal\\\\n\n  when: 1791972060\n\
- cmd: ls\n  when: 1791972070\n\
- cmd: set -x API_KEY sk-ant-secret123\n  when: 1791972080\n\
- cmd: echo ghp_0123456789abcdef\n  when: 1791972090\n\
- cmd: old command\n  when: 1700000000\n";
        let (lines, secret) = shell_lines(fish, "fish_history", now());
        assert_eq!(
            texts(&lines),
            ["cargo test --workspace", "echo line1\nline2 \\ literal\\n"]
        );
        assert_eq!(secret, 2);
        assert_eq!(lines[0].locator(), Some("fish_history"));
        assert_eq!(
            rfc3339(lines[0].captured().unwrap()),
            "2026-10-14T10:00:00Z"
        );
        // Same refs on re-run.
        let (again, _) = shell_lines(fish, "fish_history", now());
        assert_eq!(lines, again);
    }

    #[test]
    fn discovers_fish_history_via_xdg_data_home_and_home_fallback() {
        let _home = crate::feed::test_support::HOME_ENV
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let real_home = std::env::var_os("HOME");
        let real_xdg = std::env::var_os("XDG_DATA_HOME");
        let real_hist = std::env::var_os("HISTFILE");

        let tmp = std::env::temp_dir().join(format!("fatfish-fish-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fallback_fish = tmp.join(".local/share/fish/fish_history");
        fs::create_dir_all(fallback_fish.parent().unwrap()).unwrap();
        fs::write(&fallback_fish, b"- cmd: cargo check\n  when: 1791972000\n").unwrap();

        let xdg_root = tmp.join("xdg");
        let xdg_fish = xdg_root.join("fish/fish_history");
        fs::create_dir_all(xdg_fish.parent().unwrap()).unwrap();
        fs::write(&xdg_fish, b"- cmd: cargo build\n  when: 1791972000\n").unwrap();

        // SAFETY: test-only env mutation protected by HOME_ENV mutex; restored below.
        unsafe {
            std::env::set_var("HOME", &tmp);
            std::env::remove_var("XDG_DATA_HOME");
            std::env::remove_var("HISTFILE");
        }
        assert_eq!(history_files(), vec![fallback_fish.clone()]);

        // SAFETY: test-only env mutation protected by HOME_ENV mutex; restored below.
        unsafe {
            std::env::set_var("XDG_DATA_HOME", &xdg_root);
        }
        assert_eq!(history_files(), vec![xdg_fish.clone()]);

        // SAFETY: restore original env vars before drop.
        unsafe {
            match real_home {
                Some(v) => std::env::set_var("HOME", v),
                None => std::env::remove_var("HOME"),
            }
            match real_xdg {
                Some(v) => std::env::set_var("XDG_DATA_HOME", v),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
            match real_hist {
                Some(v) => std::env::set_var("HISTFILE", v),
                None => std::env::remove_var("HISTFILE"),
            }
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}
