//! Zero-socket stdio JSONL bridge (`fatfish rpc`): reads one JSON request per line on stdin,
//! opens a short-lived `Reader` or `Engine` per call (keeping `VerifiedCipher` warm in-process
//! while never holding `writer.lock` across idle waits), and flushes one JSON reply line on stdout.

use std::io::{BufRead, BufReader, Read, Write};
use std::rc::Rc;
use std::time::Duration;

use fatfish_spikes::engine::{
    Engine, Error, Hit, Hold, Line, Query, Reader, Reads, Status, Window,
};
use fatfish_spikes::policy::clock::MonotonicClock;
use fatfish_spikes::policy::ids::Feeder;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{Cli, Fail, MAX_INPUT_BYTES, Ordered, V1, feed_git, local_offset, status};

impl Cli {
    pub(super) fn rpc(&self, wait: Duration) -> Result<u8, Fail> {
        let stdin = std::io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        let mut stdout = std::io::stdout().lock();
        let mut buf = Zeroizing::new(Vec::new());
        loop {
            buf.clear();
            let mut limited = (&mut reader).take(MAX_INPUT_BYTES + 1);
            let n = limited.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            if buf.len() as u64 > MAX_INPUT_BYTES {
                // Drain remainder of oversized line so the stream stays aligned on '\n'.
                if !buf.ends_with(b"\n") {
                    let mut sink = Vec::new();
                    let _ = reader.read_until(b'\n', &mut sink);
                }
                write_reply(&mut stdout, &Value::Null, Err(Error::of("batch_too_large")))?;
                continue;
            }
            let line = match std::str::from_utf8(&buf) {
                Ok(s) => s.trim(),
                Err(_) => {
                    write_reply(&mut stdout, &Value::Null, Err(Error::of("invalid_json")))?;
                    continue;
                }
            };
            if line.is_empty() {
                continue;
            }
            let req = match serde_json::from_str::<Value>(line) {
                Ok(v) if v.is_object() => v,
                _ => {
                    write_reply(&mut stdout, &Value::Null, Err(Error::of("invalid_json")))?;
                    continue;
                }
            };
            let id = req.get("id").cloned().unwrap_or(Value::Null);
            let reply = self.dispatch_rpc(&req, wait);
            write_reply(&mut stdout, &id, reply)?;
        }
        Ok(0)
    }

    fn dispatch_rpc(&self, req: &Value, wait: Duration) -> Result<Value, Error> {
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
                serde_json::from_str(&status::json(&health, &local_offset, hook))
                    .map_err(|_| Error::of("internal"))
            }
            "recent" => {
                let query = rpc_query(req)?;
                let hits = Reader::open(paths, clock, wait)?.recent(&query)?;
                hits_value(&hits)
            }
            "search" => {
                let terms = req
                    .get("terms")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let query = rpc_query(req)?;
                let hits = Reader::open(paths, clock, wait)?.search(terms, &query)?;
                hits_value(&hits)
            }
            "show" => {
                if let Some(ids) = req.get("ids").and_then(Value::as_array) {
                    let ids: Vec<&str> = ids
                        .iter()
                        .map(|v| v.as_str().ok_or_else(|| Error::of("usage")))
                        .collect::<Result<_, _>>()?;
                    let hits = Reader::open(paths, clock, wait)?.show_many(&ids)?;
                    return Ok(Value::Array(hits.iter().map(show_value).collect()));
                }
                let id = req
                    .get("item_id")
                    .or_else(|| req.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::of("usage"))?;
                let hit = Reader::open(paths, clock, wait)?.show(id)?;
                Ok(show_value(&hit))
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

fn hits_value(hits: &[Hit]) -> Result<Value, Error> {
    hits.iter()
        .map(|hit| serde_json::to_value(V1 { v: 1, body: hit }).map_err(|_| Error::of("internal")))
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

fn show_value(hit: &Hit) -> Value {
    serde_json::to_value(Ordered(&[
        ("v", json!(1)),
        ("id", json!(hit.id)),
        ("feeder", json!(hit.feeder)),
        ("ref", json!(hit.reference)),
        ("locator", json!(hit.locator)),
        ("at", json!(hit.at)),
        ("text", json!(hit.snippet)),
    ]))
    .unwrap_or(Value::Null)
}

fn status_value(status: &Status) -> Value {
    match status {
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
    }
}

fn write_reply(
    out: &mut impl Write,
    id: &Value,
    reply: Result<Value, Error>,
) -> std::io::Result<()> {
    let line = match reply {
        Ok(result) => serde_json::to_string(&Ordered(&[
            ("id", id.clone()),
            ("ok", json!(true)),
            ("result", result),
        ])),
        Err(error) => serde_json::to_string(&Ordered(&[
            ("id", id.clone()),
            ("ok", json!(false)),
            ("code", json!(error.code)),
            ("retryable", json!(error.retryable())),
        ])),
    }
    .unwrap_or_default();
    writeln!(out, "{line}")?;
    out.flush()
}
