//! `fatfish feed-shell`, `feed-transcripts`, `feed-codex` and `feed-cursor`:
//! the last 30 days of shell commands and of prompts typed to Claude Code,
//! the Codex CLI or the Cursor CLI, read from files on this machine. Like
//! feed-git, a re-run stores nothing new: each item is kept once, by its ref.
//! Anything that looks like it holds a secret is skipped here, not sent.

mod claude;
mod codex;
mod cursor;
mod shell;

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Line, Status};
use fatfish::ids::Feeder;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::{Cli, Fail};

const DAYS: i64 = 30;
/// Lines per ingest call: up to 500 lines and 7 MiB stay safely under the engine's
/// 500-line / 8 MiB batch cap while minimizing transaction and consent overhead.
const MAX_CHUNK_LINES: usize = 500;
const MAX_CHUNK_BYTES: usize = 7 * 1024 * 1024;
const MAX_TEXT: usize = 32 * 1024;

fn utc_second(at: OffsetDateTime) -> OffsetDateTime {
    let utc = at.to_offset(UtcOffset::UTC);
    utc.replace_nanosecond(0).unwrap_or(utc)
}

fn rfc3339(at: OffsetDateTime) -> String {
    utc_second(at).format(&Rfc3339).unwrap_or_default()
}

/// Drop C0 controls but tab and newline, as feed-git does for a message.
fn clean(text: &str) -> String {
    if text
        .bytes()
        .all(|b| (0x20..=0x7e).contains(&b) || b == b'\t' || b == b'\n')
    {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !c.is_control() || c == '\t' || c == '\n' {
            out.push(c);
        }
    }
    out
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

/// Deserializes a JSON string as `Some(Cow<'de, str>)` (borrowing directly from
/// the input slice when unescaped) and skips any other JSON value (`null`, bool,
/// number, array, object) as `None` with zero heap allocations.
struct OptStr<'de>(Option<Cow<'de, str>>);

impl<'de> Deserialize<'de> for OptStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptStrVisitor;
        impl<'de> Visitor<'de> for OptStrVisitor {
            type Value = OptStr<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(OptStr(Some(Cow::Borrowed(v))))
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(OptStr(Some(Cow::Owned(v.to_owned()))))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(OptStr(Some(Cow::Owned(v))))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(OptStr(None))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(OptStr(None))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(OptStr(None))
            }
        }
        deserializer.deserialize_any(OptStrVisitor)
    }
}

/// Deserializes a JSON boolean and skips any non-boolean JSON value as `false`
/// with zero heap allocations (matching `Value::as_bool().unwrap_or(false)`).
struct OptBool(bool);

impl<'de> Deserialize<'de> for OptBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptBoolVisitor;
        impl<'de> Visitor<'de> for OptBoolVisitor {
            type Value = OptBool;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(OptBool(v))
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(OptBool(false))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(OptBool(false))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(OptBool(false))
            }
        }
        deserializer.deserialize_any(OptBoolVisitor)
    }
}

/// Deserializes JSON `null` as `false` and skips any non-null JSON value as `true`
/// with zero heap allocations (matching `!value.is_null()`).
struct NonNull(bool);

impl<'de> Deserialize<'de> for NonNull {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NonNullVisitor;
        impl<'de> Visitor<'de> for NonNullVisitor {
            type Value = NonNull;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(NonNull(false))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(NonNull(false))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(NonNull(true))
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(NonNull(true))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(NonNull(true))
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(NonNull(true))
            }

            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(NonNull(true))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(NonNull(true))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(NonNull(true))
            }
        }
        deserializer.deserialize_any(NonNullVisitor)
    }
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
        collect: impl FnOnce(&Path, OffsetDateTime) -> (Vec<Line>, usize, SkipCounts),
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
        self.feed(lines, secret, "prompt", wait)
    }

    /// Chunks of 100 through one engine. Exit 1 when a line was rejected; an
    /// engine error stops the run with its exit. When `lines` is empty, skips the
    /// second `Engine::open` entirely.
    fn feed(
        &self,
        lines: Vec<Line>,
        secret: usize,
        what: &str,
        wait: Duration,
    ) -> Result<u8, Fail> {
        if lines.is_empty() {
            if secret > 0 {
                let s = if secret == 1 { "" } else { "s" };
                eprintln!("Skipped {secret} {what}{s} that may hold a secret.");
            }
            return self.report(&[]);
        }
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = match Engine::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(engine) => engine,
            Err(error) => return Ok(self.fail(Fail::Engine(error))),
        };
        if secret > 0 {
            let s = if secret == 1 { "" } else { "s" };
            eprintln!("Skipped {secret} {what}{s} that may hold a secret.");
        }
        let mut statuses = Vec::with_capacity(lines.len());
        let mut iter = lines.into_iter().peekable();
        while iter.peek().is_some() {
            let mut chunk = Vec::with_capacity(MAX_CHUNK_LINES.min(iter.len()));
            let mut chunk_bytes = 0usize;
            while let Some(next) = iter.peek() {
                let est = next.text().len()
                    + next.reference().map_or(0, str::len)
                    + next.locator().map_or(0, str::len)
                    + 64;
                if !chunk.is_empty()
                    && (chunk.len() >= MAX_CHUNK_LINES
                        || chunk_bytes.saturating_add(est) > MAX_CHUNK_BYTES)
                {
                    break;
                }
                chunk_bytes = chunk_bytes.saturating_add(est);
                chunk.push(iter.next().expect("peeked"));
            }
            match engine.ingest_lines(chunk) {
                Ok(more) => statuses.extend(more),
                Err(error) => return Ok(self.fail(Fail::Engine(error))),
            }
        }
        self.report(&statuses)
    }
}

#[cfg(test)]
mod test_support {
    use fatfish::engine::Line;
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    use super::rfc3339;

    /// Tests that point `HOME` elsewhere hold this: it is one variable for the whole
    /// process, and tests run in parallel.
    pub(super) static HOME_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(super) fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-10-14T12:00:00Z", &Rfc3339).unwrap()
    }

    pub(super) fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.text().to_owned()).collect()
    }

    pub(super) fn refs(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.reference().unwrap().to_owned())
            .collect()
    }

    pub(super) fn captured_rfc3339(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| rfc3339(l.captured().unwrap()))
            .collect()
    }

    #[test]
    fn feed_skips_second_engine_open_when_lines_are_empty() {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::Duration;

        use fatfish::clock::ManualClock;
        use fatfish::engine::{Engine, Paths};

        use crate::{Args, Cli};

        let dir =
            std::env::temp_dir().join(format!("fatfish-feed-empty-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::under(&dir).unwrap();
        let clock = Rc::new(ManualClock::new(0));
        Engine::init(&paths, clock.clone(), Duration::ZERO).unwrap();

        // Hold the exclusive writer lock: if `Cli::feed` tried to call `Engine::open`
        // for an empty batch, it would fail with exit 3 (`journal_writer_already_open`).
        let _held = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        let args = Args::parse(&["feed-transcripts".into(), "--json".into()])
            .ok()
            .unwrap();
        let cli = Cli {
            args,
            json: true,
            paths: Some(Paths::under(&dir).unwrap()),
            stored: Cell::new(0),
        };
        assert_eq!(
            cli.feed(Vec::new(), 2, "prompt", Duration::ZERO).ok(),
            Some(0)
        );

        drop(_held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
