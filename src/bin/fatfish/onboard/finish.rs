//! Completion and teardown handlers for `fatfish onboard`:
//! `stop`, `brief`, `pin`, `finish`, `confirm`, `discard`.

use std::io::{self, Read};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Paths};
use fatfish::onboard::compact::{
    CommitOptions, DEFAULT_SOFT_BYTE_BUDGET, MAX_BRIEF_BYTES, commit_to_journal,
    select_keyframes_celf, validate_task_brief_v1,
};
use fatfish::onboard::hot::{HotStore, shred_hot_session};
use fatfish::onboard::now_wall_ms;
use fatfish::onboard::segment::segment_and_align;
use serde_json::json;
use zeroize::Zeroizing;

use super::{
    CmdFail, SubArgs, emit_json, parse_hold_24h, parse_keep_frames, require_human_confirm,
    require_slug, say,
};

pub(super) fn stop(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let now = now_wall_ms();
    store
        .set_stopped(now)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    let seg = segment_and_align(&store).map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "status": "stopped",
            "scenes": seg.scenes.len(),
            "deictic_peaks": seg.deictic.deictic_peaks.len(),
        }))?;
    } else {
        say(&format!(
            "Capture stopped for {slug}: {} scenes, {} deictic peaks.",
            seg.scenes.len(),
            seg.deictic.deictic_peaks.len()
        ))?;
    }
    Ok(0)
}

pub(super) fn brief(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let text = if args.has("--stdin") {
        let mut buf = Zeroizing::new(String::new());
        io::stdin()
            .take((MAX_BRIEF_BYTES + 1) as u64)
            .read_to_string(&mut buf)
            .map_err(|_| CmdFail::blocked("internal", "failed to read brief from stdin"))?;
        (*buf).clone()
    } else if let Some(t) = args.one("--text") {
        t.to_owned()
    } else if !args.positionals.is_empty() {
        args.positionals.join(" ")
    } else {
        return Err(CmdFail::usage(
            "Usage: fatfish onboard brief --slug <slug> [--stdin | --text \"...\"]",
        ));
    };
    let parsed =
        validate_task_brief_v1(&text).map_err(|e| CmdFail::rejected("invalid_brief", e))?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    store
        .set_draft_brief(&parsed.raw_markdown)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "anchors": parsed.anchors,
            "bytes": parsed.raw_markdown.len(),
        }))?;
    } else {
        say(&format!(
            "Saved draft Task Brief v1 for {slug} ({} bytes, {} anchors).",
            parsed.raw_markdown.len(),
            parsed.anchors.len()
        ))?;
    }
    Ok(0)
}

pub(super) fn pin(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let seq: i64 = args
        .one("--frame")
        .and_then(|s| s.parse().ok())
        .or_else(|| args.positionals.first().and_then(|s| s.parse().ok()))
        .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard pin --slug <slug> --frame <seq>"))?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let ok = store
        .pin_frame(seq)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if !ok {
        return Err(CmdFail::rejected(
            "not_found",
            format!("Frame {seq} not found"),
        ));
    }
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "pinned_frame": seq }))?;
    } else {
        say(&format!(
            "Pinned frame f-{seq:04} for 100% compaction survival."
        ))?;
    }
    Ok(0)
}

pub(super) fn finish(
    args: &SubArgs,
    paths: &Paths,
    root: &Path,
    key: &[u8; 32],
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    if args.has("--confirm") {
        return confirm(args, paths, root, key, clock, wait);
    }
    let slug = require_slug(args)?;
    let target_frames = parse_keep_frames(args)?;
    let _hold_24h = parse_hold_24h(args)?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
    let parsed = validate_task_brief_v1(&meta.draft_brief_md)
        .map_err(|e| CmdFail::rejected("invalid_brief", e))?;
    let seg = segment_and_align(&store).map_err(|e| CmdFail::blocked("internal", e))?;
    let frames = store
        .frames(None, 0)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    let sigs = store
        .frame_signatures()
        .map_err(|e| CmdFail::blocked("internal", e))?
        .into_iter()
        .collect();
    let word_times: Vec<i64> = store
        .transcript_words(0)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .into_iter()
        .map(|w| w.start_ms)
        .collect();
    let plan = select_keyframes_celf(
        &frames,
        &sigs,
        &seg.deictic.deictic_peaks,
        &word_times,
        target_frames,
        Some(DEFAULT_SOFT_BYTE_BUDGET),
    );
    store
        .update_status("ready_for_confirm")
        .map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "status": "ready_for_confirm",
            "anchors": parsed.anchors,
            "compaction_preview": plan,
        }))?;
    } else {
        say(&format!(
            "Ready to confirm {slug}: keeps {} of {} frames ({} mandatory, {}/{} scenes). Run `fatfish onboard confirm --slug {slug}` in a human TTY.",
            plan.selected_seqs.len(),
            plan.total_eligible,
            plan.mandatory_seqs.len(),
            plan.scenes_covered,
            plan.total_scenes
        ))?;
    }
    Ok(0)
}

pub(super) fn confirm(
    args: &SubArgs,
    paths: &Paths,
    root: &Path,
    key: &[u8; 32],
    clock: Rc<MonotonicClock>,
    wait: Duration,
) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let target_frames = parse_keep_frames(args)?;
    let hold_24h = parse_hold_24h(args)?;
    require_human_confirm("commit", slug)?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let meta = store.meta().map_err(|e| CmdFail::blocked("internal", e))?;
    let effective_hold = hold_24h || meta.hold_until_ms.is_some();
    let mut engine = Engine::open(paths, clock, wait).map_err(CmdFail::from_engine)?;
    let receipt = commit_to_journal(
        &mut engine,
        root,
        store,
        CommitOptions {
            target_frames,
            hold_24h: effective_hold,
            now_ms: None,
        },
    )
    .map_err(|e| {
        if e.contains("secret_detected") || e.starts_with("brief_") || e.contains("refused") {
            CmdFail::rejected("rejected", e)
        } else {
            CmdFail::blocked("internal", e)
        }
    })?;
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "receipt": receipt }))?;
    } else {
        say(&format!(
            "Committed onboard:{} (brief {}, {} scenes, {} keyframes, {} anchors). Hot store {}.",
            receipt.slug,
            &receipt.brief_item_id[..8.min(receipt.brief_item_id.len())],
            receipt.scenes_committed,
            receipt.frames_committed,
            receipt.anchors_linked,
            if receipt.hot_shredded {
                format!(
                    "shredded in {:.2} ms",
                    receipt.shred_elapsed_ms.unwrap_or(0.0)
                )
            } else {
                "held 24h".to_owned()
            }
        ))?;
    }
    Ok(0)
}

pub(super) fn discard(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    require_human_confirm("discard", slug)?;
    let store = HotStore::find_by_slug(root, key, slug, false)
        .map_err(|e| CmdFail::rejected("not_found", e))?;
    let uuid = store.session_uuid().to_owned();
    drop(store);
    let report = shred_hot_session(root, &uuid).map_err(|e| CmdFail::blocked("internal", e))?;
    if args.json {
        emit_json(&json!({ "v": 1, "ok": true, "slug": slug, "shred": report }))?;
    } else {
        say(&format!(
            "Discarded and crypto-shredded {slug} ({:.2} ms).",
            report.elapsed_ms
        ))?;
    }
    Ok(0)
}
