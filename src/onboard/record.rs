//! Long-lived pipe recorder (`fatfish onboard record`): single SQLCipher writer consuming
//! newline-delimited JSON messages from stdin (capped at 16 MiB/line in `Zeroizing` memory).

use std::io::BufRead;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::detector::{
    DEFAULT_HOLDBACK_MS, HoldbackBuffer, PendingAudio, PendingEvent, PendingFrame, PendingItem,
    PendingWord, PreClickRing, RingFrame, VisualDetector, compute_signature,
};
use super::hot::{HotEventInsert, HotFrameInsert, HotStore};
use super::segment;
use super::session::{BoundedSessionState, app_allowed, load_state};
use super::{
    MAX_IMAGE_PIXELS, base64_decode, contains_secret_anywhere, decode_png_rgba,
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
    ring: PreClickRing,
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
            ring: PreClickRing::new(),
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
            png: png_bytes,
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
            // Still refresh pre-click ring so an upcoming click has the freshest pixels.
            self.ring.push(RingFrame {
                ts_ms,
                width: w,
                height: h,
                app,
                bundle,
                window_title,
                url,
                rgba,
                sig,
            });
            self.stats.frames_dropped_visual += 1;
            return self.flush_ready(ts_ms);
        }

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

        self.ring.push(RingFrame {
            ts_ms,
            width: w,
            height: h,
            app: app.clone(),
            bundle: bundle.clone(),
            window_title: window_title.clone(),
            url: url.clone(),
            rgba,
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
        if let Some(prev) = self.ring.freeze_before_click(ts_ms)
            && prev.ts_ms < ts_ms
            && ts_ms - prev.ts_ms <= 1_000
            && let Ok(before_png) = encode_stripped_png(&prev.rgba, prev.width, prev.height)
        {
            let before_crop = extract_crop(&prev.rgba, prev.width, prev.height, cursor_x, cursor_y);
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
                    self.stats.frames_accepted += 1;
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
                    self.stats.events_accepted += 1;
                }
                PendingItem::Word(w) => {
                    self.store.insert_transcript_word(
                        w.start_ms,
                        w.end_ms,
                        &w.word,
                        w.confidence_bp,
                        w.pass,
                    )?;
                    self.stats.words_accepted += 1;
                }
                PendingItem::Audio(a) => {
                    self.store.insert_audio_chunk(
                        a.start_ms,
                        a.end_ms,
                        a.sample_rate,
                        &a.pcm_i16_le,
                    )?;
                    self.stats.audio_chunks_accepted += 1;
                }
            }
        }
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
    png: Zeroizing<Vec<u8>>,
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
        // Always re-encode as stripped 8-bit PNG so no metadata chunks survive.
        let clean_png = encode_stripped_png(&rgba, w, h)?;
        Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            png: clean_png,
        })
    } else if let (Some(b64), Some(w), Some(h)) = (rgba_b64, width, height) {
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            return Err("invalid_image_dimensions".into());
        }
        let rgba = base64_decode(b64)?;
        let clean_png = encode_stripped_png(&rgba, w, h)?;
        Ok(DecodedFrame {
            width: w,
            height: h,
            rgba,
            png: clean_png,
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
