//! Zero-socket stdio JSONL bridge (`fatfish rpc`): reads one JSON request per line on stdin,
//! keeps a `PRAGMA data_version`-checked read-only `ReaderCache` warm across read calls (never
//! holding `writer.lock` across idle waits; invalidated immediately on write commands, storage/I/O
//! errors, or shutdown), and flushes one JSON reply line on stdout.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::process::Child;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{
    DEFAULT_SIMILAR_DISTANCE, Engine, Error, Hit, Line, MaterializedImage, Moment, Query,
    ReaderCache, Reads, SimilarHit, SimilarQuery, Status, Window,
};
use fatfish::ids::Feeder;
use serde::Serialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use zeroize::{Zeroize, Zeroizing};

use super::{
    Cli, Fail, MAX_INPUT_BYTES, Ordered, V1, feed, feed_git, hold_code, local_offset, show_item,
    status,
};

/// JSON value whose string/key buffers are scrubbed on drop so plaintext never lingers across
/// idle waits in the long-lived `fatfish rpc` process.
pub(super) struct SensitiveValue(pub(super) Value);

impl SensitiveValue {
    fn take(&mut self) -> Value {
        std::mem::take(&mut self.0)
    }
}

impl Drop for SensitiveValue {
    fn drop(&mut self) {
        zeroize_value(&mut self.0);
    }
}

fn zeroize_value(value: &mut Value) {
    match value {
        Value::String(s) => s.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(zeroize_value),
        Value::Object(map) => {
            for (mut k, mut v) in std::mem::take(map) {
                k.zeroize();
                zeroize_value(&mut v);
            }
        }
        _ => {}
    }
}

pub(super) trait Scrub {
    fn scrub(&mut self);
}

/// RAII guard that zeroizes sensitive response structs on drop (normal return or error).
pub(super) struct Scrubbed<T: Scrub>(pub(super) T);

impl<T: Scrub> Drop for Scrubbed<T> {
    fn drop(&mut self) {
        self.0.scrub();
    }
}

impl Scrub for Hit {
    fn scrub(&mut self) {
        self.id.zeroize();
        if let Some(r) = &mut self.reference {
            r.zeroize();
        }
        if let Some(l) = &mut self.locator {
            l.zeroize();
        }
        self.at.zeroize();
        self.snippet.zeroize();
        if let Some(dup) = &mut self.near_duplicate_of {
            dup.zeroize();
        }
    }
}

impl Scrub for SimilarHit {
    fn scrub(&mut self) {
        self.hit.scrub();
    }
}

impl Scrub for Moment {
    fn scrub(&mut self) {
        self.id.zeroize();
        self.day.zeroize();
        self.display_time.zeroize();
        self.started_at.zeroize();
        self.ended_at.zeroize();
        self.title.zeroize();
        self.apps.iter_mut().for_each(String::zeroize);
        self.item_ids.iter_mut().for_each(String::zeroize);
    }
}

impl Scrub for MaterializedImage {
    fn scrub(&mut self) {
        self.mime_type.zeroize();
    }
}

impl<T: Scrub> Scrub for Vec<T> {
    fn scrub(&mut self) {
        self.iter_mut().for_each(Scrub::scrub);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum LineStatus {
    Eof,
    Line,
    TooLarge,
}

/// Fixed-memory zeroizing line reader: caps buffered lines at `max_bytes`, drains oversized lines
/// in 8 KiB chunks with zero extra heap allocation, and scrubs consumed chunks immediately.
pub(super) struct LineReader<R> {
    inner: R,
    buf: Zeroizing<[u8; 8192]>,
    pos: usize,
    end: usize,
}

impl<R: Read> LineReader<R> {
    pub(super) fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Zeroizing::new([0u8; 8192]),
            pos: 0,
            end: 0,
        }
    }

