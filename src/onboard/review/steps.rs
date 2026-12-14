//! Rank observations within scenes and preserve coverage across long walkthroughs.
use super::interaction::{canonical_event_kind, format_event_observation, format_place};
use super::pairing::{
    EventGroup, FramePair, GlobalEventIndex, WindowIdentity, find_same_window_before_frame,
    is_before_click_claimed_by_upcoming_click, pair_frames_for_event, window_key_for_event,
    window_key_for_frame,
};
use super::screening::excerpt;
use super::speech::{
    SpeechIndex, assign_speech_non_overlapping, collect_uncovered_narration_segments,
    compute_speech_bounds, preview_speech_in_bounds,
};
use super::visual::{
    FrameCache, VisualSummary, meaningful_tokens, normalize_line_key, summarize_visual_evidence,
};
use super::{
    ClickPoint, DEFAULT_SCENE_EVENT_SLOTS, MAX_STEPS_PER_SCENE, MAX_TOTAL_STEPS, OBSERVATION_LIMIT,
    Step, UNCOVERED_STEP_GAP_MS,
};
use crate::onboard::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotWordRow};
use crate::onboard::segment::Utterance;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

#[derive(Clone, Debug)]
enum CandidateSource {
    Event { group_idx: usize },
    Frame,
    Narration,
}

#[derive(Clone, Debug)]
pub(super) struct Candidate {
    source: CandidateSource,
    pub(super) kind: &'static str,
    pub(super) ts_ms: i64,
    pub(super) end_ts_ms: i64,
    action_seq: Option<i64>,
    app: String,
    window_title: String,
    target: String,
    observation: String,
    pair: FramePair,
    pinned: bool,
    deictic_score: f64,
    has_crop: bool,
    dirty_ratio: f64,
    is_window_transition: bool,
    blocked_by_unocrd_mutation: bool,
    pub(super) speech_lo: i64,
    pub(super) speech_hi: i64,
    speech_preview: String,
    visual: VisualSummary,
    base_score: u32,
}

#[derive(Clone, Debug)]
pub(super) struct SelectedStep {
    pub(super) step: Step,
    sort_ts: i64,
}

pub(super) struct SceneInputs<'a> {
    pub(super) scene: &'a HotSceneRow,
    pub(super) all_frames: &'a [HotFrameRow],
    pub(super) frame_by_seq: &'a HashMap<i64, usize>,
    pub(super) scene_frames: &'a [&'a HotFrameRow],
    pub(super) all_events: &'a [HotEventRow],
    pub(super) event_groups: &'a [EventGroup],
    pub(super) scene_group_range: Range<usize>,
    pub(super) ev_index: &'a GlobalEventIndex,
    pub(super) scene_utterances: &'a [&'a Utterance],
    pub(super) speech_index: &'a SpeechIndex,
    pub(super) all_words: &'a [HotWordRow],
    pub(super) claimed_after_frames: &'a HashSet<i64>,
}

