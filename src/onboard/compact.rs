//! Atomic cold `journal.db` commit, committed session view, and 1-hop anchor lookup
//! for `fatfish context` (re-exporting CELF selection from `celf` and Task Brief v1
//! validation from `brief`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub use super::brief::{MAX_BRIEF_BYTES, ParsedBrief, validate_task_brief_v1};
pub use super::celf::{
    CompactionPlan, DEFAULT_SOFT_BYTE_BUDGET, DEFAULT_TARGET_FRAMES, MAX_TARGET_FRAMES,
    MIN_TARGET_FRAMES, select_keyframes_celf,
};
use super::detector::FrameSignature;
use super::hot::{
    HOLD_24H_MS, HotFrameRow, HotMeta, HotNoteRow, HotSceneRow, HotStore, ShredReport,
    export_view_png, shred_hot_session,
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
    scenes: Vec<(HotSceneRow, String)>,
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

/// Executes deterministic compaction and commits the Task Brief, per-scene notes, surviving
/// 1568 px keyframes, anchors, and `sessions`/`session_links` in ONE atomic `journal.db` txn,
/// then crypto-shreds `hot.db` + `salt.bin` (`< 50 ms`) unless `opts.hold_24h` is set.
pub fn commit_to_journal(
    engine: &mut Engine,
    onboard_root: &Path,
    store: HotStore,
    opts: CommitOptions,
) -> Result<CommitReceipt, String> {
    let meta = store.meta()?;
    validate_slug(&meta.slug)?;

    let seg = ensure_segmentation(&store)?;
    let parsed_brief = validate_task_brief_v1(&meta.draft_brief_md)?;
    let frames = store.frames(None, 0)?;
    let sigs: BTreeMap<i64, FrameSignature> = store.frame_signatures()?.into_iter().collect();
    let notes = store.notes(None)?;
    let words = store.transcript_words(0)?;
    let word_times: Vec<i64> = words.iter().map(|w| w.start_ms).collect();

    screen_commit_inputs(&seg.scenes, &notes, &parsed_brief.anchors)?;

    let plan = select_keyframes_celf(
        &frames,
        &sigs,
        &seg.deictic.deictic_peaks,
        &word_times,
        opts.target_frames,
        Some(DEFAULT_SOFT_BYTE_BUDGET),
    );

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
    let (prepared_scenes, scene_bytes) = prepare_scene_notes(&seg.scenes, &notes, &meta.slug)?;
    let anchors = collect_session_anchors(&parsed_brief.anchors, repo_locator.as_deref(), &frames);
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

fn ensure_segmentation(store: &HotStore) -> Result<segment::SegmentationResult, String> {
    if store.scenes()?.is_empty() && store.total_untainted_frames()? > 0 {
        return segment::segment_and_align(store);
    }
    let frames = store.frames(None, 0)?;
    let events = store.events(0)?;
    let words = store.transcript_words(0)?;
    let deictic = segment::score_deictic_frames(&frames, &events, &words);
    let scenes = store.scenes()?;
    let frame_to_scene = frames
        .iter()
        .filter_map(|f| f.scene_id.map(|s| (f.seq, s)))
        .collect();
    let utterances = segment::group_utterances(&words);
    Ok(segment::SegmentationResult {
        scenes,
        frame_to_scene,
        utterances,
        deictic,
    })
}

/// Screens every scene, note, and brief anchor going into cold storage (fail closed).
fn screen_commit_inputs(
    scenes: &[HotSceneRow],
    notes: &[HotNoteRow],
    anchors: &[String],
) -> Result<(), String> {
    for s in scenes {
        if contains_secret_anywhere(&[&s.title, &s.summary, &s.lead_app]) {
            return Err("secret_detected".into());
        }
    }
    for n in notes {
        if contains_secret_anywhere(&[&n.text]) {
            return Err("secret_detected".into());
        }
    }
    for a in anchors {
        if contains_secret_anywhere(&[a]) {
            return Err("secret_detected".into());
        }
    }
    Ok(())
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
        if contains_secret_anywhere(&[&f.window_title, &f.url, &f.ax_diff, &f.app]) {
            return Err("secret_detected".into());
        }
        let raw_png = store.frame_png(seq, false)?.ok_or("missing_frame_png")?;
        let (w, h, rgba) = decode_png_rgba(&raw_png)?;
        let (nw, nh, scaled_rgba) = downscale_rgba_max_edge(&rgba, w, h, COLD_MAX_LONG_EDGE);
        let scaled_png = encode_stripped_png(&scaled_rgba, nw, nh)?;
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
        if !f.ax_diff.is_empty() {
            note_text.push_str(&format!("\nDiff: {}", f.ax_diff));
        }
        if contains_secret_anywhere(&[&caption, &note_text]) {
            return Err("secret_detected".into());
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

fn prepare_scene_notes(
    scenes: &[HotSceneRow],
    notes: &[HotNoteRow],
    slug: &str,
) -> Result<(Vec<(HotSceneRow, String)>, u64), String> {
    let mut notes_by_scene: BTreeMap<i64, Vec<&HotNoteRow>> = BTreeMap::new();
    for n in notes {
        notes_by_scene.entry(n.scene_id).or_default().push(n);
    }
    let mut prepared = Vec::with_capacity(scenes.len());
    let mut est_bytes = 0u64;
    for s in scenes {
        let mut body = format!(
            "Onboard scene {} ({slug}) — {} [{}-{} ms]\nSummary: {}",
            s.scene_id, s.title, s.start_ms, s.end_ms, s.summary
        );
        if let Some(sn) = notes_by_scene.get(&s.scene_id) {
            body.push_str("\nNotes:");
            for n in sn {
                body.push_str(&format!("\n- {}", n.text));
            }
        }
        if contains_secret_anywhere(&[&body]) {
            return Err("secret_detected".into());
        }
        est_bytes = est_bytes.saturating_add(body.len() as u64 + 512);
        prepared.push((s.clone(), body));
    }
    Ok((prepared, est_bytes))
}

fn collect_session_anchors(
    brief_anchors: &[String],
    repo_locator: Option<&str>,
    frames: &[HotFrameRow],
) -> BTreeSet<String> {
    let mut anchors: BTreeSet<String> = brief_anchors.iter().cloned().collect();
    if let Some(repo) = repo_locator {
        anchors.insert(format!("repo:{repo}"));
    }
    for f in frames {
        if !f.app.is_empty() {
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

    // 3. Write per-scene summary notes and link via `session_links`.
    let mut scenes_committed = 0usize;
    for (s, body) in &prepared.scenes {
        let sref = format!("onboard:{}:s{}", meta.slug, s.scene_id);
        let item_id = store_onboard_note(
            engine,
            body.clone(),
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
        store.update_status("committed")?;
        store.set_hold_until(Some(until))?;
        drop(store);
        Ok((false, None, Some(until)))
    } else {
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
