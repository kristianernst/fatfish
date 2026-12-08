//! Long-lived pipe recorder (`fatfish onboard record`): single SQLCipher writer consuming
//! newline-delimited JSON messages from stdin (capped at 16 MiB/line in `Zeroizing` memory).

use std::io::BufRead;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::detector::{
    DEFAULT_HOLDBACK_MS, HoldbackBuffer, PendingAudio, PendingEvent, PendingFrame, PendingItem,
    PendingWord, PngPreClickRing, PngRingFrame, PreClickRing, RingPixels, VisualDetector,
    compute_signature,
};
use super::hot::{HotEventInsert, HotFrameInsert, HotStore};
use super::segment;
use super::session::{BoundedSessionState, app_allowed, load_state};
use super::{
    MAX_IMAGE_PIXELS, MAX_PNG_BYTES, base64_decode, contains_secret_anywhere, decode_png_rgba,
    encode_stripped_png, is_keystroke_event, now_wall_ms,
};

pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const UTTERANCE_GAP_MS: i64 = 1_200;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RecordStats {
    pub lines_read: usize,
    pub malformed_lines: usize,
    pub frames_accepted: usize,
    pub frames_dropped_visual: usize,
    pub events_accepted: usize,
    pub words_accepted: usize,
    pub audio_chunks_accepted: usize,
    pub keystroke_rejects: usize,
    pub secret_drops: usize,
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
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    png_b64: Option<String>,
    #[serde(default)]
    rgba_b64: Option<String>,
    #[serde(default)]
    ax_diff: String,
    #[serde(default)]
    ax_delta: f64,
    #[serde(default)]
    force_keep: bool,
    #[serde(default)]
    user_pinned: bool,
}

