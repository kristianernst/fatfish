//! Find the frames around an interaction without crossing an unrelated action or window.
use super::interaction::{
    EventDetail, canonical_event_kind, is_pointer_interaction, parse_event_detail,
};
use super::visual::{
    FrameCache, ParsedFrame, normalize_page_url, same_normalized_text, summarize_visual_evidence,
};
use super::{AFTER_MAX_DELAY_MS, BEFORE_MAX_AGE_MS, CLICK_BURST_MS, CLICK_BURST_RADIUS_PX};
use crate::onboard::hot::{HotEventRow, HotFrameRow};
use std::collections::HashSet;

#[derive(Clone, Debug, Default)]
pub(super) struct FramePair {
    /// Comparable baseline frame (for OCR/AX diffing or visual-only pair when OCR is absent).
    pub(super) before: Option<i64>,
    /// Post-action (or snapshot) frame.
    pub(super) after: Option<i64>,
    /// Additional visual-only frames worth citing without misrepresenting OCR diffs.
    pub(super) extra_cited: Vec<i64>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct WindowIdentity<'a> {
    pub(super) app: &'a str,
    pub(super) bundle: &'a str,
    pub(super) window_title: &'a str,
    pub(super) url: &'a str,
}

impl<'a> WindowIdentity<'a> {
    pub(super) fn from_event(e: &'a HotEventRow) -> Self {
        Self {
            app: e.app.trim(),
            bundle: e.bundle.trim(),
            window_title: e.window_title.trim(),
            url: e.url.trim(),
        }
    }

    pub(super) fn from_frame(f: &'a HotFrameRow) -> Self {
        Self {
            app: f.app.trim(),
            bundle: f.bundle.trim(),
            window_title: f.window_title.trim(),
            url: f.url.trim(),
        }
    }
}

/// One interaction or a coalesced rapid same-spot click burst in `all_events`.
#[derive(Clone, Debug)]
pub(super) struct EventGroup {
    pub(super) first_idx: usize,
    pub(super) last_idx: usize,
    pub(super) detail: EventDetail,
    pub(super) all_window_share: bool,
}

pub(super) struct BeforeFrameResult<'a> {
    /// Comparable baseline frame (same modality: OCR for OCR target, AX for AX target, or visual).
    pub(super) comparable: Option<&'a HotFrameRow>,
    /// Nearest same-window preceding frame for honest citation when comparable is unavailable.
    pub(super) visual: Option<&'a HotFrameRow>,
    /// True when an intervening un-OCRed large mutation blocked an older OCR/AX baseline.
    pub(super) blocked_by_unocrd_mutation: bool,
}

fn frame_matches_event_app(frame: &HotFrameRow, event: &HotEventRow) -> bool {
    let f_app = frame.app.trim();
    let e_app = event.app.trim();
    let f_bundle = frame.bundle.trim();
    let e_bundle = event.bundle.trim();

    if !e_bundle.is_empty() && !f_bundle.is_empty() && f_bundle != e_bundle {
        return false;
    }
    if !e_app.is_empty() {
        if f_app != e_app {
            return false;
        }
    } else if !e_bundle.is_empty() {
        if f_bundle != e_bundle {
            return false;
        }
    } else if !f_app.is_empty() || !f_bundle.is_empty() {
        return false;
    }

    true
}

fn frame_matches_event_window(frame: &HotFrameRow, event: &HotEventRow) -> bool {
    if !frame_matches_event_app(frame, event) {
        return false;
    }
    let f_title = frame.window_title.trim();
    let e_title = event.window_title.trim();
    if !e_title.is_empty() && !f_title.is_empty() && !same_normalized_text(f_title, e_title) {
        return false;
    }

    let f_url = normalize_page_url(&frame.url);
    let e_url = normalize_page_url(&event.url);
    if !e_url.is_empty() && !f_url.is_empty() && f_url != e_url {
        return false;
    }

    true
}

