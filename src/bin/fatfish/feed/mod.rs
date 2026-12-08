//! `fatfish feed-shell`, `feed-transcripts`, `feed-codex` and `feed-cursor`:
//! the last 30 days of shell commands and of prompts typed to Claude Code,
//! the Codex CLI or the Cursor CLI, read from files on this machine. Like
//! feed-git, a re-run stores nothing new: each item is kept once, by its ref.
//! Anything that looks like it holds a secret is skipped here, not sent.

mod claude;
mod codex;
mod cursor;
mod shell;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Status};
use fatfish::ids::Feeder;
use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{Cli, Fail};

const DAYS: i64 = 30;
/// Lines per ingest call: 100 texts of at most 32 KiB stay under its 8 MiB cap.
const CHUNK: usize = 100;
const MAX_TEXT: usize = 32 * 1024;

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

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn ingest_line(
    feeder: &str,
    text: &str,
    reference: &str,
    locator: &str,
    captured: Option<&str>,
) -> String {
    #[derive(Serialize)]
    struct IngestLine<'a> {
        v: u8,
        feeder: &'a str,
        text: &'a str,
        #[serde(rename = "ref")]
        reference: &'a str,
        locator: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        captured: Option<&'a str>,
    }
    serde_json::to_string(&IngestLine {
        v: 1,
        feeder,
        text,
        reference,
        locator,
        captured,
    })
    .unwrap_or_default()
}

#[derive(Default, Debug, PartialEq)]
struct SkipCounts {
    unknown_outer: usize,
    unknown_payload: usize,
    unknown_role: usize,
    unknown_shape: usize,
    bad_timestamp: usize,
    /// Birth older than the 30-day window: whole session (no parsed times), or
    /// the leading untagged run before the first harness tag.
    old_session: usize,
}

impl SkipCounts {
    fn total(&self) -> usize {
        self.unknown_outer
            + self.unknown_payload
            + self.unknown_role
            + self.unknown_shape
            + self.bad_timestamp
            + self.old_session
    }

    fn add(&mut self, other: Self) {
        self.unknown_outer += other.unknown_outer;
        self.unknown_payload += other.unknown_payload;
        self.unknown_role += other.unknown_role;
        self.unknown_shape += other.unknown_shape;
        self.bad_timestamp += other.bad_timestamp;
        self.old_session += other.old_session;
    }

    fn report(&self) {
        let n = self.total();
        if n == 0 {
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        let label = if self.old_session == n {
            "old session"
        } else if self.bad_timestamp == n {
            "bad timestamp"
        } else {
            "unknown shape"
        };
        eprintln!("skipped {n} line{s} ({label})");
        let parts = [
            ("unknown outer type", self.unknown_outer),
            ("unknown payload type", self.unknown_payload),
            ("unknown role", self.unknown_role),
            ("unknown shape", self.unknown_shape),
            ("bad timestamp", self.bad_timestamp),
            ("old session", self.old_session),
        ];
        let detail: Vec<String> = parts
            .into_iter()
            .filter(|(_, c)| *c > 0)
            .map(|(name, c)| format!("{c} {name}"))
            .collect();
        if detail.len() > 1 {
            eprintln!("  ({})", detail.join(", "));
        }
    }
}

enum FeedGate {
    Ready,
    Done(u8),
}

impl Cli {
    /// Opens the engine, checks `feeder` consent, and drops the engine so the
    /// exclusive journal lock is not held while walking and parsing files on disk.
    fn open_admitted_feed(&self, feeder: Feeder, wait: Duration) -> Result<FeedGate, Fail> {
        let paths = self.paths.as_ref().expect("feed paths");
        let engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(FeedGate::Done(self.fail(Fail::Engine(error)))),
        };
        let hold = engine.source_hold(feeder)?;
        drop(engine);
        if let Some(hold) = hold {
            return Ok(FeedGate::Done(
                self.report(&[Status::Refused { feeder, hold }])?,
            ));
        }
        Ok(FeedGate::Ready)
    }

    /// Common driver for directory-based transcript feeders: argument-count check,
    /// consent gate (lock released before disk walk), root resolution, collection,
    /// skip summary and chunked ingest.
    fn feed_dir(
        &self,
        feeder: Feeder,
        command: &str,
        not_found: &str,
        wait: Duration,
        resolve_root: impl FnOnce(Option<&str>) -> Option<PathBuf>,
        collect: impl FnOnce(&Path, OffsetDateTime) -> (Vec<String>, usize, SkipCounts),
    ) -> Result<u8, Fail> {
        let arg = match self.args.words.as_slice() {
            [] => None,
            [dir] => Some(dir.as_str()),
            _ => {
                return Err(Fail::Usage(format!(
                    "{command} takes at most one folder. See fatfish {command} --help"
                )));
            }
        };
        if let FeedGate::Done(code) = self.open_admitted_feed(feeder, wait)? {
            return Ok(code);
        }
        let Some(root) = resolve_root(arg).filter(|root| root.is_dir()) else {
            eprintln!("{not_found}");
            return Ok(1);
        };
        let (lines, secret, skip) = collect(&root, OffsetDateTime::now_utc());
        skip.report();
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
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        if secret > 0 {
            let s = if secret == 1 { "" } else { "s" };
            eprintln!("Skipped {secret} {what}{s} that may hold a secret.");
        }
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
mod test_support {
    use serde_json::Value;
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    /// Tests that point `HOME` elsewhere hold this: it is one variable for the whole
    /// process, and tests run in parallel.
    pub(super) static HOME_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-10-14T12:00:00Z", &Rfc3339).unwrap()
    }

    pub(super) fn texts(lines: &[String]) -> Vec<String> {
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
}