    pub(super) fn read_line(
        &mut self,
        out: &mut Zeroizing<Vec<u8>>,
        max_bytes: usize,
    ) -> std::io::Result<LineStatus> {
        out.zeroize();
        let mut total = 0usize;
        let mut too_large = false;
        loop {
            if self.pos == self.end {
                self.pos = 0;
                self.end = 0;
                let n = loop {
                    match self.inner.read(&mut self.buf[..]) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => {
                            out.zeroize();
                            return Err(e);
                        }
                    }
                };
                if n == 0 {
                    return Ok(if too_large {
                        LineStatus::TooLarge
                    } else if total == 0 {
                        LineStatus::Eof
                    } else {
                        LineStatus::Line
                    });
                }
                self.end = n;
            }
            let start = self.pos;
            let avail = &self.buf[start..self.end];
            let (take, found_nl) = match avail.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (avail.len(), false),
            };
            total = total.saturating_add(take);
            if !too_large {
                if total > max_bytes {
                    out.zeroize();
                    too_large = true;
                } else {
                    out.extend_from_slice(&avail[..take]);
                }
            }
            self.buf[start..start + take].zeroize();
            self.pos = start + take;
            if found_nl {
                return Ok(if too_large {
                    LineStatus::TooLarge
                } else {
                    LineStatus::Line
                });
            }
        }
    }
}

/// Coalesces background `embed --backfill` (and on-demand `embed --worker`) children in
/// long-lived `fatfish rpc` and reaps every exited child via `try_wait()` (and `wait()` on
/// shutdown for backfill) so zero zombie (`Z`) processes ever accumulate.
#[derive(Default)]
pub(super) struct BackgroundEmbed {
    worker: Option<Child>,
    backfill: Option<Child>,
    pending: bool,
}

impl BackgroundEmbed {
    pub(super) fn reap(&mut self, cli: &Cli) {
        reap_slot(&mut self.worker);
        if reap_slot(&mut self.backfill) && self.pending {
            self.pending = false;
            self.start(cli);
        }
    }

    pub(super) fn schedule(&mut self, cli: &Cli) {
        reap_slot(&mut self.worker);
        reap_slot(&mut self.backfill);
        if self.backfill.is_some() {
            self.pending = true;
            return;
        }
        self.pending = false;
        self.start(cli);
    }

    fn start(&mut self, cli: &Cli) {
        if self.worker.is_none() {
            self.worker = cli.spawn_worker_if_needed();
        }
        self.backfill = cli.spawn_backfill();
    }

    pub(super) fn shutdown(&mut self) {
        // Reap an already-exited worker without blocking shutdown on a live 90s idle daemon.
        reap_slot(&mut self.worker);
        if let Some(mut child) = self.backfill.take() {
            let _ = child.wait();
        }
    }
}

impl Drop for BackgroundEmbed {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Reaps an exited child via non-blocking `try_wait()`, returning `true` when the slot is free.
fn reap_slot(slot: &mut Option<Child>) -> bool {
    if let Some(child) = slot.as_mut() {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => *slot = None,
            Ok(None) => return false,
        }
    }
    true
}

