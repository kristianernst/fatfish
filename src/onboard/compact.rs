//! Atomic cold `journal.db` commit, committed session view, and 1-hop anchor lookup
//! for `fatfish context` (re-exporting CELF selection from `celf` and Task Brief v1
//! validation from `brief`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod handoff;

pub use self::handoff::{
    CommittedFrameImage, CommittedFrameLookup, CommittedFrameRef, CommittedHandoff,
    CommittedLookup, INITIAL_HANDOFF_BYTES, MAX_HANDOFF_ANCHORS, MAX_HANDOFF_FRAMES, SavedTask,
    load_committed_frame, load_committed_handoff, saved_tasks,
};
pub use super::brief::{MAX_BRIEF_BYTES, ParsedBrief, validate_task_brief_v1};
pub use super::celf::{
    CompactionPlan, DEFAULT_SOFT_BYTE_BUDGET, DEFAULT_TARGET_FRAMES, MAX_TARGET_FRAMES,
    MIN_TARGET_FRAMES, select_keyframes_celf,
};
use super::detector::FrameSignature;
use super::hot::{
    HOLD_24H_MS, HotFrameRow, HotMeta, HotSceneRow, HotStore, ShredReport, export_view_png,
    shred_hot_session,
};
use super::segment;
use super::{
    COLD_MAX_LONG_EDGE, contains_secret_anywhere, decode_png_rgba, downscale_rgba_max_edge,
    encode_stripped_png, validate_slug,
};
use crate::engine::{Engine, Line, Reads, Status};
use crate::ids::Feeder;
use crate::journal::Journal;
use crate::storage::host::random_uuid;
use crate::storage::{Cell, Param};

pub const VISIBLE_SCREEN_TEXT_HEADING: &str = "## Visible screen text";

/// Splits a stored `ax_diff` column into `(ax_only, ocr_text)` where `ocr_text` is the
/// `## Visible screen text` section folded by `PipeRecorder` (or `None` when absent/empty).
pub fn split_ax_and_ocr(ax_diff: &str) -> (&str, Option<&str>) {
    const SEP: &str = "\n\n## Visible screen text\n";
    const PREFIX: &str = "## Visible screen text\n";
    if let Some((ax, ocr)) = ax_diff.rsplit_once(SEP) {
        let ocr_trimmed = ocr.trim();
        let ocr_opt = (!ocr_trimmed.is_empty()).then_some(ocr_trimmed);
        return (ax.trim(), ocr_opt);
    }
    if let Some(ocr) = ax_diff.strip_prefix(PREFIX) {
        let ocr_trimmed = ocr.trim();
        let ocr_opt = (!ocr_trimmed.is_empty()).then_some(ocr_trimmed);
        return ("", ocr_opt);
    }
    if ax_diff.trim() == VISIBLE_SCREEN_TEXT_HEADING {
        return ("", None);
    }
    (ax_diff.trim(), None)
}

/// Extracts the `## Visible screen text` OCR body from a stored `ax_diff` column, if non-empty.
pub fn extract_ocr_text(ax_diff: &str) -> Option<&str> {
    split_ax_and_ocr(ax_diff).1
}

#[derive(Clone, Debug)]
pub struct CommitOptions {
    pub target_frames: usize,
    pub hold_24h: bool,
    pub now_ms: Option<i64>,
}

