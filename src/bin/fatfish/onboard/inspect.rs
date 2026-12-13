//! Read, inspect, and turn-exchange handlers for `fatfish onboard`:
//! `show`, `poll`, `say`, `scenes`, `scene`, `frames`, `frame`, `transcript`, `note`, `notes`.

use std::io::{self, Read};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Paths, Reader, Reads};
use fatfish::onboard::compact::{MAX_BRIEF_BYTES, extract_ocr_text, show_committed_session};
use fatfish::onboard::hot::{HotFrameRow, VIEW_TTL_SECS, export_view_png, sweep_stale_views};
use fatfish::onboard::segment::{group_utterances, segment_and_align};
use fatfish::onboard::{contains_secret_anywhere, now_wall_ms};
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

pub(super) fn poll(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let after_seq: i64 = match args.one("--after-seq") {
        Some(v) => v
            .parse()
            .map_err(|_| CmdFail::usage("--after-seq must be an integer"))?,
        None => 0,
    };
    let store = super::open_store(args, root, key, slug, true)?;
    let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
    if args.has("--turns-only") {
        let terminal_session = fatfish::onboard::session::status_session(root, None)
            .ok()
            .filter(|s| s.active && !s.paused)
            .and_then(|s| s.session_id);
        let turns = store
            .turns(after_seq)
            .map_err(|e| CmdFail::blocked("internal", e))?;
        let cursor = turns.last().map_or(after_seq, |turn| turn.seq);
        emit_json(
            &json!({"v":1, "ok":true, "session_uuid":meta.session_uuid, "slug":slug,
            "status":meta.status,"cursor":cursor,"turns":turns,"terminal_session":terminal_session,
            "proposal": (meta.status == "ready_for_confirm").then_some(meta.draft_brief_md)}),
        )?;
        return Ok(0);
    }
    let (frames, events, words, turns, latest_seq) = store
        .poll_since(after_seq)
        .map_err(|e| CmdFail::blocked("internal", e))?;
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

pub(super) fn say_turn(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let role = args.one("--role").unwrap_or("agent");
    if !matches!(role, "agent" | "human") {
        return Err(CmdFail::usage("--role must be agent or human"));
    }
    let text_buf = if args.has("--stdin") {
        let mut buf = Zeroizing::new(String::new());
        io::stdin()
            .take((MAX_BRIEF_BYTES + 1) as u64)
            .read_to_string(&mut buf)
            .map_err(|_| CmdFail::blocked("internal", "failed to read turn from stdin"))?;
        if buf.len() > MAX_BRIEF_BYTES {
            return Err(CmdFail::rejected(
                "too_large",
                "Message exceeds maximum size",
            ));
        }
        buf
    } else {
        Zeroizing::new(
            args.one("--text")
                .map(str::to_owned)
                .unwrap_or_else(|| args.positionals.join(" ")),
        )
    };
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
    let seq = store
        .insert_turn(now_wall_ms(), role, text)
        .map_err(|e| CmdFail::blocked("internal", e))?;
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
        .ok_or_else(|| CmdFail::rejected("not_found", format!("Scene {n} not found")))?;
    let frames = store
        .frames(Some(n), 0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    let events: Vec<_> = store
        .events(0)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .into_iter()
        .filter(|e| e.ts_ms >= scene.start_ms && e.ts_ms <= scene.end_ms)
        .collect();
    let words: Vec<_> = store
        .transcript_words(0)
        .map_err(|e| CmdFail::blocked("internal", e))?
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
    let frames = store
        .frames(scene_id, 0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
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
    let frame = store
        .frame_by_seq(seq)
        .map_err(|e| CmdFail::blocked("internal", e))?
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
    let mut words = store
        .transcript_words(0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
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
    let text = args
        .one("--text")
        .map(str::to_owned)
        .unwrap_or_else(|| args.positionals.join(" "));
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
        .insert_note(scene_id, now_wall_ms(), text)
        .map_err(|e| CmdFail::blocked("internal", e))?;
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

pub(super) fn review(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let store = super::open_store(args, root, key, slug, true)?;
    let review = fatfish::onboard::review::Review::read(&store)
        .map_err(|e| CmdFail::rejected("review_unavailable", e))?;
    if args.json {
        emit_json(
            &json!({"v":1, "ok":true, "session_uuid":store.session_uuid(), "slug":slug,
            "steps":review.steps, "turns":review.turns, "frame_refs":review.frames}),
        )?;
    } else {
        say(&review.markdown())?;
    }
    Ok(0)
}