impl Cli {
    pub(super) fn rpc(&self, wait: Duration) -> Result<u8, Fail> {
        let stdin = std::io::stdin();
        let mut reader = LineReader::new(stdin.lock());
        let mut stdout = std::io::stdout().lock();
        let mut buf = Zeroizing::new(Vec::new());
        let mut embed = BackgroundEmbed::default();
        let mut reader_cache = ReaderCache::new();
        let mut hook_cache = feed_git::GlobalHookCache::new();
        let mut sync_cache = feed::sync::SyncSessionCache::new();
        let mut view_sweeper = super::media::ViewSweeper::new();
        let max_bytes = usize::try_from(MAX_INPUT_BYTES).unwrap_or(usize::MAX);
        loop {
            embed.reap(self);
            match reader.read_line(&mut buf, max_bytes)? {
                LineStatus::Eof => break,
                LineStatus::TooLarge => {
                    buf.zeroize();
                    write_reply(&mut stdout, &Value::Null, Err(Error::of("batch_too_large")))?;
                    continue;
                }
                LineStatus::Line => {}
            }
            embed.reap(self);
            let req = {
                let parsed = match std::str::from_utf8(&buf) {
                    Ok(s) => {
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(
                                serde_json::from_str::<Value>(trimmed)
                                    .ok()
                                    .filter(Value::is_object),
                            )
                        }
                    }
                    Err(_) => Some(None),
                };
                buf.zeroize();
                match parsed {
                    None => continue,
                    Some(Some(v)) => SensitiveValue(v),
                    Some(None) => {
                        write_reply(&mut stdout, &Value::Null, Err(Error::of("invalid_json")))?;
                        continue;
                    }
                }
            };
            let id = SensitiveValue(req.0.get("id").cloned().unwrap_or(Value::Null));
            let reply = self.dispatch_rpc(
                &req.0,
                wait,
                &mut embed,
                &mut reader_cache,
                &mut hook_cache,
                &mut sync_cache,
                &mut view_sweeper,
            );
            drop(req);
            write_reply(&mut stdout, &id.0, reply)?;
        }
        reader_cache.invalidate();
        embed.shutdown();
        Ok(0)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_rpc(
        &self,
        req: &Value,
        wait: Duration,
        embed: &mut BackgroundEmbed,
        reader_cache: &mut ReaderCache,
        hook_cache: &mut feed_git::GlobalHookCache,
        sync_cache: &mut feed::sync::SyncSessionCache,
        view_sweeper: &mut super::media::ViewSweeper,
    ) -> Result<SensitiveValue, Error> {
        let paths = self.paths.as_ref().expect("rpc paths");
        view_sweeper.maybe_sweep(&paths.views);
        let clock = Rc::new(MonotonicClock::default());
        let cmd = req
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::of("usage"))?;
        match cmd {
            "status" => {
                let health = reader_cache.with_reader(paths, clock, wait, |r| r.status())?;
                let hook = hook_cache.is_installed(paths);
                serde_json::to_value(status::payload(&health, &local_offset, hook))
                    .map(SensitiveValue)
                    .map_err(|_| Error::of("internal"))
            }
            "recent" => {
                let query = rpc_query(req)?;
                let hits =
                    Scrubbed(reader_cache.with_reader(paths, clock, wait, |r| r.recent(&query))?);
                hits_value(&hits.0)
            }
            "moments" => {
                let query = rpc_query(req)?;
                let include_items = opt_bool(req, "include_items")?;
                let (moments, items) = reader_cache.with_reader(paths, clock, wait, |r| {
                    let now = OffsetDateTime::now_utc();
                    if include_items {
                        let (moments, items) =
                            r.recent_moments_with_items(&query, now, &local_offset)?;
                        Ok((Scrubbed(moments), Scrubbed(items)))
                    } else {
                        let moments = r.recent_moments(&query, now, &local_offset)?;
                        Ok((Scrubbed(moments), Scrubbed(Vec::new())))
                    }
                })?;
                moments_value(&moments.0, include_items.then_some(items.0.as_slice()))
            }
            "search" => {
                let terms = req
                    .get("terms")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let query = rpc_query(req)?;
                let hits = Scrubbed(
                    reader_cache.with_reader(paths, clock, wait, |r| r.search(terms, &query))?,
                );
                hits_value(&hits.0)
            }
            "show" => {
                if let Some(v) = req.get("ids") {
                    let ids = v.as_array().ok_or_else(|| Error::of("usage"))?;
                    let ids: Vec<&str> = ids
                        .iter()
                        .map(|v| v.as_str().ok_or_else(|| Error::of("usage")))
                        .collect::<Result<_, _>>()?;
                    let hits = Scrubbed(
                        reader_cache.with_reader(paths, clock, wait, |r| r.show_many(&ids))?,
                    );
                    let mut out = SensitiveValue(Value::Array(Vec::with_capacity(hits.0.len())));
                    if let Value::Array(arr) = &mut out.0 {
                        for hit in &hits.0 {
                            arr.push(show_value(hit)?.take());
                        }
                    }
                    return Ok(out);
                }
                let id = req
                    .get("item_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let hit = Scrubbed(reader_cache.with_reader(paths, clock, wait, |r| r.show(id))?);
                show_value(&hit.0)
            }
            "show_image" => {
                view_sweeper.sweep_now(&paths.views);
                let id = req
                    .get("item_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let view = Scrubbed(reader_cache.with_reader(paths, clock, wait, |r| {
                    match r.materialize_ephemeral_image(id, &paths.views) {
                        Ok(view) => Ok(Ok(view)),
                        // Keep the warm reader alive when an item simply has no retained image.
                        Err(err) if err.code == "image_not_found" => Ok(Err(err)),
                        Err(err) => Err(err),
                    }
                })??);
                #[derive(Serialize)]
                struct ShowImageReply<'a> {
                    id: &'a str,
                    image_path: &'a Path,
                    mime_type: &'a str,
                    width: u32,
                    height: u32,
                }
                serde_json::to_value(ShowImageReply {
                    id,
                    image_path: &view.0.path,
                    mime_type: &view.0.mime_type,
                    width: view.0.width,
                    height: view.0.height,
                })
                .map(SensitiveValue)
                .map_err(|_| Error::of("internal"))
            }
            "similar" => {
                let id = req
                    .get("item_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let query = rpc_similar_query(req)?;
                let hits = Scrubbed(
                    reader_cache.with_reader(paths, clock, wait, |r| r.similar(id, &query))?,
                );
                similar_hits_value(&hits.0)
            }
            // Write commands immediately drop the cached reader before opening Engine.
            "note" => {
                reader_cache.invalidate();
                let text = req
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let reference = opt_str(req, "ref")?;
                let locator = opt_str(req, "locator")?;
                let status = match Line::new(
                    Feeder::Note,
                    Zeroizing::new(text.to_owned()),
                    reference,
                    locator,
                ) {
                    Ok(line) => {
                        let mut engine = Engine::open(paths, clock, wait)?;
                        engine.store(&line)?
                    }
                    Err(reject) => Status::Rejected(reject),
                };
                if matches!(status, Status::Ok(_)) {
                    embed.schedule(self);
                }
                Ok(status_value(&status))
            }
            "capture" => {
                reader_cache.invalidate();
                let parsed = match req.get("window") {
                    Some(Value::String(s)) => Window::parse(s.as_bytes()),
                    Some(v @ Value::Object(_)) => {
                        let raw = Zeroizing::new(
                            serde_json::to_vec(v).map_err(|_| Error::of("invalid_json"))?,
                        );
                        Window::parse(&raw)
                    }
                    _ => return Err(Error::of("usage")),
                };
                let status = match parsed.and_then(Window::line) {
                    Ok(line) => {
                        let mut engine = Engine::open(paths, clock, wait)?;
                        engine.store(&line)?
                    }
                    Err(reject) => Status::Rejected(reject),
                };
                if matches!(status, Status::Ok(_)) {
                    embed.schedule(self);
                }
                Ok(status_value(&status))
            }
            "sync" => {
                let budget_ms = match req.get("budget_ms") {
                    None | Some(Value::Null) => feed::sync::DEFAULT_BUDGET_MS,
                    Some(v) => v
                        .as_u64()
                        .ok_or_else(|| Error::of("usage"))?
                        .clamp(feed::sync::MIN_BUDGET_MS, feed::sync::MAX_BUDGET_MS),
                };
                let no_cache = opt_bool(req, "no_cache")?;
                let feeders = match req.get("feeders") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let arr = v.as_array().ok_or_else(|| Error::of("usage"))?;
                        let mut list = Vec::with_capacity(arr.len());
                        for item in arr {
                            let name = item.as_str().ok_or_else(|| Error::of("usage"))?;
                            list.push(Feeder::parse(name).ok_or_else(|| Error::of("usage"))?);
                        }
                        Some(list)
                    }
                };
                let opts = feed::sync::SyncOptions {
                    feeders,
                    budget_ms,
                    no_cache,
                };
                let report =
                    feed::sync::run_sync(paths, wait, &opts, Some(sync_cache), Some(reader_cache))?;
                if report.stored > 0 {
                    embed.schedule(self);
                }
                serde_json::to_value(report)
                    .map(SensitiveValue)
                    .map_err(|_| Error::of("internal"))
            }
            _ => Err(Error::of("usage")),
        }
    }
}

