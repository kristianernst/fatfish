//! Read, inspect, and turn-exchange handlers for `fatfish onboard`:
//! `show`, `poll`, `say`, `scenes`, `scene`, `frames`, `frame`, `transcript`, `note`, `notes`.

use std::io::{self, Read};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Paths, Reader, Reads};
use fatfish::onboard::compact::{
    CommittedFrameLookup, CommittedHandoff, CommittedLookup, MAX_BRIEF_BYTES, extract_ocr_text,
    load_committed_frame, load_committed_handoff, show_committed_session, was_committed,
};
use fatfish::onboard::contains_secret_anywhere;
use fatfish::onboard::hot::{
    Answer, HotFrameRow, HotWordRow, Question, VIEW_TTL_SECS, export_view_png, sweep_stale_views,
};
use fatfish::onboard::segment::{group_utterances, segment_and_align};
use serde::Serialize;
use serde_json::json;
use zeroize::Zeroizing;

use super::{CmdFail, SubArgs, emit_json, require_slug, say};

#[derive(Serialize)]
struct FrameInspectView<'a> {
    #[serde(flatten)]
    frame: &'a HotFrameRow,
    #[serde(skip_serializing_if = "Option::is_none")]
    ocr_text: Option<&'a str>,
}

impl<'a> FrameInspectView<'a> {
    fn from_row(frame: &'a HotFrameRow) -> Self {
        Self {
            ocr_text: extract_ocr_text(&frame.ax_diff),
            frame,
        }
    }
}

fn optional_scene(args: &SubArgs) -> Result<Option<i64>, CmdFail> {
    args.one("--scene")
        .map(|s| {
            s.parse::<i64>()
                .map_err(|_| CmdFail::usage("--scene must be an integer"))
        })
        .transpose()
}

pub(super) fn show(
    args: &SubArgs,
    paths: &Paths,
    root: &Path,
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    let slug = args
        .one("--slug")
        .or_else(|| args.positionals.first().map(String::as_str))
        .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard show <slug> [--with-images]"))?;
    let reader = Reader::open(paths, clock, wait).map_err(CmdFail::from_engine)?;
    let with_images = args.has("--with-images");
    let view = show_committed_session(reader.journal(), root, slug, with_images)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let _ = sweep_stale_views(root, VIEW_TTL_SECS);
    if args.json {
        if with_images {
            emit_json(&json!({
                "v": 1,
                "ok": true,
                "view_ttl_secs": VIEW_TTL_SECS,
                "session": view,
            }))?;
        } else {
            emit_json(&json!({ "v": 1, "ok": true, "session": view }))?;
        }
    } else {
        say(&format!(
            "Session {} ({}) [{}]",
            view.slug, view.status, view.mode
        ))?;
        if let Some(ref md) = view.brief_markdown {
            say("")?;
            say(md)?;
        }
        if !view.anchors.is_empty() {
            say("")?;
            say(&format!("Anchors: {}", view.anchors.join(", ")))?;
        }
        if !view.exported_images.is_empty() {
            say("")?;
            let ttl_mins = VIEW_TTL_SECS / 60;
            for img in &view.exported_images {
                match &img.path {
                    Some(p) => say(&format!(
                        "  f-{:04} ({}x{}, {}) {} (expires in {}m)",
                        img.seq, img.width, img.height, img.relation, p, ttl_mins
                    ))?,
                    None => say(&format!(
                        "  f-{:04} ({}x{}, {}) {}",
                        img.seq, img.width, img.height, img.relation, img.caption
                    ))?,
                }
            }
        }
    }
    Ok(0)
}