/// Conservative check: true only when `focus` is positively identifiable as the exact same
/// app, bundle, window title, and page URL as `win`. Missing/ambiguous discriminators or
/// cross-app/cross-window differences return `false` so pairing stays conservative.
pub(super) fn focus_matches_same_window(focus: &HotEventRow, win: WindowIdentity<'_>) -> bool {
    let f_app = focus.app.trim();
    let f_bundle = focus.bundle.trim();

    if win.app.is_empty() && win.bundle.is_empty() {
        return false;
    }
    if (!win.bundle.is_empty() || !f_bundle.is_empty()) && f_bundle != win.bundle {
        return false;
    }
    if (!win.app.is_empty() || !f_app.is_empty()) && f_app != win.app {
        return false;
    }

    let f_url = normalize_page_url(&focus.url);
    let w_url = normalize_page_url(win.url);
    if (!w_url.is_empty() || !f_url.is_empty()) && f_url != w_url {
        return false;
    }

    let f_title = focus.window_title.trim();
    if !win.window_title.is_empty() || !f_title.is_empty() {
        return !win.window_title.is_empty()
            && !f_title.is_empty()
            && same_normalized_text(f_title, win.window_title);
    }

    !w_url.is_empty()
}

fn frames_same_window(a: &HotFrameRow, b: &HotFrameRow) -> bool {
    let a_app = a.app.trim();
    let b_app = b.app.trim();
    let a_bundle = a.bundle.trim();
    let b_bundle = b.bundle.trim();

    if !a_bundle.is_empty() && !b_bundle.is_empty() && a_bundle != b_bundle {
        return false;
    }
    if a_app != b_app {
        return false;
    }
    let a_title = a.window_title.trim();
    let b_title = b.window_title.trim();
    if !a_title.is_empty() && !b_title.is_empty() && !same_normalized_text(a_title, b_title) {
        return false;
    }
    let a_url = normalize_page_url(&a.url);
    let b_url = normalize_page_url(&b.url);
    if !a_url.is_empty() && !b_url.is_empty() && a_url != b_url {
        return false;
    }
    true
}

pub(super) fn window_key_for_event(
    e: &HotEventRow,
    fallback_frame: Option<&HotFrameRow>,
) -> (String, String) {
    let app = if !e.app.trim().is_empty() {
        e.app.trim()
    } else {
        fallback_frame.map_or("", |f| f.app.trim())
    };
    let title = if !e.window_title.trim().is_empty() {
        e.window_title.trim()
    } else {
        fallback_frame.map_or("", |f| f.window_title.trim())
    };
    (app.to_owned(), title.to_owned())
}

pub(super) fn window_key_for_frame(f: &HotFrameRow) -> (String, String) {
    (f.app.trim().to_owned(), f.window_title.trim().to_owned())
}

fn same_click_coords(a: &HotEventRow, b: &HotEventRow) -> bool {
    match (a.x, a.y, b.x, b.y) {
        (Some(x1), Some(y1), Some(x2), Some(y2)) => {
            x1.abs_diff(x2) <= CLICK_BURST_RADIUS_PX as u32
                && y1.abs_diff(y2) <= CLICK_BURST_RADIUS_PX as u32
        }
        (None, None, None, None) => true,
        _ => false,
    }
}

fn find_matching_post_frame<'a>(
    frames: &'a [HotFrameRow],
    lo_ts: i64,
    hi_ts: i64,
    event: &HotEventRow,
) -> Option<&'a HotFrameRow> {
    if hi_ts < lo_ts {
        return None;
    }
    let start = frames.partition_point(|f| f.ts_ms < lo_ts);
    for f in &frames[start..] {
        if f.ts_ms > hi_ts {
            break;
        }
        if f.trigger == "before_click" {
            continue;
        }
        if !frame_matches_event_window(f, event) {
            break;
        }
        return Some(f);
    }
    None
}

fn find_preceding_same_window_frame<'a>(
    frames: &'a [HotFrameRow],
    before_ts: i64,
    event: &HotEventRow,
) -> Option<&'a HotFrameRow> {
    let min_ts = before_ts.saturating_sub(BEFORE_MAX_AGE_MS);
    let split = frames.partition_point(|f| f.ts_ms < before_ts);
    for f in frames[..split].iter().rev() {
        if f.ts_ms < min_ts {
            break;
        }
        if f.trigger == "before_click" {
            continue;
        }
        if !frame_matches_event_window(f, event) {
            break;
        }
        return Some(f);
    }
    None
}