fn opt_str<'a>(req: &'a Value, key: &str) -> Result<Option<&'a str>, Error> {
    match req.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(Error::of("usage")),
    }
}

fn opt_bool(req: &Value, key: &str) -> Result<bool, Error> {
    match req.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(Error::of("usage")),
    }
}

fn rpc_query(req: &Value) -> Result<Query, Error> {
    let mut query = Query::default();
    if let Some(v) = req.get("limit") {
        let n = v.as_u64().ok_or_else(|| Error::of("usage"))?;
        query.limit = usize::try_from(n).map_err(|_| Error::of("usage"))?;
    }
    if let Some(v) = req.get("snippet_bytes") {
        let n = v.as_u64().ok_or_else(|| Error::of("usage"))?;
        query.snippet_bytes = usize::try_from(n).map_err(|_| Error::of("usage"))?;
    }
    query.since = opt_str(req, "since")?.map(str::to_owned);
    if let Some(v) = req.get("feeders") {
        let arr = v.as_array().ok_or_else(|| Error::of("usage"))?;
        for item in arr {
            let name = item.as_str().ok_or_else(|| Error::of("usage"))?;
            query
                .feeders
                .push(Feeder::parse(name).ok_or_else(|| Error::of("usage"))?);
        }
    } else if let Some(name) = opt_str(req, "feeder")? {
        query
            .feeders
            .push(Feeder::parse(name).ok_or_else(|| Error::of("usage"))?);
    }
    query.images_only = opt_bool(req, "has_image")?;
    Ok(query)
}