impl Default for CommitOptions {
    fn default() -> Self {
        Self {
            target_frames: DEFAULT_TARGET_FRAMES,
            hold_24h: false,
            now_ms: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub session_id: String,
    pub slug: String,
    pub brief_item_id: String,
    pub scenes_committed: usize,
    pub frames_committed: usize,
    pub anchors_linked: usize,
    pub hot_shredded: bool,
    pub shred_elapsed_ms: Option<f64>,
    pub hold_until_ms: Option<i64>,
    pub compaction: CompactionPlan,
}

struct PreparedFrame {
    seq: i64,
    scene_id: Option<i64>,
    width: u32,
    height: u32,
    relation: &'static str,
    caption: String,
    note_text: String,
    locator: Option<String>,
    png: Zeroizing<Vec<u8>>,
}

struct PreparedCommit {
    meta: HotMeta,
    parsed_brief: ParsedBrief,
    repo_locator: Option<String>,
    scenes: Vec<SceneReference>,
    frames: Vec<PreparedFrame>,
    anchors: BTreeSet<String>,
    created_rfc3339: String,
    now_rfc3339: String,
}

struct ColdCommitCounts {
    brief_item_id: String,
    scenes_committed: usize,
    frames_committed: usize,
    anchors_linked: usize,
}

/// Shared single-load planning output used by both `onboard finish` preview and `commit_to_journal`.
pub struct PlannedCompaction {
    pub seg: segment::SegmentationResult,
    pub frames: Vec<HotFrameRow>,
    pub plan: CompactionPlan,
}

/// Loads frames, signatures, events, and transcript words once; optionally re-runs and persists
/// segmentation; and computes the deterministic keyframe compaction plan.
pub fn plan_compaction(
    store: &HotStore,
    target_frames: usize,
    resegment: bool,
) -> Result<PlannedCompaction, String> {
    let mut frames = store.frames(None, 0)?;
    let sigs: BTreeMap<i64, FrameSignature> = store.frame_signatures()?.into_iter().collect();
    let events = store.events(0)?;
    let words = segment::reconcile_words(&store.transcript_words(0)?);

    let existing_scenes = if resegment {
        Vec::new()
    } else {
        store.scenes()?
    };
    let needs_segment = resegment || (existing_scenes.is_empty() && !frames.is_empty());

    let seg = if needs_segment {
        let result = segment::segment_timeline(&frames, &sigs, &events, &words);
        let updates: Vec<(i64, Option<i64>, f64)> = frames
            .iter()
            .map(|f| {
                let sid = result.frame_to_scene.get(&f.seq).copied();
                let score = result
                    .deictic
                    .frame_scores
                    .get(&f.seq)
                    .copied()
                    .unwrap_or(0.0);
                (f.seq, sid, score)
            })
            .collect();
        store.apply_segmentation(&result.scenes, &updates)?;
        for (f, &(_, sid, score)) in frames.iter_mut().zip(&updates) {
            f.scene_id = sid;
            f.deictic_score = ((score.clamp(0.0, 1.0) * 10_000.0).round() as i64) as f64 / 10_000.0;
        }
        result
    } else {
        let deictic = segment::score_deictic_frames(&frames, &events, &words);
        let frame_to_scene = frames
            .iter()
            .filter_map(|f| f.scene_id.map(|s| (f.seq, s)))
            .collect();
        let utterances = segment::group_utterances(&words);
        segment::SegmentationResult {
            scenes: existing_scenes,
            frame_to_scene,
            utterances,
            deictic,
        }
    };

    let word_times: Vec<i64> = words.iter().map(|w| w.start_ms).collect();
    let plan = select_keyframes_celf(
        &frames,
        &sigs,
        &seg.deictic.deictic_peaks,
        &word_times,
        target_frames,
        Some(DEFAULT_SOFT_BYTE_BUDGET),
    );
    Ok(PlannedCompaction { seg, frames, plan })
}

/// Executes deterministic compaction and commits the Task Brief, scene references, surviving
/// 1568 px keyframes, anchors, and `sessions`/`session_links` in ONE atomic `journal.db` txn,
/// then crypto-shreds `hot.db` + `salt.bin` (`< 50 ms`) unless `opts.hold_24h` is set.
pub fn commit_to_journal(
    engine: &mut Engine,
    onboard_root: &Path,
    store: HotStore,
    opts: CommitOptions,
) -> Result<CommitReceipt, String> {
    commit_reviewed_to_journal(engine, onboard_root, store, opts, None)
}

/// Confirmation previews pin the selection as well as the brief. If a change
/// during the human prompt affects selection, stop before writing to the journal.
pub fn commit_reviewed_to_journal(
    engine: &mut Engine,
    onboard_root: &Path,
    store: HotStore,
    opts: CommitOptions,
    reviewed_frames: Option<&[i64]>,
) -> Result<CommitReceipt, String> {
    let meta = store.meta()?;
    validate_slug(&meta.slug)?;

    let parsed_brief = validate_task_brief_v1(&meta.draft_brief_md)?;
    let PlannedCompaction { seg, frames, plan } =
        plan_compaction(&store, opts.target_frames, false)?;
    if reviewed_frames.is_some_and(|expected| expected != plan.selected_seqs) {
        return Err("brief_changed".into());
    }
    if parsed_brief
        .anchors
        .iter()
        .any(|a| contains_secret_anywhere(&[a]))
    {
        return Err("secret_detected".into());
    }

    let repo_locator = Path::new(&meta.repo_root)
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_locator)
        .filter(|s| !s.is_empty());

    let (prepared_frames, frame_bytes) = prepare_keyframes(
        &store,
        &frames,
        &plan,
        &seg.deictic.deictic_peaks,
        &meta.slug,
        repo_locator.as_deref(),
    )?;
    let (prepared_scenes, scene_bytes) =
        scene_references(&seg.scenes, &prepared_frames, &meta.slug)?;
    let anchors = collect_session_anchors(
        &parsed_brief.anchors,
        repo_locator.as_deref(),
        &frames,
        &plan,
    );
    let est_bytes = (parsed_brief.raw_markdown.len() as u64 + 8192)
        .saturating_add(frame_bytes)
        .saturating_add(scene_bytes);

    let journal_now_ns = engine.journal().wall_now_ns();
    let now_ms = opts.now_ms.unwrap_or((journal_now_ns / 1_000_000) as i64);
    let now_rfc3339 = match opts.now_ms {
        Some(ms) => crate::journal::format_utc_ms(ms),
        None => crate::journal::format_utc_ns(journal_now_ns),
    };
    let created_rfc3339 = crate::journal::format_utc_ms(meta.created_at_ms);

    let prepared = PreparedCommit {
        meta,
        parsed_brief,
        repo_locator,
        scenes: prepared_scenes,
        frames: prepared_frames,
        anchors,
        created_rfc3339,
        now_rfc3339,
    };

    engine
        .journal_mut()
        .begin_batch(est_bytes)
        .map_err(|e| format!("batch_begin_failed:{e}"))?;

    let counts = match write_cold_session_batch(engine, &prepared) {
        Ok(counts) => {
            engine
                .journal_mut()
                .commit_batch()
                .map_err(|e| format!("batch_commit_failed:{e}"))?;
            counts
        }
        Err(e) => {
            engine.journal_mut().abort_batch();
            return Err(e);
        }
    };

    // ONLY AFTER atomic commit succeeds: close `store` cleanly before crypto-shredding
    // `hot.db` + `salt.bin` (unless `--hold 24h` is explicitly set).
    let (hot_shredded, shred_elapsed_ms, hold_until_ms) = finalize_hot_store(
        store,
        onboard_root,
        &prepared.meta.session_uuid,
        opts.hold_24h,
        now_ms,
    )?;

    Ok(CommitReceipt {
        session_id: prepared.meta.session_uuid,
        slug: prepared.meta.slug,
        brief_item_id: counts.brief_item_id,
        scenes_committed: counts.scenes_committed,
        frames_committed: counts.frames_committed,
        anchors_linked: counts.anchors_linked,
        hot_shredded,
        shred_elapsed_ms,
        hold_until_ms,
        compaction: plan,
    })
}

fn png_ihdr_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// Prepares downscaled 1568 px stripped PNGs and note bodies for surviving keyframes before the txn.
fn prepare_keyframes(
    store: &HotStore,
    frames: &[HotFrameRow],
    plan: &CompactionPlan,
    deictic_peaks: &BTreeSet<i64>,
    slug: &str,
    repo_locator: Option<&str>,
) -> Result<(Vec<PreparedFrame>, u64), String> {
    let frame_map: BTreeMap<i64, &HotFrameRow> = frames.iter().map(|f| (f.seq, f)).collect();
    let mut prepared = Vec::with_capacity(plan.selected_seqs.len());
    let mut est_bytes = 0u64;
    for &seq in &plan.selected_seqs {
        let Some(&f) = frame_map.get(&seq) else {
            continue;
        };
        if crate::appshot::redact::check_window_exclusion_with_app(
            &f.bundle,
            &f.app,
            &f.window_title,
            false,
        )
        .is_some()
        {
            return Err("excluded_window_refused".into());
        }
        if super::review::frame_has_secret(f) {
            return Err("secret_detected".into());
        }
        if let Some(ocr) = extract_ocr_text(&f.ax_diff) {
            crate::appshot::ocr::scan_text_for_secrets(ocr).map_err(|r| r.code.to_owned())?;
        }
        let raw_png = store.frame_png(seq, false)?.ok_or("missing_frame_png")?;
        let (nw, nh, scaled_png) = if let Some((w, h)) = png_ihdr_dims(&raw_png)
            && w.max(h) <= COLD_MAX_LONG_EDGE
            && raw_png.len() <= super::MAX_PNG_BYTES
            && crate::appshot::is_stripped_png(&raw_png)
        {
            (w, h, raw_png)
        } else {
            let (w, h, rgba) = decode_png_rgba(&raw_png)?;
            let (nw, nh, scaled_rgba) = downscale_rgba_max_edge(&rgba, w, h, COLD_MAX_LONG_EDGE);
            let scaled_png = encode_stripped_png(&scaled_rgba, nw, nh)?;
            (nw, nh, scaled_png)
        };
        est_bytes = est_bytes.saturating_add(scaled_png.len() as u64 + 1024);

        let relation = if f.user_pinned || deictic_peaks.contains(&seq) {
            "pinned"
        } else if f.agent_cited {
            "cited"
        } else {
            "evidence"
        };
        let caption = format!(
            "f-{seq:04} [{}] {} — {}",
            f.trigger,
            f.app,
            if f.window_title.is_empty() {
                "screen"
            } else {
                &f.window_title
            }
        );
        let mut note_text = format!(
            "Onboard keyframe f-{seq:04} (slug: {slug}, scene: {:?}, {nw}x{nh}, relation: {relation})\nApp: {}\nWindow: {}",
            f.scene_id, f.app, f.window_title
        );
        if !f.url.is_empty() {
            note_text.push_str(&format!("\nURL: {}", f.url));
        }
        let (ax_only, ocr_text) = split_ax_and_ocr(&f.ax_diff);
        if !ax_only.is_empty() {
            note_text.push_str(&format!("\nDiff: {ax_only}"));
        }
        if let Some(ocr) = ocr_text {
            note_text.push_str("\n\n");
            note_text.push_str(VISIBLE_SCREEN_TEXT_HEADING);
            note_text.push('\n');
            note_text.push_str(ocr);
        }
        if contains_secret_anywhere(&[&caption, &note_text]) {
            return Err("secret_detected".into());
        }
        const MAX_NOTE_BYTES: usize = 32 * 1024;
        if note_text.len() > MAX_NOTE_BYTES {
            let mut end = MAX_NOTE_BYTES;
            while !note_text.is_char_boundary(end) {
                end -= 1;
            }
            note_text.truncate(end);
            if contains_secret_anywhere(&[&note_text]) {
                return Err("secret_detected".into());
            }
        }
        let locator = if !f.app.is_empty() {
            Some(sanitize_locator(&f.app))
        } else {
            repo_locator.map(str::to_owned)
        };
        prepared.push(PreparedFrame {
            seq,
            scene_id: f.scene_id,
            width: nw,
            height: nh,
            relation,
            caption,
            note_text,
            locator,
            png: scaled_png,
        });
    }
    Ok((prepared, est_bytes))
}

struct SceneReference {
    id: i64,
    title: String,
    body: String,
}

/// Hot scene titles and summaries can be built from unconfirmed narration.
/// Draft notes can quote a withdrawn answer. Only reference selected pictures.
fn scene_references(
    scenes: &[HotSceneRow],
    frames: &[PreparedFrame],
    slug: &str,
) -> Result<(Vec<SceneReference>, u64), String> {
    let mut by_scene: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for frame in frames {
        if let Some(id) = frame.scene_id {
            by_scene
                .entry(id)
                .or_default()
                .push(format!("f-{:04}", frame.seq));
        }
    }
    let mut prepared = Vec::with_capacity(by_scene.len());
    let mut est_bytes = 0u64;
    for s in scenes {
        let Some(ids) = by_scene.get(&s.scene_id) else {
            continue;
        };
        let title = format!("Scene {}", s.scene_id);
        let body = format!(
            "Onboard {slug} — {title} [{}-{} ms]\n{}",
            s.start_ms,
            s.end_ms,
            ids.join(", ")
        );
        if contains_secret_anywhere(&[&body]) {
            return Err("secret_detected".into());
        }
        est_bytes = est_bytes.saturating_add(body.len() as u64 + 512);
        prepared.push(SceneReference {
            id: s.scene_id,
            title,
            body,
        });
    }
    Ok((prepared, est_bytes))
}

fn collect_session_anchors(
    brief_anchors: &[String],
    repo_locator: Option<&str>,
    frames: &[HotFrameRow],
    plan: &CompactionPlan,
) -> BTreeSet<String> {
    let mut anchors: BTreeSet<String> = brief_anchors.iter().cloned().collect();
    if let Some(repo) = repo_locator {
        anchors.insert(format!("repo:{repo}"));
    }
    let selected: BTreeSet<_> = plan.selected_seqs.iter().copied().collect();
    for f in frames {
        if selected.contains(&f.seq) && !f.app.is_empty() {
            anchors.insert(format!("app:{}", f.app.trim()));
        }
    }
    anchors
}

fn store_onboard_note(
    engine: &mut Engine,
    text: String,
    reference: &str,
    locator: Option<&str>,
    fail_code: &'static str,
) -> Result<String, String> {
    let line = Line::new(Feeder::Note, Zeroizing::new(text), Some(reference), locator)
        .map_err(|r| r.code.to_owned())?;
    match engine
        .store_confirmed_onboard_note(&line)
        .map_err(|e| e.code.to_owned())?
    {
        Status::Ok(id) | Status::Dup(Some(id)) => Ok(id),
        Status::Rejected(r) => Err(r.code.to_owned()),
        _ => Err(fail_code.into()),
    }
}

fn write_cold_session_batch(
    engine: &mut Engine,
    prepared: &PreparedCommit,
) -> Result<ColdCommitCounts, String> {
    let meta = &prepared.meta;
    let now_rfc3339 = prepared.now_rfc3339.as_str();

    // 1. Write Task Brief observation (`Feeder::Note`, `ref = "onboard:<slug>"`).
    let brief_ref = format!("onboard:{}", meta.slug);
    let brief_item_id = store_onboard_note(
        engine,
        prepared.parsed_brief.raw_markdown.clone(),
        &brief_ref,
        prepared.repo_locator.as_deref(),
        "brief_store_failed",
    )?;

    // 2. Insert `sessions` row (`UNIQUE(workspace_id, slug)` prevents silent overwrite).
    {
        let db = engine.journal().db();
        db.execute(
            "INSERT INTO sessions(session_id,workspace_id,slug,status,mode,brief_item_id,created_at,updated_at,committed_at) \
             VALUES(?1,'agents',?2,'committed',?3,?4,?5,?6,?6)",
            &[
                Param::Text(&meta.session_uuid),
                Param::Text(&meta.slug),
                Param::Text(&meta.mode),
                Param::Text(&brief_item_id),
                Param::Text(&prepared.created_rfc3339),
                Param::Text(now_rfc3339),
            ],
        )?;
        db.execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES(?1,?2,NULL,'produced',?3,?4)",
            &[
                Param::Text(&meta.session_uuid),
                Param::Text(&brief_item_id),
                Param::Text(&brief_ref),
                Param::Text(now_rfc3339),
            ],
        )?;
    }