fn has_distinct_post_frames_on_both_sides(
    events: &[HotEventRow],
    frames: &[HotFrameRow],
    first_idx: usize,
    cur_idx: usize,
) -> bool {
    let e_first = &events[first_idx];
    let e_cur = &events[cur_idx];
    let Some(fb) = find_matching_post_frame(
        frames,
        e_first.ts_ms,
        e_cur.ts_ms.saturating_sub(1),
        e_first,
    ) else {
        return false;
    };

    let mut after_hi = e_cur.ts_ms.saturating_add(AFTER_MAX_DELAY_MS);
    let cur_win = WindowIdentity::from_event(e_cur);
    for next_ev in &events[cur_idx + 1..] {
        if next_ev.ts_ms > after_hi {
            break;
        }
        let kind = canonical_event_kind(&next_ev.kind);
        if is_pointer_interaction(&next_ev.kind)
            || (kind == "focus" && !focus_matches_same_window(next_ev, cur_win))
        {
            after_hi = after_hi.min(next_ev.ts_ms.saturating_sub(1));
            break;
        }
    }

    let Some(fa) = find_matching_post_frame(frames, e_cur.ts_ms, after_hi, e_cur) else {
        return false;
    };

    let fb_is_action = matches!(fb.trigger.as_str(), "click" | "after_click");
    let fa_is_action = matches!(fa.trigger.as_str(), "click" | "after_click");
    let fb_changed = fb_is_action
        || find_preceding_same_window_frame(frames, e_first.ts_ms, e_first)
            .is_none_or(|base| base.ax_diff != fb.ax_diff);
    let fa_changed = fa_is_action || fa.ax_diff != fb.ax_diff;
    fb_changed && fa_changed
}

/// Coalesce rapid same-spot double/triple-click bursts BEFORE frame pairing so both the
/// pre-burst `before` baseline and the post-burst `after_click` image are preserved together.
pub(super) fn coalesce_event_groups(
    events: &[HotEventRow],
    frames: &[HotFrameRow],
) -> Vec<EventGroup> {
    let mut out: Vec<EventGroup> = Vec::with_capacity(events.len());
    for (idx, ev) in events.iter().enumerate() {
        let detail = parse_event_detail(ev);
        let share_window = detail.share_window;

        let should_merge = if let Some(prev) = out.last()
            && prev.last_idx + 1 == idx
        {
            let e_first = &events[prev.first_idx];
            let e_last = &events[prev.last_idx];
            canonical_event_kind(&e_first.kind) == "click"
                && canonical_event_kind(&ev.kind) == "click"
                && ev.ts_ms.saturating_sub(e_last.ts_ms) <= CLICK_BURST_MS
                && ev.ts_ms.saturating_sub(e_first.ts_ms) <= CLICK_BURST_MS.saturating_mul(2)
                && e_first.app.trim() == ev.app.trim()
                && e_first.bundle.trim() == ev.bundle.trim()
                && same_normalized_text(e_first.window_title.trim(), ev.window_title.trim())
                && normalize_page_url(&e_first.url) == normalize_page_url(&ev.url)
                && prev.detail.button.unwrap_or("left") == detail.button.unwrap_or("left")
                && prev.detail.target_summary == detail.target_summary
                && same_click_coords(e_first, ev)
                && same_click_coords(e_last, ev)
                && !has_distinct_post_frames_on_both_sides(events, frames, prev.first_idx, idx)
        } else {
            false
        };

        if should_merge {
            if let Some(prev) = out.last_mut() {
                prev.last_idx = idx;
                prev.detail.click_count = prev.detail.click_count.max(detail.click_count);
                prev.all_window_share &= share_window;
            }
        } else {
            out.push(EventGroup {
                first_idx: idx,
                last_idx: idx,
                detail,
                all_window_share: share_window,
            });
        }
    }
    out
}

pub(super) struct GlobalEventIndex {
    /// Sorted pointer interaction burst spans `(start_ts, end_ts)`.
    interactions: Vec<(i64, i64)>,
    /// Sorted `(ts_ms, event_idx)` for every `focus` event in `all_events`.
    focus_events: Vec<(i64, usize)>,
}

impl GlobalEventIndex {
    pub(super) fn build(all_events: &[HotEventRow], groups: &[EventGroup]) -> Self {
        let mut interactions: Vec<(i64, i64)> = Vec::new();
        let mut focus_events: Vec<(i64, usize)> = Vec::new();
        for g in groups {
            let e_first = &all_events[g.first_idx];
            let e_last = &all_events[g.last_idx];
            let kind = canonical_event_kind(&e_first.kind);
            if kind == "focus" {
                focus_events.push((e_first.ts_ms, g.first_idx));
            } else if is_pointer_interaction(&e_first.kind) {
                let span = (e_first.ts_ms, e_last.ts_ms.max(e_first.ts_ms));
                if interactions.last() != Some(&span) {
                    interactions.push(span);
                }
            }
        }
        Self {
            interactions,
            focus_events,
        }
    }