fn rpc_similar_query(req: &Value) -> Result<SimilarQuery, Error> {
    let mut query = SimilarQuery {
        max_distance: DEFAULT_SIMILAR_DISTANCE,
        ..SimilarQuery::default()
    };
    if let Some(v) = req.get("limit").filter(|v| !v.is_null()) {
        let n = v.as_u64().ok_or_else(|| Error::of("usage"))?;
        query.limit = usize::try_from(n).map_err(|_| Error::of("usage"))?;
    }
    if let Some(v) = req.get("max_distance").filter(|v| !v.is_null()) {
        let d = v.as_f64().ok_or_else(|| Error::of("usage"))?;
        if !d.is_finite() || !(0.0..=1.0).contains(&d) {
            return Err(Error::of("usage"));
        }
        query.max_distance = d;
    }
    if let Some(v) = req.get("snippet_bytes").filter(|v| !v.is_null()) {
        let n = v.as_u64().ok_or_else(|| Error::of("usage"))?;
        query.snippet_bytes = usize::try_from(n).map_err(|_| Error::of("usage"))?;
    }
    query.since = opt_str(req, "since")?.map(str::to_owned);
    Ok(query)
}

fn hits_value(hits: &[Hit]) -> Result<SensitiveValue, Error> {
    let mut out = SensitiveValue(Value::Array(Vec::with_capacity(hits.len())));
    if let Value::Array(arr) = &mut out.0 {
        for hit in hits {
            arr.push(
                serde_json::to_value(V1 { v: 1, body: hit }).map_err(|_| Error::of("internal"))?,
            );
        }
    }
    Ok(out)
}

fn similar_hits_value(hits: &[SimilarHit]) -> Result<SensitiveValue, Error> {
    let mut out = SensitiveValue(Value::Array(Vec::with_capacity(hits.len())));
    if let Value::Array(arr) = &mut out.0 {
        for hit in hits {
            arr.push(
                serde_json::to_value(V1 { v: 1, body: hit }).map_err(|_| Error::of("internal"))?,
            );
        }
    }
    Ok(out)
}

