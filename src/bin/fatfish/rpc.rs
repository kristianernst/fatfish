//! Zero-socket stdio JSONL bridge (`fatfish rpc`): reads one JSON request per line on stdin,
//! opens a short-lived `Reader` or `Engine` per call (keeping `VerifiedCipher` warm in-process
//! while never holding `writer.lock` across idle waits), and flushes one JSON reply line on stdout.

use std::io::{ErrorKind, Read, Write};
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Error, Hit, Hold, Line, Query, Reader, Reads, Status, Window};
use fatfish::ids::Feeder;
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

use super::{Cli, Fail, MAX_INPUT_BYTES, Ordered, V1, feed_git, local_offset, status};

/// JSON value whose string/key buffers are scrubbed on drop so plaintext never lingers across
/// idle waits in the long-lived `fatfish rpc` process.
struct SensitiveValue(Value);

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

fn zeroize_hit(hit: &mut Hit) {
    hit.id.zeroize();
    if let Some(r) = &mut hit.reference {
        r.zeroize();
    }
    if let Some(l) = &mut hit.locator {
        l.zeroize();
    }
    hit.at.zeroize();
    hit.snippet.zeroize();
}

#[derive(Debug, Eq, PartialEq)]
enum LineStatus {
    Eof,
    Line,
    TooLarge,
}

/// Fixed-memory zeroizing line reader: caps buffered lines at `max_bytes`, drains oversized lines
/// in 8 KiB chunks with zero extra heap allocation, and scrubs consumed chunks immediately.
struct LineReader<R> {
    inner: R,
    buf: Zeroizing<[u8; 8192]>,
    pos: usize,
    end: usize,
}

