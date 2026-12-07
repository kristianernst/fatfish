//! `fatfish feed-shell`, `feed-transcripts`, `feed-codex` and `feed-cursor`:
//! the last 30 days of shell commands and of prompts typed to Claude Code,
//! the Codex CLI or the Cursor CLI, read from files on this machine. Like
//! feed-git, a re-run stores nothing new: each item is kept once, by its ref.
//! Anything that looks like it holds a secret is skipped here, not sent.

mod claude;
mod codex;
mod cursor;
mod shell;

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Status};
use fatfish::ids::Feeder;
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

enum FeedGate {
    Ready(Box<Engine>),
    Done(u8),
}

impl Cli {
    /// Opens the engine and checks `feeder` consent before walking any files on disk.
    fn open_admitted_feed(&self, feeder: Feeder, wait: Duration) -> Result<FeedGate, Fail> {
        let paths = self.paths.as_ref().expect("feed paths");
        let engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(FeedGate::Done(self.fail(Fail::Engine(error)))),
        };
        if let Some(hold) = engine.source_hold(feeder)? {
            return Ok(FeedGate::Done(
                self.report(&[Status::Refused { feeder, hold }])?,
            ));
        }
        Ok(FeedGate::Ready(Box::new(engine)))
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
        self.feed_into(&mut engine, lines, secret, what)
    }

    fn feed_into(
        &self,
        engine: &mut Engine,
        lines: &[String],
        secret: usize,
        what: &str,
    ) -> Result<u8, Fail> {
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