impl Drop for FrameMsg {
    fn drop(&mut self) {
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
        if let Some(s) = &mut self.png_b64 {
            s.zeroize();
        }
        if let Some(s) = &mut self.rgba_b64 {
            s.zeroize();
        }
        self.ax_diff.zeroize();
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
struct AudioChunkMsg {
    start_ms: i64,
    end_ms: i64,
    #[serde(default = "default_sample_rate")]
    sample_rate: i64,
    pcm_b64: String,
}

impl Drop for AudioChunkMsg {
    fn drop(&mut self) {
        self.pcm_b64.zeroize();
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
    AudioChunk(AudioChunkMsg),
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
fn default_sample_rate() -> i64 {
    16_000
}
fn default_taint_window() -> i64 {
    DEFAULT_HOLDBACK_MS
}

pub struct PipeRecorder<'a> {
    store: &'a HotStore,
    session_root: Option<PathBuf>,
    detector: VisualDetector,
    ring: PngPreClickRing,
    holdback: HoldbackBuffer,
    paused: bool,
    last_ts_ms: i64,
    rolling_utterance_start_ms: i64,
    rolling_utterance_end_ms: i64,
    rolling_utterance_text: Zeroizing<String>,
    rolling_utterance_compact: Zeroizing<String>,
    stats: RecordStats,
}

impl<'a> PipeRecorder<'a> {
    pub fn new(store: &'a HotStore, holdback_ms: i64) -> Self {
        Self {
            store,
            session_root: None,
            detector: VisualDetector::default(),
            ring: PngPreClickRing::new(),
            holdback: HoldbackBuffer::new(holdback_ms),
            paused: false,
            last_ts_ms: 0,
            rolling_utterance_start_ms: 0,
            rolling_utterance_end_ms: 0,
            rolling_utterance_text: Zeroizing::new(String::new()),
            rolling_utterance_compact: Zeroizing::new(String::new()),
            stats: RecordStats::default(),
        }
    }

    /// Enforces `BoundedSessionState` (`session start|stop|status`, 2h hard cap, `--allow-apps`)
    /// located under `root`.
    pub fn with_session_root(mut self, root: PathBuf) -> Self {
        self.session_root = Some(root);
        self
    }

    fn load_active_session(&self) -> Result<Option<BoundedSessionState>, String> {
        let Some(ref root) = self.session_root else {
            return Ok(None);
        };
        let state = load_state(root)?;
        let now = now_wall_ms();
        match state {
            Some(s) if s.active && !s.paused && now < s.expires_at_ms => Ok(Some(s)),
            _ => Err("session_not_active".into()),
        }
    }

    fn check_session_app(&self, app: &str, bundle: &str) -> Result<bool, String> {
        let Some(ref root) = self.session_root else {
            return Ok(true);
        };
        let Some(state) = load_state(root)? else {
            return Ok(false);
        };
        let now = now_wall_ms();
        Ok(app_allowed(&state, app, now)
            || (!bundle.is_empty() && app_allowed(&state, bundle, now)))
    }

    pub fn run_stream<R: BufRead>(&mut self, mut reader: R) -> Result<RecordStats, String> {
        if self.session_root.is_some() {
            let _ = self.load_active_session()?;
            let _ = self.store.update_status("active");
        }
        let mut line = Zeroizing::new(Vec::new());
        loop {
            line.clear();
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES)? {
                LineRead::Eof => break,
                LineRead::Oversize => {
                    self.stats.lines_read += 1;
                    self.stats.malformed_lines += 1;
                    continue;
                }
                LineRead::Ok => {
                    self.stats.lines_read += 1;
                    if line.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    let stop = self.process_line(&line)?;
                    if stop {
                        break;
                    }
                }
            }
        }
        if !self.stats.stopped {
            let remaining = self.holdback.drain_all();
            self.commit_items(remaining)?;
        }
        self.stats.keystroke_rejects += self.holdback.keystroke_rejects;
        self.stats.secret_drops += self.holdback.secret_drops;
        Ok(self.stats.clone())
    }

    fn process_line(&mut self, raw: &[u8]) -> Result<bool, String> {
        let Ok(msg) = serde_json::from_slice::<WireMessage>(raw) else {
            self.stats.malformed_lines += 1;
            return Ok(false);
        };
        match msg {
            WireMessage::Pause {} => self.handle_pause()?,
            WireMessage::Resume {} => self.handle_resume()?,
            WireMessage::Stop { ts_ms } => return self.handle_stop(ts_ms),
            WireMessage::Taint(taint) => self.handle_taint(taint)?,
            WireMessage::Pin { ts_ms, frame_seq } => self.handle_pin(ts_ms, frame_seq)?,
            WireMessage::Frame(frame) => self.handle_frame(*frame)?,
            WireMessage::Event(ev) => self.handle_event(ev)?,
            WireMessage::TranscriptWord(word) => self.handle_word(word)?,
            WireMessage::AudioChunk(chunk) => self.handle_audio_chunk(chunk)?,
        }
        Ok(false)
    }

    fn handle_pause(&mut self) -> Result<(), String> {
        self.paused = true;
        self.store.update_status("paused")
    }

    fn handle_resume(&mut self) -> Result<(), String> {
        self.paused = false;
        self.store.update_status("active")
    }

    fn handle_stop(&mut self, ts_ms: Option<i64>) -> Result<bool, String> {
        let remaining = self.holdback.drain_all();
        self.commit_items(remaining)?;
        let stop_ts = ts_ms.unwrap_or_else(|| self.last_ts_ms.max(now_wall_ms()));
        self.store.set_stopped(stop_ts)?;
        let _ = segment::segment_and_align(self.store);
        self.stats.stopped = true;
        Ok(true)
    }

    fn handle_taint(&mut self, taint: TaintMsg) -> Result<(), String> {
        self.stats.taint_events += 1;
        let out = self
            .holdback
            .taint(taint.ts_ms, taint.window_ms, &taint.reason);
        self.ring.purge_range(out.t0_ms, out.t1_ms);
        self.store.taint_range(out.t0_ms, out.t1_ms)
    }

    fn handle_pin(&mut self, ts_ms: Option<i64>, frame_seq: Option<i64>) -> Result<(), String> {
        if let Some(seq) = frame_seq {
            let _ = self.store.pin_frame(seq)?;
        } else if let Some(ts) = ts_ms
            && !self.holdback.pin_near(ts)
        {
            let _ = self.store.pin_nearest_frame(ts)?;
        }
        Ok(())
    }

    fn handle_frame(&mut self, mut msg: FrameMsg) -> Result<(), String> {
        let ts_ms = msg.ts_ms;
        if self.paused || !self.check_session_app(&msg.app, &msg.bundle)? {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        self.last_ts_ms = self.last_ts_ms.max(ts_ms);
        let dirty_raw = msg
            .dirty_rect
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        if contains_secret_anywhere(&[
            &msg.window_title,
            &msg.url,
            &msg.ax_diff,
            &msg.app,
            &msg.bundle,
            &dirty_raw,
        ]) {
            self.stats.secret_drops += 1;
            return Ok(());
        }
        let decoded = decode_frame_payload(
            msg.png_b64.as_deref(),
            msg.rgba_b64.as_deref(),
            msg.width,
            msg.height,
        );
        let Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            raw_png,
        }) = decoded
        else {
            self.stats.malformed_lines += 1;
            return Ok(());
        };
        let trigger = std::mem::take(&mut msg.trigger);
        let app = std::mem::take(&mut msg.app);
        let bundle = std::mem::take(&mut msg.bundle);
        let window_title = std::mem::take(&mut msg.window_title);
        let url = std::mem::take(&mut msg.url);
        let ax_diff = std::mem::take(&mut msg.ax_diff);
        let dirty_rect = msg.dirty_rect.take();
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
            // has the freshest frame without holding raw RGBA or re-encoding dropped frames.
            let pixels = match raw_png {
                Some(png) => RingPixels::Png(png),
                None => RingPixels::Rgba(rgba),
            };
            self.ring.push(PngRingFrame {
                ts_ms,
                width: w,
                height: h,
                app,
                bundle,
                window_title,
                url,
                pixels,
                sig,
            });
            self.stats.frames_dropped_visual += 1;
            return self.flush_ready(ts_ms);
        }

        let png_bytes = match raw_png {
            Some(raw) if raw.len() <= MAX_PNG_BYTES && crate::appshot::is_stripped_png(&raw) => raw,
            _ => {
                let Ok(encoded) = encode_stripped_png(&rgba, w, h) else {
                    self.stats.malformed_lines += 1;
                    return Ok(());
                };
                encoded
            }
        };

        if matches!(trigger.as_str(), "click" | "after_click") {
            self.enqueue_before_click(ts_ms, msg.cursor_x, msg.cursor_y);
        }

        let crop_png = extract_crop(&rgba, w, h, msg.cursor_x, msg.cursor_y);
        let dirty_rect_json = if let Some(v) = dirty_rect {
            v.to_string()
        } else if let super::detector::DetectDecision::Keep {
            dirty_rect: Some(rect),
            ..
        } = decision
        {
            serde_json::to_string(&rect).unwrap_or_else(|_| "{}".to_owned())
        } else {
            "{}".to_owned()
        };

        self.ring.push(PngRingFrame {
            ts_ms,
            width: w,
            height: h,
            app: app.clone(),
            bundle: bundle.clone(),
            window_title: window_title.clone(),
            url: url.clone(),
            pixels: RingPixels::Png(png_bytes.clone()),
            sig: sig.clone(),
        });

        let _ = self.holdback.push_frame(PendingFrame {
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
            ax_diff: Zeroizing::new(ax_diff),
            user_pinned: msg.user_pinned,
        });
        self.flush_ready(ts_ms)
    }

