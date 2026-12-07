//! Leskovec–Krause 2-pass CELF submodular keyframe compaction, Task Brief v1 validation,
//! idempotent `sessions`/`session_links`/`session_frames` schema, atomic cold `journal.db` commit,
//! and 1-hop anchor lookup for `fatfish context`.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::detector::{FrameSignature, signature_distance};
use super::hot::{
    HOLD_24H_MS, HotFrameRow, HotNoteRow, HotSceneRow, HotStore, ShredReport, export_view_png,
    shred_hot_session,
};
use super::segment;
use super::{
    COLD_MAX_LONG_EDGE, contains_secret_anywhere, decode_png_rgba, downscale_rgba_max_edge,
    encode_stripped_png, validate_slug,
};
use crate::engine::{Engine, Line, Status};
use crate::journal::Journal;
use crate::policy::ids::Feeder;
use crate::runtime::sink::Sink;
use crate::storage::host::random_uuid;
use crate::storage::{Cell, Connection, Param};

pub const DEFAULT_TARGET_FRAMES: usize = 16;
pub const MIN_TARGET_FRAMES: usize = 8;
pub const MAX_TARGET_FRAMES: usize = 25;
pub const DEFAULT_SOFT_BYTE_BUDGET: usize = 3 * 1024 * 1024;

const ONBOARD_COLD_DDL: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS sessions (
  session_id TEXT PRIMARY KEY,
  workspace_id TEXT NOT NULL DEFAULT 'agents' REFERENCES workspaces(workspace_id),
  slug TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('draft','active','paused','committed','discarded','expired')),
  mode TEXT NOT NULL DEFAULT 'walkthrough',
  brief_item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  committed_at TEXT,
  UNIQUE(workspace_id, slug)
) STRICT",
    "CREATE INDEX IF NOT EXISTS sessions_by_workspace_updated ON sessions(workspace_id,updated_at)",
    "CREATE TABLE IF NOT EXISTS session_links (
  session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
  item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  anchor TEXT,
  relation TEXT NOT NULL CHECK(relation IN ('anchor','evidence','pinned','cited','produced')),
  caption TEXT,
  created_at TEXT NOT NULL
) STRICT",
    "CREATE TABLE IF NOT EXISTS session_frames (
  frame_id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(session_id) ON DELETE CASCADE,
  item_id TEXT REFERENCES observations(observation_id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  scene_id INTEGER,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  relation TEXT NOT NULL CHECK(relation IN ('pinned','cited','evidence')),
  caption TEXT NOT NULL,
  png_bytes BLOB NOT NULL,
  created_at TEXT NOT NULL
) STRICT",
    "CREATE INDEX IF NOT EXISTS session_links_by_session ON session_links(session_id)",
    "CREATE INDEX IF NOT EXISTS session_links_by_item ON session_links(item_id)",
    "CREATE INDEX IF NOT EXISTS session_links_by_anchor ON session_links(anchor)",
    "CREATE INDEX IF NOT EXISTS session_frames_by_session ON session_frames(session_id, seq)",
];

/// Idempotently creates `sessions`, `session_links`, and `session_frames` on `journal.db`
/// without altering Format 5 `schema_version` or breaking Format 2-5 migration tests.
pub(crate) fn ensure_onboard_tables(db: &Connection) -> Result<(), String> {
    if db.scalar("PRAGMA foreign_keys", &[])? != Cell::Integer(1) {
        db.execute("PRAGMA foreign_keys=ON", &[])?;
    }
    for stmt in ONBOARD_COLD_DDL {
        db.execute(stmt, &[])?;
    }
    Ok(())
}

pub(crate) fn has_onboard_tables(db: &Connection) -> Result<bool, String> {
    let count = db.scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('sessions','session_links')",
        &[],
    )?;
    Ok(count == Cell::Integer(2))
}

#[derive(Clone, Copy, Debug)]
struct OrderedF64(f64);

impl PartialEq for OrderedF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}
impl Eq for OrderedF64 {}
impl PartialOrd for OrderedF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrderedF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompactionPlan {
    pub total_eligible: usize,
    pub mandatory_seqs: Vec<i64>,
    pub selected_seqs: Vec<i64>,
    pub scenes_covered: usize,
    pub total_scenes: usize,
    pub utility_score: f64,
    pub winning_pass: String,
    pub selected_bytes_estimate: usize,
}