pub(super) fn comprehend_scene(
    ctx: &SceneInputs<'_>,
    frame_cache: &mut FrameCache,
) -> (Vec<SelectedStep>, usize, bool) {
    let lookup_frame = |seq: i64| ctx.frame_by_seq.get(&seq).map(|&i| &ctx.all_frames[i]);

    // 1. Build event candidates from pre-coalesced event groups, pairing across scene cuts
    // without switching windows or inventing causality.
    let mut event_candidates: Vec<Candidate> = Vec::with_capacity(ctx.scene_group_range.len());
    let mut seen_event_windows: HashSet<(String, String)> = HashSet::new();

    for group_idx in ctx.scene_group_range.clone() {
        let group = &ctx.event_groups[group_idx];
        let ev = &ctx.all_events[group.first_idx];
        let last_ev = &ctx.all_events[group.last_idx];
        let end_ts_ms = last_ev.ts_ms.max(ev.ts_ms);

        let pair = pair_frames_for_event(
            group,
            ctx.all_events,
            ctx.ev_index,
            ctx.all_frames,
            frame_cache,
        );
        let before_row = pair.before.and_then(lookup_frame);
        let after_row = pair.after.and_then(lookup_frame);
        let visual_row = after_row.or(before_row);

        let (app, window_title) = window_key_for_event(ev, visual_row);
        let bundle = if !ev.bundle.trim().is_empty() {
            ev.bundle.trim()
        } else {
            visual_row.map_or("", |f| f.bundle.trim())
        };
        let url = if !ev.url.trim().is_empty() {
            ev.url.trim().to_owned()
        } else {
            visual_row.map_or_else(String::new, |f| f.url.trim().to_owned())
        };
        let win_id = WindowIdentity {
            app: &app,
            bundle,
            window_title: &window_title,
            url: &url,
        };
        let (speech_lo, speech_hi) = compute_speech_bounds(
            ev.ts_ms,
            end_ts_ms,
            Some(group.first_idx),
            Some(group.last_idx),
            win_id,
            ctx.ev_index,
            ctx.all_events,
            ctx.scene,
            ctx.scene_frames,
        );
        let speech_preview = preview_speech_in_bounds(
            ev.ts_ms,
            end_ts_ms,
            speech_lo,
            speech_hi,
            ctx.scene_utterances,
            ctx.speech_index,
            ctx.all_words,
        );

        let mut ctx_tokens = meaningful_tokens(&speech_preview);
        ctx_tokens.extend(meaningful_tokens(&group.detail.target_summary));

        let before_pf = before_row.map(|f| frame_cache.get_or_parse(f));
        let after_pf = after_row.map(|f| frame_cache.get_or_parse(f));
        let visual = summarize_visual_evidence(
            before_pf.as_deref(),
            after_pf.as_deref(),
            visual_row.is_some(),
            &ctx_tokens,
        );

        let pinned = after_row.is_some_and(|f| f.user_pinned || f.agent_cited);
        let deictic_score = after_row
            .map(|f| f.deictic_score)
            .or_else(|| {
                before_row
                    .filter(|f| f.trigger == "before_click")
                    .map(|f| f.deictic_score)
            })
            .unwrap_or(0.0);
        let has_crop = after_row.is_some_and(|f| f.has_crop)
            || before_row.is_some_and(|f| f.trigger == "before_click" && f.has_crop);
        let dirty_ratio = after_pf.as_deref().map_or(0.0, |p| p.dirty_ratio);

        let place = format_place(&app, &window_title, &url);
        let observation = format_event_observation(ev, &group.detail, &place, visual_row.is_some());
        let kind = canonical_event_kind(&ev.kind);
        let is_window_transition = (!app.is_empty() || !window_title.is_empty())
            && (after_row.is_some() || !group.detail.target_summary.is_empty() || kind != "focus")
            && seen_event_windows.insert((app.clone(), window_title.clone()));

        let mut cand = Candidate {
            source: CandidateSource::Event { group_idx },
            kind,
            ts_ms: ev.ts_ms,
            end_ts_ms,
            action_seq: Some(ev.seq),
            app,
            window_title,
            target: group.detail.target_summary.clone(),
            observation,
            pair,
            pinned,
            deictic_score,
            has_crop,
            dirty_ratio,
            is_window_transition,
            blocked_by_unocrd_mutation: false,
            speech_lo,
            speech_hi,
            speech_preview,
            visual,
            base_score: 0,
        };
        cand.base_score = score_candidate(&cand);
        event_candidates.push(cand);
    }

    // Track frames and windows already represented by event candidates.
    let mut covered_frame_seqs: HashSet<i64> = HashSet::new();
    let mut event_after_seqs: HashSet<i64> = HashSet::new();
    let mut covered_windows: HashSet<(String, String)> = HashSet::new();
    for c in &event_candidates {
        if let Some(b) = c.pair.before {
            covered_frame_seqs.insert(b);
        }
        if let Some(a) = c.pair.after {
            covered_frame_seqs.insert(a);
            event_after_seqs.insert(a);
        }
        for &e in &c.pair.extra_cited {
            covered_frame_seqs.insert(e);
        }
        if !c.app.is_empty() || !c.window_title.is_empty() {
            covered_windows.insert((c.app.clone(), c.window_title.clone()));
        }
    }

    // 2. Build non-click / uncovered frame candidates (covers keyboard/terminal workflows,
    // pinned/cited frames, deictic peaks, window transitions, and sparse visual scenes).
    let mut frame_candidates: Vec<Candidate> = Vec::new();
    let mut seen_frame_windows = covered_windows.clone();
    let has_any_events = !event_candidates.is_empty();

    for &frame in ctx.scene_frames {
        if frame.trigger == "before_click" {
            continue;
        }
        if event_after_seqs.contains(&frame.seq) || ctx.claimed_after_frames.contains(&frame.seq) {
            continue;
        }
        let is_covered = covered_frame_seqs.contains(&frame.seq);
        let is_pinned = frame.user_pinned || frame.agent_cited;
        if is_covered && !is_pinned {
            continue;
        }
        let win_key = window_key_for_frame(frame);
        let is_new_window = (!win_key.0.is_empty() || !win_key.1.is_empty())
            && !seen_frame_windows.contains(&win_key);
        let far_from_events = !has_any_events
            || !ctx
                .ev_index
                .has_any_within(frame.ts_ms, UNCOVERED_STEP_GAP_MS - 1);
        if has_any_events && !is_pinned && !is_new_window && !far_from_events {
            continue;
        }

        let is_deictic = frame.deictic_score >= 0.35;
        let is_action_trigger = matches!(
            frame.trigger.as_str(),
            "click" | "after_click" | "dwell" | "pin"
        );

        let after_pf = frame_cache.get_or_parse(frame);
        let before_res = find_same_window_before_frame(
            frame,
            after_pf.as_ref(),
            ctx.all_frames,
            ctx.all_events,
            ctx.ev_index,
            frame_cache,
        );
        let before_for_pair = before_res.comparable;
        let before_pf = before_for_pair.map(|b| frame_cache.get_or_parse(b));

        let (speech_lo, speech_hi) = compute_speech_bounds(
            frame.ts_ms,
            frame.ts_ms,
            None,
            None,
            WindowIdentity::from_frame(frame),
            ctx.ev_index,
            ctx.all_events,
            ctx.scene,
            ctx.scene_frames,
        );
        let speech_preview = preview_speech_in_bounds(
            frame.ts_ms,
            frame.ts_ms,
            speech_lo,
            speech_hi,
            ctx.scene_utterances,
            ctx.speech_index,
            ctx.all_words,
        );
        let ctx_tokens = meaningful_tokens(&speech_preview);

        let visual = summarize_visual_evidence(
            before_pf.as_deref(),
            Some(after_pf.as_ref()),
            true,
            &ctx_tokens,
        );

        let has_real_change = matches!(visual.visible_status, "diff" | "cleared" | "ax_only")
            || (!after_pf.has_ocr && after_pf.dirty_ratio >= 0.10)
            || before_res.blocked_by_unocrd_mutation;

        // When events exist, only admit uncovered frames carrying genuinely distinct evidence.
        if has_any_events {
            let worthy = is_pinned
                || is_new_window
                || (far_from_events && (is_deictic || has_real_change || is_action_trigger));
            if !worthy {
                continue;
            }
        } else if !is_pinned
            && !is_new_window
            && !is_deictic
            && !has_real_change
            && !is_action_trigger
            && !frame_candidates.is_empty()
            && visual.visible_status == "unchanged"
        {
            continue;
        }

        if is_new_window {
            seen_frame_windows.insert(win_key.clone());
        }

        let extra_cited = match (before_res.visual, before_for_pair) {
            (Some(raw_b), None) => vec![raw_b.seq],
            _ => Vec::new(),
        };

        let place = format_place(&win_key.0, &win_key.1, &frame.url);
        let (kind, observation) =
            format_frame_observation(frame, &place, &visual, before_for_pair.is_some());

        let mut cand = Candidate {
            source: CandidateSource::Frame,
            kind,
            ts_ms: frame.ts_ms,
            end_ts_ms: frame.ts_ms,
            action_seq: None,
            app: win_key.0,
            window_title: win_key.1,
            target: String::new(),
            observation,
            pair: FramePair {
                before: before_for_pair.map(|b| b.seq),
                after: Some(frame.seq),
                extra_cited,
            },
            pinned: is_pinned,
            deictic_score: frame.deictic_score,
            has_crop: frame.has_crop,
            dirty_ratio: after_pf.dirty_ratio,
            is_window_transition: is_new_window,
            blocked_by_unocrd_mutation: before_res.blocked_by_unocrd_mutation,
            speech_lo,
            speech_hi,
            speech_preview,
            visual,
            base_score: 0,
        };
        cand.base_score = score_candidate(&cand);
        frame_candidates.push(cand);
    }

    // Fallback: if a scene has unclaimed frames but none passed filters (e.g. a single static
    // frame without OCR or an unattached `before_click` frame), emit its best representative
    // frame honestly without repeating images already claimed by an adjacent scene's click.
    if event_candidates.is_empty() && frame_candidates.is_empty() && !ctx.scene_frames.is_empty() {
        let fallback_frames = ctx.scene_frames.iter().copied().filter(|f| {
            !(ctx.claimed_after_frames.contains(&f.seq)
                || f.trigger == "before_click"
                    && is_before_click_claimed_by_upcoming_click(f, ctx.all_frames, ctx.all_events))
        });
        if let Some(frame) = fallback_frames.max_by_key(|&f| {
            let pf = frame_cache.get_or_parse(f);
            (
                u8::from(f.user_pinned || f.agent_cited),
                u8::from(pf.has_ocr),
                u8::from(!pf.ax_lines.is_empty()),
                (f.deictic_score * 1000.0) as i64,
                -f.seq,
            )
        }) {
            let win_key = window_key_for_frame(frame);
            let after_pf = frame_cache.get_or_parse(frame);
            let scene_end = ctx.scene.end_ms.max(ctx.scene.start_ms);
            let speech_preview = preview_speech_in_bounds(
                frame.ts_ms,
                frame.ts_ms,
                ctx.scene.start_ms,
                scene_end,
                ctx.scene_utterances,
                ctx.speech_index,
                ctx.all_words,
            );
            let ctx_tokens = meaningful_tokens(&speech_preview);
            let visual =
                summarize_visual_evidence(None, Some(after_pf.as_ref()), true, &ctx_tokens);
            let place = format_place(&win_key.0, &win_key.1, &frame.url);
            let (kind, observation) = format_frame_observation(frame, &place, &visual, false);
            let mut cand = Candidate {
                source: CandidateSource::Frame,
                kind,
                ts_ms: frame.ts_ms,
                end_ts_ms: frame.ts_ms,
                action_seq: None,
                app: win_key.0,
                window_title: win_key.1,
                target: String::new(),
                observation,
                pair: FramePair {
                    before: None,
                    after: Some(frame.seq),
                    extra_cited: Vec::new(),
                },
                pinned: frame.user_pinned || frame.agent_cited,
                deictic_score: frame.deictic_score,
                has_crop: frame.has_crop,
                dirty_ratio: after_pf.dirty_ratio,
                is_window_transition: true,
                blocked_by_unocrd_mutation: false,
                speech_lo: ctx.scene.start_ms,
                speech_hi: scene_end,
                speech_preview,
                visual,
                base_score: 0,
            };
            cand.base_score = score_candidate(&cand);
            frame_candidates.push(cand);
        }
    }

    // 3. Combine candidates and split uncovered narration cleanly across gaps before/between/after
    // actions so long uncovered speech on both sides of a click survives.
    let mut candidates = Vec::with_capacity(event_candidates.len() + frame_candidates.len() + 2);
    candidates.extend(event_candidates);
    candidates.extend(frame_candidates);

    if !ctx.scene_utterances.is_empty() {
        let covered_spans: Vec<(i64, i64)> = candidates
            .iter()
            .filter(|c| c.speech_hi >= c.speech_lo)
            .map(|c| (c.speech_lo, c.speech_hi))
            .collect();
        let uncovered_segments = collect_uncovered_narration_segments(
            ctx.scene,
            covered_spans,
            !candidates.is_empty(),
            ctx.scene_utterances,
            ctx.speech_index,
            ctx.all_words,
        );
        for seg in uncovered_segments {
            let mut cand = Candidate {
                source: CandidateSource::Narration,
                kind: "narration",
                ts_ms: seg.ts_ms,
                end_ts_ms: seg.ts_ms,
                action_seq: None,
                app: String::new(),
                window_title: String::new(),
                target: String::new(),
                observation: "Narration".to_owned(),
                pair: FramePair::default(),
                pinned: false,
                deictic_score: 0.0,
                has_crop: false,
                dirty_ratio: 0.0,
                is_window_transition: false,
                blocked_by_unocrd_mutation: false,
                speech_lo: seg.speech_lo,
                speech_hi: seg.speech_hi,
                speech_preview: seg.spoken_preview,
                visual: VisualSummary {
                    visible_status: "no_frames",
                    ..VisualSummary::default()
                },
                base_score: 0,
            };
            cand.base_score = score_candidate(&cand);
            candidates.push(cand);
        }
    }

    let candidate_count = candidates.len();
    if candidates.is_empty() {
        return (Vec::new(), 0, false);
    }

    // 4. Diversity-aware greedy selection within scene budget.
    let (mut chosen, scene_bounded) = select_scene_candidates(candidates, ctx.scene);
    chosen.sort_by_key(|c| (c.ts_ms, c.action_seq, c.pair.after, c.pair.before));

    // 5. Final non-overlapping speech assignment across the chosen steps (re-scoring OCR salience
    // with the final attributed speech so cross-modal lines win cleanly).
    let assigned_speech = assign_speech_non_overlapping(
        &chosen,
        ctx.scene,
        ctx.ev_index,
        ctx.scene_utterances,
        ctx.speech_index,
        ctx.all_words,
    );

    let mut out = Vec::with_capacity(chosen.len());
    for (cand, (spoken, speech_status)) in chosen.into_iter().zip(assigned_speech) {
        let before_row = cand.pair.before.and_then(lookup_frame);
        let after_row = cand.pair.after.and_then(lookup_frame);
        let before_pf = before_row.map(|f| frame_cache.get_or_parse(f));
        let after_pf = after_row.map(|f| frame_cache.get_or_parse(f));

        let mut ctx_tokens = meaningful_tokens(&spoken);
        ctx_tokens.extend(meaningful_tokens(&cand.target));
        let visual = if cand.kind == "narration" {
            cand.visual
        } else {
            summarize_visual_evidence(
                before_pf.as_deref(),
                after_pf.as_deref(),
                before_row.is_some() || after_row.is_some(),
                &ctx_tokens,
            )
        };

        let mut cited_frames: Vec<i64> = Vec::new();
        for seq in [cand.pair.before, cand.pair.after]
            .into_iter()
            .flatten()
            .chain(cand.pair.extra_cited.iter().copied())
        {
            if !cited_frames.contains(&seq) {
                cited_frames.push(seq);
            }
        }
        cited_frames.sort_unstable();

        let step = Step {
            scene: ctx.scene.scene_id,
            observation: cand.observation,
            spoken,
            visible: visual.visible,
            before_frame: cand.pair.before,
            after_frame: cand.pair.after,
            moment_ms: cand.ts_ms,
            action_ms: match cand.source {
                CandidateSource::Event { .. } => Some(cand.ts_ms),
                CandidateSource::Frame | CandidateSource::Narration => None,
            },
            click_point: match cand.source {
                CandidateSource::Event { group_idx } => {
                    let primary = &ctx.all_events[ctx.event_groups[group_idx].first_idx];
                    ClickPoint::for_event(primary, before_row, after_row)
                }
                _ => None,
            },
            action_seq: cand.action_seq,
            kind: cand.kind,
            app: cand.app,
            window_title: cand.window_title,
            target: cand.target,
            ax_detail: visual.ax_detail,
            removed_visible: visual.removed_visible,
            visible_status: visual.visible_status,
            speech_status,
            cited_frames,
            pinned: cand.pinned,
            evidence_score: cand.base_score,
        };
        out.push(SelectedStep {
            step,
            sort_ts: cand.ts_ms,
        });
    }

    (out, candidate_count, scene_bounded)
}