fn moments_value(moments: &[Moment], items: Option<&[Hit]>) -> Result<SensitiveValue, Error> {
    let mut moments_json =
        SensitiveValue(serde_json::to_value(moments).map_err(|_| Error::of("internal"))?);
    let mut map = serde_json::Map::with_capacity(if items.is_some() { 3 } else { 2 });
    map.insert("schema_version".into(), json!(1));
    map.insert("moments".into(), moments_json.take());
    let mut out = SensitiveValue(Value::Object(map));
    if let Some(hits) = items {
        let mut hits_json = hits_value(hits)?;
        if let Value::Object(obj) = &mut out.0 {
            obj.insert("items".into(), hits_json.take());
        }
    }
    Ok(out)
}

fn show_value(hit: &Hit) -> Result<SensitiveValue, Error> {
    serde_json::to_value(show_item(hit))
        .map(SensitiveValue)
        .map_err(|_| Error::of("internal"))
}

fn status_value(status: &Status) -> SensitiveValue {
    SensitiveValue(match status {
        Status::Ok(id) => json!({"status": "ok", "id": id}),
        Status::Dup(Some(id)) => json!({"status": "dup", "id": id}),
        Status::Dup(None) => json!({"status": "dup"}),
        Status::Gap => json!({"status": "gap"}),
        Status::Rejected(reject) => json!({"status": "rejected", "code": reject.code}),
        Status::Refused { hold, .. } => {
            json!({"status": "rejected", "code": hold_code(*hold)})
        }
    })
}