/// Exact Leskovec–Krause 2-pass CELF lazy-greedy submodular selector.
///
/// Invariants:
/// - `100%` of `M = { user_pinned ∪ agent_cited ∪ deictic_peaks }` survives even if `|M| > target_frames`.
/// - Tainted or `looks_secret`-failing frames are excluded (`0%` survival).
/// - Deterministic across repeated runs (strict tie-breaking by `seq`).
pub fn select_keyframes_celf(
    frames: &[HotFrameRow],
    sigs: &BTreeMap<i64, FrameSignature>,
    deictic_peaks: &BTreeSet<i64>,
    word_times: &[i64],
    target_frames: usize,
    max_soft_bytes: Option<usize>,
) -> CompactionPlan {
    let target = target_frames.clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
    let eligible: Vec<&HotFrameRow> = frames
        .iter()
        .filter(|f| {
            !f.tainted && !contains_secret_anywhere(&[&f.window_title, &f.url, &f.ax_diff, &f.app])
        })
        .collect();

    if eligible.is_empty() {
        return CompactionPlan {
            total_eligible: 0,
            mandatory_seqs: Vec::new(),
            selected_seqs: Vec::new(),
            scenes_covered: 0,
            total_scenes: 0,
            utility_score: 0.0,
            winning_pass: "empty".to_owned(),
            selected_bytes_estimate: 0,
        };
    }

    let n = eligible.len();
    let mut mandatory_indices = Vec::new();
    let mut soft_indices = Vec::new();
    for (idx, f) in eligible.iter().enumerate() {
        if f.user_pinned || f.agent_cited || deictic_peaks.contains(&f.seq) {
            mandatory_indices.push(idx);
        } else {
            soft_indices.push(idx);
        }
    }

    // Precompute pairwise visual similarity matrix `sim[u][v] in [0, 1]` and per-frame metadata.
    let mut sim = vec![vec![0.0f64; n]; n];
    for i in 0..n {
        sim[i][i] = 1.0;
        for j in (i + 1)..n {
            let s = match (sigs.get(&eligible[i].seq), sigs.get(&eligible[j].seq)) {
                (Some(sa), Some(sb)) => (1.0 - signature_distance(sa, sb)).clamp(0.0, 1.0),
                _ => 0.0,
            };
            sim[i][j] = s;
            sim[j][i] = s;
        }
    }

    let mut scene_ids: BTreeSet<i64> = BTreeSet::new();
    let mut frame_scene = vec![0i64; n];
    let mut anchor_weight = vec![0.0f64; n];
    let mut frame_bytes = vec![1usize; n];
    for (i, f) in eligible.iter().enumerate() {
        let sid = f.scene_id.unwrap_or(1);
        scene_ids.insert(sid);
        frame_scene[i] = sid;
        let has_speech = word_times
            .binary_search_by(|&wt| {
                if wt < f.ts_ms - 1_500 {
                    Ordering::Less
                } else if wt > f.ts_ms + 1_500 {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .is_ok();
        let trigger_bonus = match f.trigger.as_str() {
            "click" | "before_click" | "after_click" => 0.35,
            "dwell" | "settle" => 0.25,
            _ => 0.05,
        };
        anchor_weight[i] = f.deictic_score
            + if has_speech { 0.30 } else { 0.0 }
            + if !f.ax_diff.is_empty() { 0.20 } else { 0.0 }
            + trigger_bonus;
        frame_bytes[i] = f.png_len.max(1);
    }

    let scene_list: Vec<i64> = scene_ids.iter().copied().collect();
    let scene_to_slot: BTreeMap<i64, usize> = scene_list
        .iter()
        .enumerate()
        .map(|(slot, &sid)| (sid, slot))
        .collect();
    let frame_slot: Vec<usize> = frame_scene.iter().map(|sid| scene_to_slot[sid]).collect();
    let num_scenes = scene_list.len();

    let ctx = SubmodCtx {
        n,
        num_scenes,
        sim: &sim,
        frame_slot: &frame_slot,
        anchor_weight: &anchor_weight,
        frame_bytes: &frame_bytes,
        eligible: &eligible,
    };

    let (chosen_indices, utility_score, winning_pass) =
        if mandatory_indices.len() >= target || soft_indices.is_empty() {
            let u = ctx.eval(&mandatory_indices);
            (mandatory_indices.clone(), u, "mandatory_only")
        } else {
            // Pass 1: unit-cost CELF lazy-greedy respecting the same byte budget.
            let (a1, u1) = ctx.celf_pass(
                &mandatory_indices,
                &soft_indices,
                target,
                max_soft_bytes,
                false,
            );
            // Pass 2: cost-normalized CELF lazy-greedy (gain / byte_cost) under the same byte budget.
            let (a2, u2) = ctx.celf_pass(
                &mandatory_indices,
                &soft_indices,
                target,
                max_soft_bytes,
                true,
            );
            if u2 > u1 + 1e-9 {
                (a2, u2, "celf_cost_normalized")
            } else {
                (a1, u1, "celf_unit_cost")
            }
        };

    let mut selected_seqs: Vec<i64> = chosen_indices.iter().map(|&i| eligible[i].seq).collect();
    selected_seqs.sort_unstable();
    let mut mandatory_seqs: Vec<i64> = mandatory_indices.iter().map(|&i| eligible[i].seq).collect();
    mandatory_seqs.sort_unstable();

    let covered: BTreeSet<usize> = chosen_indices.iter().map(|&i| frame_slot[i]).collect();
    let bytes_est: usize = chosen_indices.iter().map(|&i| eligible[i].png_len).sum();

    CompactionPlan {
        total_eligible: n,
        mandatory_seqs,
        selected_seqs,
        scenes_covered: covered.len(),
        total_scenes: num_scenes,
        utility_score,
        winning_pass: winning_pass.to_owned(),
        selected_bytes_estimate: bytes_est,
    }
}

struct SubmodCtx<'a> {
    n: usize,
    num_scenes: usize,
    sim: &'a [Vec<f64>],
    frame_slot: &'a [usize],
    anchor_weight: &'a [f64],
    frame_bytes: &'a [usize],
    eligible: &'a [&'a HotFrameRow],
}

impl SubmodCtx<'_> {
    const W_SCENE_FIRST: f64 = 25.0;
    const W_SCENE_SQRT: f64 = 12.0;
    const W_VIS: f64 = 1.0;
    const W_ANCHOR: f64 = 4.0;

    fn eval(&self, selected: &[usize]) -> f64 {
        if selected.is_empty() {
            return 0.0;
        }
        let mut scene_counts = vec![0usize; self.num_scenes];
        let mut max_sim = vec![0.0f64; self.n];
        let mut anchor_sum = 0.0;
        for &j in selected {
            scene_counts[self.frame_slot[j]] += 1;
            anchor_sum += self.anchor_weight[j];
            for (u, ms) in max_sim.iter_mut().enumerate() {
                if self.sim[u][j] > *ms {
                    *ms = self.sim[u][j];
                }
            }
        }
        let scene_term: f64 = scene_counts
            .iter()
            .map(|&c| {
                if c == 0 {
                    0.0
                } else {
                    Self::W_SCENE_FIRST + Self::W_SCENE_SQRT * (c as f64).sqrt()
                }
            })
            .sum();
        let vis_term: f64 = max_sim.iter().sum::<f64>() * Self::W_VIS;
        scene_term + vis_term + Self::W_ANCHOR * anchor_sum
    }

    fn marginal_gain(&self, cand: usize, scene_counts: &[usize], max_sim: &[f64]) -> f64 {
        let slot = self.frame_slot[cand];
        let c = scene_counts[slot];
        let scene_gain = if c == 0 {
            Self::W_SCENE_FIRST + Self::W_SCENE_SQRT
        } else {
            Self::W_SCENE_SQRT * (((c + 1) as f64).sqrt() - (c as f64).sqrt())
        };
        let mut vis_gain = 0.0;
        for (u, &ms) in max_sim.iter().enumerate() {
            let s = self.sim[u][cand];
            if s > ms {
                vis_gain += s - ms;
            }
        }
        scene_gain + Self::W_VIS * vis_gain + Self::W_ANCHOR * self.anchor_weight[cand]
    }

    fn celf_pass(
        &self,
        mandatory: &[usize],
        soft: &[usize],
        target: usize,
        max_soft_bytes: Option<usize>,
        cost_normalized: bool,
    ) -> (Vec<usize>, f64) {
        let mut selected = mandatory.to_vec();
        let mut scene_counts = vec![0usize; self.num_scenes];
        let mut max_sim = vec![0.0f64; self.n];
        for &j in &selected {
            scene_counts[self.frame_slot[j]] += 1;
            for (u, ms) in max_sim.iter_mut().enumerate() {
                if self.sim[u][j] > *ms {
                    *ms = self.sim[u][j];
                }
            }
        }
        let mut soft_bytes_used = 0usize;
        let mut heap: BinaryHeap<(OrderedF64, Reverse<i64>, usize, usize)> = BinaryHeap::new();
        for &cand in soft {
            let gain = self.marginal_gain(cand, &scene_counts, &max_sim);
            let score = if cost_normalized {
                gain / (self.frame_bytes[cand] as f64)
            } else {
                gain
            };
            heap.push((OrderedF64(score), Reverse(self.eligible[cand].seq), cand, 0));
        }

        let mut step = 1usize;
        while selected.len() < target {
            let Some((_, Reverse(seq), cand, last_iter)) = heap.pop() else {
                break;
            };
            if let Some(cap) = max_soft_bytes
                && soft_bytes_used.saturating_add(self.frame_bytes[cand]) > cap
            {
                continue;
            }
            if last_iter == step {
                selected.push(cand);
                soft_bytes_used = soft_bytes_used.saturating_add(self.frame_bytes[cand]);
                scene_counts[self.frame_slot[cand]] += 1;
                for (u, ms) in max_sim.iter_mut().enumerate() {
                    if self.sim[u][cand] > *ms {
                        *ms = self.sim[u][cand];
                    }
                }
                step += 1;
                continue;
            }
            let gain = self.marginal_gain(cand, &scene_counts, &max_sim);
            let score = if cost_normalized {
                gain / (self.frame_bytes[cand] as f64)
            } else {
                gain
            };
            heap.push((OrderedF64(score), Reverse(seq), cand, step));
        }
        let utility = self.eval(&selected);
        (selected, utility)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ParsedBrief {
    pub raw_markdown: String,
    pub anchors: Vec<String>,
}

pub const MAX_BRIEF_BYTES: usize = 32 * 1024;

/// Validates Task Brief v1 structure and enforces fail-closed `looks_secret` screening
/// and `Line::new`'s 32 KiB note size ceiling.
/// Required non-empty sections: `Goal`, `Why`, `Decisions`, `Constraints`/`Do not touch`,
/// `Open questions`, `Anchors`.
pub fn validate_task_brief_v1(markdown: &str) -> Result<ParsedBrief, String> {
    let trimmed = markdown.trim();
    if trimmed.is_empty() {
        return Err("brief_empty".into());
    }
    if trimmed.len() > MAX_BRIEF_BYTES {
        return Err("brief_too_large".into());
    }
    if contains_secret_anywhere(&[trimmed]) {
        return Err("secret_detected".into());
    }

    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in trimmed.lines() {
        let s = line.trim();
        if let Some(heading) = parse_section_heading(s) {
            current = Some(heading.clone());
            sections.entry(heading).or_default();
        } else if let Some(ref cur) = current
            && !s.is_empty()
        {
            sections.entry(cur.clone()).or_default().push(s.to_owned());
        }
    }

    let has_non_empty = |key: &str| {
        sections
            .get(key)
            .is_some_and(|lines| lines.iter().any(|l| !l.trim().is_empty()))
    };
    let missing = [
        ("goal", has_non_empty("goal")),
        ("why", has_non_empty("why")),
        ("decisions", has_non_empty("decisions")),
        (
            "constraints",
            has_non_empty("constraints") || has_non_empty("do not touch"),
        ),
        ("open questions", has_non_empty("open questions")),
        ("anchors", has_non_empty("anchors")),
    ];
    for (name, ok) in missing {
        if !ok {
            return Err(format!("brief_missing_section:{name}"));
        }
    }

    let mut anchors = BTreeSet::new();
    if let Some(lines) = sections.get("anchors") {
        for line in lines {
            for token in extract_anchors(line) {
                anchors.insert(token);
            }
        }
    }
    for token in extract_anchors(trimmed) {
        anchors.insert(token);
    }

    Ok(ParsedBrief {
        raw_markdown: trimmed.to_owned(),
        anchors: anchors.into_iter().collect(),
    })
}

fn parse_section_heading(line: &str) -> Option<String> {
    let stripped = if let Some(rest) = line.strip_prefix('#') {
        rest.trim_start_matches('#').trim()
    } else if let Some(rest) = line.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
        rest.trim()
    } else {
        return None;
    };
    let normalized = stripped.trim_end_matches(':').trim().to_ascii_lowercase();
    match normalized.as_str() {
        "goal" | "why" | "decisions" | "constraints" | "do not touch" | "open questions"
        | "anchors" => Some(normalized),
        s if s.starts_with("constraints") || s.starts_with("do not touch") => {
            Some("constraints".to_owned())
        }
        s if s.starts_with("open question") => Some("open questions".to_owned()),
        _ => None,
    }
}

fn extract_anchors(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let tok = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'' | '*' | '-'
            )
        });
        for prefix in ["repo:", "file:", "app:", "host:"] {
            if let Some(val) = tok.strip_prefix(prefix)
                && !val.is_empty()
                && val.len() <= 200
            {
                out.push(format!("{prefix}{val}"));
            }
        }
    }
    out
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

    // Ensure scenes & deictic alignment exist before compacting.
    let seg = if store.scenes()?.is_empty() && store.total_untainted_frames()? > 0 {
        segment::segment_and_align(&store)?
    } else {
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
        segment::SegmentationResult {
            scenes,
            frame_to_scene,
            utterances,
            deictic,
        }
    };

    let parsed_brief = validate_task_brief_v1(&meta.draft_brief_md)?;
    let frames = store.frames(None, 0)?;
    let sigs: BTreeMap<i64, FrameSignature> = store.frame_signatures()?.into_iter().collect();
    let notes = store.notes(None)?;
    let words = store.transcript_words(0)?;
    let word_times: Vec<i64> = words.iter().map(|w| w.start_ms).collect();

    // Screen EVERY byte going into cold storage through `looks_secret` (fail closed!).
    for s in &seg.scenes {
        if contains_secret_anywhere(&[&s.title, &s.summary, &s.lead_app]) {
            return Err("secret_detected".into());
        }
    }
    for n in &notes {
        if contains_secret_anywhere(&[&n.text]) {
            return Err("secret_detected".into());
        }
    }
    for a in &parsed_brief.anchors {
        if contains_secret_anywhere(&[a]) {
            return Err("secret_detected".into());
        }
    }

    let plan = select_keyframes_celf(
        &frames,
        &sigs,
        &seg.deictic.deictic_peaks,
        &word_times,
        opts.target_frames,
        Some(DEFAULT_SOFT_BYTE_BUDGET),
    );

    // Prepare downscaled 1568 px stripped PNGs for every surviving frame BEFORE opening txn.
    let frame_map: BTreeMap<i64, &HotFrameRow> = frames.iter().map(|f| (f.seq, f)).collect();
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

    let repo_locator = Path::new(&meta.repo_root)
        .file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_locator)
        .filter(|s| !s.is_empty());

    let mut prepared_frames = Vec::with_capacity(plan.selected_seqs.len());
    let mut est_bytes = parsed_brief.raw_markdown.len() as u64 + 8192;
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

        let relation = if f.user_pinned || seg.deictic.deictic_peaks.contains(&seq) {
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
            "Onboard keyframe f-{seq:04} (slug: {}, scene: {:?}, {}x{}, relation: {relation})\nApp: {}\nWindow: {}",
            meta.slug, f.scene_id, nw, nh, f.app, f.window_title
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
            repo_locator.clone()
        };
        prepared_frames.push(PreparedFrame {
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

    // Build per-scene compressed summary notes.
    let mut scene_notes_by_scene: BTreeMap<i64, Vec<&HotNoteRow>> = BTreeMap::new();
    for n in &notes {
        scene_notes_by_scene.entry(n.scene_id).or_default().push(n);
    }
    let mut prepared_scenes: Vec<(HotSceneRow, String)> = Vec::new();
    for s in &seg.scenes {
        let mut body = format!(
            "Onboard scene {} ({}) — {} [{}-{} ms]\nSummary: {}",
            s.scene_id, meta.slug, s.title, s.start_ms, s.end_ms, s.summary
        );
        if let Some(sn) = scene_notes_by_scene.get(&s.scene_id) {
            body.push_str("\nNotes:");
            for n in sn {
                body.push_str(&format!("\n- {}", n.text));
            }
        }
        if contains_secret_anywhere(&[&body]) {
            return Err("secret_detected".into());
        }
        est_bytes = est_bytes.saturating_add(body.len() as u64 + 512);
        prepared_scenes.push((s.clone(), body));
    }

    // Collect automatic anchors alongside brief anchors.
    let mut anchors: BTreeSet<String> = parsed_brief.anchors.iter().cloned().collect();
    if let Some(ref repo) = repo_locator {
        anchors.insert(format!("repo:{repo}"));
    }
    for f in &frames {
        if !f.app.is_empty() {
            anchors.insert(format!("app:{}", f.app.trim()));
        }
    }

    let journal_now_ns = engine.runtime.sink().wall_now_ns();
    let now_ms = opts.now_ms.unwrap_or((journal_now_ns / 1_000_000) as i64);
    let now_rfc3339 = match opts.now_ms {
        Some(ms) => crate::journal::format_utc_ms(ms),
        None => crate::journal::format_utc_ns(journal_now_ns),
    };
    let created_rfc3339 = crate::journal::format_utc_ms(meta.created_at_ms);

    // Ensure tables BEFORE opening the batch transaction (so SQLite schema cache is ready),
    // OR inside the transaction: `CREATE TABLE IF NOT EXISTS` is transactional in SQLite.
    engine
        .runtime
        .sink_mut()
        .begin_batch(est_bytes)
        .map_err(|e| format!("batch_begin_failed:{e}"))?;

    let commit_body = (|| -> Result<(String, usize, usize, usize), String> {
        ensure_onboard_tables(engine.runtime.sink().db())?;

        // 1. Write Task Brief observation (`Feeder::Note`, `ref = "onboard:<slug>"`).
        let brief_ref = format!("onboard:{}", meta.slug);
        let brief_line = Line::new(
            Feeder::Note,
            Zeroizing::new(parsed_brief.raw_markdown.clone()),
            Some(&brief_ref),
            repo_locator.as_deref(),
        )
        .map_err(|r| r.code.to_owned())?;
        let brief_item_id = match engine
            .store_confirmed_onboard_note(&brief_line)
            .map_err(|e| e.code.to_owned())?
        {
            Status::Ok(id) | Status::Dup(Some(id)) => id,
            Status::Rejected(r) => return Err(r.code.to_owned()),
            _ => return Err("brief_store_failed".into()),
        };

        // 2. Upsert `sessions` row (UNIQUE(workspace_id, slug) prevents silent duplicate overwrite).
        {
            let db = engine.runtime.sink().db();
            db.execute(
                "INSERT INTO sessions(session_id,workspace_id,slug,status,mode,brief_item_id,created_at,updated_at,committed_at) \
                 VALUES(?1,'agents',?2,'committed',?3,?4,?5,?6,?6)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(&meta.slug),
                    Param::Text(&meta.mode),
                    Param::Text(&brief_item_id),
                    Param::Text(&created_rfc3339),
                    Param::Text(&now_rfc3339),
                ],
            )?;
            db.execute(
                "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
                 VALUES(?1,?2,NULL,'produced',?3,?4)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(&brief_item_id),
                    Param::Text(&brief_ref),
                    Param::Text(&now_rfc3339),
                ],
            )?;
        }

        // 3. Write per-scene summary notes and link via `session_links`.
        let mut scenes_committed = 0usize;
        for (s, body) in &prepared_scenes {
            let sref = format!("onboard:{}:s{}", meta.slug, s.scene_id);
            let line = Line::new(
                Feeder::Note,
                Zeroizing::new(body.clone()),
                Some(&sref),
                repo_locator.as_deref(),
            )
            .map_err(|r| r.code.to_owned())?;
            let item_id = match engine
                .store_confirmed_onboard_note(&line)
                .map_err(|e| e.code.to_owned())?
            {
                Status::Ok(id) | Status::Dup(Some(id)) => id,
                Status::Rejected(r) => return Err(r.code.to_owned()),
                _ => return Err("scene_store_failed".into()),
            };
            engine.runtime.sink().db().execute(
                "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
                 VALUES(?1,?2,NULL,'evidence',?3,?4)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(&item_id),
                    Param::Text(&s.title),
                    Param::Text(&now_rfc3339),
                ],
            )?;
            scenes_committed += 1;
        }

        // 4. Write surviving 1568 px keyframe observations, `session_links`, and encrypted `session_frames`.
        let mut frames_committed = 0usize;
        for pf in &prepared_frames {
            let fref = format!("onboard:{}:f{}", meta.slug, pf.seq);
            let line = Line::new(
                Feeder::Note,
                Zeroizing::new(pf.note_text.clone()),
                Some(&fref),
                pf.locator.as_deref(),
            )
            .map_err(|r| r.code.to_owned())?;
            let item_id = match engine
                .store_confirmed_onboard_note(&line)
                .map_err(|e| e.code.to_owned())?
            {
                Status::Ok(id) | Status::Dup(Some(id)) => id,
                Status::Rejected(r) => return Err(r.code.to_owned()),
                _ => return Err("frame_store_failed".into()),
            };
            let db = engine.runtime.sink().db();
            db.execute(
                "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
                 VALUES(?1,?2,NULL,?3,?4,?5)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(&item_id),
                    Param::Text(pf.relation),
                    Param::Text(&pf.caption),
                    Param::Text(&now_rfc3339),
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
                    Param::Text(&now_rfc3339),
                ],
            )?;
            frames_committed += 1;
        }

        // 5. Write anchor links (`repo:`, `file:`, `app:`, `host:`).
        let mut anchors_linked = 0usize;
        for anchor in &anchors {
            engine.runtime.sink().db().execute(
                "INSERT INTO session_links(session_id,item_id,anchor,relation,caption,created_at) \
                 VALUES(?1,NULL,?2,'anchor',?2,?3)",
                &[
                    Param::Text(&meta.session_uuid),
                    Param::Text(anchor),
                    Param::Text(&now_rfc3339),
                ],
            )?;
            anchors_linked += 1;
        }

        Ok((
            brief_item_id,
            scenes_committed,
            frames_committed,
            anchors_linked,
        ))
    })();

    let (brief_item_id, scenes_committed, frames_committed, anchors_linked) = match commit_body {
        Ok(res) => {
            engine
                .runtime
                .sink_mut()
                .commit_batch()
                .map_err(|e| format!("batch_commit_failed:{e}"))?;
            res
        }
        Err(e) => {
            // Roll back cleanly; journal.db remains untouched.
            engine.runtime.sink_mut().abort_batch();
            return Err(e);
        }
    };

    // ONLY AFTER atomic commit succeeds: close `store` cleanly before crypto-shredding
    // `hot.db` + `salt.bin` (unless `--hold 24h` is explicitly set).
    let (hot_shredded, shred_elapsed_ms, hold_until_ms) = if opts.hold_24h {
        let until = now_ms.saturating_add(HOLD_24H_MS);
        store.update_status("committed")?;
        store.set_hold_until(Some(until))?;
        drop(store);
        (false, None, Some(until))
    } else {
        drop(store);
        let report: ShredReport = shred_hot_session(onboard_root, &meta.session_uuid)?;
        (true, Some(report.elapsed_ms), None)
    };

    Ok(CommitReceipt {
        session_id: meta.session_uuid,
        slug: meta.slug,
        brief_item_id,
        scenes_committed,
        frames_committed,
        anchors_linked,
        hot_shredded,
        shred_elapsed_ms,
        hold_until_ms,
        compaction: plan,
    })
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
    if !has_onboard_tables(db)? {
        return Err("session_not_found".into());
    }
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

    let ws = crate::policy::ids::WorkspaceId::parse("agents").expect("agents workspace");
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
    let has_frames = db.scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='session_frames'",
        &[],
    )? == Cell::Integer(1);
    if has_frames {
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
    if !has_onboard_tables(db)? {
        return Ok(Vec::new());
    }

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
