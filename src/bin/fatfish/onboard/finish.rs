//! Completion and teardown handlers for `fatfish onboard`:
//! `stop`, `brief`, `pin`, `finish`, `confirm`, `discard`.

use std::io::{self, Read};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use fatfish::clock::MonotonicClock;
use fatfish::engine::{Engine, Paths};
use fatfish::onboard::compact::{
    CommitOptions, MAX_BRIEF_BYTES, commit_reviewed_to_journal, plan_compaction,
    validate_task_brief_v1,
};
use fatfish::onboard::hot::{HOLD_24H_MS, HotMeta, HotStore, shred_hot_session};
use fatfish::onboard::now_wall_ms;
use fatfish::onboard::segment::segment_and_align;
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    CmdFail, SubArgs, emit_json, parse_hold_24h, parse_keep_frames, require_human_confirm,
    require_slug, say,
};

pub(super) fn stop(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let store = super::open_store(args, root, key, slug, false)?;
    let guard = store.try_capture_lock().map_err(CmdFail::store)?;
    // Reviewing a typed interview must never end somebody else's live pipe.
    if args.has("--if-waiting") {
        if args.one("--session-id").is_none() {
            return Err(CmdFail::usage("--if-waiting requires --session-id"));
        }
        if guard.is_none() || store.meta().map_err(CmdFail::store)?.status != "waiting_for_person" {
            return Err(CmdFail::rejected(
                "not_waiting",
                "This interview is no longer waiting.",
            ));
        }
    }
    let status = if guard.is_some() {
        store.meta().map_err(CmdFail::store)?.status
    } else {
        store.request_capture_stop().map_err(CmdFail::store)?
    };
    if guard.is_none() || matches!(status.as_str(), "ready_for_confirm" | "committed") {
        let message = match status.as_str() {
            "stopping" => {
                "Finishing the recording. Check `onboard poll` for the stopped state before reviewing."
            }
            "stopped" | "ready_for_confirm" | "committed" => "Capture has already stopped.",
            _ => {
                return Err(CmdFail::blocked(
                    "busy",
                    "Walkthrough is busy. Try stop again.",
                ));
            }
        };
        if args.json {
            emit_json(&json!({"v":1, "ok":true, "slug":slug, "status":status}))?;
        } else {
            say(message)?;
        }
        return Ok(0);
    }

    // No live pipe owns this draft. This also recovers a recorder that exited
    // without draining, using only the evidence already written to the store.
    let seg = segment_and_align(&store).map_err(CmdFail::store)?;
    if status != "stopped" {
        store.set_stopped(now_wall_ms()).map_err(CmdFail::store)?;
    }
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

/// Keep a recorder from claiming a text-only draft during preview or commit.
pub(super) fn idle_draft(store: &HotStore) -> Result<(std::fs::File, HotMeta), CmdFail> {
    let pending = || {
        CmdFail::rejected(
            "not_stopped",
            "Stop the walkthrough and wait for it to finish.",
        )
    };
    let guard = store
        .try_capture_lock()
        .map_err(CmdFail::store)?
        .ok_or_else(pending)?;
    let meta = store.meta().map_err(CmdFail::store)?;
    if meta.expired_at(now_wall_ms())
        || !matches!(
            meta.status.as_str(),
            "waiting_for_person" | "stopped" | "ready_for_confirm"
        )
    {
        return Err(pending());
    }
    Ok((guard, meta))
}

fn brief_sha256(markdown: &str) -> String {
    use std::fmt::Write;
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(markdown.trim().as_bytes()) {
        let _ = write!(digest, "{byte:02x}");
    }
    digest
}

fn brief_changed() -> CmdFail {
    CmdFail::rejected(
        "brief_changed",
        "The draft changed. Review it again before confirming.",
    )
}

/// Render untrusted prose literally. Never let an escape or a direction override
/// erase the review, hide a line or manufacture a prompt in the person's terminal.
fn terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch != '\n'
            && (ch.is_control()
                || matches!(ch, '\u{61c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn brief(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let text = if args.has("--stdin") {
        let mut buf = Zeroizing::new(String::new());
        io::stdin()
            .take((MAX_BRIEF_BYTES + 1) as u64)
            .read_to_string(&mut buf)
            .map_err(|_| CmdFail::blocked("internal", "failed to read brief from stdin"))?;
        buf
    } else if let Some(t) = args.one("--text") {
        Zeroizing::new(t.to_owned())
    } else if !args.positionals.is_empty() {
        Zeroizing::new(args.positionals.join(" "))
    } else {
        return Err(CmdFail::usage(
            "Usage: fatfish onboard brief --slug <slug> [--stdin | --text \"...\"]",
        ));
    };
    // The stdin read is bounded. Never accept a truncated prefix just because
    // the byte at the limit is whitespace and the prefix looks complete.
    if text.len() > MAX_BRIEF_BYTES {
        return Err(CmdFail::rejected("invalid_brief", "brief_too_large"));
    }
    let parsed =
        validate_task_brief_v1(&text).map_err(|e| CmdFail::rejected("invalid_brief", e))?;
    let store = super::open_store(args, root, key, slug, false)?;
    let (_guard, _) = idle_draft(&store)?;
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
            "brief_sha256": brief_sha256(&parsed.raw_markdown),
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

/// Removing a picture leaves the spoken and typed parts of that step alone.
pub(super) fn omit(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let seq: i64 = args
        .one("--frame")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| CmdFail::usage("Missing --frame"))?;
    if args.one("--session-id").is_none() {
        return Err(CmdFail::usage("Missing --session-id"));
    }
    let store = super::open_store(args, root, key, slug, false)?;
    let (_guard, meta) = idle_draft(&store)?;
    if meta.status != "stopped" {
        return Err(CmdFail::rejected(
            "not_stopped",
            "Remove frames before finalizing the walkthrough",
        ));
    }
    if !store.omit_frame(seq).map_err(CmdFail::store)? {
        return Err(CmdFail::rejected("not_found", "Frame not found"));
    }
    segment_and_align(&store).map_err(CmdFail::store)?;
    emit_json(&json!({"v":1, "ok":true,"slug":slug, "removed_frame":seq}))?;
    Ok(0)
}

pub(super) fn pin(args: &SubArgs, root: &Path, key: &[u8; 32]) -> Result<u8, CmdFail> {
    let slug = require_slug(args)?;
    let seq: i64 = args
        .one("--frame")
        .and_then(|s| s.parse().ok())
        .or_else(|| args.positionals.first().and_then(|s| s.parse().ok()))
        .ok_or_else(|| CmdFail::usage("Usage: fatfish onboard pin --slug <slug> --frame <seq>"))?;
    let store = super::open_store(args, root, key, slug, false)?;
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
    let hold_24h = parse_hold_24h(args)?;
    let store = super::open_store(args, root, key, slug, false)?;
    let (_guard, meta) = idle_draft(&store)?;
    let parsed = validate_task_brief_v1(&meta.draft_brief_md)
        .map_err(|e| CmdFail::rejected("invalid_brief", e))?;
    let plan = plan_compaction(&store, target_frames, true)
        .map_err(|e| CmdFail::blocked("internal", e))?
        .plan;
    let hold_until = hold_24h.then(|| now_wall_ms().saturating_add(HOLD_24H_MS));
    store
        .mark_ready_for_confirm(hold_until)
        .map_err(|e| CmdFail::blocked("internal", e))?;
    let effective_hold = hold_24h || meta.hold_until_ms.is_some();
    let digest = brief_sha256(&parsed.raw_markdown);
    let command = format!(
        "fatfish onboard confirm --slug {slug} --session-id {} --expect-sha256 {digest} --keep-frames {target_frames}",
        meta.session_uuid
    );
    if args.json {
        emit_json(&json!({
            "v": 1,
            "ok": true,
            "slug": slug,
            "status": "ready_for_confirm",
            "hold_24h": effective_hold,
            "anchors": parsed.anchors,
            "compaction_preview": plan,
            "brief_sha256": digest,
            "confirm_command": command,
        }))?;
    } else {
        say(&format!(
            "Ready to confirm {slug}: keeps {} of {} frames ({} mandatory, {}/{} scenes). Run `{command}` in a human TTY.",
            plan.selected_seqs.len(),
            plan.total_eligible,
            plan.mandatory_seqs.len(),
            plan.scenes_covered,
            plan.total_scenes
        ))?;
    }
    Ok(0)
}

/// A separate path for the native app. The writer displays its own exact
/// preview, then rechecks the same selection and brief under lock. A caller
/// can request this dialog but cannot acknowledge it through stdin.
fn require_desktop_review(
    slug: &str,
    markdown: Option<&str>,
    details: &str,
) -> Result<(), CmdFail> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CString, c_char};
        unsafe extern "C" {
            fn fatfish_review_draft(
                slug: *const c_char,
                markdown: *const c_char,
                details: *const c_char,
            ) -> i32;
        }
        let invalid = |_| CmdFail::rejected("invalid_brief", "Invalid confirmation text.");
        let name = CString::new(slug).map_err(invalid)?;
        let brief = markdown.map(CString::new).transpose().map_err(invalid)?;
        let text = CString::new(details).map_err(invalid)?;
        // SAFETY: all three strings live through this synchronous call on the
        // CLI main thread. A null markdown pointer requests a discard.
        let approved = unsafe {
            fatfish_review_draft(
                name.as_ptr(),
                brief.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                text.as_ptr(),
            )
        };
        if approved == 1 {
            return Ok(());
        }
        Err(CmdFail::rejected(
            "confirmation_declined",
            "Action cancelled.",
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (slug, markdown, details);
        Err(CmdFail::rejected(
            "tty_required",
            "Use an interactive terminal.",
        ))
    }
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
    let expected = args.one("--expect-sha256");
    let desktop = args.has("--desktop");
    if desktop {
        if !args.json || args.one("--session-id").is_none() || expected.is_none() {
            return Err(CmdFail::usage(
                "Desktop save requires a session ID and reviewed digest.",
            ));
        }
    } else {
        super::require_human_tty("Confirmation")?;
    }
    if let Some(hash) = expected
        && (hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(CmdFail::usage(
            "--expect-sha256 requires a 64-digit SHA-256 digest",
        ));
    }
    // Let the Mac revoke a draft even while the prompt is on screen. Take a new
    // lock after the answer, then verify both the draft and the selected pictures.
    let (reviewed, frames, effective_hold) = {
        let store = super::open_store(args, root, key, slug, false)?;
        let (_guard, meta) = idle_draft(&store)?;
        let digest = brief_sha256(&meta.draft_brief_md);
        if expected.is_some_and(|hash| !hash.eq_ignore_ascii_case(&digest)) {
            return Err(brief_changed());
        }
        validate_task_brief_v1(&meta.draft_brief_md)
            .map_err(|e| CmdFail::rejected("invalid_brief", e))?;
        let frames = plan_compaction(&store, target_frames, false)
            .map_err(CmdFail::store)?
            .plan
            .selected_seqs;
        let effective_hold = hold_24h || meta.hold_until_ms.is_some();
        (meta, frames, effective_hold)
    };
    let retention = if effective_hold {
        "Keep the encrypted draft for up to 24 hours."
    } else {
        "Remove the draft after saving."
    };
    let summary = format!(
        "Also save {} selected pictures with their screen text and scene references.\nDraft notes and the spoken transcript stay out of the journal. {retention}",
        frames.len()
    );
    let display = Zeroizing::new(terminal_text(&reviewed.draft_brief_md));
    if desktop {
        require_desktop_review(slug, Some(&display), &summary)?;
    } else {
        let preview = Zeroizing::new(format!(
            "\nBrief to save\n\n{}\n\n{summary}\n\n",
            display.as_str()
        ));
        require_human_confirm("commit", slug, &preview)?;
    }
    let store = super::open_store(args, root, key, slug, false)?;
    let (_guard, meta) = idle_draft(&store)?;
    if meta.session_uuid != reviewed.session_uuid
        || meta.draft_brief_md != reviewed.draft_brief_md
        || meta.hold_until_ms != reviewed.hold_until_ms
        || meta.status != reviewed.status
    {
        return Err(brief_changed());
    }
    let mut engine = Engine::open(paths, clock, wait).map_err(CmdFail::from_engine)?;
    let receipt = commit_reviewed_to_journal(
        &mut engine,
        root,
        store,
        CommitOptions {
            target_frames,
            hold_24h: effective_hold,
            now_ms: None,
        },
        Some(&frames),
    )
    .map_err(|e| {
        if e == "brief_changed" {
            brief_changed()
        } else if e.contains("secret_detected") || e.starts_with("brief_") || e.contains("refused")
        {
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
    if args.has("--desktop") {
        if !args.json || args.one("--session-id").is_none() {
            return Err(CmdFail::usage("Desktop discard requires a session ID."));
        }
        let store = super::open_store(args, root, key, slug, false)?;
        let (_guard, _) = idle_draft(&store)?;
        drop(_guard);
        drop(store);
        require_desktop_review(
            slug,
            None,
            "Delete the draft, its answers and all its pictures. Your journal will stay unchanged. This cannot be undone.",
        )?;
    } else {
        require_human_confirm("discard", slug, "")?;
    }
    let store = super::open_store(args, root, key, slug, false)?;
    let _guard = if args.has("--desktop") {
        Some(idle_draft(&store)?.0)
    } else {
        None
    };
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