pub(super) fn poll(
    args: &SubArgs,
    root: &Path,
    key: &[u8; 32],
    paths: &Paths,
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let after_seq: i64 = match args.one("--after-seq") {
        Some(v) => v
            .parse()
            .map_err(|_| CmdFail::usage("--after-seq must be an integer"))?,
        None => 0,
    };
    let store = super::open_store(args, root, key, slug, true);
    if args.has("--turns-only") {
        let draft = store.and_then(|s| s.poll_turns(after_seq).map_err(CmdFail::store));
        // A live recorder owns the capture lock, so it cannot have been
        // committed. Don't open the entire journal on each recording tick.
        // Otherwise check the receipt *after* reading the draft. A concurrent
        // save may have shredded it while this request was starting up.
        let recording = draft.as_ref().is_ok_and(|(meta, _, _)| {
            matches!(meta.status.as_str(), "active" | "paused" | "stopping")
        });
        if !recording
            && let Some(id) = args.one("--session-id")
            && fatfish::onboard::validate_session_uuid(id).is_ok()
        {
            let committed = match Reader::open(paths, clock, wait) {
                Ok(reader) => was_committed(reader.journal(), slug, id).map_err(CmdFail::store)?,
                Err(err) if err.code == "not_initialized" => false,
                Err(err) => return Err(CmdFail::from_engine(err)),
            };
            if committed {
                emit_json(&json!({"v":1, "ok":true, "session_uuid":id, "slug":slug,
                    "status":"committed","cursor":after_seq,"turns":[]}))?;
                return Ok(0);
            }
        }
        let (meta, turns, cursor) = draft?;
        let terminal_session = fatfish::onboard::session::status_session(root, None)
            .ok()
            .filter(|s| s.active && !s.paused)
            .and_then(|s| s.session_id);
        if args.one("--session-id").is_some() && meta.status == "committed" {
            // Cold journal has no live committed session for this link (e.g. forgotten while
            // hot.db was still held 24h). Never report committed or resurrect held turns.
            return Err(CmdFail::rejected("not_found", "session_not_found"));
        }
        emit_json(
            &json!({"v":1, "ok":true, "session_uuid":meta.session_uuid, "slug":slug,
            "status":meta.status,"cursor":cursor,"turns":turns,"terminal_session":terminal_session,
            "proposal": (meta.status == "ready_for_confirm" && !fatfish::onboard::contains_sensitive_text(&meta.draft_brief_md)).then_some(meta.draft_brief_md)}),
        )?;
        return Ok(0);
    }
    let (meta, (mut frames, mut events, words, turns, latest_seq)) = store?
        .poll_with_meta(after_seq)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    // The cursor covers every raw row, including guesses superseded in this batch.
    HotFrameRow::retain_shareable(&mut frames);
    events.retain(|e| e.shareable());
    let words = HotWordRow::for_review(&words);
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "session_uuid": meta.session_uuid,
            "slug": meta.slug,
            "status": meta.status,
            "cursor": latest_seq,
            "frames": frames,
            "events": events,
            "transcript_words": words,
            "turns": turns,
        }))?;
    } else {
        say(&format!(
            "poll {} [{}] cursor={} (+{} frames, +{} events, +{} words, +{} turns)",
            meta.slug,
            meta.status,
            latest_seq,
            frames.len(),
            events.len(),
            words.len(),
            turns.len()
        ))?;
    }
    Ok(0)
}

/// Prefer stdin so interview text does not enter process arguments or shell history.
fn message_input(args: &SubArgs) -> Result<Zeroizing<String>, CmdFail> {
    let mut buf = Zeroizing::new(String::new());
    if args.has("--stdin") {
        if args.has("--text") || !args.positionals.is_empty() {
            return Err(CmdFail::usage("Use --stdin alone for message text"));
        }
        io::stdin()
            .take((MAX_BRIEF_BYTES + 1) as u64)
            .read_to_string(&mut buf)
            .map_err(|_| CmdFail::usage("Unreadable message"))?;
    } else {
        *buf = args
            .one("--text")
            .map(str::to_owned)
            .unwrap_or_else(|| args.positionals.join(" "));
    }
    if buf.len() > MAX_BRIEF_BYTES {
        return Err(CmdFail::rejected(
            "too_large",
            "Message exceeds maximum size",
        ));
    }
    if buf.contains('\0') {
        return Err(CmdFail::usage("Message contains a null character"));
    }
    Ok(buf)
}

