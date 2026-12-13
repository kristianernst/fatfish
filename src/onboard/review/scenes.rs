//! Recover missing scene boundaries in memory and slice the timeline for each scene.
use super::pairing::EventGroup;
use super::{LONG_UTTERANCE_MS, LONG_UTTERANCE_WORDS};
use crate::onboard::hot::{HotEventRow, HotFrameRow, HotSceneRow, HotWordRow};
use crate::onboard::segment::{Utterance, segment_timeline};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

pub(super) fn resolve_scenes(
    mut raw_scenes: Vec<HotSceneRow>,
    frames: &[HotFrameRow],
    events: &[HotEventRow],
    words: &[HotWordRow],
) -> (Vec<HotSceneRow>, BTreeMap<i64, i64>, bool) {
    raw_scenes.sort_by_key(|s| (s.start_ms, s.end_ms, s.scene_id));
    if raw_scenes.is_empty() {
        if frames.is_empty() && events.is_empty() && words.is_empty() {
            return (Vec::new(), BTreeMap::new(), false);
        }
        let seg = segment_timeline(frames, &BTreeMap::new(), events, words);
        return (seg.scenes, seg.frame_to_scene, true);
    }

    // Check for orphaned untainted activity outside all persisted hot_scenes (for example,
    // after `taint_range` deletes a scene row without re-running `segment_and_align`) in O(log S).
    let scene_span_by_id: HashMap<i64, (i64, i64)> = raw_scenes
        .iter()
        .map(|s| (s.scene_id, (s.start_ms, s.end_ms.max(s.start_ms))))
        .collect();
    let mut merged_spans: Vec<(i64, i64)> = Vec::with_capacity(raw_scenes.len());
    for s in &raw_scenes {
        let s_end = s.end_ms.max(s.start_ms);
        if let Some(last) = merged_spans.last_mut()
            && s.start_ms <= last.1
        {
            last.1 = last.1.max(s_end);
        } else {
            merged_spans.push((s.start_ms, s_end));
        }
    }
    let ts_in_spans = |ts: i64| -> bool {
        let idx = merged_spans.partition_point(|&(_, end)| end < ts);
        merged_spans.get(idx).is_some_and(|&(start, _)| start <= ts)
    };
    // A frame carrying a deleted `scene_id` will never be matched by `slice_scene_frames` for any
    // surviving scene even when `f.ts_ms == surviving.end_ms`, so treat it as orphaned.
    let frame_in_any_scene = |f: &HotFrameRow| -> bool {
        match f.scene_id {
            Some(sid) => scene_span_by_id
                .get(&sid)
                .is_some_and(|&(s, e)| f.ts_ms >= s && f.ts_ms <= e),
            None => ts_in_spans(f.ts_ms),
        }
    };

    let orphan_frames: Vec<HotFrameRow> = frames
        .iter()
        .filter(|f| !frame_in_any_scene(f))
        .cloned()
        .collect();
    let orphan_events: Vec<HotEventRow> = events
        .iter()
        .filter(|e| !ts_in_spans(e.ts_ms))
        .cloned()
        .collect();
    let orphan_words: Vec<HotWordRow> = words
        .iter()
        .filter(|w| !ts_in_spans(w.start_ms) && !ts_in_spans(w.end_ms))
        .cloned()
        .collect();

    if orphan_frames.is_empty() && orphan_events.is_empty() && orphan_words.is_empty() {
        return (raw_scenes, BTreeMap::new(), false);
    }

    let seg = segment_timeline(
        &orphan_frames,
        &BTreeMap::new(),
        &orphan_events,
        &orphan_words,
    );
    if seg.scenes.is_empty() {
        return (raw_scenes, BTreeMap::new(), false);
    }

    let id_offset = raw_scenes.iter().map(|s| s.scene_id).max().unwrap_or(0);
    let mut fallback_map = BTreeMap::new();
    for (seq, sid) in seg.frame_to_scene {
        fallback_map.insert(seq, sid + id_offset);
    }
    for mut s in seg.scenes {
        s.scene_id += id_offset;
        raw_scenes.push(s);
    }
    raw_scenes.sort_by_key(|s| (s.start_ms, s.end_ms, s.scene_id));
    (raw_scenes, fallback_map, true)
}

pub(super) fn slice_scene_frames<'a>(
    frames: &'a [HotFrameRow],
    scene: &HotSceneRow,
    inclusive_end: bool,
    fallback_frame_scene: &BTreeMap<i64, i64>,
) -> Vec<&'a HotFrameRow> {
    let scene_end = scene.end_ms.max(scene.start_ms);
    let start = frames.partition_point(|f| f.ts_ms < scene.start_ms);
    let end = frames.partition_point(|f| f.ts_ms <= scene_end);
    frames[start..end]
        .iter()
        .filter(|f| {
            if let Some(&mapped) = fallback_frame_scene.get(&f.seq) {
                return mapped == scene.scene_id;
            }
            match f.scene_id {
                Some(sid) => sid == scene.scene_id,
                None => f.ts_ms < scene_end || (inclusive_end && f.ts_ms == scene_end),
            }
        })
        .collect()
}

pub(super) fn slice_scene_event_groups(
    groups: &[EventGroup],
    events: &[HotEventRow],
    scene: &HotSceneRow,
    inclusive_end: bool,
) -> Range<usize> {
    let scene_end = scene.end_ms.max(scene.start_ms);
    let first = groups.partition_point(|g| events[g.first_idx].ts_ms < scene.start_ms);
    let last = groups.partition_point(|g| {
        let ts = events[g.first_idx].ts_ms;
        ts < scene_end || (inclusive_end && ts == scene_end)
    });
    first..last
}

pub(super) fn slice_scene_utterances<'a>(
    speech: &'a [Utterance],
    scene: &HotSceneRow,
    scene_idx: usize,
    total_scenes: usize,
    inclusive_end: bool,
) -> Vec<&'a Utterance> {
    // Binary search utterances whose end_ms >= scene.start_ms (utterances are sorted by start_ms,
    // and non-overlapping due to 1200ms grouping gap, so end_ms is also non-decreasing).
    let lo = speech.partition_point(|u| u.end_ms < scene.start_ms);
    let mut out = Vec::new();
    for u in &speech[lo..] {
        if u.start_ms > scene.end_ms {
            break;
        }
        let is_long = u.end_ms.saturating_sub(u.start_ms) > LONG_UTTERANCE_MS
            || u.word_indices.len() > LONG_UTTERANCE_WORDS;
        if is_long {
            out.push(u);
            continue;
        }
        let mid = u
            .start_ms
            .saturating_add(u.end_ms.saturating_sub(u.start_ms) / 2);
        let in_scene = (mid >= scene.start_ms || scene_idx == 0)
            && (mid < scene.end_ms
                || (inclusive_end && mid <= scene.end_ms)
                || scene_idx + 1 == total_scenes);
        if in_scene {
            out.push(u);
        }
    }
    out
}