fn write_reply(
    out: &mut impl Write,
    id: &Value,
    reply: Result<SensitiveValue, Error>,
) -> std::io::Result<()> {
    let line = Zeroizing::new(match reply {
        Ok(mut result) => {
            let mut fields = [
                ("id", id.clone()),
                ("ok", json!(true)),
                ("result", result.take()),
            ];
            let encoded = serde_json::to_string(&Ordered(&fields));
            for (_, v) in &mut fields {
                zeroize_value(v);
            }
            encoded.map_err(std::io::Error::other)?
        }
        Err(error) => {
            let mut fields = [
                ("id", id.clone()),
                ("ok", json!(false)),
                ("code", json!(error.code)),
                ("retryable", json!(error.retryable())),
            ];
            let encoded = serde_json::to_string(&Ordered(&fields));
            for (_, v) in &mut fields {
                zeroize_value(v);
            }
            encoded.map_err(std::io::Error::other)?
        }
    });
    writeln!(out, "{}", line.as_str())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_reader_caps_oversized_lines_and_stays_aligned() {
        let mut input = Vec::new();
        input.extend_from_slice(b"ok-1\n");
        input.extend(std::iter::repeat_n(b'x', 32 * 1024));
        input.push(b'\n');
        input.extend_from_slice(b"ok-2\n");
        input.extend_from_slice(b"eof-no-nl");

        let mut reader = LineReader::new(&input[..]);
        let mut out = Zeroizing::new(Vec::new());

        assert_eq!(reader.read_line(&mut out, 64).unwrap(), LineStatus::Line);
        assert_eq!(&*out, b"ok-1\n");

        assert_eq!(
            reader.read_line(&mut out, 64).unwrap(),
            LineStatus::TooLarge
        );
        assert!(out.is_empty());

        assert_eq!(reader.read_line(&mut out, 64).unwrap(), LineStatus::Line);
        assert_eq!(&*out, b"ok-2\n");

        assert_eq!(reader.read_line(&mut out, 64).unwrap(), LineStatus::Line);
        assert_eq!(&*out, b"eof-no-nl");

        assert_eq!(reader.read_line(&mut out, 64).unwrap(), LineStatus::Eof);
        assert!(reader.buf.iter().all(|&b| b == 0));
    }

    #[test]
    fn background_embed_coalesces_and_reaps_zero_zombies_across_repeated_write_rpcs() {
        use std::cell::Cell;
        use std::fs;
        use std::time::Instant;

        use fatfish::engine::{Ask, Paths};

        let root = std::env::temp_dir().join(format!(
            "fatfish-rpc-zombie-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = Paths::under(&root).unwrap();
        let clock = Rc::new(MonotonicClock::default());
        Engine::init(&paths, clock.clone(), Duration::from_secs(5)).unwrap();
        let mut engine = Engine::open(&paths, clock, Duration::from_secs(5)).unwrap();
        engine.set_source(Feeder::Note, Ask::Enable).unwrap();
        drop(engine);

        // Plant dummy model + runtime files so `embed_ready_exe()` triggers spawning.
        let model_dir = fatfish::journal::model_dir(&paths.key);
        fs::create_dir_all(model_dir.join("onnx")).unwrap();
        fs::write(model_dir.join("tokenizer.json"), b"dummy").unwrap();
        fs::write(model_dir.join("onnx/model_quantized.onnx"), b"dummy").unwrap();
        fs::write(model_dir.join("onnx/model_quantized.onnx_data"), b"dummy").unwrap();
        let runtime_dir = fatfish::journal::runtime_dir(&paths.key);
        fs::create_dir_all(&runtime_dir).unwrap();
        fs::write(runtime_dir.join(fatfish::journal::runtime_file()), b"dummy").unwrap();

        let cli = Cli {
            args: crate::Args {
                home: Some(root.clone()),
                ..crate::Args::default()
            },
            json: true,
            paths: Some(paths),
            stored: Cell::new(0),
        };
        let mut embed = BackgroundEmbed::default();
        let mut reader_cache = ReaderCache::new();
        let mut hook_cache = feed_git::GlobalHookCache::new();
        let mut sync_cache = feed::sync::SyncSessionCache::new();
        let mut view_sweeper = crate::media::ViewSweeper::new();
        let mut spawned_pids: Vec<i32> = Vec::new();

        for i in 0..20usize {
            embed.reap(&cli);
            let req = json!({
                "id": i,
                "cmd": "note",
                "text": format!("synthetic rpc zombie regression note {i}"),
                "ref": format!("rpc-z-{i}")
            });
            let reply = cli
                .dispatch_rpc(
                    &req,
                    Duration::from_secs(5),
                    &mut embed,
                    &mut reader_cache,
                    &mut hook_cache,
                    &mut sync_cache,
                    &mut view_sweeper,
                )
                .unwrap();
            assert_eq!(reply.0["status"], "ok");
            if let Some(child) = embed.backfill.as_ref() {
                let pid = child.id() as i32;
                if !spawned_pids.contains(&pid) {
                    spawned_pids.push(pid);
                }
            }
            if let Some(child) = embed.worker.as_ref() {
                let pid = child.id() as i32;
                if !spawned_pids.contains(&pid) {
                    spawned_pids.push(pid);
                }
            }
            // Wait briefly on every few writes so fast-exiting children complete and get reaped
            // across subsequent RPC iterations (rather than only at shutdown).
            if i % 4 == 3 {
                let deadline = Instant::now() + Duration::from_secs(2);
                while (embed.backfill.is_some() || embed.worker.is_some())
                    && Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(10));
                    embed.reap(&cli);
                }
            }
        }

        // Coalescing check: while one backfill child is live, repeated schedules coalesce into
        // `pending = true` instead of spawning concurrent children.
        embed.shutdown();
        let blocker = std::process::Command::new("/bin/sleep")
            .arg("0.2")
            .spawn()
            .unwrap();
        let blocker_pid = blocker.id() as i32;
        embed.backfill = Some(blocker);
        embed.pending = false;
        embed.schedule(&cli);
        embed.schedule(&cli);
        assert!(
            embed.pending,
            "overlapping write must coalesce into pending"
        );
        assert_eq!(
            embed.backfill.as_ref().map(Child::id),
            Some(blocker_pid as u32),
            "live child must not be replaced or forked alongside"
        );
        embed.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while embed.worker.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            embed.reap(&cli);
        }

        assert!(
            !spawned_pids.is_empty(),
            "test must have actually spawned background embed children"
        );
        for pid in spawned_pids.into_iter().chain(std::iter::once(blocker_pid)) {
            let mut status: libc::c_int = 0;
            // SAFETY: non-blocking waitpid probe checks no zombie remains in the process table.
            let rc = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
            assert_eq!(
                rc, -1,
                "child pid {pid} was not reaped (waitpid returned {rc})"
            );
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ECHILD),
                "expected ECHILD for reaped pid {pid}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }
}