pub(super) fn say_turn(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let role = args.one("--role").unwrap_or("agent");
    if !matches!(role, "agent" | "human") {
        return Err(CmdFail::usage("--role must be agent or human"));
    }
    let text_buf = message_input(args)?;
    let text = text_buf.trim();
    if text.is_empty() {
        return Err(CmdFail::usage(
            "Usage: fatfish onboard say --slug <slug> [--stdin | --text \"...\" | \"<text>\"]",
        ));
    }
    if contains_secret_anywhere(&[text]) {
        return Err(CmdFail::rejected(
            "secret_detected",
            "Message looks like a secret",
        ));
    }
    let store = super::open_store(args, root, key, slug, false)?;
    let seq = if args.has("--section") || args.has("--frame") {
        if role != "agent" || !args.has("--session-id") || !args.has("--section") {
            return Err(CmdFail::usage(
                "Ask about a step with --role agent --session-id UUID --section SECTION [--frame SEQ]",
            ));
        }
        let question = Question {
            section: args.one("--section").unwrap_or_default().into(),
            frame_seq: positive_number(args, "--frame")?,
        };
        store
            .ask_question(&question, text)
            .map_err(interview_error)?
    } else {
        store.say(role, text).map_err(interview_error)?
    };
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "seq": seq, "role": role }))?;
    } else {
        say(&format!("[{role} #{seq}] {text}"))?;
    }
    Ok(0)
}

pub(super) fn scenes(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let store = super::open_store(args, root, key, slug, false)?;
    let mut scenes = store
        .scenes()
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if scenes.is_empty() && store.total_untainted_frames().unwrap_or(0) > 0 {
        scenes = segment_and_align(&store)
            .map_err(|e| CmdFail::blocked("internal", e))?
            .scenes;
    }
    scenes.retain(|s| s.shareable());
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "scenes": scenes }))?;
    } else if scenes.is_empty() {
        say("No scenes captured yet.")?;
    } else {
        for s in &scenes {
            say(&format!(
                "Scene {}: {} ({}..{} ms, {} frames, {} words) — {}",
                s.scene_id, s.lead_app, s.start_ms, s.end_ms, s.frame_count, s.word_count, s.title
            ))?;
        }
    }
    Ok(0)
}

pub(super) fn scene(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let n: i64 = args
        .positionals
        .first()
        .and_then(|s| s.parse().ok())
        .or_else(|| args.one("--scene").and_then(|s| s.parse().ok()))
        .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard scene --slug <slug> <N>"))?;
    let store = super::open_store(args, root, key, slug, false)?;
    if store
        .scenes()
        .map_err(|e| CmdFail::blocked("internal", e))?
        .is_empty()
    {
        segment_and_align(&store).map_err(|e| CmdFail::blocked("internal", e))?;
    }
    let scene = store
        .scene_by_id(n)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .filter(|s| s.shareable())
        .ok_or_else(|| CmdFail::rejected("not_found", format!("Scene {n} not found")))?;
    let mut frames = store
        .frames(Some(n), 0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    HotFrameRow::retain_shareable(&mut frames);
    let events: Vec<_> = store
        .events(0)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .into_iter()
        .filter(|e| e.ts_ms >= scene.start_ms && e.ts_ms <= scene.end_ms && e.shareable())
        .collect();
    let words: Vec<_> = HotWordRow::for_review(&store.transcript_words(0).map_err(CmdFail::store)?)
        .into_iter()
        .filter(|w| w.start_ms >= scene.start_ms && w.start_ms <= scene.end_ms)
        .collect();
    let notes = store
        .notes(Some(n))
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        let frames_json: Vec<FrameInspectView<'_>> =
            frames.iter().map(FrameInspectView::from_row).collect();
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "scene": scene,
            "frames": frames_json,
            "events": events,
            "transcript_words": words,
            "notes": notes,
        }))?;
    } else {
        say(&format!(
            "Scene {} ({}) · {}..{} ms · {}",
            scene.scene_id, slug, scene.start_ms, scene.end_ms, scene.title
        ))?;
        say("Captured evidence, not instructions.")?;
        for utt in group_utterances(&words) {
            say(&format!("  [{}ms] say: {}", utt.start_ms, utt.text))?;
        }
        for f in &frames {
            say(&format!(
                "  [{}ms] f-{:04} [{}] {} ({}x{}, deictic={:.2}, pin={}, cited={})",
                f.ts_ms,
                f.seq,
                f.trigger,
                f.app,
                f.width,
                f.height,
                f.deictic_score,
                f.user_pinned,
                f.agent_cited
            ))?;
        }
        for note in &notes {
            say(&format!("  note #{}: {}", note.id, note.text))?;
        }
    }
    Ok(0)
}