    /// Pairs a click/after_click frame with a frozen pre-click frame + 512x512 crop when available.
    fn enqueue_before_click(&mut self, ts_ms: i64, cursor_x: Option<i32>, cursor_y: Option<i32>) {
        let Some(prev) = self.ring.freeze_before_click(ts_ms) else {
            return;
        };
        if prev.ts_ms >= ts_ms || ts_ms - prev.ts_ms > 1_000 {
            return;
        }
        let (before_png, before_crop) = match &prev.pixels {
            RingPixels::Png(png) => {
                let stripped_ok =
                    png.len() <= MAX_PNG_BYTES && crate::appshot::is_stripped_png(png);
                if stripped_ok && (cursor_x.is_none() || cursor_y.is_none()) {
                    (png.clone(), None)
                } else {
                    let Ok((w, h, rgba)) = decode_png_rgba(png) else {
                        return;
                    };
                    let png_bytes = if stripped_ok {
                        png.clone()
                    } else {
                        let Ok(clean) = encode_stripped_png(&rgba, w, h) else {
                            return;
                        };
                        clean
                    };
                    let crop = extract_crop(&rgba, w, h, cursor_x, cursor_y);
                    (png_bytes, crop)
                }
            }
            RingPixels::Rgba(rgba) => {
                let Ok(png_bytes) = encode_stripped_png(rgba, prev.width, prev.height) else {
                    return;
                };
                let crop = extract_crop(rgba, prev.width, prev.height, cursor_x, cursor_y);
                (png_bytes, crop)
            }
        };
        let _ = self.holdback.push_frame(PendingFrame {
            ts_ms: prev.ts_ms,
            trigger: "before_click".to_owned(),
            app: prev.app.clone(),
            bundle: prev.bundle.clone(),
            window_title: prev.window_title.clone(),
            url: prev.url.clone(),
            cursor_x,
            cursor_y,
            dirty_rect_json: "{}".to_owned(),
            width: prev.width,
            height: prev.height,
            png_bytes: before_png,
            crop_png_bytes: before_crop,
            signature: prev.sig.clone(),
            ax_diff: Zeroizing::new(String::new()),
            user_pinned: false,
        });
    }