    pub(super) fn prev_interaction_strict(&self, at: i64) -> Option<i64> {
        let idx = self.interactions.partition_point(|&(s, _)| s < at);
        idx.checked_sub(1).map(|i| self.interactions[i].1.min(at))
    }

    pub(super) fn prev_interaction_strict_in_scene(
        &self,
        at: i64,
        scene_start: i64,
    ) -> Option<i64> {
        self.prev_interaction_strict(at)
            .filter(|&t| t >= scene_start)
    }

    pub(super) fn next_interaction_strict(&self, at: i64) -> Option<i64> {
        let idx = self.interactions.partition_point(|&(s, _)| s <= at);
        self.interactions.get(idx).map(|&(s, _)| s)
    }

    pub(super) fn next_interaction_strict_in_scene(&self, at: i64, scene_end: i64) -> Option<i64> {
        self.next_interaction_strict(at).filter(|&t| t <= scene_end)
    }

    pub(super) fn prev_conflicting_focus(
        &self,
        at: i64,
        before_event_idx: Option<usize>,
        win: WindowIdentity<'_>,
        all_events: &[HotEventRow],
        min_ts: i64,
    ) -> Option<i64> {
        let idx = match before_event_idx {
            Some(ev_idx) => self
                .focus_events
                .partition_point(|&(t, i)| (t, i) < (at, ev_idx)),
            None => self.focus_events.partition_point(|&(t, _)| t < at),
        };
        for &(t, ev_i) in self.focus_events[..idx].iter().rev() {
            if t < min_ts {
                break;
            }
            if !focus_matches_same_window(&all_events[ev_i], win) {
                return Some(t);
            }
        }
        None
    }

    pub(super) fn next_conflicting_focus(
        &self,
        at: i64,
        after_event_idx: Option<usize>,
        win: WindowIdentity<'_>,
        all_events: &[HotEventRow],
        max_ts: i64,
    ) -> Option<i64> {
        let idx = match after_event_idx {
            Some(ev_idx) => self
                .focus_events
                .partition_point(|&(t, i)| (t, i) <= (at, ev_idx)),
            None => self.focus_events.partition_point(|&(t, _)| t <= at),
        };
        for &(t, ev_i) in &self.focus_events[idx..] {
            if t > max_ts {
                break;
            }
            if !focus_matches_same_window(&all_events[ev_i], win) {
                return Some(t);
            }
        }
        None
    }

    pub(super) fn has_any_within(&self, at: i64, radius: i64) -> bool {
        let lo = at.saturating_sub(radius);
        let hi = at.saturating_add(radius);
        let idx_i = self.interactions.partition_point(|&(_, e)| e < lo);
        if self.interactions.get(idx_i).is_some_and(|&(s, _)| s <= hi) {
            return true;
        }
        let idx_f = self.focus_events.partition_point(|&(t, _)| t < lo);
        self.focus_events.get(idx_f).is_some_and(|&(t, _)| t <= hi)
    }

    pub(super) fn nearest_other_interaction_dist_in_scene<F>(
        &self,
        target_t: i64,
        self_start: i64,
        self_end: i64,
        scene_start: i64,
        scene_end: i64,
        mut dist_fn: F,
    ) -> u64
    where
        F: FnMut(i64, i64) -> u64,
    {
        let pos = self.interactions.partition_point(|&(s, _)| s < target_t);
        let mut best = u64::MAX;
        for i in pos.saturating_sub(1)..=(pos + 1).min(self.interactions.len()) {
            if let Some(&(s, e)) = self.interactions.get(i)
                && s >= scene_start
                && s <= scene_end
                && !(s == self_start && e == self_end)
            {
                best = best.min(dist_fn(s, e));
            }
        }
        best
    }
}