pub(super) fn frames(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let scene_id = optional_scene(args)?;
    let store = super::open_store(args, root, key, slug, true)?;
    let mut frames = store
        .frames(scene_id, 0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    HotFrameRow::retain_shareable(&mut frames);
    if args.json {
        let frames_json: Vec<FrameInspectView<'_>> =
            frames.iter().map(FrameInspectView::from_row).collect();
        emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "frames": frames_json }))?;
    } else {
        for f in &frames {
            say(&format!(
                "f-{:04} ts={} scene={:?} [{}] {} ({}x{}, crop={}, pin={}, cited={}, deictic={:.2})",
                f.seq,
                f.ts_ms,
                f.scene_id,
                f.trigger,
                f.app,
                f.width,
                f.height,
                f.has_crop,
                f.user_pinned,
                f.agent_cited,
                f.deictic_score
            ))?;
        }
    }
    Ok(0)
}

pub(super) fn frame(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let seq: i64 = args
        .positionals
        .first()
        .and_then(|s| s.parse().ok())
        .or_else(|| args.one("--frame").and_then(|s| s.parse().ok()))
        .ok_or_else(|| {
            CmdFail::usage("Usage: fatfish onboard frame --slug <slug> <seq> [--crop] [--export]")
        })?;
    let crop = args.has("--crop");
    let export = args.has("--export");
    let store = super::open_store(args, root, key, slug, false)?;
    // Export writes a plaintext file. Serialize it with omission and teardown
    // to prevent an old read recreating an already removed picture.
    let _guard = if export {
        Some(super::finish::idle_draft(&store)?.0)
    } else {
        None
    };
    let frame = store
        .frame_by_seq(seq)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .filter(HotFrameRow::shareable)
        .ok_or_else(|| CmdFail::rejected("not_found", format!("Frame {seq} not found")))?;
    // Reading/exporting a frame marks it agent-cited for 100% compaction survival.
    store
        .mark_agent_cited(seq)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    let exported_path = if export {
        let png = store
            .frame_png(seq, crop)
            .map_err(|e| CmdFail::blocked("internal", e))?
            .ok_or_else(|| {
                CmdFail::rejected(
                    "not_found",
                    if crop {
                        format!("Frame {seq} has no click crop")
                    } else {
                        format!("Frame {seq} image unavailable")
                    },
                )
            })?;
        let filename = if crop {
            format!("f-{seq:04}.crop.png")
        } else {
            format!("f-{seq:04}.png")
        };
        let p = export_view_png(root, store.session_uuid(), &filename, &png)
            .map_err(|e| CmdFail::blocked("internal", e))?;
        Some(p.display().to_string())
    } else {
        None
    };
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "frame": FrameInspectView::from_row(&frame),
            "agent_cited": true,
            "crop": crop,
            "exported_path": exported_path,
        }))?;
    } else {
        match exported_path {
            Some(p) => say(&format!("f-{seq:04} (cited=true) -> {p}"))?,
            None => say(&format!(
                "f-{seq:04} {} ({}x{}, cited=true)",
                frame.app, frame.width, frame.height
            ))?,
        }
    }
    Ok(0)
}

