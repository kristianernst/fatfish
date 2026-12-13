//! `fatfish feed-shell`, `feed-transcripts`, `feed-codex`, `feed-cursor`,
//! `feed-markdown`, and `feed-sync`: local file collectors over a streaming
//! 256 KiB reader and HMAC-authenticated `feed-stat.v1` cache. Anything that
//! looks like it holds a secret is skipped here, not sent.

mod agents;
mod aider;
mod cache;
mod claude;
mod codex;
mod cursor;
mod gemini;
mod jsonl;
mod markdown;
mod opencode;
mod shell;
pub(crate) mod sync;

use std::borrow::Cow;
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Line, Reader, Reads, Reject, Status, SyncToken};
use fatfish::ids::Feeder;
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use sha2::{Digest, Sha256};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use self::cache::{CacheEntry, CacheKey, StatCache};
use crate::{Cli, Fail};

const DAYS: i64 = 30;
/// Lines per ingest call: up to 500 lines and 7 MiB stay safely under the engine's
/// 500-line / 8 MiB batch cap while minimizing transaction and consent overhead.
const MAX_CHUNK_LINES: usize = 500;
const MAX_CHUNK_BYTES: usize = 7 * 1024 * 1024;
const MAX_TEXT: usize = 32 * 1024;
/// Cap stored assistant replies so explanations and decisions stay searchable
/// without letting giant generated code dumps drown ranking or quota.
const MAX_ASSISTANT_TEXT: usize = 4 * 1024;

/// Formats a coding-agent plain-text reply with its speaker prefix (`Claude: ...`,
/// `Codex: ...`, `Cursor: ...`), cleaned and capped to `MAX_ASSISTANT_TEXT`.
fn format_assistant_reply(agent: &str, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let prefix = format!("{agent}: ");
    let body_cap = MAX_ASSISTANT_TEXT.saturating_sub(prefix.len());
    let cleaned = clean(cut(trimmed, body_cap));
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return None;
    }
    Some(format!("{prefix}{cleaned}"))
}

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