/// Checks whether a frame in a retitled window belongs to a confirmed single-window click retitle.
/// The one-window inclusion filter stays bound to its window across title changes; a whole-app
/// share can contain unrelated windows so we require `share == "window"`, matching app+bundle,
/// empty URLs, <= 1000 ms delay, and only benign same-window focus + one consistent retitle focus.
fn retitle_context_matches(
    event: &HotEventRow,
    burst_end_ts: i64,
    all_window_share: bool,
    intervening: &[HotEventRow],
    frame: &HotFrameRow,
) -> bool {
    if !all_window_share
        || canonical_event_kind(&event.kind) != "click"
        || frame.ts_ms.saturating_sub(burst_end_ts) > 1_000
        || event.bundle.is_empty()
        || frame.bundle != event.bundle
        || frame.app != event.app
        || frame.window_title.is_empty()
        || same_normalized_text(frame.window_title.trim(), event.window_title.trim())
        || !event.url.is_empty()
        || !frame.url.is_empty()
    {
        return false;
    }
    let event_win = WindowIdentity::from_event(event);
    let mut saw_retitle_focus = false;
    for ev in intervening {
        if canonical_event_kind(&ev.kind) != "focus" {
            return false;
        }
        if focus_matches_same_window(ev, event_win) {
            continue;
        }
        if ev.app != event.app
            || ev.bundle != event.bundle
            || !ev.url.is_empty()
            || ev.window_title.is_empty()
            || !same_normalized_text(ev.window_title.trim(), frame.window_title.trim())
        {
            return false;
        }
        saw_retitle_focus = true;
    }
    saw_retitle_focus
}

pub(super) fn pair_frames_for_event(
    group: &EventGroup,
    all_events: &[HotEventRow],
    ev_index: &GlobalEventIndex,
    all_frames: &[HotFrameRow],
    frame_cache: &mut FrameCache,
) -> FramePair {
    let event = &all_events[group.first_idx];
    let last_event = &all_events[group.last_idx];
    let start_ts = event.ts_ms;
    let end_ts = last_event.ts_ms.max(start_ts);
    let is_focus = canonical_event_kind(&event.kind) == "focus";
    let event_win = WindowIdentity::from_event(event);

    let prev_interaction_ts = ev_index.prev_interaction_strict(start_ts);
    let next_interaction_ts = ev_index.next_interaction_strict(end_ts);

    let split = all_frames.partition_point(|f| f.ts_ms < start_ts);

    // 1. Scan backward across scene boundaries (time-bounded) for valid same-window `before`
    // frame (disabled for focus transitions, which enter a window rather than modifying it).
    let mut before_ocr: Option<&HotFrameRow> = None;
    let mut before_ax: Option<&HotFrameRow> = None;
    let mut before_visual: Option<&HotFrameRow> = None;
    if !is_focus {
        let mut before_lo = start_ts.saturating_sub(BEFORE_MAX_AGE_MS);
        if let Some(pf) = ev_index.prev_conflicting_focus(
            start_ts,
            Some(group.first_idx),
            event_win,
            all_events,
            before_lo,
        ) {
            before_lo = before_lo.max(pf);
        }
        for f in all_frames[..split].iter().rev() {
            if f.ts_ms < before_lo {
                break;
            }
            if let Some(pi) = prev_interaction_ts
                && (f.ts_ms < pi || (f.ts_ms == pi && f.trigger == "before_click"))
            {
                break;
            }
            if !frame_matches_event_window(f, event) {
                // Never leapfrog backward over another window's frame.
                break;
            }
            if before_visual.is_none() {
                before_visual = Some(f);
            }
            let pf = frame_cache.get_or_parse(f);
            if pf.has_ocr {
                before_ocr = Some(f);
                break;
            }
            if before_ax.is_none() && !pf.ax_lines.is_empty() {
                before_ax = Some(f);
            }
            // A non-before_click frame with a real dirty rect or AX change means the screen
            // mutated without OCR, making older OCR baselines stale for this click.
            if f.trigger != "before_click" && (pf.dirty_ratio >= 0.05 || !pf.ax_lines.is_empty()) {
                break;
            }
        }
    }

    // 2. Scan forward across scene boundaries (time-bounded) for valid same-window `after`
    // candidates in [start_ts, after_hi]. Same-window focus notifications do not sever pairing;
    // confirmed single-window retitles skip intervening ambient frames in the new title to reach
    // the explicit `after_click` capture.
    let mut after_hi = end_ts.saturating_add(AFTER_MAX_DELAY_MS);
    if let Some(ni) = next_interaction_ts {
        after_hi = after_hi.min(ni.saturating_sub(1));
    }
    let next_conflicting_focus_ts = ev_index.next_conflicting_focus(
        end_ts,
        Some(group.last_idx),
        event_win,
        all_events,
        after_hi,
    );

    let mut after_candidates: Vec<&HotFrameRow> = Vec::new();
    let mut retitle_target_title: Option<&str> = None;
    for f in &all_frames[split..] {
        if f.ts_ms > after_hi {
            break;
        }
        if f.trigger == "before_click" {
            continue;
        }
        let crossed_focus = next_conflicting_focus_ts.is_some_and(|t| f.ts_ms >= t);
        if crossed_focus || !frame_matches_event_window(f, event) {
            let later = &all_events[group.last_idx + 1..];
            let end = later.partition_point(|e| e.ts_ms <= f.ts_ms);
            if retitle_context_matches(event, end_ts, group.all_window_share, &later[..end], f)
                && retitle_target_title
                    .is_none_or(|t| same_normalized_text(t, f.window_title.trim()))
            {
                retitle_target_title = Some(f.window_title.trim());
                if f.trigger == "after_click" {
                    after_candidates.push(f);
                    break;
                }
                continue;
            }
            break;
        }
        after_candidates.push(f);
    }

    // Rank `after` candidates: prefer earliest post-action frame showing a real non-chrome OCR/AX
    // diff against `before_ocr`, then nearest OCR/AX frame, then nearest visual frame.
    let before_ocr_pf = before_ocr.map(|f| frame_cache.get_or_parse(f));
    let after_chosen = pick_best_after_frame(
        &after_candidates,
        before_ocr_pf.as_deref(),
        start_ts,
        frame_cache,
    );

    let after_pf = after_chosen.map(|f| frame_cache.get_or_parse(f));
    let after_has_ocr = after_pf.as_deref().is_some_and(|pf| pf.has_ocr);
    let after_has_ax = after_pf
        .as_deref()
        .is_some_and(|pf| !pf.ax_lines.is_empty());

    let mut extra_cited = Vec::new();
    let before_chosen = if after_has_ocr {
        // Only pair `before_frame` with an OCR `after` frame when `before` ALSO has OCR;
        // otherwise Swift UI would mislabel an un-diffed snapshot as "New on screen".
        if let Some(bv) = before_visual
            && before_ocr.is_none()
        {
            extra_cited.push(bv.seq);
        }
        before_ocr
    } else if after_has_ax {
        if let Some(bv) = before_visual
            && before_ax.is_none()
        {
            extra_cited.push(bv.seq);
        }
        before_ax
    } else {
        // Neither has OCR (or after is None): citing visual/OCR `before` honestly is safe because
        // `visible` will be empty.
        before_ocr.or(before_ax).or(before_visual)
    };

    if let Some(bv) = before_visual
        && before_chosen.is_some_and(|bc| bc.seq != bv.seq)
        && bv.trigger == "before_click"
        && bv.has_crop
    {
        extra_cited.push(bv.seq);
    }

    FramePair {
        before: before_chosen.map(|f| f.seq),
        after: after_chosen.map(|f| f.seq),
        extra_cited,
    }
}