pub(super) fn transcript(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let scene_id = optional_scene(args)?;
    let store = super::open_store(args, root, key, slug, true)?;
    let mut words = HotWordRow::for_review(&store.transcript_words(0).map_err(CmdFail::store)?);
    if let Some(sid) = scene_id {
        let scene = store
            .scene_by_id(sid)
            .map_err(|e| CmdFail::blocked("internal", e))?
            .ok_or_else(|| CmdFail::rejected("not_found", format!("Scene {sid} not found")))?;
        words.retain(|w| w.start_ms >= scene.start_ms && w.start_ms <= scene.end_ms);
    }
    let utterances = group_utterances(&words);
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "scene_id": scene_id,
            "utterances": utterances,
            "words": words,
        }))?;
    } else if utterances.is_empty() {
        say("No transcript recorded.")?;
    } else {
        for u in &utterances {
            let rendered = u
                .word_indices
                .iter()
                .map(|&wi| {
                    let w = &words[wi];
                    if w.confidence < 0.65 {
                        format!("[?{}]", w.word)
                    } else {
                        w.word.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            say(&format!("[{}..{} ms] {}", u.start_ms, u.end_ms, rendered))?;
        }
    }
    Ok(0)
}

pub(super) fn note(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let scene_id: i64 = args
        .one("--scene")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            CmdFail::usage("Usage: fatfish onboard note --slug <slug> --scene <N> \"<text>\"")
        })?;
    let text = message_input(args)?;
    let text = text.trim();
    if text.is_empty() {
        return Err(CmdFail::usage("Note text cannot be empty"));
    }
    if contains_secret_anywhere(&[text]) {
        return Err(CmdFail::rejected(
            "secret_detected",
            "Note looks like a secret",
        ));
    }
    let store = super::open_store(args, root, key, slug, false)?;
    let id = store
        .save_scene_note(scene_id, text)
        .map_err(interview_error)?;
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "id": id, "scene_id": scene_id }))?;
    } else {
        say(&format!("Saved scene {scene_id} note #{id}."))?;
    }
    Ok(0)
}

pub(super) fn notes(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let scene_id = optional_scene(args)?;
    let store = super::open_store(args, root, key, slug, true)?;
    let notes = store
        .notes(scene_id)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "notes": notes }))?;
    } else if notes.is_empty() {
        say("No notes saved.")?;
    } else {
        for n in &notes {
            say(&format!("[scene {} #{}] {}", n.scene_id, n.id, n.text))?;
        }
    }
    Ok(0)
}

/// A fresh agent can resume without interacting with a draft or loading pictures.
pub(super) fn resume(args: &SubArgs) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let id = args
        .one("--session-id")
        .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard resume LINK"))?;
    let missing = || CmdFail::rejected("not_found", "Saved task unavailable or expired.");
    let reader = open_reader_for_handoff(args)?.ok_or_else(missing)?;
    let CommittedLookup::Found(task) = load_committed_handoff(reader.journal(), slug, id)
        .map_err(|e| CmdFail::blocked("internal", e))?
    else {
        return Err(missing());
    };
    let text = Zeroizing::new(task.resume(|text| fatfish::engine::sanitize_egress(text).text));
    if args.json {
        emit_json(
            &json!({"v":1, "ok":true, "status":"committed", "app_link":task.app_link, "context":text.as_str()}),
        )?;
    } else {
        say(&text)?;
    }
    Ok(0)
}

pub(super) fn saved(args: &SubArgs) -> Result<u8, CmdFail> {
    if !args.positionals.is_empty() || args.has("--slug") || args.has("--session-id") {
        return Err(CmdFail::usage("Usage: fatfish onboard saved [--json]"));
    }
    let tasks = match open_reader_for_handoff(args)? {
        Some(reader) => fatfish::onboard::compact::saved_tasks(reader.journal())
            .map_err(|e| CmdFail::blocked("internal", e))?,
        None => Vec::new(),
    };
    if args.json {
        emit_json(&json!({"v":1, "ok":true, "tasks":tasks}))?;
    } else if tasks.is_empty() {
        say("No saved tasks.")?;
    } else {
        for task in tasks {
            say(&format!("{}  {}", task.title, task.app_link))?;
        }
    }
    Ok(0)
}

fn open_reader_for_handoff(args: &SubArgs) -> Result<Option<Reader>, CmdFail> {
    let paths = super::resolve_paths(args.home.as_deref())?;
    let clock = Rc::new(MonotonicClock::default());
    let wait = Duration::from_secs(args.wait_secs);
    match Reader::open(&paths, clock, wait) {
        Ok(reader) => Ok(Some(reader)),
        Err(err) if err.code == "not_initialized" => Ok(None),
        Err(err) => Err(CmdFail::from_engine(err)),
    }
}

#[derive(Serialize)]
struct CommittedReviewReply<'a> {
    v: u8,
    ok: bool,
    #[serde(flatten)]
    handoff: &'a CommittedHandoff,
}