fn format_frame_observation(
    frame: &HotFrameRow,
    place: &str,
    visual: &VisualSummary,
    has_before: bool,
) -> (&'static str, String) {
    let kind = if frame.user_pinned {
        "pinned"
    } else {
        match frame.trigger.as_str() {
            "click" | "after_click" => "click",
            "dwell" => "dwell",
            _ => "visual",
        }
    };
    if place.is_empty() {
        let label = if frame.user_pinned {
            "Pinned shared window"
        } else {
            "Shared window"
        };
        return (kind, label.to_owned());
    }
    let prefix = if frame.user_pinned {
        "Pinned frame in"
    } else {
        match frame.trigger.as_str() {
            "click" | "after_click" => "Clicked in",
            "dwell" => "Pointed in",
            _ if has_before && matches!(visual.visible_status, "diff" | "cleared" | "ax_only") => {
                "Screen changed in"
            }
            _ => "Viewed",
        }
    };
    (
        kind,
        excerpt(&format!("{prefix} {place}"), OBSERVATION_LIMIT),
    )
}

fn score_candidate(c: &Candidate) -> u32 {
    let mut score = 0u32;

    if c.pinned {
        score += 120;
    }

    score += match c.visual.visible_status {
        "diff" => {
            55 + (c.visual.new_line_count.min(3) as u32) * 5
                + if c.visual.has_high_signal_line { 12 } else { 0 }
        }
        "ax_only" => 45,
        "cleared" => 40 + if c.visual.has_high_signal_line { 10 } else { 0 },
        "snapshot" => 30 + if c.visual.has_high_signal_line { 8 } else { 0 },
        "missing_ocr" => {
            if c.dirty_ratio >= 0.05 {
                18
            } else {
                6
            }
        }
        _ => 0,
    };

    if c.has_crop {
        score += 8;
    }

    if c.deictic_score > 0.0 {
        score += (c.deictic_score.clamp(0.0, 1.0) * 50.0).round() as u32;
    }
    if !c.speech_preview.is_empty() {
        score += 35;
    }
    if c.visual.corroborates_context {
        score += 25;
    }

    if !c.target.is_empty() {
        score += 25;
    }
    if c.is_window_transition {
        score += 28;
    }

    score += match c.kind {
        "click" | "select" => 20,
        "focus" => 18,
        "dwell" => 16,
        "pinned" => 22,
        "visual" => 14,
        "narration" => 12,
        _ => 10,
    };

    score
}