fn pick_best_after_frame<'a>(
    candidates: &[&'a HotFrameRow],
    before_ocr: Option<&ParsedFrame>,
    at: i64,
    frame_cache: &mut FrameCache,
) -> Option<&'a HotFrameRow> {
    if candidates.is_empty() {
        return None;
    }
    type AfterFrameKey = (u8, u8, u8, i64, i64);
    let empty_ctx = HashSet::new();
    let mut best: Option<(AfterFrameKey, &'a HotFrameRow)> = None;
    for &f in candidates {
        let pf = frame_cache.get_or_parse(f);
        let tier = if pf.has_ocr {
            if let Some(b) = before_ocr {
                let vis = summarize_visual_evidence(Some(b), Some(pf.as_ref()), true, &empty_ctx);
                if matches!(vis.visible_status, "diff" | "cleared") {
                    4u8
                } else {
                    2u8
                }
            } else {
                3u8
            }
        } else if !pf.ax_lines.is_empty() {
            2u8
        } else {
            1u8
        };
        let pinned_rank = u8::from(f.user_pinned || f.agent_cited);
        let trigger_rank = match f.trigger.as_str() {
            "click" | "after_click" => 2u8,
            "dwell" | "settle" | "pin" => 1u8,
            _ => 0u8,
        };
        let dt = f.ts_ms.saturating_sub(at);
        // Higher tier/pinned/trigger wins; among equal tiers, earliest post-action frame wins.
        let key = (tier, pinned_rank, trigger_rank, -dt, -f.seq);
        if best.is_none_or(|(bkey, _)| key > bkey) {
            best = Some((key, f));
        }
    }
    best.map(|(_, f)| f)
}