    // 3. Link the selected pictures by scene without copying draft prose.
    let mut scenes_committed = 0usize;
    for s in &prepared.scenes {
        let sref = format!("onboard:{}:s{}", meta.slug, s.id);
        let item_id = store_onboard_note(
            engine,
            s.body.clone(),
            &sref,
            prepared.repo_locator.as_deref(),
            "scene_store_failed",
        )?;
        engine.journal().db().execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES(?1,?2,NULL,'evidence',?3,?4)",
            &[
                Param::Text(&meta.session_uuid),
                Param::Text(&item_id),
                Param::Text(&s.title),
                Param::Text(now_rfc3339),
            ],
        )?;
        scenes_committed += 1;
    }

    // 4. Write surviving 1568 px keyframe observations, `session_links`, and `session_frames`.
    let mut frames_committed = 0usize;
    for pf in &prepared.frames {
        let fref = format!("onboard:{}:f{}", meta.slug, pf.seq);
        let item_id = store_onboard_note(
            engine,
            pf.note_text.clone(),
            &fref,
            pf.locator.as_deref(),
            "frame_store_failed",
        )?;
        let db = engine.journal().db();
        db.execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES(?1,?2,NULL,?3,?4,?5)",
            &[
                Param::Text(&meta.session_uuid),
                Param::Text(&item_id),
                Param::Text(pf.relation),
                Param::Text(&pf.caption),
                Param::Text(now_rfc3339),
            ],
        )?;
        let frame_id = random_uuid()?;
        let sid = pf.scene_id.map_or(Param::Null, Param::Integer);
        db.execute(
            "INSERT INTO session_frames(frame_id,session_id,item_id,seq,scene_id,width,height,relation,caption,png_bytes,created_at) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            &[
                Param::Text(&frame_id),
                Param::Text(&meta.session_uuid),
                Param::Text(&item_id),
                Param::Integer(pf.seq),
                sid,
                Param::Integer(i64::from(pf.width)),
                Param::Integer(i64::from(pf.height)),
                Param::Text(pf.relation),
                Param::Text(&pf.caption),
                Param::Blob(&pf.png),
                Param::Text(now_rfc3339),
            ],
        )?;
        frames_committed += 1;
    }

    // 5. Write anchor links (`repo:`, `file:`, `app:`, `host:`).
    let mut anchors_linked = 0usize;
    for anchor in &prepared.anchors {
        engine.journal().db().execute(
            "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
             VALUES(?1,NULL,?2,'anchor',?2,?3)",
            &[
                Param::Text(&meta.session_uuid),
                Param::Text(anchor),
                Param::Text(now_rfc3339),
            ],
        )?;
        anchors_linked += 1;
    }

    Ok(ColdCommitCounts {
        brief_item_id,
        scenes_committed,
        frames_committed,
        anchors_linked,
    })
}