    fn handle_event(&mut self, mut msg: EventMsg) -> Result<(), String> {
        if is_keystroke_event(&msg.kind) {
            self.stats.keystroke_rejects += 1;
            return Ok(());
        }
        if self.paused || !self.check_session_app(&msg.app, &msg.bundle)? {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        self.last_ts_ms = self.last_ts_ms.max(msg.ts_ms);
        let detail_json = msg
            .detail
            .take()
            .map(|v| v.to_string())
            .unwrap_or_else(|| "{}".to_owned());
        let _ = self.holdback.push_event(PendingEvent {
            ts_ms: msg.ts_ms,
            kind: std::mem::take(&mut msg.kind),
            app: std::mem::take(&mut msg.app),
            bundle: std::mem::take(&mut msg.bundle),
            window_title: std::mem::take(&mut msg.window_title),
            url: std::mem::take(&mut msg.url),
            x: msg.x,
            y: msg.y,
            detail_json: Zeroizing::new(detail_json),
        });
        self.flush_ready(msg.ts_ms)
    }

    fn handle_word(&mut self, mut msg: TranscriptWordMsg) -> Result<(), String> {
        if self.paused || self.load_active_session().is_err() {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        self.last_ts_ms = self.last_ts_ms.max(msg.end_ms);
        if self.rolling_utterance_text.is_empty()
            || msg.start_ms.saturating_sub(self.rolling_utterance_end_ms) >= UTTERANCE_GAP_MS
        {
            self.rolling_utterance_text.clear();
            self.rolling_utterance_compact.clear();
            self.rolling_utterance_start_ms = msg.start_ms;
        } else {
            self.rolling_utterance_text.push(' ');
        }
        self.rolling_utterance_text.push_str(&msg.word);
        self.rolling_utterance_compact.push_str(msg.word.trim());
        self.rolling_utterance_end_ms = msg.end_ms;

        // Screen individual word, space-joined utterance, and whitespace-collapsed window
        // so secrets tokenized across adjacent ASR words are still caught.
        if contains_secret_anywhere(&[
            &msg.word,
            &self.rolling_utterance_text,
            &self.rolling_utterance_compact,
        ]) {
            self.stats.secret_drops += 1;
            let win = msg.end_ms.saturating_sub(self.rolling_utterance_start_ms);
            let out = self.holdback.taint(msg.end_ms, win, "transcript_secret");
            self.ring.purge_range(out.t0_ms, out.t1_ms);
            self.store.taint_range(out.t0_ms, out.t1_ms)?;
            self.rolling_utterance_text.clear();
            self.rolling_utterance_compact.clear();
            return Ok(());
        }

        let conf_bp = (msg.confidence.clamp(0.0, 1.0) * 10_000.0).round() as i64;
        let _ = self.holdback.push_word(PendingWord {
            start_ms: msg.start_ms,
            end_ms: msg.end_ms,
            word: Zeroizing::new(std::mem::take(&mut msg.word)),
            confidence_bp: conf_bp,
            pass: msg.pass,
        });
        self.flush_ready(msg.end_ms)
    }

    fn handle_audio_chunk(&mut self, chunk: AudioChunkMsg) -> Result<(), String> {
        if self.paused || self.load_active_session().is_err() {
            self.stats.paused_drops += 1;
            return Ok(());
        }
        self.last_ts_ms = self.last_ts_ms.max(chunk.end_ms);
        let Ok(pcm) = base64_decode(&chunk.pcm_b64) else {
            self.stats.malformed_lines += 1;
            return Ok(());
        };
        if pcm.len() > 4 * 1024 * 1024 {
            self.stats.malformed_lines += 1;
            return Ok(());
        }
        self.holdback.push_audio(PendingAudio {
            start_ms: chunk.start_ms,
            end_ms: chunk.end_ms,
            sample_rate: chunk.sample_rate,
            pcm_i16_le: pcm,
        });
        self.flush_ready(chunk.end_ms)
    }

    fn flush_ready(&mut self, now_ms: i64) -> Result<(), String> {
        let ready = self.holdback.drain_ready(now_ms);
        if !ready.is_empty() {
            self.commit_items(ready)?;
        }
        Ok(())
    }

    fn commit_items(&mut self, items: Vec<PendingItem>) -> Result<(), String> {
        if items.is_empty() {
            return Ok(());
        }
        let mut frames = 0usize;
        let mut events = 0usize;
        let mut words = 0usize;
        let mut audio = 0usize;
        self.store.write_batch(|| {
            for item in items {
                match item {
                    PendingItem::Frame(f) => {
                        self.store.insert_frame(&HotFrameInsert {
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
                        })?;
                        frames += 1;
                    }
                    PendingItem::Event(e) => {
                        self.store.insert_event(&HotEventInsert {
                            ts_ms: e.ts_ms,
                            kind: &e.kind,
                            app: &e.app,
                            bundle: &e.bundle,
                            window_title: &e.window_title,
                            url: &e.url,
                            x: e.x,
                            y: e.y,
                            detail_json: &e.detail_json,
                        })?;
                        events += 1;
                    }
                    PendingItem::Word(w) => {
                        self.store.insert_transcript_word(
                            w.start_ms,
                            w.end_ms,
                            &w.word,
                            w.confidence_bp,
                            w.pass,
                        )?;
                        words += 1;
                    }
                    PendingItem::Audio(a) => {
                        self.store.insert_audio_chunk(
                            a.start_ms,
                            a.end_ms,
                            a.sample_rate,
                            &a.pcm_i16_le,
                        )?;
                        audio += 1;
                    }
                }
            }
            Ok(())
        })?;
        self.stats.frames_accepted += frames;
        self.stats.events_accepted += events;
        self.stats.words_accepted += words;
        self.stats.audio_chunks_accepted += audio;
        Ok(())
    }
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
    raw_png: Option<Zeroizing<Vec<u8>>>,
}

fn decode_frame_payload(
    png_b64: Option<&str>,
    rgba_b64: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<DecodedFrame, String> {
    if let Some(b64) = png_b64 {
        let raw_png = base64_decode(b64)?;
        let (w, h, rgba) = decode_png_rgba(&raw_png)?;
        Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            raw_png: Some(raw_png),
        })
    } else if let (Some(b64), Some(w), Some(h)) = (rgba_b64, width, height) {
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            return Err("invalid_image_dimensions".into());
        }
        let expected = (w as usize)
            .checked_mul(h as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or("invalid_image_dimensions")?;
        let rgba = base64_decode(b64)?;
        if rgba.len() != expected {
            return Err("invalid_rgba_buffer_len".into());
        }
        Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            raw_png: None,
        })
    } else {
        Err("missing_frame_pixels".into())
    }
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
            out.clear();
        }
        reader.consume(n);
    }
}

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
}