fn select_scene_candidates(
    candidates: Vec<Candidate>,
    scene: &HotSceneRow,
) -> (Vec<Candidate>, bool) {
    if candidates.len() <= 1 {
        return (candidates, false);
    }

    // Allow up to 4 slots if the scene has pinned/multi-window/non-click evidence, else 3.
    let distinct_windows: HashSet<(&str, &str)> = candidates
        .iter()
        .filter(|c| !c.app.is_empty() || !c.window_title.is_empty())
        .map(|c| (c.app.as_str(), c.window_title.as_str()))
        .collect();
    let has_pinned = candidates.iter().any(|c| c.pinned);
    let has_mixed_modalities = candidates.iter().any(|c| c.kind == "click")
        && candidates.iter().any(|c| c.kind != "click");
    let budget = if has_pinned || distinct_windows.len() > 1 || has_mixed_modalities {
        MAX_STEPS_PER_SCENE
    } else {
        DEFAULT_SCENE_EVENT_SLOTS
    };

    let dur = scene.end_ms.saturating_sub(scene.start_ms);
    let time_bucket = |ts: i64| -> u8 {
        if dur < 15_000 {
            0
        } else {
            let rel = ts.saturating_sub(scene.start_ms).clamp(0, dur);
            ((rel * 3) / (dur + 1)) as u8
        }
    };

    let mut chosen_indices: Vec<usize> = Vec::with_capacity(budget);
    let mut used = vec![false; candidates.len()];
    let mut covered_windows: HashSet<(&str, &str)> = HashSet::new();
    let mut covered_buckets = [false; 3];
    let mut covered_after_frames: HashSet<i64> = HashSet::new();
    let mut covered_visibles: HashSet<String> = HashSet::new();

    // Always prioritize explicitly pinned/cited candidates first (up to budget).
    let mut pinned_order: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.pinned.then_some(i))
        .collect();
    pinned_order.sort_by(|&a, &b| {
        candidates[b]
            .base_score
            .cmp(&candidates[a].base_score)
            .then_with(|| candidates[a].ts_ms.cmp(&candidates[b].ts_ms))
            .then_with(|| candidates[a].action_seq.cmp(&candidates[b].action_seq))
    });
    for idx in pinned_order {
        if chosen_indices.len() >= budget {
            break;
        }
        let c = &candidates[idx];
        if c.pair
            .after
            .is_some_and(|seq| covered_after_frames.contains(&seq))
        {
            continue;
        }
        used[idx] = true;
        chosen_indices.push(idx);
        if !c.app.is_empty() || !c.window_title.is_empty() {
            covered_windows.insert((c.app.as_str(), c.window_title.as_str()));
        }
        covered_buckets[time_bucket(c.ts_ms) as usize] = true;
        if let Some(a) = c.pair.after {
            covered_after_frames.insert(a);
        }
        if !c.visual.visible.is_empty() {
            covered_visibles.insert(normalize_line_key(&c.visual.visible));
        }
    }

    let pick_next = |used: &[bool],
                     chosen_indices: &[usize],
                     covered_windows: &HashSet<(&str, &str)>,
                     covered_buckets: &[bool; 3],
                     covered_after_frames: &HashSet<i64>,
                     covered_visibles: &HashSet<String>|
     -> Option<usize> {
        let mut best: Option<(i32, i64, Option<i64>, usize)> = None;
        for (i, c) in candidates.iter().enumerate() {
            if used[i] {
                continue;
            }
            // Skip redundant non-event visual frames that duplicate an already-selected after frame.
            if c.action_seq.is_none()
                && c.pair
                    .after
                    .is_some_and(|seq| covered_after_frames.contains(&seq))
            {
                continue;
            }

            let mut gain = c.base_score as i32;
            let win = (c.app.as_str(), c.window_title.as_str());
            if (!c.app.is_empty() || !c.window_title.is_empty()) && !covered_windows.contains(&win)
            {
                gain += 35;
            }
            let bucket = time_bucket(c.ts_ms) as usize;
            if dur >= 15_000 && !covered_buckets[bucket] {
                gain += 10;
            }

            // Redundancy penalties against already-selected steps.
            if let Some(a) = c.pair.after
                && covered_after_frames.contains(&a)
            {
                gain -= 50;
            }
            if !c.visual.visible.is_empty()
                && covered_visibles.contains(&normalize_line_key(&c.visual.visible))
            {
                gain -= 30;
            }
            let near_same_window = chosen_indices.iter().any(|&sel| {
                let s = &candidates[sel];
                s.ts_ms.abs_diff(c.ts_ms) < 1_200
                    && s.app == c.app
                    && s.window_title == c.window_title
                    && c.target.is_empty()
                    && !matches!(c.visual.visible_status, "diff" | "cleared" | "ax_only")
            });
            if near_same_window {
                gain -= 30;
            }

            // Avoid padding a scene with low-value idle focus/dwell noise once a stronger step
            // already covers the same window, unless this candidate adds real new evidence.
            if !chosen_indices.is_empty() {
                let same_win_already = covered_windows.contains(&win);
                let is_same_window_focus_echo = c.kind == "focus"
                    && same_win_already
                    && !c.pinned
                    && c.target.is_empty()
                    && (near_same_window
                        || c.pair
                            .after
                            .is_some_and(|a| covered_after_frames.contains(&a)));
                if is_same_window_focus_echo {
                    continue;
                }
                let has_own_evidence = c.pinned
                    || !c.target.is_empty()
                    || !c.speech_preview.is_empty()
                    || c.deictic_score >= 0.35
                    || c.blocked_by_unocrd_mutation
                    || matches!(c.visual.visible_status, "diff" | "cleared" | "ax_only");
                if same_win_already && !has_own_evidence && c.kind != "click" {
                    continue;
                }
                if gain <= 10 {
                    continue;
                }
            }

            let key = (gain, -c.ts_ms, c.action_seq.map(|s| -s));
            let is_better = match best {
                None => true,
                Some((bg, bts, bseq, _)) => key > (bg, bts, bseq),
            };
            if is_better {
                best = Some((gain, -c.ts_ms, c.action_seq.map(|s| -s), i));
            }
        }
        best.map(|(_, _, _, pick)| pick)
    };

    while chosen_indices.len() < budget {
        let Some(pick) = pick_next(
            &used,
            &chosen_indices,
            &covered_windows,
            &covered_buckets,
            &covered_after_frames,
            &covered_visibles,
        ) else {
            break;
        };
        used[pick] = true;
        chosen_indices.push(pick);
        let c = &candidates[pick];
        if !c.app.is_empty() || !c.window_title.is_empty() {
            covered_windows.insert((c.app.as_str(), c.window_title.as_str()));
        }
        covered_buckets[time_bucket(c.ts_ms) as usize] = true;
        if let Some(a) = c.pair.after {
            covered_after_frames.insert(a);
        }
        if !c.visual.visible.is_empty() {
            covered_visibles.insert(normalize_line_key(&c.visual.visible));
        }
    }

    let scene_bounded = chosen_indices.len() >= budget
        && pick_next(
            &used,
            &chosen_indices,
            &covered_windows,
            &covered_buckets,
            &covered_after_frames,
            &covered_visibles,
        )
        .is_some();

    let chosen = chosen_indices
        .into_iter()
        .map(|i| candidates[i].clone())
        .collect();
    (chosen, scene_bounded)
}