impl<R: Read> LineReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Zeroizing::new([0u8; 8192]),
            pos: 0,
            end: 0,
        }
    }

    fn read_line(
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

impl Cli {
    pub(super) fn rpc(&self, wait: Duration) -> Result<u8, Fail> {
        let stdin = std::io::stdin();
        let mut reader = LineReader::new(stdin.lock());
        let mut stdout = std::io::stdout().lock();
        let mut buf = Zeroizing::new(Vec::new());
        let max_bytes = usize::try_from(MAX_INPUT_BYTES).unwrap_or(usize::MAX);
        loop {
            match reader.read_line(&mut buf, max_bytes)? {
                LineStatus::Eof => break,
                LineStatus::TooLarge => {
                    buf.zeroize();
                    write_reply(&mut stdout, &Value::Null, Err(Error::of("batch_too_large")))?;
                    continue;
                }
                LineStatus::Line => {}
            }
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
            let reply = self.dispatch_rpc(&req.0, wait);
            drop(req);
            write_reply(&mut stdout, &id.0, reply)?;
        }
        Ok(0)
    }

    fn dispatch_rpc(&self, req: &Value, wait: Duration) -> Result<SensitiveValue, Error> {
        let paths = self.paths.as_ref().expect("rpc paths");
        let clock = Rc::new(MonotonicClock::default());
        let cmd = req
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::of("usage"))?;
        match cmd {
            "status" => {
                let health = Reader::open(paths, clock, wait)?.status()?;
                let hook = feed_git::global_hook_installed(paths);
                let rendered = Zeroizing::new(status::json(&health, &local_offset, hook));
                serde_json::from_str(&rendered)
                    .map(SensitiveValue)
                    .map_err(|_| Error::of("internal"))
            }
            "recent" => {
                let query = rpc_query(req)?;
                let mut hits = Reader::open(paths, clock, wait)?.recent(&query)?;
                let out = hits_value(&hits);
                hits.iter_mut().for_each(zeroize_hit);
                out
            }
            "search" => {
                let terms = req
                    .get("terms")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let query = rpc_query(req)?;
                let mut hits = Reader::open(paths, clock, wait)?.search(terms, &query)?;
                let out = hits_value(&hits);
                hits.iter_mut().for_each(zeroize_hit);
                out
            }
            "show" => {
                if let Some(v) = req.get("ids") {
                    let ids = v.as_array().ok_or_else(|| Error::of("usage"))?;
                    let ids: Vec<&str> = ids
                        .iter()
                        .map(|v| v.as_str().ok_or_else(|| Error::of("usage")))
                        .collect::<Result<_, _>>()?;
                    let mut hits = Reader::open(paths, clock, wait)?.show_many(&ids)?;
                    let mut out = SensitiveValue(Value::Array(Vec::with_capacity(hits.len())));
                    let mut err = None;
                    if let Value::Array(arr) = &mut out.0 {
                        for hit in &mut hits {
                            if err.is_none() {
                                match show_value(hit) {
                                    Ok(mut v) => arr.push(v.take()),
                                    Err(e) => err = Some(e),
                                }
                            }
                            zeroize_hit(hit);
                        }
                    }
                    if let Some(e) = err {
                        return Err(e);
                    }
                    return Ok(out);
                }
                let id = req
                    .get("item_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let mut hit = Reader::open(paths, clock, wait)?.show(id)?;
                let out = show_value(&hit);
                zeroize_hit(&mut hit);
                out
            }
            "note" => {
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
                    self.embed_later();
                }
                Ok(status_value(&status))
            }
            "capture" => {
                let raw = match req.get("window") {
                    Some(Value::String(s)) => Zeroizing::new(s.as_bytes().to_vec()),
                    Some(v @ Value::Object(_)) => Zeroizing::new(
                        serde_json::to_vec(v).map_err(|_| Error::of("invalid_json"))?,
                    ),
                    _ => return Err(Error::of("usage")),
                };
                let status = match Window::parse(&raw).and_then(Window::line) {
                    Ok(line) => {
                        let mut engine = Engine::open(paths, clock, wait)?;
                        engine.store(&line)?
                    }
                    Err(reject) => Status::Rejected(reject),
                };
                if matches!(status, Status::Ok(_)) {
                    self.embed_later();
                }
                Ok(status_value(&status))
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

fn show_value(hit: &Hit) -> Result<SensitiveValue, Error> {
    let mut fields = [
        ("v", json!(1)),
        ("id", json!(hit.id)),
        ("feeder", json!(hit.feeder)),
        ("ref", json!(hit.reference)),
        ("locator", json!(hit.locator)),
        ("at", json!(hit.at)),
        ("text", json!(hit.snippet)),
    ];
    let value = serde_json::to_value(Ordered(&fields))
        .map(SensitiveValue)
        .map_err(|_| Error::of("internal"));
    for (_, v) in &mut fields {
        zeroize_value(v);
    }
    value
}

fn status_value(status: &Status) -> SensitiveValue {
    SensitiveValue(match status {
        Status::Ok(id) => json!({"status": "ok", "id": id}),
        Status::Dup(Some(id)) => json!({"status": "dup", "id": id}),
        Status::Dup(None) => json!({"status": "dup"}),
        Status::Gap => json!({"status": "gap"}),
        Status::Rejected(reject) => json!({"status": "rejected", "code": reject.code}),
        Status::Refused { hold, .. } => {
            let code = match hold {
                Hold::Paused => "source_paused",
                Hold::Off => "source_disabled",
            };
            json!({"status": "rejected", "code": code})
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
            let encoded = serde_json::to_string(&Ordered(&fields)).unwrap_or_default();
            for (_, v) in &mut fields {
                zeroize_value(v);
            }
            encoded
        }
        Err(error) => {
            let mut fields = [
                ("id", id.clone()),
                ("ok", json!(false)),
                ("code", json!(error.code)),
                ("retryable", json!(error.retryable())),
            ];
            let encoded = serde_json::to_string(&Ordered(&fields)).unwrap_or_default();
            for (_, v) in &mut fields {
                zeroize_value(v);
            }
            encoded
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
}
