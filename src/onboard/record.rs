//! Long-lived pipe recorder (`fatfish onboard record`): single SQLCipher writer consuming
//! newline-delimited JSON messages from stdin (capped at 16 MiB/line in `Zeroizing` memory).

use std::collections::VecDeque;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::detector::{
    DEFAULT_HOLDBACK_MS, HoldbackBuffer, PendingEvent, PendingFrame, PendingItem, PendingWord,
    PngPreClickRing, PngRingFrame, PreClickRing, VisualDetector, compute_signature,
};
use super::hot::{HotEventInsert, HotFrameInsert, HotStore};
use super::segment;
use super::session::{
    BoundedSessionState, app_allowed_with_mono, load_state, now_mono_ms, session_remaining_ms,
};
use super::{
    MAX_PNG_BYTES, base64_decode, contains_secret_anywhere, decode_png_rgba, encode_stripped_png,
    is_keystroke_event, now_wall_ms,
};

pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum byte length for short metadata text fields (`window_title`, `url`, `app`, `bundle`,
/// `trigger`, `kind`, `word`). Keeps assembled cold notes well under the 32 KiB `Line::new` cap
/// and the 512 KiB SQLite bind limit.
pub const MAX_META_FIELD_BYTES: usize = 4 * 1024;
/// Maximum byte length for structured detail fields (`ax_diff`, `dirty_rect`, `detail`).
pub const MAX_DETAIL_FIELD_BYTES: usize = 16 * 1024;
const UTTERANCE_GAP_MS: i64 = 1_200;
/// Sliding-window bounds for continuous-speech secret screening (`O(1)` per word).
const MAX_ROLLING_WORDS: usize = 24;
const MAX_ROLLING_BYTES: usize = 512;
const MAX_ROLLING_WINDOW_MS: i64 = 15_000;
/// Hard ceiling on forward continuation suppression after a spoken secret triggers.
/// Within this ceiling, consecutive words separated by `< UTTERANCE_GAP_MS` are dropped
/// so payload tokens spoken immediately after a triggering prefix cannot leak.
const SPEECH_FORWARD_DROP_MAX_MS: i64 = 4_000;
const MAX_SPEECH_TAINT_WINDOWS: usize = 256;
/// Bounded tracking caps for click boundaries, focus transitions, and retained frame metadata.
const MAX_TRACKED_CLICKS: usize = 32;
const MAX_TRACKED_FOCUS: usize = 32;
const MAX_RETAINED_FRAMES: usize = 64;
const MAX_SYNTHETIC_BEFORE_CLICKS: usize = 32;
/// Maximum delay between an explicit click event and its `after_click` / `click` frame.
const CLICK_EVENT_MATCH_MAX_MS: i64 = 4_000;
/// Maximum age of a dropped ring frame before the click boundary.
const RING_BEFORE_CLICK_MAX_AGE_MS: i64 = 1_000;
/// Maximum age of an already-retained explicit `before_click` baseline before a click.
const EXPLICIT_BEFORE_CLICK_MAX_AGE_MS: i64 = 30_000;
/// Bounded retries on transient SQLite busy (`sqlite_query_5` / `sqlite_query_6`).
const MAX_BUSY_RETRIES: usize = 6;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RecordStats {
    pub lines_read: usize,
    pub malformed_lines: usize,
    pub frames_accepted: usize,
    pub frames_dropped_visual: usize,
    pub events_accepted: usize,
    pub words_accepted: usize,
    pub keystroke_rejects: usize,
    pub secret_drops: usize,
    pub oversize_drops: usize,
    pub write_errors: usize,
    pub busy_retries: usize,
    pub taint_events: usize,
    pub paused_drops: usize,
    pub stopped: bool,
}

#[derive(Deserialize)]
struct FrameMsg {
    ts_ms: i64,
    #[serde(default = "default_trigger")]
    trigger: String,
    #[serde(default)]
    app: String,
    #[serde(default)]
    bundle: String,
    #[serde(default)]
    window_title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    cursor_x: Option<i32>,
    #[serde(default)]
    cursor_y: Option<i32>,
    #[serde(default)]
    dirty_rect: Option<serde_json::Value>,
    png_b64: String,
    #[serde(default)]
    ax_diff: String,
    #[serde(default)]
    ax_delta: f64,
    #[serde(default)]
    ocr_text: Option<String>,
    #[serde(default)]
    force_keep: bool,
    #[serde(default)]
    user_pinned: bool,
}

impl Drop for FrameMsg {
    fn drop(&mut self) {
        self.trigger.zeroize();
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
        self.png_b64.zeroize();
        self.ax_diff.zeroize();
        if let Some(ref mut ocr) = self.ocr_text {
            ocr.zeroize();
        }
    }
}

#[derive(Deserialize)]
struct EventMsg {
    ts_ms: i64,
    kind: String,
    #[serde(default)]
    app: String,
    #[serde(default)]
    bundle: String,
    #[serde(default)]
    window_title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    detail: Option<serde_json::Value>,
}

impl Drop for EventMsg {
    fn drop(&mut self) {
        self.kind.zeroize();
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
    }
}

#[derive(Deserialize)]
struct TranscriptWordMsg {
    start_ms: i64,
    end_ms: i64,
    word: String,
    #[serde(default = "default_confidence")]
    confidence: f64,
    #[serde(default = "default_pass")]
    pass: i64,
}

impl Drop for TranscriptWordMsg {
    fn drop(&mut self) {
        self.word.zeroize();
    }
}

#[derive(Deserialize)]
struct TaintMsg {
    ts_ms: i64,
    #[serde(default = "default_taint_window")]
    window_ms: i64,
    #[serde(default)]
    reason: String,
}

impl Drop for TaintMsg {
    fn drop(&mut self) {
        self.reason.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireMessage {
    Frame(Box<FrameMsg>),
    Event(EventMsg),
    TranscriptWord(TranscriptWordMsg),
    Taint(TaintMsg),
    Pin {
        #[serde(default)]
        ts_ms: Option<i64>,
        #[serde(default)]
        frame_seq: Option<i64>,
    },
    Pause {},
    Resume {},
    Stop {
        #[serde(default)]
        ts_ms: Option<i64>,
    },
}

fn default_trigger() -> String {
    "visual".to_owned()
}
fn default_confidence() -> f64 {
    0.95
}
fn default_pass() -> i64 {
    1
}
fn default_taint_window() -> i64 {
    DEFAULT_HOLDBACK_MS
}

struct RollingWord {
    start_ms: i64,
    end_ms: i64,
    word: Zeroizing<String>,
    compact_len: usize,
}

struct RollingUtterance {
    words: VecDeque<RollingWord>,
    text_bytes: usize,
    start_ms: i64,
    end_ms: i64,
    text: Zeroizing<String>,
    compact: Zeroizing<String>,
}

impl RollingUtterance {
    fn new() -> Self {
        Self {
            words: VecDeque::with_capacity(MAX_ROLLING_WORDS + 1),
            text_bytes: 0,
            start_ms: 0,
            end_ms: 0,
            text: Zeroizing::new(String::new()),
            compact: Zeroizing::new(String::new()),
        }
    }

    fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    fn clear(&mut self) {
        self.words.clear();
        self.text_bytes = 0;
        self.start_ms = 0;
        self.end_ms = 0;
        self.text.zeroize();
        self.compact.zeroize();
    }

    fn purge_range(&mut self, t0_ms: i64, t1_ms: i64) {
        let before = self.words.len();
        self.words
            .retain(|w| w.end_ms < t0_ms || w.start_ms > t1_ms);
        if self.words.len() != before {
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        self.text.zeroize();
        self.compact.zeroize();
        self.text_bytes = 0;
        if self.words.is_empty() {
            self.start_ms = 0;
            self.end_ms = 0;
            return;
        }
        let mut min_start = i64::MAX;
        let mut max_end = i64::MIN;
        for (i, rw) in self.words.iter_mut().enumerate() {
            if i > 0 {
                self.text.push(' ');
            }
            self.text.push_str(&rw.word);
            let compact_before = self.compact.len();
            for piece in rw.word.split_whitespace() {
                self.compact.push_str(piece);
            }
            rw.compact_len = self.compact.len() - compact_before;
            self.text_bytes = self
                .text_bytes
                .saturating_add(rw.word.len().saturating_add(1));
            min_start = min_start.min(rw.start_ms);
            max_end = max_end.max(rw.end_ms);
        }
        self.start_ms = min_start;
        self.end_ms = max_end;
    }

    fn push(&mut self, start_ms: i64, end_ms: i64, word: &str) {
        if self.words.is_empty()
            || start_ms.saturating_sub(self.end_ms) >= UTTERANCE_GAP_MS
            || self.start_ms.saturating_sub(end_ms) >= UTTERANCE_GAP_MS
        {
            self.clear();
            self.start_ms = start_ms;
            self.end_ms = end_ms;
        }
        let compact_len: usize = word.split_whitespace().map(str::len).sum();
        let entry_bytes = word.len().saturating_add(1);
        let out_of_order = !self.words.is_empty() && start_ms < self.start_ms;
        self.words.push_back(RollingWord {
            start_ms,
            end_ms,
            word: Zeroizing::new(word.to_owned()),
            compact_len,
        });
        self.text_bytes = self.text_bytes.saturating_add(entry_bytes);

        let mut evicted = false;
        while self.words.len() > 1 {
            let too_many = self.words.len() > MAX_ROLLING_WORDS;
            let too_big = self.text_bytes > MAX_ROLLING_BYTES;
            let too_old = self
                .words
                .front()
                .is_some_and(|w| end_ms.saturating_sub(w.start_ms) > MAX_ROLLING_WINDOW_MS);
            if !too_many && !too_big && !too_old {
                break;
            }
            if let Some(old) = self.words.pop_front() {
                let old_bytes = old.word.len().saturating_add(1);
                self.text_bytes = self.text_bytes.saturating_sub(old_bytes);
                evicted = true;
            }
        }
        if evicted || out_of_order {
            self.rebuild();
        } else {
            if !self.text.is_empty() {
                self.text.push(' ');
            }
            self.text.push_str(word);
            for piece in word.split_whitespace() {
                self.compact.push_str(piece);
            }
            if self.words.len() == 1 {
                self.start_ms = start_ms;
                self.end_ms = end_ms;
            } else {
                self.end_ms = self.end_ms.max(end_ms);
            }
        }
    }

    fn retro_start_ms(&self, fallback_start_ms: i64) -> i64 {
        self.words
            .iter()
            .map(|w| w.start_ms)
            .min()
            .unwrap_or(fallback_start_ms)
            .min(fallback_start_ms)
    }

    fn has_secret(&self, current_word: &str) -> bool {
        if contains_secret_anywhere(&[current_word, &self.text, &self.compact]) {
            return true;
        }
        let len = self.words.len();
        if len < 2 {
            return false;
        }
        // Check every word-bounded tight suffix (last 2..len words) via zero-alloc slices of
        // `self.compact` so a preceding label cannot defeat `after_bounded` in `looks_secret`.
        let mut offset = 0usize;
        let last_start_idx = len - 2;
        for (idx, rw) in self.words.iter().enumerate() {
            if idx > 0
                && idx <= last_start_idx
                && offset < self.compact.len()
                && contains_secret_anywhere(&[&self.compact[offset..]])
            {
                return true;
            }
            offset += rw.compact_len;
        }
        false
    }
}

fn word_has_direct_secret(word: &str) -> bool {
    word.contains('\0')
        || contains_secret_anywhere(&[word])
        || (word.contains(char::is_whitespace) && super::contains_split_token(word, 12))
}

#[derive(Clone, Copy, Debug)]
struct SpeechTaintWindow {
    start_ms: i64,
    drop_until_ms: i64,
    hard_end_ms: i64,
}

fn normalize_scope_url(raw: &str) -> &str {
    raw.trim().trim_end_matches('/')
}

fn same_trimmed_words(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

fn is_click_event_kind(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "click" | "left_click" | "right_click" | "double_click" | "triple_click"
    )
}

fn is_focus_event_kind(kind: &str) -> bool {
    kind.trim().eq_ignore_ascii_case("focus")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FrameScope {
    app: String,
    bundle: String,
    window_title: String,
    url: String,
}

impl Drop for FrameScope {
    fn drop(&mut self) {
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
    }
}

impl FrameScope {
    fn from_parts(app: &str, bundle: &str, window_title: &str, url: &str) -> Self {
        Self {
            app: app.to_owned(),
            bundle: bundle.to_owned(),
            window_title: window_title.to_owned(),
            url: url.to_owned(),
        }
    }

    fn matches_app(&self, other: &Self) -> bool {
        let a_app = self.app.trim();
        let b_app = other.app.trim();
        let a_bundle = self.bundle.trim();
        let b_bundle = other.bundle.trim();

        if !a_bundle.is_empty() && !b_bundle.is_empty() {
            if a_bundle != b_bundle {
                return false;
            }
            return a_app.is_empty() || b_app.is_empty() || a_app == b_app;
        }
        if !a_app.is_empty() && !b_app.is_empty() {
            return a_app == b_app;
        }
        a_app.is_empty() && b_app.is_empty() && a_bundle.is_empty() && b_bundle.is_empty()
    }

    fn matches_window(&self, other: &Self) -> bool {
        if !self.matches_app(other) {
            return false;
        }
        let a_title = self.window_title.trim();
        let b_title = other.window_title.trim();
        if !a_title.is_empty() && !b_title.is_empty() && !same_trimmed_words(a_title, b_title) {
            return false;
        }
        let a_url = normalize_scope_url(&self.url);
        let b_url = normalize_scope_url(&other.url);
        if !a_url.is_empty() && !b_url.is_empty() && a_url != b_url {
            return false;
        }
        true
    }

    fn exact_eq(&self, other: &Self) -> bool {
        self.app.trim() == other.app.trim()
            && self.bundle.trim() == other.bundle.trim()
            && same_trimmed_words(&self.window_title, &other.window_title)
            && normalize_scope_url(&self.url) == normalize_scope_url(&other.url)
    }
}

struct TrackedClick {
    ts_ms: i64,
    scope: FrameScope,
    x: Option<i32>,
    y: Option<i32>,
    before_satisfied: bool,
}

struct RetainedFrameMeta {
    ts_ms: i64,
    scope: FrameScope,
    is_before_click: bool,
    synthetic: bool,
}

struct SyntheticBeforeClick {
    ts_ms: i64,
    click_ts_ms: Option<i64>,
    scope: FrameScope,
}

fn is_busy_error(err: &str) -> bool {
    matches!(err, "sqlite_query_5" | "sqlite_query_6")
}

pub struct PipeRecorder<'a> {
    store: &'a HotStore,
    capture_lock: Option<std::fs::File>,
    terminal_session: Option<String>,
    session_root: Option<PathBuf>,
    session_cache: Option<(Option<SystemTime>, Option<BoundedSessionState>)>,
    session_mono_cap: Option<(Instant, Duration)>,
    detector: VisualDetector,
    ring: PngPreClickRing,
    holdback: HoldbackBuffer,
    retry_batch: Vec<PendingItem>,
    busy_attempts: usize,
    paused: bool,
    last_ts_ms: i64,
    recent_clicks: VecDeque<TrackedClick>,
    recent_focus: VecDeque<i64>,
    retained_frames: VecDeque<RetainedFrameMeta>,
    synthetic_before_clicks: VecDeque<SyntheticBeforeClick>,
    rolling_provisional: RollingUtterance,
    rolling_settled: RollingUtterance,
    speech_taint_windows: Vec<SpeechTaintWindow>,
    max_word_end_ms: i64,
    max_committed_word_end_ms: i64,
    stats: RecordStats,
}

impl<'a> PipeRecorder<'a> {
    pub fn new(store: &'a HotStore, holdback_ms: i64) -> Self {
        Self {
            store,
            capture_lock: None,
            terminal_session: None,
            session_root: None,
            session_cache: None,
            session_mono_cap: None,
            detector: VisualDetector::default(),
            ring: PngPreClickRing::new(),
            holdback: HoldbackBuffer::new(holdback_ms),
            retry_batch: Vec::new(),
            busy_attempts: 0,
            paused: false,
            last_ts_ms: 0,
            recent_clicks: VecDeque::with_capacity(MAX_TRACKED_CLICKS),
            recent_focus: VecDeque::with_capacity(MAX_TRACKED_FOCUS),
            retained_frames: VecDeque::with_capacity(MAX_RETAINED_FRAMES),
            synthetic_before_clicks: VecDeque::with_capacity(MAX_SYNTHETIC_BEFORE_CLICKS),
            rolling_provisional: RollingUtterance::new(),
            rolling_settled: RollingUtterance::new(),
            speech_taint_windows: Vec::new(),
            max_word_end_ms: i64::MIN,
            max_committed_word_end_ms: i64::MIN,
            stats: RecordStats::default(),
        }
    }

    fn clear_rolling_utterance(&mut self) {
        self.rolling_provisional.clear();
        self.rolling_settled.clear();
    }

    fn clear_click_tracking(&mut self) {
        self.recent_clicks.clear();
        self.recent_focus.clear();
        self.retained_frames.clear();
        self.synthetic_before_clicks.clear();
    }

    fn purge_click_tracking(&mut self, t0_ms: i64, t1_ms: i64) {
        self.recent_clicks
            .retain(|c| c.ts_ms < t0_ms || c.ts_ms > t1_ms);
        self.recent_focus.retain(|&ts| ts < t0_ms || ts > t1_ms);
        self.retained_frames
            .retain(|r| r.ts_ms < t0_ms || r.ts_ms > t1_ms);
        self.synthetic_before_clicks.retain(|s| {
            (s.ts_ms < t0_ms || s.ts_ms > t1_ms)
                && s.click_ts_ms.is_none_or(|ct| ct < t0_ms || ct > t1_ms)
        });
    }

    fn record_tracked_click(
        &mut self,
        ts_ms: i64,
        scope: FrameScope,
        x: Option<i32>,
        y: Option<i32>,
    ) {
        let before_satisfied = self.has_retained_before_click(ts_ms, &scope);
        let entry = TrackedClick {
            ts_ms,
            scope,
            x,
            y,
            before_satisfied,
        };
        let pos = self
            .recent_clicks
            .iter()
            .position(|c| c.ts_ms > ts_ms)
            .unwrap_or(self.recent_clicks.len());
        self.recent_clicks.insert(pos, entry);
        while self.recent_clicks.len() > MAX_TRACKED_CLICKS {
            self.recent_clicks.pop_front();
        }
    }

    fn record_tracked_focus(&mut self, ts_ms: i64) {
        let pos = self
            .recent_focus
            .iter()
            .position(|&ts| ts > ts_ms)
            .unwrap_or(self.recent_focus.len());
        self.recent_focus.insert(pos, ts_ms);
        while self.recent_focus.len() > MAX_TRACKED_FOCUS {
            self.recent_focus.pop_front();
        }
    }

    fn record_retained_frame(
        &mut self,
        ts_ms: i64,
        scope: FrameScope,
        is_before_click: bool,
        synthetic: bool,
    ) {
        if self.retained_frames.len() >= MAX_RETAINED_FRAMES {
            self.retained_frames.pop_front();
        }
        self.retained_frames.push_back(RetainedFrameMeta {
            ts_ms,
            scope,
            is_before_click,
            synthetic,
        });
    }

    fn record_synthetic_before_click(
        &mut self,
        ts_ms: i64,
        click_ts_ms: Option<i64>,
        scope: FrameScope,
    ) {
        if self.synthetic_before_clicks.len() >= MAX_SYNTHETIC_BEFORE_CLICKS {
            self.synthetic_before_clicks.pop_front();
        }
        self.synthetic_before_clicks
            .push_back(SyntheticBeforeClick {
                ts_ms,
                click_ts_ms,
                scope,
            });
    }

    fn prev_click_strict(&self, boundary_ts_ms: i64) -> Option<i64> {
        self.recent_clicks
            .iter()
            .rev()
            .find(|c| c.ts_ms < boundary_ts_ms)
            .map(|c| c.ts_ms)
    }

    fn prev_focus_inclusive(&self, boundary_ts_ms: i64) -> Option<i64> {
        self.recent_focus
            .iter()
            .rev()
            .copied()
            .find(|&ts| ts <= boundary_ts_ms)
    }

    fn has_retained_before_click(&self, boundary_ts_ms: i64, target_scope: &FrameScope) -> bool {
        let prev_click_ts = self.prev_click_strict(boundary_ts_ms);
        let prev_focus_ts = self.prev_focus_inclusive(boundary_ts_ms);
        self.retained_frames.iter().any(|r| {
            r.is_before_click
                && r.ts_ms < boundary_ts_ms
                && boundary_ts_ms.saturating_sub(r.ts_ms) <= EXPLICIT_BEFORE_CLICK_MAX_AGE_MS
                && prev_click_ts.is_none_or(|pc| r.ts_ms > pc)
                && prev_focus_ts.is_none_or(|pf| r.ts_ms >= pf)
                && r.scope.matches_window(target_scope)
        })
    }

    fn find_matching_click(&self, frame_ts_ms: i64, frame_scope: &FrameScope) -> Option<usize> {
        // Prefer the newest click <= frame_ts_ms whose full window scope matches (handles
        // delayed after_click arriving after a click in a different window of the same app).
        let exact = self.recent_clicks.iter().enumerate().rev().find(|(_, c)| {
            c.ts_ms <= frame_ts_ms
                && frame_ts_ms.saturating_sub(c.ts_ms) <= CLICK_EVENT_MATCH_MAX_MS
                && c.scope.matches_window(frame_scope)
        });
        if let Some((idx, _)) = exact {
            return Some(idx);
        }
        // Fallback to same-app match for click-triggered retitles / URL navigations.
        self.recent_clicks
            .iter()
            .enumerate()
            .rev()
            .find(|(_, c)| {
                c.ts_ms <= frame_ts_ms
                    && frame_ts_ms.saturating_sub(c.ts_ms) <= CLICK_EVENT_MATCH_MAX_MS
                    && c.scope.matches_app(frame_scope)
            })
            .map(|(idx, _)| idx)
    }

    fn reconcile_explicit_before_click(
        &mut self,
        ts_ms: i64,
        frame_scope: &FrameScope,
        has_extra_metadata: bool,
        user_pinned: &mut bool,
    ) -> bool {
        // Drop any ring frame at this exact timestamp/scope so it cannot be promoted later.
        self.ring.remove_matching(|slot| {
            slot.ts_ms == ts_ms
                && FrameScope::from_parts(&slot.app, &slot.bundle, &slot.window_title, &slot.url)
                    .matches_window(frame_scope)
        });

        // Match this explicit before_click to the earliest subsequent tracked click in scope
        // without crossing an intervening focus switch.
        let matched_click_ts = self
            .recent_clicks
            .iter()
            .enumerate()
            .find(|(_, c)| {
                c.ts_ms > ts_ms
                    && c.ts_ms.saturating_sub(ts_ms) <= EXPLICIT_BEFORE_CLICK_MAX_AGE_MS
                    && c.scope.matches_window(frame_scope)
                    && !self
                        .recent_focus
                        .iter()
                        .any(|&fts| fts > ts_ms && fts <= c.ts_ms)
            })
            .map(|(idx, c)| (idx, c.ts_ms));

        let click_ts_opt = if let Some((idx, click_ts)) = matched_click_ts {
            self.recent_clicks[idx].before_satisfied = true;
            Some(click_ts)
        } else {
            None
        };

        // If an earlier out-of-order `after_click` already promoted a synthetic `before_click`
        // for this click (or exact timestamp/scope), replace it while it is still buffered.
        let mut removed_any_synthetic = false;
        let mut already_committed_identical = false;
        let mut remaining_synthetics = VecDeque::with_capacity(self.synthetic_before_clicks.len());
        while let Some(synth) = self.synthetic_before_clicks.pop_front() {
            let same_click = click_ts_opt.is_some_and(|ct| synth.click_ts_ms == Some(ct));
            let same_frame = synth.ts_ms == ts_ms && synth.scope.matches_window(frame_scope);
            if same_click || same_frame {
                let removed_pin = self
                    .holdback
                    .remove_synthetic_before_click(
                        synth.ts_ms,
                        &synth.scope.app,
                        &synth.scope.bundle,
                        &synth.scope.window_title,
                        &synth.scope.url,
                    )
                    .or_else(|| {
                        remove_synthetic_before_click_from_batch(
                            &mut self.retry_batch,
                            synth.ts_ms,
                            &synth.scope,
                        )
                    });
                if let Some(was_pinned) = removed_pin {
                    removed_any_synthetic = true;
                    if was_pinned {
                        *user_pinned = true;
                    }
                    self.retained_frames.retain(|r| {
                        !(r.synthetic && r.ts_ms == synth.ts_ms && r.scope.exact_eq(&synth.scope))
                    });
                } else if synth.ts_ms == ts_ms && synth.scope.exact_eq(frame_scope) {
                    already_committed_identical = true;
                }
            } else {
                remaining_synthetics.push_back(synth);
            }
        }
        self.synthetic_before_clicks = remaining_synthetics;

        // If an identical synthetic `before_click` was already flushed (e.g. holdback_ms == 0)
        // and this delayed explicit frame adds neither OCR/AX metadata nor a pin, skip duplicating.
        !(already_committed_identical
            && !removed_any_synthetic
            && !has_extra_metadata
            && !*user_pinned)
    }

    fn merge_speech_taint_windows(&mut self) {
        if self.speech_taint_windows.len() <= 1 {
            return;
        }
        self.speech_taint_windows
            .sort_unstable_by_key(|w| (w.start_ms, w.drop_until_ms));
        let mut merged: Vec<SpeechTaintWindow> =
            Vec::with_capacity(self.speech_taint_windows.len());
        for w in self.speech_taint_windows.drain(..) {
            if let Some(last) = merged.last_mut()
                && w.start_ms <= last.drop_until_ms.saturating_add(1)
            {
                last.drop_until_ms = last.drop_until_ms.max(w.drop_until_ms);
                last.hard_end_ms = last.hard_end_ms.max(w.hard_end_ms);
            } else {
                merged.push(w);
            }
        }
        if merged.len() > MAX_SPEECH_TAINT_WINDOWS {
            let excess = merged.len() - MAX_SPEECH_TAINT_WINDOWS;
            merged.drain(..excess);
        }
        self.speech_taint_windows = merged;
    }

    fn record_speech_taint(&mut self, start_ms: i64, trigger_end_ms: i64) -> (i64, i64) {
        let hard_end = trigger_end_ms.saturating_add(SPEECH_FORWARD_DROP_MAX_MS);
        let drop_until = trigger_end_ms
            .saturating_add(UTTERANCE_GAP_MS - 1)
            .min(hard_end);
        self.speech_taint_windows.push(SpeechTaintWindow {
            start_ms,
            drop_until_ms: drop_until,
            hard_end_ms: hard_end,
        });
        self.merge_speech_taint_windows();
        (start_ms, hard_end)
    }

    fn extend_speech_taint_window(&mut self, start_ms: i64, drop_until_ms: i64, hard_end_ms: i64) {
        self.speech_taint_windows.push(SpeechTaintWindow {
            start_ms,
            drop_until_ms: drop_until_ms.min(hard_end_ms),
            hard_end_ms,
        });
        self.merge_speech_taint_windows();
    }

    fn speech_taint_drop_until(&self, start_ms: i64, end_ms: i64) -> Option<i64> {
        self.speech_taint_windows
            .iter()
            .filter(|w| end_ms >= w.start_ms && start_ms <= w.drop_until_ms)
            .map(|w| w.drop_until_ms)
            .max()
    }

    /// Checks whether `[word_start, word_end]` overlaps any active spoken-secret continuation
    /// window and, if so, chains `drop_until_ms` forward within the window's `hard_end_ms`.
    /// Returns `Some((win_start_ms, win_hard_end_ms, extended))`.
    fn match_and_extend_speech_taint(
        &mut self,
        word_start: i64,
        word_end: i64,
    ) -> Option<(i64, i64, bool)> {
        let mut matched: Option<(i64, i64, bool)> = None;
        for win in &mut self.speech_taint_windows {
            if word_end >= win.start_ms && word_start <= win.drop_until_ms {
                let candidate_until = word_end
                    .saturating_add(UTTERANCE_GAP_MS - 1)
                    .min(win.hard_end_ms);
                let extended = candidate_until > win.drop_until_ms;
                if extended {
                    win.drop_until_ms = candidate_until;
                }
                matched = Some(match matched {
                    None => (win.start_ms, win.hard_end_ms, extended),
                    Some((s, h, ext)) => {
                        (s.min(win.start_ms), h.max(win.hard_end_ms), ext || extended)
                    }
                });
            }
        }
        if matched.is_some_and(|(_, _, ext)| ext) {
            self.merge_speech_taint_windows();
        }
        matched
    }

    /// When a late revision (e.g. Pass 2) triggers or extends a spoken secret whose continuation
    /// words already arrived in Pass 1 (in holdback, retry_batch, or hot.db), chains forward
    /// across contiguous `< UTTERANCE_GAP_MS` words up to `hard_end_ms` and scrubs them.
    fn purge_forward_speech_continuation(
        &mut self,
        start_ms: i64,
        anchor_end_ms: i64,
        hard_end_ms: i64,
        store_tainted_through: Option<i64>,
    ) -> Result<(), String> {
        if self.max_word_end_ms <= anchor_end_ms {
            return Ok(());
        }
        let mut candidates: Vec<(i64, i64, bool)> = Vec::new();
        for (s, e) in self.holdback.word_spans_in(start_ms, hard_end_ms) {
            candidates.push((s, e, false));
        }
        for item in &self.retry_batch {
            if let PendingItem::Word(w) = item {
                let s = w.start_ms;
                let e = w.end_ms.max(w.start_ms);
                if e >= start_ms && s <= hard_end_ms {
                    candidates.push((s, e, false));
                }
            }
        }
        let need_store_scan = store_tainted_through
            .map_or(self.max_committed_word_end_ms >= start_ms, |t| {
                self.max_committed_word_end_ms > t
            });
        if need_store_scan {
            for (s, e) in self.retry_busy(|| self.store.word_spans_in(start_ms, hard_end_ms))? {
                candidates.push((s, e.max(s), true));
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        candidates.sort_unstable_by_key(|&(s, e, _)| (s, e));

        let mut drop_until = self
            .speech_taint_drop_until(start_ms, anchor_end_ms)
            .unwrap_or_else(|| {
                anchor_end_ms
                    .saturating_add(UTTERANCE_GAP_MS - 1)
                    .min(hard_end_ms)
            });
        let mut max_buffered_end: Option<i64> = None;
        let mut max_committed_end: Option<i64> = None;
        for (s, e, is_committed) in candidates {
            if e >= start_ms && s <= drop_until {
                let next_until = e.saturating_add(UTTERANCE_GAP_MS - 1).min(hard_end_ms);
                if next_until > drop_until {
                    drop_until = next_until;
                }
                if is_committed {
                    max_committed_end = Some(max_committed_end.map_or(e, |cur| cur.max(e)));
                } else {
                    max_buffered_end = Some(max_buffered_end.map_or(e, |cur| cur.max(e)));
                }
            }
        }
        self.extend_speech_taint_window(start_ms, drop_until, hard_end_ms);
        if let Some(buf_end) = max_buffered_end {
            self.holdback.purge_words_range(start_ms, buf_end);
            purge_retry_batch_words(&mut self.retry_batch, start_ms, buf_end);
            self.rolling_provisional.purge_range(start_ms, drop_until);
            self.rolling_settled.purge_range(start_ms, drop_until);
        }
        if let Some(comm_end) = max_committed_end
            && store_tainted_through.is_none_or(|t| comm_end > t)
        {
            // The forward window covers speech only. A late speech correction
            // must not erase unrelated clicks or photos taken after the block.
            purge_retry_batch_words(&mut self.retry_batch, start_ms, comm_end);
            self.rolling_provisional.purge_range(start_ms, drop_until);
            self.rolling_settled.purge_range(start_ms, drop_until);
            self.retry_busy(|| self.store.remove_speech_and_summaries(start_ms, comm_end))?;
        }
        Ok(())
    }

    fn purge_retry_batch(&mut self, t0_ms: i64, t1_ms: i64) {
        self.retry_batch.retain(|item| {
            let (s, e) = item.span_ms();
            e < t0_ms || s > t1_ms
        });
    }

    fn retry_busy<T>(&mut self, mut op: impl FnMut() -> Result<T, String>) -> Result<T, String> {
        let mut attempt = 0usize;
        loop {
            match op() {
                Ok(v) => return Ok(v),
                Err(e) if is_busy_error(&e) && attempt < MAX_BUSY_RETRIES => {
                    attempt += 1;
                    self.stats.busy_retries += 1;
                    std::thread::sleep(Duration::from_millis(20 * attempt as u64));
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Enforces `BoundedSessionState` (`session start|stop|status`, 2h hard cap, `--allow-apps`)
    /// located under `root`.
    pub fn with_session_root(mut self, root: PathBuf) -> Self {
        self.session_root = Some(root);
        self
    }

    /// Claim a waiting draft once, after desktop consent and before acknowledging the pipe.
    pub fn begin_desktop(&mut self, remaining_secs: u64) -> Result<Option<String>, String> {
        if remaining_secs == 0 || remaining_secs > super::session::MAX_SESSION_DURATION_SECS {
            return Err("session_not_active".into());
        }
        self.terminal_session = self.load_active_session()?.map(|s| s.session_id);
        self.claim_capture()?;
        self.session_mono_cap
            .get_or_insert((Instant::now(), Duration::from_secs(remaining_secs)));
        Ok(self.terminal_session.clone())
    }

    fn claim_capture(&mut self) -> Result<(), String> {
        let store = self.store;
        self.capture_lock = Some(self.retry_busy(|| {
            store.write_batch(|| {
                if store.meta()?.status != "waiting_for_person" {
                    return Err("not_waiting".into());
                }
                let guard = store.try_capture_lock()?.ok_or("capture_busy")?;
                store.update_status("active")?;
                Ok(guard)
            })
        })?);
        Ok(())
    }

    fn refresh_session_state(&mut self) -> Result<Option<&BoundedSessionState>, String> {
        let Some(ref root) = self.session_root else {
            return Ok(None);
        };
        let state_path = root.join("session-state.json");
        let mtime = std::fs::symlink_metadata(&state_path)
            .and_then(|m| m.modified())
            .ok();
        let needs_reload = match &self.session_cache {
            Some((cached_mtime, _)) => *cached_mtime != mtime,
            None => true,
        };
        if needs_reload {
            let loaded = load_state(root)?;
            self.session_cache = Some((mtime, loaded));
        }
        Ok(self.session_cache.as_ref().and_then(|(_, s)| s.as_ref()))
    }

    fn monotonic_cap_expired(&self) -> bool {
        self.session_mono_cap
            .is_some_and(|(started, budget)| started.elapsed() >= budget)
    }

    fn load_active_session(&mut self) -> Result<Option<BoundedSessionState>, String> {
        if self.session_root.is_none() {
            return Ok(None);
        }
        if self.monotonic_cap_expired() {
            return Err("session_not_active".into());
        }
        let now = now_wall_ms();
        let mono = now_mono_ms();
        let state = self.refresh_session_state()?.cloned();
        match state {
            Some(s)
                if s.active
                    && !s.paused
                    && session_remaining_ms(&s, now, mono) > 0
                    && self
                        .terminal_session
                        .as_ref()
                        .is_none_or(|id| *id == s.session_id) =>
            {
                if self.session_mono_cap.is_none() {
                    let rem_ms = session_remaining_ms(&s, now, mono) as u64;
                    self.session_mono_cap = Some((Instant::now(), Duration::from_millis(rem_ms)));
                }
                Ok(Some(s))
            }
            _ => Err("session_not_active".into()),
        }
    }

    fn check_session_app(&mut self, app: &str, bundle: &str) -> Result<bool, String> {
        if self.session_root.is_none() {
            return Ok(true);
        }
        if self.monotonic_cap_expired() {
            return Ok(false);
        }
        let Some(state) = self.refresh_session_state()?.cloned() else {
            return Ok(false);
        };
        let now = now_wall_ms();
        let mono = now_mono_ms();
        if self
            .terminal_session
            .as_ref()
            .is_some_and(|id| *id != state.session_id)
        {
            return Ok(false);
        }
        Ok(app_allowed_with_mono(&state, app, now, mono)
            || (!bundle.is_empty() && app_allowed_with_mono(&state, bundle, now, mono)))
    }

    pub fn run_stream<R: BufRead>(&mut self, mut reader: R) -> Result<RecordStats, String> {
        if self.session_root.is_some() && self.capture_lock.is_none() {
            self.terminal_session = self.load_active_session()?.map(|s| s.session_id);
            self.claim_capture()?;
        }
        let mut line = Zeroizing::new(Vec::new());
        let mut fatal_err: Option<String> = None;
        loop {
            line.zeroize();
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                Ok(LineRead::Eof) => break,
                Ok(LineRead::Oversize) => {
                    self.stats.lines_read += 1;
                    self.stats.malformed_lines += 1;
                    continue;
                }
                Ok(LineRead::Ok) => {
                    self.stats.lines_read += 1;
                    if line.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    match self.process_line(&line) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(e) => {
                            fatal_err = Some(e);
                            break;
                        }
                    }
                }
                Err(e) => {
                    fatal_err = Some(e);
                    break;
                }
            }
        }
        line.zeroize();
        self.clear_rolling_utterance();
        self.ring.clear();
        self.clear_click_tracking();

        if fatal_err.is_none() && !self.stats.stopped {
            fatal_err = self.drain_recording(None).err();
        }
        if fatal_err.is_some() {
            // Save what we can, but do not publish an incomplete review as stopped.
            let remaining = self.holdback.drain_all();
            let _ = self.commit_items(remaining, true);
            let _ = self.retry_busy(|| self.store.update_status("error"));
        }
        self.capture_lock = None;
        self.stats.keystroke_rejects += self.holdback.keystroke_rejects;
        self.stats.secret_drops += self.holdback.secret_drops;
        match fatal_err {
            Some(err) => Err(err),
            None => Ok(self.stats.clone()),
        }
    }

    fn process_line(&mut self, raw: &[u8]) -> Result<bool, String> {
        let Ok(msg) = serde_json::from_slice::<WireMessage>(raw) else {
            self.stats.malformed_lines += 1;
            return Ok(false);
        };
        // A stopped walkthrough cannot be restarted by a queued resume. Still accept
        // taints and stop so a late privacy signal can purge the holdback.
        if self.capture_lock.is_some()
            && !matches!(msg, WireMessage::Taint(_) | WireMessage::Stop { .. })
            && (self.monotonic_cap_expired()
                || self.load_active_session().is_err()
                || !self.retry_busy(|| self.store.capture_live())?)
        {
            self.stats.paused_drops += 1;
            return Ok(false);
        }
        match msg {
            WireMessage::Pause {} => self.handle_pause()?,
            WireMessage::Resume {} => self.handle_resume()?,
            WireMessage::Stop { ts_ms } => {
                self.drain_recording(ts_ms)?;
                self.stats.stopped = true;
                return Ok(true);
            }
            WireMessage::Taint(taint) => self.handle_taint(taint)?,
            WireMessage::Pin { ts_ms, frame_seq } => self.handle_pin(ts_ms, frame_seq)?,
            WireMessage::Frame(frame) => self.handle_frame(*frame)?,
            WireMessage::Event(ev) => self.handle_event(ev)?,
            WireMessage::TranscriptWord(word) => self.handle_word(word)?,
        }
        Ok(false)
    }

    fn handle_pause(&mut self) -> Result<(), String> {
        self.paused = true;
        self.ring.clear();
        self.clear_click_tracking();
        self.clear_rolling_utterance();
        self.set_capture_status("paused")
    }

    fn handle_resume(&mut self) -> Result<(), String> {
        self.paused = false;
        self.set_capture_status("active")
    }

    fn set_capture_status(&mut self, status: &str) -> Result<(), String> {
        let store = self.store;
        let claimed = self.capture_lock.is_some();
        self.retry_busy(|| {
            store.write_batch(|| {
                if claimed && !store.capture_live()? {
                    return Ok(());
                }
                store.update_status(status)
            })
        })
    }

    fn drain_recording(&mut self, ts_ms: Option<i64>) -> Result<(), String> {
        let remaining = self.holdback.drain_all();
        self.commit_items(remaining, true)?;
        let stop_ts = ts_ms.unwrap_or_else(|| self.last_ts_ms.max(now_wall_ms()));
        self.retry_busy(|| segment::segment_and_align(self.store))?;
        self.retry_busy(|| self.store.set_stopped(stop_ts))
    }

    fn handle_taint(&mut self, taint: TaintMsg) -> Result<(), String> {
        self.stats.taint_events += 1;
        if taint.reason == "user_removed" && taint.window_ms == 0 {
            // This is a filmstrip edit, never a request to cut the transcript.
            let ts = taint.ts_ms;
            self.holdback.omit_picture(ts);
            self.retry_batch
                .retain(|item| !matches!(item, PendingItem::Frame(f) if f.ts_ms == ts));
            self.ring.purge_range(ts, ts);
            self.detector.purge_range(ts, ts);
            self.retained_frames.retain(|r| r.ts_ms != ts);
            self.synthetic_before_clicks.retain(|s| s.ts_ms != ts);
            return self.retry_busy(|| self.store.omit_pictures_at(ts));
        }
        let out = self
            .holdback
            .taint(taint.ts_ms, taint.window_ms, &taint.reason);
        self.purge_retry_batch(out.t0_ms, out.t1_ms);
        self.ring.purge_range(out.t0_ms, out.t1_ms);
        self.detector.purge_range(out.t0_ms, out.t1_ms);
        self.purge_click_tracking(out.t0_ms, out.t1_ms);
        self.rolling_provisional.purge_range(out.t0_ms, out.t1_ms);
        self.rolling_settled.purge_range(out.t0_ms, out.t1_ms);
        self.retry_busy(|| self.store.taint_range(out.t0_ms, out.t1_ms))
    }

    fn handle_pin(&mut self, ts_ms: Option<i64>, frame_seq: Option<i64>) -> Result<(), String> {
        if let Some(seq) = frame_seq {
            let _ = self.retry_busy(|| self.store.pin_frame(seq))?;
        } else if let Some(ts) = ts_ms
            && !self.holdback.pin_near(ts)
            && !pin_near_batch(&mut self.retry_batch, ts)
        {
            let _ = self.retry_busy(|| self.store.pin_nearest_frame(ts))?;
        }
        Ok(())
    }

    fn drop_for_ocr_secret(&mut self, ts_ms: i64) -> Result<(), String> {
        self.stats.secret_drops += 1;
        self.handle_taint(TaintMsg {
            ts_ms,
            window_ms: default_taint_window(),
            reason: "ocr_secret".to_owned(),
        })
    }

    fn handle_frame(&mut self, mut msg: FrameMsg) -> Result<(), String> {
        let ts_ms = msg.ts_ms;
        if self.paused || !self.check_session_app(&msg.app, &msg.bundle)? {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        if msg.trigger.len() > MAX_META_FIELD_BYTES
            || msg.app.len() > MAX_META_FIELD_BYTES
            || msg.bundle.len() > MAX_META_FIELD_BYTES
            || msg.window_title.len() > MAX_META_FIELD_BYTES
            || msg.url.len() > MAX_META_FIELD_BYTES
            || msg.ax_diff.len() > MAX_DETAIL_FIELD_BYTES
            || msg
                .ocr_text
                .as_deref()
                .is_some_and(|ocr| ocr.len() > crate::appshot::ocr::MAX_OCR_WIRE_TEXT_BYTES)
        {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        let mut dirty_raw = Zeroizing::new(
            msg.dirty_rect
                .take()
                .map(|v| v.to_string())
                .unwrap_or_default(),
        );
        if dirty_raw.len() > MAX_DETAIL_FIELD_BYTES {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        if crate::appshot::redact::check_window_exclusion_with_app(
            &msg.bundle,
            &msg.app,
            &msg.window_title,
            false,
        )
        .is_some()
        {
            self.stats.secret_drops += 1;
            return Ok(());
        }
        self.last_ts_ms = self.last_ts_ms.max(ts_ms);
        if [
            &msg.trigger,
            &msg.window_title,
            &msg.url,
            &msg.ax_diff,
            &msg.app,
            &msg.bundle,
            &dirty_raw,
        ]
        .iter()
        .any(|text| super::contains_sensitive_text(text))
        {
            self.stats.secret_drops += 1;
            return Ok(());
        }
        let folded_ocr = if let Some(raw_ocr) = msg.ocr_text.as_deref() {
            // Security Invariant #3: fail-closed secret scan on raw OCR text (per-line,
            // newline/space/tight joins, and 2..=4 line sliding windows) BEFORE any junk
            // filtering or folding. If OCR sees any secret, drop the ENTIRE frame.
            match crate::appshot::ocr::scan_text_for_secrets(raw_ocr) {
                Ok(()) => {}
                Err(r) if r.code == "secret_detected" => {
                    return self.drop_for_ocr_secret(ts_ms);
                }
                Err(_) => {
                    self.stats.oversize_drops += 1;
                    return Ok(());
                }
            }
            let cleaned_owned: Option<Zeroizing<String>> = if raw_ocr.as_bytes().contains(&0) {
                let stripped = Zeroizing::new(raw_ocr.replace('\0', ""));
                match crate::appshot::ocr::scan_text_for_secrets(&stripped) {
                    Ok(()) => {}
                    Err(r) if r.code == "secret_detected" => {
                        return self.drop_for_ocr_secret(ts_ms);
                    }
                    Err(_) => {
                        self.stats.oversize_drops += 1;
                        return Ok(());
                    }
                }
                Some(stripped)
            } else {
                None
            };
            let ocr_source = cleaned_owned.as_deref().map_or(raw_ocr, String::as_str);
            if super::contains_split_token(ocr_source, 6) {
                return self.drop_for_ocr_secret(ts_ms);
            }
            if ocr_source.trim().is_empty() {
                None
            } else {
                let ocr_lines: Vec<crate::appshot::OcrLine> = ocr_source
                    .lines()
                    .map(|line| crate::appshot::OcrLine {
                        t: line.to_owned(),
                        c: 1.0,
                    })
                    .collect();
                match crate::appshot::ocr::process_ocr_lines(&ocr_lines, &msg.ax_diff) {
                    Ok(filtered) => filtered,
                    Err(r) if r.code == "secret_detected" => {
                        return self.drop_for_ocr_secret(ts_ms);
                    }
                    Err(_) => {
                        self.stats.oversize_drops += 1;
                        return Ok(());
                    }
                }
            }
        } else {
            None
        };
        let ax_diff = Zeroizing::new(if let Some(ocr) = folded_ocr {
            if crate::appshot::ocr::scan_text_for_secrets(&ocr).is_err() {
                return self.drop_for_ocr_secret(ts_ms);
            }
            crate::appshot::combine_ax_and_ocr(&msg.ax_diff, Some(ocr.as_str()))
        } else {
            std::mem::take(&mut msg.ax_diff)
        });
        if super::contains_split_token(&ax_diff, 6)
            || crate::appshot::ocr::scan_text_for_secrets(&ax_diff).is_err()
        {
            return self.drop_for_ocr_secret(ts_ms);
        }
        if self.holdback.excludes_picture(ts_ms) {
            self.holdback.record_taint_drop();
            return self.flush_ready(ts_ms);
        }
        let Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            raw_png,
        }) = decode_frame_payload(&msg.png_b64)
        else {
            self.stats.malformed_lines += 1;
            return Ok(());
        };
        let trigger = std::mem::take(&mut msg.trigger);
        let app = std::mem::take(&mut msg.app);
        let bundle = std::mem::take(&mut msg.bundle);
        let window_title = std::mem::take(&mut msg.window_title);
        let url = std::mem::take(&mut msg.url);
        let sig = compute_signature(&rgba, w, h);
        let is_click_trigger = matches!(
            trigger.as_str(),
            "click" | "before_click" | "after_click" | "pin" | "dwell"
        );
        let decision = self.detector.evaluate(
            ts_ms,
            sig.clone(),
            w,
            h,
            msg.ax_delta,
            msg.force_keep || msg.user_pinned || is_click_trigger,
        );
        if !decision.should_keep() {
            // Still refresh pre-click ring with compressed PNG bytes so an upcoming click
            // has the freshest dropped frame without holding raw RGBA or cloning kept frames.
            let frame_scope = FrameScope::from_parts(&app, &bundle, &window_title, &url);
            let ring_frame = PngRingFrame {
                ts_ms,
                width: w,
                height: h,
                app,
                bundle,
                window_title,
                url,
                png: raw_png,
                sig,
            };
            let clicks = &self.recent_clicks;
            let focus = &self.recent_focus;
            self.ring.push_coalesced(ring_frame, |existing, incoming| {
                let lo = existing.ts_ms.min(incoming.ts_ms);
                let hi = existing.ts_ms.max(incoming.ts_ms);
                let boundary = clicks.iter().any(|c| c.ts_ms > lo && c.ts_ms <= hi)
                    || focus.iter().any(|&fts| fts > lo && fts <= hi);
                !boundary
                    && FrameScope::from_parts(
                        &existing.app,
                        &existing.bundle,
                        &existing.window_title,
                        &existing.url,
                    )
                    .exact_eq(&frame_scope)
            });
            self.stats.frames_dropped_visual += 1;
            return self.flush_ready(ts_ms);
        }

        let png_bytes =
            if raw_png.len() <= MAX_PNG_BYTES && crate::appshot::is_stripped_png(&raw_png) {
                raw_png
            } else {
                let Ok(encoded) = encode_stripped_png(&rgba, w, h) else {
                    self.stats.malformed_lines += 1;
                    return Ok(());
                };
                encoded
            };

        let frame_scope = FrameScope::from_parts(&app, &bundle, &window_title, &url);
        let mut user_pinned = msg.user_pinned;
        if trigger == "before_click" {
            let should_keep = self.reconcile_explicit_before_click(
                ts_ms,
                &frame_scope,
                !ax_diff.is_empty(),
                &mut user_pinned,
            );
            if !should_keep {
                return self.flush_ready(ts_ms);
            }
        } else if matches!(trigger.as_str(), "click" | "after_click") {
            self.enqueue_before_click(ts_ms, w, h, &frame_scope, msg.cursor_x, msg.cursor_y);
        }

        let crop_png = extract_crop(&rgba, w, h, msg.cursor_x, msg.cursor_y);
        let dirty_rect_json = if !dirty_raw.is_empty() {
            std::mem::take(&mut *dirty_raw)
        } else if let super::detector::DetectDecision::Keep {
            dirty_rect: Some(rect),
            ..
        } = decision
        {
            serde_json::to_string(&rect).unwrap_or_else(|_| "{}".to_owned())
        } else {
            "{}".to_owned()
        };

        let is_before_click = trigger == "before_click";
        let pushed = self.holdback.push_frame(PendingFrame {
            ts_ms,
            trigger,
            app,
            bundle,
            window_title,
            url,
            cursor_x: msg.cursor_x,
            cursor_y: msg.cursor_y,
            dirty_rect_json,
            width: w,
            height: h,
            png_bytes,
            crop_png_bytes: crop_png,
            signature: sig,
            ax_diff,
            user_pinned,
        });
        if matches!(pushed, Ok(true)) {
            self.record_retained_frame(ts_ms, frame_scope, is_before_click, false);
        }
        self.flush_ready(ts_ms)
    }

    /// Pairs a click/after_click frame with a dropped pre-click ring frame + 512x512 crop when
    /// available, respecting the actual click event boundary, window/app scope, dimensions, and
    /// already-retained frames without cloning kept full-res PNGs.
    fn enqueue_before_click(
        &mut self,
        frame_ts_ms: i64,
        frame_w: u32,
        frame_h: u32,
        frame_scope: &FrameScope,
        msg_cursor_x: Option<i32>,
        msg_cursor_y: Option<i32>,
    ) {
        let matched_click_idx = self.find_matching_click(frame_ts_ms, frame_scope);
        let (boundary_ts_ms, mut target_scope, event_cursor, click_ts_opt) =
            if let Some(idx) = matched_click_idx {
                if self.recent_clicks[idx].before_satisfied {
                    return;
                }
                let click = &self.recent_clicks[idx];
                (
                    click.ts_ms,
                    click.scope.clone(),
                    click.x.zip(click.y),
                    Some(click.ts_ms),
                )
            } else {
                (frame_ts_ms, frame_scope.clone(), None, None)
            };

        // Enrich missing window/url on a same-timestamp click event from the click frame itself
        // (keeps compatibility with CLI pipes whose click event omits window_title/url while
        // preserving pre-click title on retitled `after_click` frames).
        if matched_click_idx.is_some() && boundary_ts_ms == frame_ts_ms {
            if target_scope.window_title.trim().is_empty()
                && !frame_scope.window_title.trim().is_empty()
            {
                target_scope.window_title = frame_scope.window_title.clone();
            }
            if target_scope.url.trim().is_empty() && !frame_scope.url.trim().is_empty() {
                target_scope.url = frame_scope.url.clone();
            }
        }

        if self.has_retained_before_click(boundary_ts_ms, &target_scope) {
            if let Some(idx) = matched_click_idx {
                self.recent_clicks[idx].before_satisfied = true;
            }
            return;
        }

        let prev_click_ts = self.prev_click_strict(boundary_ts_ms);
        let prev_focus_ts = self.prev_focus_inclusive(boundary_ts_ms);
        let mut min_ring_ts = boundary_ts_ms.saturating_sub(RING_BEFORE_CLICK_MAX_AGE_MS);
        if let Some(pc) = prev_click_ts {
            min_ring_ts = min_ring_ts.max(pc);
        }
        if let Some(pf) = prev_focus_ts {
            min_ring_ts = min_ring_ts.max(pf);
        }

        let latest_retained_before = self
            .retained_frames
            .iter()
            .filter(|r| {
                r.ts_ms >= min_ring_ts
                    && r.ts_ms < boundary_ts_ms
                    && r.scope.matches_window(&target_scope)
            })
            .map(|r| r.ts_ms)
            .max();

        let holdback = &self.holdback;
        let Some(mut prev) = self.ring.take_before_click(|slot| {
            slot.ts_ms < boundary_ts_ms
                && slot.ts_ms >= min_ring_ts
                && latest_retained_before.is_none_or(|rt| slot.ts_ms > rt)
                && !holdback.is_span_tainted(slot.ts_ms, slot.ts_ms)
                && FrameScope::from_parts(&slot.app, &slot.bundle, &slot.window_title, &slot.url)
                    .matches_window(&target_scope)
        }) else {
            return;
        };

        let dims_match = prev.width == frame_w && prev.height == frame_h;
        let raw_cursor = if dims_match {
            event_cursor.or_else(|| msg_cursor_x.zip(msg_cursor_y))
        } else {
            None
        };
        let crop_cursor = raw_cursor.filter(|&(cx, cy)| {
            cx >= 0
                && cy >= 0
                && u32::try_from(cx).is_ok_and(|x| x < prev.width)
                && u32::try_from(cy).is_ok_and(|y| y < prev.height)
        });
        let (before_cx, before_cy) = match crop_cursor {
            Some((cx, cy)) => (Some(cx), Some(cy)),
            None => (None, None),
        };

        let prev_ts_ms = prev.ts_ms;
        let prev_width = prev.width;
        let prev_height = prev.height;
        let prev_sig = prev.sig.clone();
        let prev_raw_png = prev.take_png();
        let (prev_app, prev_bundle, prev_title, prev_url) = prev.take_metadata();
        let prev_scope = FrameScope::from_parts(&prev_app, &prev_bundle, &prev_title, &prev_url);

        let stripped_ok =
            prev_raw_png.len() <= MAX_PNG_BYTES && crate::appshot::is_stripped_png(&prev_raw_png);
        let (before_png, before_crop) = if stripped_ok && before_cx.is_none() {
            (prev_raw_png, None)
        } else {
            let Ok((w, h, rgba)) = decode_png_rgba(&prev_raw_png) else {
                return;
            };
            let png_bytes = if stripped_ok {
                prev_raw_png
            } else {
                let Ok(clean) = encode_stripped_png(&rgba, w, h) else {
                    return;
                };
                clean
            };
            let crop = extract_crop(&rgba, w, h, before_cx, before_cy);
            (png_bytes, crop)
        };

        let pushed = self.holdback.push_frame(PendingFrame {
            ts_ms: prev_ts_ms,
            trigger: "before_click".to_owned(),
            app: prev_app,
            bundle: prev_bundle,
            window_title: prev_title,
            url: prev_url,
            cursor_x: before_cx,
            cursor_y: before_cy,
            dirty_rect_json: "{}".to_owned(),
            width: prev_width,
            height: prev_height,
            png_bytes: before_png,
            crop_png_bytes: before_crop,
            signature: prev_sig,
            ax_diff: Zeroizing::new(String::new()),
            user_pinned: false,
        });
        if matches!(pushed, Ok(true)) {
            if let Some(idx) = matched_click_idx {
                self.recent_clicks[idx].before_satisfied = true;
            }
            self.record_retained_frame(prev_ts_ms, prev_scope.clone(), true, true);
            self.record_synthetic_before_click(prev_ts_ms, click_ts_opt, prev_scope);
        }
    }

    fn handle_event(&mut self, mut msg: EventMsg) -> Result<(), String> {
        if msg.kind.len() > MAX_META_FIELD_BYTES {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        if is_keystroke_event(&msg.kind) {
            self.stats.keystroke_rejects += 1;
            return Ok(());
        }
        if self.paused || !self.check_session_app(&msg.app, &msg.bundle)? {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        if msg.app.len() > MAX_META_FIELD_BYTES
            || msg.bundle.len() > MAX_META_FIELD_BYTES
            || msg.window_title.len() > MAX_META_FIELD_BYTES
            || msg.url.len() > MAX_META_FIELD_BYTES
        {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        let detail_json = Zeroizing::new(
            msg.detail
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "{}".to_owned()),
        );
        if detail_json.len() > MAX_DETAIL_FIELD_BYTES {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        if msg
            .detail
            .as_ref()
            .is_some_and(super::review::event_detail_is_sensitive)
            || crate::appshot::redact::check_window_exclusion_with_app(
                &msg.bundle,
                &msg.app,
                &msg.window_title,
                false,
            )
            .is_some()
        {
            self.stats.secret_drops += 1;
            return Ok(());
        }
        let ev_ts_ms = msg.ts_ms;
        let ev_is_click = is_click_event_kind(&msg.kind);
        let ev_is_focus = is_focus_event_kind(&msg.kind);
        let ev_x = msg.x;
        let ev_y = msg.y;
        let ev_scope = ev_is_click
            .then(|| FrameScope::from_parts(&msg.app, &msg.bundle, &msg.window_title, &msg.url));
        self.last_ts_ms = self.last_ts_ms.max(ev_ts_ms);
        let pushed = self.holdback.push_event(PendingEvent {
            ts_ms: ev_ts_ms,
            kind: std::mem::take(&mut msg.kind),
            app: std::mem::take(&mut msg.app),
            bundle: std::mem::take(&mut msg.bundle),
            window_title: std::mem::take(&mut msg.window_title),
            url: std::mem::take(&mut msg.url),
            x: ev_x,
            y: ev_y,
            detail_json,
        });
        if matches!(pushed, Ok(true)) {
            if let Some(scope) = ev_scope {
                self.record_tracked_click(ev_ts_ms, scope, ev_x, ev_y);
            } else if ev_is_focus {
                self.record_tracked_focus(ev_ts_ms);
            }
        }
        self.flush_ready(ev_ts_ms)
    }

    fn handle_word(&mut self, mut msg: TranscriptWordMsg) -> Result<(), String> {
        if self.paused || self.load_active_session().is_err() {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        if msg.word.len() > MAX_META_FIELD_BYTES {
            self.stats.oversize_drops += 1;
            return Ok(());
        }
        let word_start = msg.start_ms;
        let word_end = msg.end_ms.max(msg.start_ms);
        self.last_ts_ms = self.last_ts_ms.max(word_end);

        let in_explicit_taint = self.holdback.is_span_tainted(word_start, word_end);
        let speech_taint_match = self.match_and_extend_speech_taint(word_start, word_end);
        let single_word_secret = word_has_direct_secret(&msg.word);

        if (in_explicit_taint || speech_taint_match.is_some()) && !single_word_secret {
            if let Some((win_start, win_hard_end, extended)) = speech_taint_match {
                self.stats.secret_drops += 1;
                if extended && self.max_word_end_ms > word_end {
                    self.purge_forward_speech_continuation(
                        win_start,
                        word_end,
                        win_hard_end,
                        None,
                    )?;
                }
            } else {
                self.holdback.record_taint_drop();
            }
            return self.flush_ready(word_end);
        }

        let is_settled = msg.pass >= 2;
        let rolling = if is_settled {
            &mut self.rolling_settled
        } else {
            &mut self.rolling_provisional
        };
        let contiguous_retro_start = if !rolling.is_empty()
            && word_start.saturating_sub(rolling.end_ms) < UTTERANCE_GAP_MS
            && rolling.start_ms.saturating_sub(word_end) < UTTERANCE_GAP_MS
        {
            rolling.retro_start_ms(word_start)
        } else {
            word_start
        };
        if !in_explicit_taint && speech_taint_match.is_none() {
            rolling.push(word_start, word_end, &msg.word);
        }

        // Screen individual word, bounded space-joined sliding window, whitespace-collapsed
        // window, and all word-bounded tight suffixes in O(1) time per word.
        let secret_hit = single_word_secret || rolling.has_secret(&msg.word);
        if secret_hit {
            self.stats.secret_drops += 1;
            let retro_start = if in_explicit_taint || speech_taint_match.is_some() {
                contiguous_retro_start
            } else {
                rolling.retro_start_ms(word_start)
            };
            let win = word_end
                .saturating_sub(retro_start)
                .min(MAX_ROLLING_WINDOW_MS);
            let out = self.holdback.taint(word_end, win, "transcript_secret");
            self.purge_retry_batch(out.t0_ms, out.t1_ms);
            self.ring.purge_range(out.t0_ms, out.t1_ms);
            self.detector.purge_range(out.t0_ms, out.t1_ms);
            self.purge_click_tracking(out.t0_ms, out.t1_ms);
            self.retry_busy(|| self.store.taint_range(out.t0_ms, out.t1_ms))?;

            let (_, hard_end) = self.record_speech_taint(out.t0_ms, out.t1_ms);
            self.rolling_provisional.purge_range(out.t0_ms, hard_end);
            self.rolling_settled.purge_range(out.t0_ms, hard_end);
            if self.max_word_end_ms > out.t1_ms {
                self.purge_forward_speech_continuation(
                    out.t0_ms,
                    out.t1_ms,
                    hard_end,
                    Some(out.t1_ms),
                )?;
            }
            return Ok(());
        }

        self.max_word_end_ms = self.max_word_end_ms.max(word_end);
        let conf_bp = (msg.confidence.clamp(0.0, 1.0) * 10_000.0).round() as i64;
        let _ = self.holdback.push_word(PendingWord {
            start_ms: word_start,
            end_ms: word_end,
            word: Zeroizing::new(std::mem::take(&mut msg.word)),
            confidence_bp: conf_bp,
            pass: msg.pass,
        });
        self.flush_ready(word_end)
    }

    fn flush_ready(&mut self, now_ms: i64) -> Result<(), String> {
        let ready = self.holdback.drain_ready(now_ms);
        if !ready.is_empty() || !self.retry_batch.is_empty() {
            self.commit_items(ready, false)?;
        }
        Ok(())
    }

    fn commit_items(&mut self, items: Vec<PendingItem>, force_drain: bool) -> Result<(), String> {
        let mut batch = std::mem::take(&mut self.retry_batch);
        batch.extend(items);
        if batch.is_empty() {
            return Ok(());
        }
        loop {
            let mut frames = 0usize;
            let mut events = 0usize;
            let mut words = 0usize;
            let mut item_errors = 0usize;
            let res = self.store.write_batch(|| {
                for item in &batch {
                    let step = self.store.with_item_savepoint(|| match item {
                        PendingItem::Frame(f) => self
                            .store
                            .insert_frame(&HotFrameInsert {
                                ts_ms: f.ts_ms,
                                trigger: &f.trigger,
                                app: &f.app,
                                bundle: &f.bundle,
                                window_title: &f.window_title,
                                url: &f.url,
                                cursor_x: f.cursor_x,
                                cursor_y: f.cursor_y,
                                dirty_rect_json: &f.dirty_rect_json,
                                width: f.width,
                                height: f.height,
                                png_bytes: &f.png_bytes,
                                crop_png_bytes: f.crop_png_bytes.as_deref().map(Vec::as_slice),
                                signature: &f.signature,
                                ax_diff: &f.ax_diff,
                                user_pinned: f.user_pinned,
                            })
                            .map(|_| ()),
                        PendingItem::Event(e) => self
                            .store
                            .insert_event(&HotEventInsert {
                                ts_ms: e.ts_ms,
                                kind: &e.kind,
                                app: &e.app,
                                bundle: &e.bundle,
                                window_title: &e.window_title,
                                url: &e.url,
                                x: e.x,
                                y: e.y,
                                detail_json: &e.detail_json,
                            })
                            .map(|_| ()),
                        PendingItem::Word(w) => self
                            .store
                            .insert_transcript_word(
                                w.start_ms,
                                w.end_ms,
                                &w.word,
                                w.confidence_bp,
                                w.pass,
                            )
                            .map(|_| ()),
                    });
                    match step {
                        Ok(()) => match item {
                            PendingItem::Frame(_) => frames += 1,
                            PendingItem::Event(_) => events += 1,
                            PendingItem::Word(_) => words += 1,
                        },
                        Err(e) if is_busy_error(&e) => return Err(e),
                        Err(_) => item_errors += 1,
                    }
                }
                Ok(())
            });
            match res {
                Ok(()) => {
                    self.busy_attempts = 0;
                    for item in &batch {
                        if let PendingItem::Word(w) = item {
                            self.max_committed_word_end_ms =
                                self.max_committed_word_end_ms.max(w.end_ms.max(w.start_ms));
                        }
                    }
                    self.stats.frames_accepted += frames;
                    self.stats.events_accepted += events;
                    self.stats.words_accepted += words;
                    self.stats.write_errors += item_errors;
                    return Ok(());
                }
                Err(e) if is_busy_error(&e) && self.busy_attempts < MAX_BUSY_RETRIES => {
                    self.busy_attempts += 1;
                    self.stats.busy_retries += 1;
                    if !force_drain {
                        self.retry_batch = batch;
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(20 * self.busy_attempts as u64));
                }
                Err(e) => {
                    return Err(e);
                }
            }
        }
    }
}

fn purge_retry_batch_words(batch: &mut Vec<PendingItem>, t0_ms: i64, t1_ms: i64) {
    batch.retain(|item| match item {
        PendingItem::Word(w) => {
            let s = w.start_ms;
            let e = w.end_ms.max(w.start_ms);
            e < t0_ms || s > t1_ms
        }
        PendingItem::Frame(_) | PendingItem::Event(_) => true,
    });
}

fn remove_synthetic_before_click_from_batch(
    batch: &mut Vec<PendingItem>,
    ts_ms: i64,
    scope: &FrameScope,
) -> Option<bool> {
    let pos = batch.iter().rposition(|item| match item {
        PendingItem::Frame(f) => {
            f.ts_ms == ts_ms
                && f.trigger == "before_click"
                && f.ax_diff.is_empty()
                && f.app == scope.app
                && f.bundle == scope.bundle
                && f.window_title == scope.window_title
                && f.url == scope.url
        }
        _ => false,
    })?;
    match batch.remove(pos) {
        PendingItem::Frame(f) => Some(f.user_pinned),
        _ => None,
    }
}

fn pin_near_batch(batch: &mut [PendingItem], ts_ms: i64) -> bool {
    let best = batch
        .iter_mut()
        .filter_map(|item| match item {
            PendingItem::Frame(f) => Some(f),
            _ => None,
        })
        .min_by_key(|f| f.ts_ms.abs_diff(ts_ms));
    if let Some(frame) = best
        && frame.ts_ms.abs_diff(ts_ms) <= 2_500
    {
        frame.user_pinned = true;
        return true;
    }
    false
}

fn extract_crop(
    rgba: &[u8],
    width: u32,
    height: u32,
    cursor_x: Option<i32>,
    cursor_y: Option<i32>,
) -> Option<Zeroizing<Vec<u8>>> {
    let (cx, cy) = (cursor_x?, cursor_y?);
    PreClickRing::extract_click_crop(rgba, width, height, cx, cy)
        .ok()
        .map(|(_, p)| p)
}

struct DecodedFrame {
    width: u32,
    height: u32,
    rgba: Zeroizing<Vec<u8>>,
    raw_png: Zeroizing<Vec<u8>>,
}

fn decode_frame_payload(png_b64: &str) -> Result<DecodedFrame, String> {
    let raw_png = base64_decode(png_b64)?;
    let (w, h, rgba) = decode_png_rgba(&raw_png)?;
    Ok(DecodedFrame {
        width: w,
        height: h,
        rgba,
        raw_png,
    })
}

enum LineRead {
    Ok,
    Eof,
    Oversize,
}

/// Reads a single `\n`-terminated line up to `max_bytes` without ever allocating past the cap.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<LineRead, String> {
    let mut oversize = false;
    let mut any = false;
    loop {
        let buf = reader.fill_buf().map_err(|_| "record_stdin_read_failed")?;
        if buf.is_empty() {
            return Ok(if !any {
                LineRead::Eof
            } else if oversize {
                LineRead::Oversize
            } else {
                LineRead::Ok
            });
        }
        any = true;
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if !oversize && out.len() + pos <= max_bytes {
                out.extend_from_slice(&buf[..pos]);
            } else {
                oversize = true;
            }
            reader.consume(pos + 1);
            return Ok(if oversize {
                LineRead::Oversize
            } else {
                LineRead::Ok
            });
        }
        let n = buf.len();
        if !oversize && out.len() + n <= max_bytes {
            out.extend_from_slice(buf);
        } else {
            oversize = true;
            out.zeroize();
        }
        reader.consume(n);
    }
}

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use std::fs::{self, DirBuilder};
    use std::io::Cursor;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    use super::*;
    use crate::onboard::base64_encode;
    use crate::onboard::hot::HotMeta;

    fn temp_store(tag: &str) -> (PathBuf, HotStore) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "fatfish-rec-t33-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .unwrap();
        let key = [0x5Au8; 32];
        let store = HotStore::create(
            &root,
            &key,
            &HotMeta {
                session_uuid: "66666666-6666-4666-8666-666666666666".into(),
                slug: "rec-test".into(),
                mode: "synthetic".into(),
                status: "recording".into(),
                created_at_ms: 1_000,
                hold_until_ms: None,
                repo_root: "/tmp/synthetic".into(),
                initial_guess_json: "{}".into(),
                draft_brief_md: String::new(),
                stopped_at_ms: None,
            },
        )
        .unwrap();
        (root, store)
    }

    #[test]
    fn desktop_consent_is_single_use_and_stops_admitting_media_at_expiry_or_external_stop() {
        for expired in [true, false] {
            let (root, store) = temp_store("desktop");
            store.update_status("waiting_for_person").unwrap();
            let mut recorder = PipeRecorder::new(&store, 0);
            recorder.begin_desktop(1800).unwrap();
            assert!(PipeRecorder::new(&store, 0).begin_desktop(1800).is_err());
            assert!(!root.join("session-state.json").exists());
            if expired {
                recorder.session_mono_cap = Some((Instant::now(), Duration::ZERO));
            } else {
                store.set_stopped(1000).unwrap();
            }
            let stats = recorder
                .run_stream(Cursor::new(
                    br#"{"type":"resume"}
{"type":"event","ts_ms":1200,"kind":"click","app":"Design"}
{"type":"transcript_word","start_ms":1300,"end_ms":1500,"word":"hello"}
{"type":"frame","ts_ms":1800,"app":"Design","png_b64":"AA=="}
{"type":"taint","ts_ms":2000,"window_ms":500,"reason":"secure_field"}
{"type":"stop"}
"#,
                ))
                .unwrap();
            assert_eq!(stats.paused_drops, 4);
            assert_eq!(stats.taint_events, 1);
            assert_eq!(store.meta().unwrap().status, "stopped");
            assert!(store.events(0).unwrap().is_empty());
            assert!(store.transcript_words(0).unwrap().is_empty());
            assert!(store.frames(None, 0).unwrap().is_empty());
            drop(store);
            fs::remove_dir_all(root).unwrap();
        }
    }

    fn make_png(
        w: u32,
        h: u32,
        seed: u8,
        compression: png::Compression,
        add_text: bool,
    ) -> Vec<u8> {
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                rgba[off] = ((x.wrapping_mul(7) + y.wrapping_mul(13)) as u8).wrapping_add(seed);
                rgba[off + 1] = ((x ^ y) as u8).wrapping_add(seed.wrapping_mul(3));
                rgba[off + 2] = seed.wrapping_add((y & 0xFF) as u8);
                rgba[off + 3] = 255;
            }
        }
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(compression);
        if add_text {
            enc.add_text_chunk("Comment".into(), "must-be-stripped-metadata".into())
                .unwrap();
        }
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&rgba).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn stripped_png_passthrough_text_strip_and_static_drop() {
        let (root, store) = temp_store("passthrough");

        // Build a stripped PNG with Best compression so any re-encode with Fast would differ.
        let stripped_png = make_png(128, 96, 17, png::Compression::High, false);
        assert!(crate::appshot::is_stripped_png(&stripped_png));

        // Build a second distinct PNG carrying a tEXt metadata chunk.
        let dirty_png = make_png(128, 96, 140, png::Compression::High, true);
        assert!(!crate::appshot::is_stripped_png(&dirty_png));
        assert!(dirty_png.windows(4).any(|w| w == b"tEXt"));

        // Line 1: stripped PNG -> kept byte-identical.
        // Line 2: identical stripped PNG -> dropped visually (no row added).
        // Line 3: distinct PNG with tEXt -> kept with tEXt stripped.
        let lines = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({
                "type": "frame",
                "ts_ms": 1_000,
                "app": "Code",
                "bundle": "com.microsoft.VSCode",
                "window_title": "editor",
                "png_b64": base64_encode(&stripped_png),
            }),
            serde_json::json!({
                "type": "frame",
                "ts_ms": 1_500,
                "app": "Code",
                "bundle": "com.microsoft.VSCode",
                "window_title": "editor",
                "png_b64": base64_encode(&stripped_png),
            }),
            serde_json::json!({
                "type": "frame",
                "ts_ms": 2_000,
                "app": "Code",
                "bundle": "com.microsoft.VSCode",
                "window_title": "editor2",
                "png_b64": base64_encode(&dirty_png),
            }),
        );

        let mut rec = PipeRecorder::new(&store, 0);
        let stats = rec.run_stream(Cursor::new(lines.as_bytes())).unwrap();
        assert_eq!(stats.frames_accepted, 2);
        assert_eq!(stats.frames_dropped_visual, 1);

        let frames = store.frames(None, 0).unwrap();
        assert_eq!(frames.len(), 2);

        // Frame 1 must be byte-for-byte identical to the stripped input PNG.
        let stored_1 = store.frame_png(frames[0].seq, false).unwrap().unwrap();
        assert_eq!(stored_1.as_slice(), stripped_png.as_slice());

        // Frame 2 must have its tEXt chunk stripped while preserving decoded pixels.
        let stored_2 = store.frame_png(frames[1].seq, false).unwrap().unwrap();
        assert!(crate::appshot::is_stripped_png(&stored_2));
        assert!(!stored_2.windows(4).any(|w| w == b"tEXt"));
        assert!(!stored_2.windows(16).any(|w| w == b"must-be-stripped"));
        assert_eq!(
            decode_png_rgba(&stored_2).unwrap().2.as_slice(),
            decode_png_rgba(&dirty_png).unwrap().2.as_slice()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pre_click_ring_holds_png_and_decodes_crop_on_click() {
        let (root, store) = temp_store("preclick");
        let base_png = make_png(640, 480, 10, png::Compression::High, false);
        let click_png = make_png(640, 480, 200, png::Compression::High, false);
        assert!(crate::appshot::is_stripped_png(&base_png));

        // Frame 1 kept, Frame 2 static (dropped visually but pushed into PNG ring at ts=1500),
        // Frame 3 click at ts=2000 freezes the ts=1500 pre-click PNG and cuts a 512x512 crop.
        let lines = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({
                "type": "frame",
                "ts_ms": 1_000,
                "app": "Code",
                "png_b64": base64_encode(&base_png),
            }),
            serde_json::json!({
                "type": "frame",
                "ts_ms": 1_500,
                "app": "Code",
                "png_b64": base64_encode(&base_png),
            }),
            serde_json::json!({
                "type": "frame",
                "ts_ms": 2_000,
                "trigger": "click",
                "app": "Code",
                "cursor_x": 320,
                "cursor_y": 240,
                "png_b64": base64_encode(&click_png),
            }),
        );

        let mut rec = PipeRecorder::new(&store, 0);
        let stats = rec.run_stream(Cursor::new(lines.as_bytes())).unwrap();
        assert_eq!(stats.frames_dropped_visual, 1);
        assert_eq!(stats.frames_accepted, 3); // initial + before_click + click

        let frames = store.frames(None, 0).unwrap();
        let before = frames.iter().find(|f| f.trigger == "before_click").unwrap();
        assert_eq!(before.ts_ms, 1_500);
        assert!(before.has_crop);
        // Reused stripped PNG byte-for-byte from the ring.
        assert_eq!(
            store
                .frame_png(before.seq, false)
                .unwrap()
                .unwrap()
                .as_slice(),
            base_png.as_slice()
        );
        // Crop decoded from the ring PNG is 512x480 (height clamped to frame height 480).
        let crop_bytes = store.frame_png(before.seq, true).unwrap().unwrap();
        let (cw, ch, _) = decode_png_rgba(&crop_bytes).unwrap();
        assert_eq!((cw, ch), (512, 480));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn poison_oversized_fields_dropped_and_valid_items_preserved() {
        let (root, store) = temp_store("poison");
        let big_title = "a".repeat(600 * 1024);
        let big_ax = "x".repeat(20 * 1024);
        let png = make_png(64, 48, 9, png::Compression::Fast, false);
        let b64 = base64_encode(&png);
        let lines = [
            serde_json::json!({"type":"event","ts_ms":1000,"kind":"click","app":"Editor","window_title":"main.rs"}).to_string(),
            serde_json::json!({"type":"event","ts_ms":2000,"kind":"focus","app":"Editor","window_title":big_title}).to_string(),
            serde_json::json!({"type":"frame","ts_ms":2500,"app":"Editor","window_title":"ok.rs","ax_diff":big_ax,"png_b64":b64,"force_keep":true}).to_string(),
            serde_json::json!({"type":"event","ts_ms":3000,"kind":"click","app":"Editor","window_title":"lib.rs"}).to_string(),
            serde_json::json!({"type":"event","ts_ms":20000,"kind":"click","app":"Editor","window_title":"late.rs"}).to_string(),
            serde_json::json!({"type":"event","ts_ms":21000,"kind":"click","app":"Editor","window_title":"later.rs"}).to_string(),
            serde_json::json!({"type":"stop","ts_ms":40000}).to_string(),
        ]
        .join("\n");

        let mut rec = PipeRecorder::new(&store, 2_500);
        let stats = rec.run_stream(Cursor::new(lines.as_bytes())).unwrap();
        assert_eq!(stats.oversize_drops, 2);
        assert_eq!(stats.events_accepted, 4);
        assert!(stats.stopped);
        assert_eq!(store.events(0).unwrap().len(), 4);
        assert_eq!(store.frames(None, 0).unwrap().len(), 0);
        assert_eq!(store.meta().unwrap().status, "stopped");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_batch_item_savepoint_isolates_failing_row() {
        let (root, store) = temp_store("savepoint");
        let big = "z".repeat(600 * 1024);
        let mut ok_count = 0usize;
        let mut err_count = 0usize;
        store
            .write_batch(|| {
                let items = [
                    ("click", "good-1", "{}"),
                    ("click", "bad-param", big.as_str()),
                    ("keydown", "bad-key", "{}"),
                    ("click", "good-2", "{}"),
                ];
                for (i, (kind, title, detail)) in items.iter().enumerate() {
                    let res = store.with_item_savepoint(|| {
                        store
                            .insert_event(&HotEventInsert {
                                ts_ms: 1000 + i as i64 * 100,
                                kind,
                                app: "Editor",
                                bundle: "com.example.editor",
                                window_title: title,
                                url: "",
                                x: None,
                                y: None,
                                detail_json: detail,
                            })
                            .map(|_| ())
                    });
                    if res.is_ok() {
                        ok_count += 1;
                    } else {
                        err_count += 1;
                    }
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(ok_count, 2);
        assert_eq!(err_count, 2);
        let events = store.events(0).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].window_title, "good-1");
        assert_eq!(events[1].window_title, "good-2");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn continuous_speech_sliding_window_is_linear_and_bounds_taint() {
        let (root, store) = temp_store("speech-linear");
        let mut lines = String::new();
        // 1,500 continuous words 200ms apart (5 minutes of uninterrupted speech), then a secret.
        for i in 0..1500i64 {
            let s = 1_000 + i * 200;
            let e = s + 150;
            lines.push_str(&format!(
                "{{\"type\":\"transcript_word\",\"start_ms\":{s},\"end_ms\":{e},\"word\":\"word{i}\"}}\n"
            ));
        }
        let sec_s = 1_000 + 1500 * 200;
        lines.push_str(&format!(
            "{{\"type\":\"transcript_word\",\"start_ms\":{sec_s},\"end_ms\":{},\"word\":\"sk-\"}}\n",
            sec_s + 100
        ));
        lines.push_str(&format!(
            "{{\"type\":\"transcript_word\",\"start_ms\":{},\"end_ms\":{},\"word\":\"ant1234567890abcdefghijklmnop\"}}\n",
            sec_s + 150,
            sec_s + 300
        ));

        let t0 = std::time::Instant::now();
        let mut rec = PipeRecorder::new(&store, 0);
        let stats = rec.run_stream(Cursor::new(lines.as_bytes())).unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(stats.secret_drops, 1);
        // Must NOT wipe the entire 5-minute session — earlier words well before the 15s window survive.
        let stored = store.transcript_words(0).unwrap();
        assert!(
            stored.len() > 1_300,
            "expected earlier speech outside the 15s window to survive, got {}",
            stored.len()
        );
        // Bare EOF without explicit `stop` still marks hot store cleanly stopped.
        assert_eq!(store.meta().unwrap().status, "stopped");
        // Must stay fast (linear, not quadratic).
        assert!(
            elapsed < Duration::from_secs(5),
            "continuous speech scan took {elapsed:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn transient_sqlite_busy_retries_and_preserves_batch() {
        let (root, store) = temp_store("busy-retry");
        let key = [0x5Au8; 32];
        let uuid = store.session_uuid().to_owned();
        // Force immediate SQLITE_BUSY on contention so our retry_batch path is exercised.
        store.set_busy_timeout_ms(0).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let blocker_root = root.clone();
        let releaser = std::thread::spawn(move || {
            let blocker = HotStore::open(&blocker_root, &key, &uuid, false).unwrap();
            blocker.exec_raw_sql("BEGIN IMMEDIATE").unwrap();
            tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            let _ = blocker.exec_raw_sql("COMMIT");
        });
        rx.recv().unwrap();

        let lines = [
            serde_json::json!({"type":"event","ts_ms":1000,"kind":"click","app":"Editor","window_title":"first.rs"}).to_string(),
            serde_json::json!({"type":"event","ts_ms":5000,"kind":"click","app":"Editor","window_title":"second.rs"}).to_string(),
            serde_json::json!({"type":"stop","ts_ms":9000}).to_string(),
        ]
        .join("\n");

        let mut rec = PipeRecorder::new(&store, 1_000);
        let stats = rec.run_stream(Cursor::new(lines.as_bytes())).unwrap();
        releaser.join().unwrap();

        assert!(
            stats.busy_retries >= 1,
            "expected at least one transient busy retry, got {}",
            stats.busy_retries
        );
        assert_eq!(stats.events_accepted, 2);
        assert!(stats.stopped);
        assert_eq!(store.events(0).unwrap().len(), 2);
        assert_eq!(store.meta().unwrap().status, "stopped");

        let _ = fs::remove_dir_all(&root);
    }
}