pub(super) fn bound_steps_globally(
    mut all: Vec<SelectedStep>,
    scenes: &[HotSceneRow],
) -> (Vec<Step>, bool) {
    if all.len() <= MAX_TOTAL_STEPS {
        all.sort_by_key(|s| {
            (
                s.step.scene,
                s.sort_ts,
                s.step.action_seq,
                s.step.after_frame,
                s.step.before_frame,
            )
        });
        return (all.into_iter().map(|s| s.step).collect(), false);
    }

    let n = all.len();
    let mut keep = vec![false; n];
    let mut kept_count = 0usize;

    // 1. Always preserve pinned/cited steps first (highest score first if > MAX_TOTAL_STEPS).
    let mut pinned: Vec<usize> = all
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.step.pinned.then_some(i))
        .collect();
    pinned.sort_by(|&a, &b| {
        all[b]
            .step
            .evidence_score
            .cmp(&all[a].step.evidence_score)
            .then_with(|| all[a].sort_ts.cmp(&all[b].sort_ts))
    });
    for idx in pinned {
        if kept_count >= MAX_TOTAL_STEPS {
            break;
        }
        keep[idx] = true;
        kept_count += 1;
    }

    // 2. Group best representative step per scene.
    let mut best_per_scene: BTreeMap<i64, usize> = BTreeMap::new();
    for (i, s) in all.iter().enumerate() {
        best_per_scene
            .entry(s.step.scene)
            .and_modify(|cur| {
                let better = (s.step.evidence_score, -s.sort_ts)
                    > (all[*cur].step.evidence_score, -all[*cur].sort_ts);
                if better {
                    *cur = i;
                }
            })
            .or_insert(i);
    }

    // Guarantee first and last active scenes survive even on extreme 100+ scene demonstrations.
    if let Some(first_scene) = scenes
        .first()
        .and_then(|s| best_per_scene.get(&s.scene_id).copied())
        && !keep[first_scene]
        && kept_count < MAX_TOTAL_STEPS
    {
        keep[first_scene] = true;
        kept_count += 1;
    }
    if let Some(last_scene) = scenes
        .last()
        .and_then(|s| best_per_scene.get(&s.scene_id).copied())
        && !keep[last_scene]
        && kept_count < MAX_TOTAL_STEPS
    {
        keep[last_scene] = true;
        kept_count += 1;
    }

    // 3. Cover as many scenes as possible with their highest-evidence step.
    let mut scene_reps: Vec<usize> = best_per_scene.into_values().filter(|&i| !keep[i]).collect();
    scene_reps.sort_by(|&a, &b| {
        all[b]
            .step
            .evidence_score
            .cmp(&all[a].step.evidence_score)
            .then_with(|| all[a].sort_ts.cmp(&all[b].sort_ts))
    });
    for idx in scene_reps {
        if kept_count >= MAX_TOTAL_STEPS {
            break;
        }
        keep[idx] = true;
        kept_count += 1;
    }

    // 4. Fill any remaining slots with globally highest-scoring secondary steps.
    if kept_count < MAX_TOTAL_STEPS {
        let mut rest: Vec<usize> = (0..n).filter(|&i| !keep[i]).collect();
        rest.sort_by(|&a, &b| {
            all[b]
                .step
                .evidence_score
                .cmp(&all[a].step.evidence_score)
                .then_with(|| all[a].sort_ts.cmp(&all[b].sort_ts))
        });
        for idx in rest {
            if kept_count >= MAX_TOTAL_STEPS {
                break;
            }
            keep[idx] = true;
            kept_count += 1;
        }
    }

    let mut final_steps: Vec<SelectedStep> = all
        .into_iter()
        .enumerate()
        .filter_map(|(i, s)| keep[i].then_some(s))
        .collect();
    final_steps.sort_by_key(|s| {
        (
            s.step.scene,
            s.sort_ts,
            s.step.action_seq,
            s.step.after_frame,
            s.step.before_frame,
        )
    });
    (final_steps.into_iter().map(|s| s.step).collect(), true)
}