fn finalize_hot_store(
    store: HotStore,
    onboard_root: &Path,
    session_uuid: &str,
    hold_24h: bool,
    now_ms: i64,
) -> Result<(bool, Option<f64>, Option<i64>), String> {
    if hold_24h {
        let until = now_ms.saturating_add(HOLD_24H_MS);
        store.mark_committed_with_hold(until)?;
        drop(store);
        Ok((false, None, Some(until)))
    } else {
        // Mark committed before shredding so even a crash/error mid-shred causes the next
        // sweep to shred immediately rather than waiting 24h.
        let _ = store.update_status("committed");
        drop(store);
        let report: ShredReport = shred_hot_session(onboard_root, session_uuid)?;
        Ok((true, Some(report.elapsed_ms), None))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommittedSessionView {
    pub session_id: String,
    pub slug: String,
    pub status: String,
    pub mode: String,
    pub brief_item_id: Option<String>,
    pub committed_at: Option<String>,
    pub brief_markdown: Option<String>,
    pub anchors: Vec<String>,
    pub links: Vec<SessionLinkView>,
    pub exported_images: Vec<ExportedFrameView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionLinkView {
    pub item_id: Option<String>,
    pub anchor: Option<String>,
    pub relation: String,
    pub caption: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportedFrameView {
    pub seq: i64,
    pub scene_id: Option<i64>,
    pub width: u32,
    pub height: u32,
    pub relation: String,
    pub caption: String,
    pub path: Option<String>,
}

/// A shredded draft is not proof of a commit. Match the precise link instead
/// of inferring success from a different session reusing the slug, and ensure
/// the committed brief observation has not expired.
pub fn was_committed(journal: &Journal, slug: &str, session_id: &str) -> Result<bool, String> {
    if validate_slug(slug).is_err() || super::validate_session_uuid(session_id).is_err() {
        return Ok(false);
    }
    let now_utc = crate::journal::format_utc_ns(journal.wall_now_ns());
    Ok(journal.db().scalar(
        "SELECT count(*) \
         FROM sessions s \
         JOIN observations o \
           ON o.observation_id=s.brief_item_id AND o.workspace_id=s.workspace_id \
         WHERE s.session_id=?1 AND s.workspace_id='agents' AND s.slug=?2 \
           AND s.status='committed' AND s.brief_item_id IS NOT NULL \
           AND o.expires_at_utc>?3",
        &[
            Param::Text(session_id),
            Param::Text(slug),
            Param::Text(&now_utc),
        ],
    )? == Cell::Integer(1))
}

/// Loads a committed `/onboard` session from `journal.db` (read-only), optionally exporting
/// its surviving 1568 px PNGs to the private `0700`/`0600` views directory.
pub fn show_committed_session(
    journal: &Journal,
    onboard_root: &Path,
    slug: &str,
    with_images: bool,
) -> Result<CommittedSessionView, String> {
    validate_slug(slug)?;
    let db = journal.db();
    let rows = db.query(
        "SELECT session_id,slug,status,mode,brief_item_id,committed_at \
         FROM sessions WHERE workspace_id='agents' AND slug=?1",
        &[Param::Text(slug)],
    )?;
    let row = rows.first().ok_or("session_not_found")?;
    let session_id = cell_str(&row[0])?;
    let slug = cell_str(&row[1])?;
    let status = cell_str(&row[2])?;
    let mode = cell_str(&row[3])?;
    let brief_item_id = cell_opt_str(&row[4])?;
    let committed_at = cell_opt_str(&row[5])?;

    let ws = crate::ids::WorkspaceId::parse("agents").expect("agents workspace");
    let brief_markdown = match &brief_item_id {
        Some(id) => journal
            .item(&ws, id)?
            .and_then(|rec| rec.text.as_ref().map(|t| (**t).clone())),
        None => None,
    };

    let link_rows = db.query(
        "SELECT item_id,anchor,relation,caption FROM session_links WHERE session_id=?1 ORDER BY rowid ASC",
        &[Param::Text(&session_id)],
    )?;
    let mut anchors = Vec::new();
    let mut links = Vec::new();
    for lr in &link_rows {
        let item_id = cell_opt_str(&lr[0])?;
        let anchor = cell_opt_str(&lr[1])?;
        let relation = cell_str(&lr[2])?;
        let caption = cell_opt_str(&lr[3])?;
        if relation == "anchor"
            && let Some(ref a) = anchor
        {
            anchors.push(a.clone());
        }
        links.push(SessionLinkView {
            item_id,
            anchor,
            relation,
            caption,
        });
    }

    let mut exported_images = Vec::new();
    let now_utc = crate::journal::format_utc_ns(journal.wall_now_ns());
    let images_after = crate::journal::expiry(&now_utc, -7)?;
    let frows = db.query(
        "SELECT seq,scene_id,width,height,relation,caption \
         FROM session_frames WHERE session_id=?1 AND created_at>?2 ORDER BY seq ASC LIMIT 500",
        &[Param::Text(&session_id), Param::Text(&images_after)],
    )?;
    for fr in &frows {
        let seq = cell_i64(&fr[0])?;
        let scene_id = cell_opt_i64(&fr[1])?;
        let width = cell_i64(&fr[2])? as u32;
        let height = cell_i64(&fr[3])? as u32;
        let relation = cell_str(&fr[4])?;
        let caption = cell_str(&fr[5])?;
        let path = if with_images {
            if let Cell::Blob(raw) = db.scalar(
                "SELECT png_bytes FROM session_frames WHERE session_id=?1 AND seq=?2",
                &[Param::Text(&session_id), Param::Integer(seq)],
            )? {
                let bytes = Zeroizing::new(raw);
                let filename = format!("cold-f-{seq:04}.png");
                let p = export_view_png(onboard_root, &session_id, &filename, &bytes)?;
                Some(p.display().to_string())
            } else {
                None
            }
        } else {
            None
        };
        exported_images.push(ExportedFrameView {
            seq,
            scene_id,
            width,
            height,
            relation,
            caption,
            path,
        });
    }

    Ok(CommittedSessionView {
        session_id,
        slug,
        status,
        mode,
        brief_item_id,
        committed_at,
        brief_markdown,
        anchors,
        links,
        exported_images,
    })
}

/// Deterministic 1-hop lookup in `session_links` for `fatfish context`:
/// given query terms and candidate observation IDs/locators, returns `(brief_item_id, hop_hits)`
/// for committed parent `onboard:<slug>` Task Briefs matching any linked `item_id` or anchor.
/// Paginated past `Connection::query`'s 1,000-row hard cap so large session histories never fail.
pub fn lookup_one_hop_briefs(
    journal: &Journal,
    query_terms: &[&str],
    candidate_ids: &[&str],
    candidate_locators: &[&str],
) -> Result<Vec<(String, usize)>, String> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "with", "from", "that", "this", "into", "src", "lib", "bin", "mod",
        "test", "tests", "app", "file", "repo", "host", "main", "index",
    ];
    let db = journal.db();

    let id_set: BTreeSet<&str> = candidate_ids.iter().copied().collect();
    let lower_terms: Vec<String> = query_terms
        .iter()
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    let lower_locators: Vec<String> = candidate_locators
        .iter()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
        .collect();

    let mut hits: BTreeMap<String, usize> = BTreeMap::new();
    let mut last_rowid = 0i64;
    loop {
        let rows = db.query(
            "SELECT l.rowid, s.brief_item_id, l.item_id, l.anchor \
             FROM session_links l JOIN sessions s USING(session_id) \
             WHERE l.rowid>?1 AND s.workspace_id='agents' AND s.status='committed' \
               AND s.brief_item_id IS NOT NULL \
             ORDER BY l.rowid ASC LIMIT 500",
            &[Param::Integer(last_rowid)],
        )?;
        if rows.is_empty() {
            break;
        }
        for row in &rows {
            if let Ok(rid) = cell_i64(&row[0]) {
                last_rowid = rid;
            }
            let Ok(brief_id) = cell_str(&row[1]) else {
                continue;
            };
            let item_id = cell_opt_str(&row[2]).ok().flatten();
            let anchor = cell_opt_str(&row[3]).ok().flatten();
            let mut matched = false;
            if let Some(ref iid) = item_id
                && id_set.contains(iid.as_str())
            {
                matched = true;
            }
            if !matched && let Some(ref anc) = anchor {
                let anc_l = anc.to_ascii_lowercase();
                let suffix = anc_l
                    .split_once(':')
                    .map_or(anc_l.as_str(), |(_, rest)| rest);
                let file_base = suffix.rsplit('/').next().unwrap_or(suffix);
                let segments: Vec<&str> = suffix
                    .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
                    .filter(|s| !s.is_empty())
                    .collect();
                if lower_terms.iter().any(|t| {
                    t == &anc_l
                        || t == suffix
                        || t == file_base
                        || (t.len() >= 4
                            && !STOPWORDS.contains(&t.as_str())
                            && segments
                                .iter()
                                .any(|seg| *seg == t.as_str() || seg.starts_with(t.as_str())))
                }) || lower_locators.iter().any(|l| {
                    l == suffix || anc_l == format!("repo:{l}") || anc_l == format!("app:{l}")
                }) {
                    matched = true;
                }
            }
            if matched {
                *hits.entry(brief_id).or_insert(0) += 1;
            }
        }
        if rows.len() < 500 {
            break;
        }
    }

    let mut ranked: Vec<(String, usize)> = hits.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(ranked)
}

fn sanitize_locator(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(128)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed == "." || trimmed == ".." {
        String::new()
    } else {
        trimmed.to_owned()
    }
}

fn cell_str(cell: &Cell) -> Result<String, String> {
    match cell {
        Cell::Text(s) => Ok(s.clone()),
        _ => Err("onboard_column_type".into()),
    }
}

fn cell_opt_str(cell: &Cell) -> Result<Option<String>, String> {
    match cell {
        Cell::Text(s) => Ok(Some(s.clone())),
        Cell::Null => Ok(None),
        _ => Err("onboard_column_type".into()),
    }
}

fn cell_i64(cell: &Cell) -> Result<i64, String> {
    match cell {
        Cell::Integer(v) => Ok(*v),
        _ => Err("onboard_column_type".into()),
    }
}

fn cell_opt_i64(cell: &Cell) -> Result<Option<i64>, String> {
    match cell {
        Cell::Integer(v) => Ok(Some(*v)),
        Cell::Null => Ok(None),
        _ => Err("onboard_column_type".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::DirBuilderExt;

    use super::*;
    use crate::onboard::detector::compute_signature;
    use crate::onboard::hot::HotFrameInsert;

    fn make_png(w: u32, h: u32, seed: u8, high: bool, add_text: bool) -> Vec<u8> {
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = ((x.wrapping_mul(5) + y.wrapping_mul(11)) as u8).wrapping_add(seed);
                rgba[off + 1] = ((x ^ y) as u8).wrapping_add(seed);
                rgba[off + 2] = seed.wrapping_add((x & 0xFF) as u8);
                rgba[off + 3] = 255;
            }
        }
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        if high {
            enc.set_compression(png::Compression::High);
        }
        if add_text {
            enc.add_text_chunk("Software".into(), "must-strip".into())
                .unwrap();
        }
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn plan_compaction_and_prepare_keyframes_passthrough() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "fatfish-compact-t32-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .unwrap();
        let key = [0x77u8; 32];
        let store = HotStore::create(
            &root,
            &key,
            &HotMeta {
                session_uuid: "77777777-7777-4777-8777-777777777777".into(),
                slug: "compact-t32".into(),
                mode: "synthetic".into(),
                status: "stopped".into(),
                created_at_ms: 1_000,
                hold_until_ms: None,
                repo_root: "/tmp/synthetic".into(),
                initial_guess_json: "{}".into(),
                draft_brief_md: String::new(),
                stopped_at_ms: Some(10_000),
            },
        )
        .unwrap();

        let small_stripped = make_png(320, 200, 11, true, false);
        let small_dirty = make_png(320, 200, 99, true, true);
        let large_stripped = make_png(1600, 800, 201, false, false);
        let sig1 = compute_signature(&vec![0x11u8; 32 * 32 * 4], 32, 32);
        let sig2 = compute_signature(&vec![0x88u8; 32 * 32 * 4], 32, 32);
        let sig3 = compute_signature(&vec![0xEEu8; 32 * 32 * 4], 32, 32);

        let s1 = store
            .insert_frame(&HotFrameInsert {
                ts_ms: 1_000,
                trigger: "click",
                app: "Code",
                bundle: "com.microsoft.VSCode",
                window_title: "a.rs",
                url: "",
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}",
                width: 320,
                height: 200,
                png_bytes: &small_stripped,
                crop_png_bytes: None,
                signature: &sig1,
                ax_diff: "",
                user_pinned: true,
            })
            .unwrap();
        let s2 = store
            .insert_frame(&HotFrameInsert {
                ts_ms: 2_000,
                trigger: "visual",
                app: "Code",
                bundle: "com.microsoft.VSCode",
                window_title: "b.rs",
                url: "",
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}",
                width: 320,
                height: 200,
                png_bytes: &small_dirty,
                crop_png_bytes: None,
                signature: &sig2,
                ax_diff: "",
                user_pinned: true,
            })
            .unwrap();
        let s3 = store
            .insert_frame(&HotFrameInsert {
                ts_ms: 3_000,
                trigger: "visual",
                app: "Terminal",
                bundle: "com.apple.Terminal",
                window_title: "sh",
                url: "",
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}",
                width: 1600,
                height: 800,
                png_bytes: &large_stripped,
                crop_png_bytes: None,
                signature: &sig3,
                ax_diff: "",
                user_pinned: true,
            })
            .unwrap();

        let p_reseg = plan_compaction(&store, 16, true).unwrap();
        let p_cached = plan_compaction(&store, 16, false).unwrap();
        assert_eq!(p_reseg.plan.selected_seqs, p_cached.plan.selected_seqs);
        assert_eq!(p_reseg.plan.selected_seqs, vec![s1, s2, s3]);
        assert!(p_reseg.frames.iter().all(|f| f.scene_id.is_some()));

        let (prepared, _) = prepare_keyframes(
            &store,
            &p_cached.frames,
            &p_cached.plan,
            &p_cached.seg.deictic.deictic_peaks,
            "compact-t32",
            None,
        )
        .unwrap();
        assert_eq!(prepared.len(), 3);
        // s1: stripped <= COLD_MAX_LONG_EDGE passes through byte-identical.
        assert_eq!(prepared[0].png.as_slice(), small_stripped.as_slice());
        assert_eq!((prepared[0].width, prepared[0].height), (320, 200));
        // s2: had tEXt metadata chunk, so must be re-encoded stripped.
        assert!(crate::appshot::is_stripped_png(&prepared[1].png));
        assert!(!prepared[1].png.windows(4).any(|w| w == b"tEXt"));
        // s3: 1600 > 1568, so must be downscaled to 1568x784 and stripped.
        assert_eq!((prepared[2].width, prepared[2].height), (1568, 784));
        assert!(crate::appshot::is_stripped_png(&prepared[2].png));

        let _ = fs::remove_dir_all(&root);
    }
}