pub(super) fn find_same_window_before_frame<'a>(
    target: &HotFrameRow,
    target_pf: &ParsedFrame,
    all_frames: &'a [HotFrameRow],
    all_events: &[HotEventRow],
    ev_index: &GlobalEventIndex,
    frame_cache: &mut FrameCache,
) -> BeforeFrameResult<'a> {
    let target_pos = all_frames.partition_point(|f| (f.ts_ms, f.seq) < (target.ts_ms, target.seq));
    let min_ts = target.ts_ms.saturating_sub(BEFORE_MAX_AGE_MS);
    let target_win = WindowIdentity::from_frame(target);

    // Do not cross an intervening pointer interaction or cross-window focus event (O(log E)).
    let prev_interaction = ev_index.prev_interaction_strict(target.ts_ms);
    let prev_focus =
        ev_index.prev_conflicting_focus(target.ts_ms, None, target_win, all_events, min_ts);
    let barrier_ts = match (prev_interaction, prev_focus) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };

    let mut visual: Option<&'a HotFrameRow> = None;
    for prev in all_frames[..target_pos].iter().rev() {
        if prev.ts_ms < min_ts {
            break;
        }
        if let Some(b) = barrier_ts
            && (prev.ts_ms < b || (prev.ts_ms == b && prev.trigger == "before_click"))
        {
            break;
        }
        if !frames_same_window(prev, target) {
            break;
        }
        if visual.is_none() {
            visual = Some(prev);
        }
        let pf = frame_cache.get_or_parse(prev);
        if target_pf.has_ocr {
            if pf.has_ocr {
                return BeforeFrameResult {
                    comparable: Some(prev),
                    visual,
                    blocked_by_unocrd_mutation: false,
                };
            }
            if prev.trigger != "before_click" && (pf.dirty_ratio >= 0.05 || !pf.ax_lines.is_empty())
            {
                return BeforeFrameResult {
                    comparable: None,
                    visual,
                    blocked_by_unocrd_mutation: true,
                };
            }
        } else if !target_pf.ax_lines.is_empty() {
            if !pf.ax_lines.is_empty() {
                return BeforeFrameResult {
                    comparable: Some(prev),
                    visual,
                    blocked_by_unocrd_mutation: false,
                };
            }
            if prev.trigger != "before_click" && pf.dirty_ratio >= 0.05 {
                return BeforeFrameResult {
                    comparable: None,
                    visual,
                    blocked_by_unocrd_mutation: true,
                };
            }
        } else {
            return BeforeFrameResult {
                comparable: Some(prev),
                visual,
                blocked_by_unocrd_mutation: false,
            };
        }
    }

    BeforeFrameResult {
        comparable: None,
        visual,
        blocked_by_unocrd_mutation: false,
    }
}

/// Returns true if a `before_click` helper frame is immediately claimed by an upcoming same-window
/// click (including across a scene boundary), so an empty-scene fallback does not emit it alone.
pub(super) fn is_before_click_claimed_by_upcoming_click(
    frame: &HotFrameRow,
    all_frames: &[HotFrameRow],
    all_events: &[HotEventRow],
) -> bool {
    if frame.trigger != "before_click" {
        return false;
    }
    let max_ts = frame.ts_ms.saturating_add(BEFORE_MAX_AGE_MS);
    let win = WindowIdentity::from_frame(frame);
    let start_ev = all_events.partition_point(|e| e.ts_ms < frame.ts_ms);
    let mut click_ts: Option<i64> = None;
    for ev in &all_events[start_ev..] {
        if ev.ts_ms > max_ts {
            break;
        }
        let kind = canonical_event_kind(&ev.kind);
        if kind == "focus" {
            if focus_matches_same_window(ev, win) {
                continue;
            }
            return false;
        }
        if kind == "click" && frame_matches_event_window(frame, ev) {
            click_ts = Some(ev.ts_ms);
        }
        break;
    }
    let Some(c_ts) = click_ts else {
        return false;
    };
    let start_f = all_frames.partition_point(|f| (f.ts_ms, f.seq) <= (frame.ts_ms, frame.seq));
    for f in &all_frames[start_f..] {
        if f.ts_ms >= c_ts {
            break;
        }
        if !frames_same_window(frame, f) {
            return false;
        }
    }
    true
}