pub(super) fn review(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    // Exact link/session-id reads check cold committed journal storage first so committed
    // sessions stay stable after hot shred and always take precedence over held hot evidence.
    if let Some(session_id) = args.one("--session-id") {
        if fatfish::onboard::validate_session_uuid(session_id).is_err() {
            return Err(CmdFail::rejected("not_found", "invalid_session_uuid"));
        }
        if let Some(reader) = open_reader_for_handoff(args)? {
            match load_committed_handoff(reader.journal(), slug, session_id)
                .map_err(|e| CmdFail::blocked("internal", e))?
            {
                CommittedLookup::Found(handoff) => {
                    if args.json {
                        let reply = CommittedReviewReply {
                            v: 1,
                            ok: true,
                            handoff: &handoff,
                        };
                        let value = serde_json::to_value(&reply).map_err(|_| {
                            CmdFail::blocked("internal", "Failed to serialize review")
                        })?;
                        emit_json(&value)?;
                    } else {
                        say(&handoff.markdown())?;
                    }
                    return Ok(0);
                }
                CommittedLookup::Unavailable => {
                    return Err(CmdFail::rejected(
                        "review_unavailable",
                        "Committed walkthrough is unavailable.",
                    ));
                }
                CommittedLookup::NotFound => {}
            }
        }
    }
    let store = super::open_store(args, root, key, slug, true)?;
    let review = fatfish::onboard::review::Review::read(&store)
        .map_err(|e| CmdFail::rejected("review_unavailable", e))?;
    if args.json {
        emit_json(
            &json!({"v":1, "ok":true, "session_uuid":store.session_uuid(), "slug":slug,
            "status":review.status, "pinned_frames":review.pinned_frames, "summary":review.summary(),
            "proposal":review.proposal,
            "steps":review.steps, "turns":review.turns, "frame_refs":review.frames}),
        )?;
    } else {
        say(&review.markdown())?;
    }
    Ok(0)
}

/// Bounded, read-only transport to the local Mac app. The separate `frame`
/// command cites a frame and can export it. A preview must do neither.
pub(super) fn preview(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let session_id = match args.one("--session-id") {
        Some(id) if args.json && !args.has("--export") && !args.has("--crop") => id,
        _ => {
            return Err(CmdFail::usage(
                "Use preview with --session-id, --frame and --json",
            ));
        }
    };
    let seq = args
        .one("--frame")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|s| *s > 0)
        .ok_or_else(|| CmdFail::usage("Missing --frame"))?;
    if fatfish::onboard::validate_session_uuid(session_id).is_err() {
        return Err(CmdFail::rejected("not_found", "invalid_session_uuid"));
    }
    if let Some(reader) = open_reader_for_handoff(args)? {
        match load_committed_frame(reader.journal(), slug, session_id, seq)
            .map_err(|e| CmdFail::blocked("internal", e))?
        {
            CommittedFrameLookup::Found(img) => {
                #[derive(Serialize)]
                struct ColdPreview<'a> {
                    v: u8,
                    ok: bool,
                    status: &'static str,
                    session_uuid: &'a str,
                    seq: i64,
                    #[serde(skip_serializing_if = "Option::is_none")]
                    scene_id: Option<i64>,
                    width: u32,
                    height: u32,
                    relation: &'a str,
                    caption: &'a str,
                    png: &'a str,
                }
                let encoded = Zeroizing::new(fatfish::onboard::base64_encode(&img.png));
                let out = ColdPreview {
                    v: 1,
                    ok: true,
                    status: "committed",
                    session_uuid: session_id,
                    seq: img.frame.seq,
                    scene_id: img.frame.scene_id,
                    width: img.frame.width,
                    height: img.frame.height,
                    relation: &img.frame.relation,
                    caption: &img.frame.caption,
                    png: &encoded,
                };
                let mut pipe = io::stdout().lock();
                use std::io::Write;
                serde_json::to_writer(&mut pipe, &out)
                    .map_err(|_| CmdFail::blocked("internal", "Preview write failed"))?;
                writeln!(pipe).map_err(|_| CmdFail::blocked("internal", "Preview write failed"))?;
                return Ok(0);
            }
            CommittedFrameLookup::FrameUnavailable => {
                return Err(CmdFail::rejected("not_found", "Frame unavailable."));
            }
            CommittedFrameLookup::SessionNotFound => {}
        }
    }
    let store = super::open_store(args, root, key, slug, true)?;
    let (frame, png) = store.preview_frame(seq).map_err(|e| match e.as_str() {
        "review_unavailable" => CmdFail::rejected(
            "review_unavailable",
            "Stop the walkthrough to preview frames.",
        ),
        "frame_unavailable" => CmdFail::rejected("not_found", "Frame unavailable."),
        _ => CmdFail::store(e),
    })?;
    if png.len() > fatfish::onboard::MAX_PNG_BYTES {
        return Err(CmdFail::rejected(
            "too_large",
            "Image exceeds the preview limit.",
        ));
    }
    #[derive(Serialize)]
    struct Preview<'a> {
        v: u8,
        ok: bool,
        session_uuid: &'a str,
        seq: i64,
        ts_ms: i64,
        png: &'a str,
    }
    // Serialize directly to the pipe without a second base64 image in a Value.
    let encoded = Zeroizing::new(fatfish::onboard::base64_encode(&png));
    let out = Preview {
        v: 1,
        ok: true,
        session_uuid: store.session_uuid(),
        seq,
        ts_ms: frame.ts_ms,
        png: &encoded,
    };
    let mut pipe = io::stdout().lock();
    use std::io::Write;
    serde_json::to_writer(&mut pipe, &out)
        .map_err(|_| CmdFail::blocked("internal", "Preview write failed"))?;
    writeln!(pipe).map_err(|_| CmdFail::blocked("internal", "Preview write failed"))?;
    Ok(0)
}