fn window_start(now: OffsetDateTime) -> OffsetDateTime {
    now.checked_sub(time::Duration::days(DAYS))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn check_window(
    at: OffsetDateTime,
    since: OffsetDateTime,
    now: OffsetDateTime,
    counts: &mut ParseCounts,
) -> bool {
    if at > now {
        counts.saw_future = true;
        return false;
    }
    at > since
}

fn locator_from_cwd(cwd: Option<&str>, fallback: &str) -> String {
    cwd.and_then(|cwd| Path::new(cwd).file_name()?.to_str())
        .map(clean)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

fn push_line(lines: &mut Vec<Line>, counts: &mut ParseCounts, res: Result<Line, Reject>) {
    match res {
        Ok(line) => lines.push(line),
        Err(reject) if reject.code == "secret_detected" => counts.secrets += 1,
        Err(_) => counts.rejected += 1,
    }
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

fn path_tag_hex(path: &Path) -> String {
    let mut hash = Sha256::new();
    let bytes = path.as_os_str().as_bytes();
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
    hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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

#[derive(Default, Debug, PartialEq)]
struct ParseCounts {
    secrets: usize,
    rejected: usize,
    saw_future: bool,
    skip: SkipCounts,
}

impl ParseCounts {
    fn add(&mut self, other: Self) {
        self.secrets += other.secrets;
        self.rejected += other.rejected;
        self.saw_future |= other.saw_future;
        self.skip.add(other.skip);
    }

    fn report(&self, what: &str) {
        self.skip.report();
        if self.secrets > 0 {
            let s = if self.secrets == 1 { "" } else { "s" };
            eprintln!("Skipped {} {what}{s} that may hold a secret.", self.secrets);
        }
        if self.rejected > 0 {
            let s = if self.rejected == 1 { "" } else { "s" };
            eprintln!("Skipped {} invalid {what}{s}.", self.rejected);
        }
    }
}

enum FeedGate {
    Ready(SyncToken),
    Done(u8),
}

impl Cli {
    /// Checks `feeder` consent and reads the journal's `SyncToken` on a read-only
    /// connection with zero writer opens.
    fn open_admitted_feed(&self, feeder: Feeder, wait: Duration) -> Result<FeedGate, Fail> {
        let paths = self.paths.as_ref().expect("feed paths");
        let reader = match Reader::open(paths, Rc::new(MonotonicClock::default()), wait) {
            Ok(reader) => reader,
            Err(error) => return Ok(FeedGate::Done(self.fail(Fail::Engine(error)))),
        };
        let hold = reader.source_hold(feeder)?;
        let token = reader.sync_token()?;
        drop(reader);
        if let Some(hold) = hold {
            return Ok(FeedGate::Done(
                self.report(&[Status::Refused { feeder, hold }])?,
            ));
        }
        Ok(FeedGate::Ready(token))
    }

    /// Common driver for directory-based transcript feeders: argument-count check,
    /// read-only consent gate, HMAC stat cache load, root resolution, collection,
    /// skip/rejection summary, and chunked ingest with tombstone enforcement.
    fn feed_dir(
        &self,
        feeder: Feeder,
        command: &str,
        not_found: &str,
        wait: Duration,
        resolve_root: impl FnOnce(Option<&str>) -> Option<PathBuf>,
        collect: impl FnOnce(
            &Path,
            OffsetDateTime,
            SystemTime,
            Option<&StatCache>,
            Option<&CacheKey>,
        ) -> (Vec<Line>, ParseCounts, Vec<CacheEntry>),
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
        let token = match self.open_admitted_feed(feeder, wait)? {
            FeedGate::Ready(token) => token,
            FeedGate::Done(code) => return Ok(code),
        };
        let Some(root) = resolve_root(arg).filter(|root| root.is_dir()) else {
            eprintln!("{not_found}");
            return Ok(1);
        };
        let no_cache = self.args.has("--no-cache");
        let paths = self.paths.as_ref().expect("feed paths");
        let cache_key = (!no_cache).then(|| CacheKey::derive(paths).ok()).flatten();
        let mut cache = cache_key
            .as_ref()
            .map(|k| StatCache::load(paths, k, &token).0);
        let sweep_start = SystemTime::now();
        let (lines, counts, updates) = collect(
            &root,
            OffsetDateTime::now_utc(),
            sweep_start,
            cache.as_ref(),
            cache_key.as_ref(),
        );
        self.feed_with_cache(
            lines,
            counts,
            "prompt",
            wait,
            cache.as_mut(),
            cache_key.as_ref(),
            &token,
            updates,
        )
    }

    /// Ingests non-empty feed lines in bounded chunks through one `Engine`, enforcing
    /// 30-day forget tombstones via `ingest_feed_lines`.
    fn ingest_feed_chunks(
        &self,
        lines: Vec<Line>,
        counts: ParseCounts,
        what: &str,
        wait: Duration,
    ) -> Result<(Vec<Status>, SyncToken), Fail> {
        counts.report(what);
        let paths = self.paths.as_ref().expect("feed paths");
        let mut engine = Engine::open(paths, Rc::new(MonotonicClock::default()), wait)?;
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
            let ingested = engine.ingest_feed_lines(chunk)?;
            statuses.extend(ingested.statuses);
        }
        let post_token = engine.sync_token()?;
        Ok((statuses, post_token))
    }

    /// Persists `feed-stat.v1` updates and ingests lines in bounded chunks.
    /// When `lines` is empty, skips `Engine::open` entirely (zero writer opens).
    #[allow(clippy::too_many_arguments)]
    fn feed_with_cache(
        &self,
        lines: Vec<Line>,
        counts: ParseCounts,
        what: &str,
        wait: Duration,
        cache: Option<&mut StatCache>,
        cache_key: Option<&CacheKey>,
        pre_token: &SyncToken,
        updates: Vec<CacheEntry>,
    ) -> Result<u8, Fail> {
        let paths = self.paths.as_ref().expect("feed paths");
        if lines.is_empty() {
            counts.report(what);
            if let (Some(c), Some(k)) = (cache, cache_key)
                && !updates.is_empty()
            {
                for entry in updates {
                    c.upsert(entry);
                }
                let _ = c.save(paths, k, pre_token);
            }
            return self.report(&[]);
        }
        let (statuses, post_token) = match self.ingest_feed_chunks(lines, counts, what, wait) {
            Ok(res) => res,
            Err(fail) => return Ok(self.fail(fail)),
        };
        let had_write_failed = statuses
            .iter()
            .any(|s| matches!(s, Status::Rejected(r) if r.code == "write_failed"));
        if !had_write_failed
            && let (Some(c), Some(k)) = (cache, cache_key)
            && !updates.is_empty()
        {
            for entry in updates {
                c.upsert(entry);
            }
            let _ = c.save(paths, k, &post_token);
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

        let args = Args::parse(&["feed-transcripts".into(), "--json".into()])
            .ok()
            .unwrap();
        let cli = Cli {
            args,
            json: true,
            paths: Some(Paths::under(&dir).unwrap()),
            stored: Cell::new(0),
        };
        // Hold a shared Reader lock: `open_admitted_feed` uses a read-only connection
        // (zero writer opens), so it must succeed without colliding with another reader.
        let reader_hold =
            fatfish::engine::Reader::open(&paths, clock.clone(), Duration::ZERO).unwrap();
        assert!(matches!(
            cli.open_admitted_feed(fatfish::ids::Feeder::Transcript, Duration::ZERO)
                .ok(),
            Some(super::FeedGate::Done(1))
        ));
        drop(reader_hold);

        // Hold the exclusive writer lock: empty `feed_with_cache` must skip `Engine::open`
        // (which would fail with exit 3 `journal_writer_already_open`).
        let held = Engine::open(&paths, clock, Duration::ZERO).unwrap();
        let token = held.sync_token().unwrap();
        let counts = super::ParseCounts {
            secrets: 2,
            ..super::ParseCounts::default()
        };
        assert_eq!(
            cli.feed_with_cache(
                Vec::new(),
                counts,
                "prompt",
                Duration::ZERO,
                None,
                None,
                &token,
                Vec::new(),
            )
            .ok(),
            Some(0)
        );

        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