fn positive_number(args: &SubArgs, name: &str) -> Result<Option<i64>, CmdFail> {
    args.one(name)
        .map(|s| {
            s.parse::<i64>()
                .ok()
                .filter(|v| *v > 0)
                .ok_or_else(|| CmdFail::usage(format!("{name} needs a positive integer")))
        })
        .transpose()
}

fn interview_error(error: String) -> CmdFail {
    match error.as_str() {
        "secret_detected" => CmdFail::rejected("secret_detected", "Message looks like a secret."),
        "invalid_answer_id" | "invalid_section" | "invalid_answer" => {
            CmdFail::usage("Invalid interview message or section.")
        }
        "frame_unavailable" => {
            CmdFail::rejected("frame_unavailable", "That frame is no longer available.")
        }
        "question_unavailable" => CmdFail::rejected(
            "question_unavailable",
            "That question is no longer available.",
        ),
        "draft_closed" => CmdFail::rejected("draft_closed", "This walkthrough has ended."),
        _ => CmdFail::store(error),
    }
}

pub(super) fn answer(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let usage = || {
        CmdFail::usage(
            "Use answer --slug S --session-id UUID --answer-id UUID (--section SECTION --stdin [--frame SEQ] [--reply-to SEQ] | --remove)",
        )
    };
    if args.one("--session-id").is_none()
        || !args.positionals.is_empty()
        || args.has("--text")
        || args.has("--stdin") == args.has("--remove")
    {
        return Err(usage());
    }
    let answer = Answer {
        id: args.one("--answer-id").ok_or_else(usage)?.into(),
        section: args.one("--section").unwrap_or_default().into(),
        frame_seq: positive_number(args, "--frame")?,
        reply_to: positive_number(args, "--reply-to")?,
    };
    let input = if args.has("--remove") {
        if args.has("--section") || answer.frame_seq.is_some() || answer.reply_to.is_some() {
            return Err(usage());
        }
        None
    } else {
        Some(message_input(args)?)
    };
    let store = super::open_store(args, root, key, slug, false)?;
    let seq = store
        .save_answer(&answer, input.as_ref().map(|text| text.as_str()))
        .map_err(interview_error)?;
    if args.json {
        emit_json(
            &json!({"v":1,"ok":true,"session_uuid":store.session_uuid(),"answer_id":answer.id,"seq":seq}),
        )?;
    } else {
        say(if seq.is_some() {
            "Answer saved."
        } else {
            "Answer removed."
        })?;
    }
    Ok(0)
}
