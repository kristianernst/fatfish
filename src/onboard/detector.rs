//! Hot visual change detector, 2-frame blink-XOR filter, 2.5 s RAM holdback queue,
//! and 2-slot `Zeroizing` pre-click ring with 512x512 click-crop extraction.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::{
    CLICK_CROP_EDGE, contains_secret_anywhere, crop_rgba_centered, encode_stripped_png,
    is_keystroke_event,
};

pub const DEFAULT_HOLDBACK_MS: i64 = 2_500;
pub const DHASH_TILES: usize = 64;
pub const DHASH_BYTES: usize = 512;
pub const LUMA_CELLS: usize = 64 * 72; // 8x8 tiles * (9x8 cells per tile) = 4608 bytes
/// Top-right menu-bar clock tile (row 0, col 7).
const CLOCK_TILE: usize = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameSignature {
    pub tiled_dhash: [u64; DHASH_TILES],
    pub luma_means: [u8; LUMA_CELLS],
}

impl Zeroize for FrameSignature {
    fn zeroize(&mut self) {
        self.tiled_dhash.zeroize();
        self.luma_means.zeroize();
    }
}

impl FrameSignature {
    pub fn dhash_to_bytes(&self) -> [u8; DHASH_BYTES] {
        let mut out = [0u8; DHASH_BYTES];
        for (i, h) in self.tiled_dhash.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&h.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(dhash: &[u8], luma: &[u8]) -> Result<Self, String> {
        if dhash.len() != DHASH_BYTES || luma.len() != LUMA_CELLS {
            return Err("invalid_signature_bytes".into());
        }
        let mut tiled_dhash = [0u64; DHASH_TILES];
        for (i, chunk) in dhash.chunks_exact(8).enumerate() {
            tiled_dhash[i] = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
        }
        let mut luma_means = [0u8; LUMA_CELLS];
        luma_means.copy_from_slice(luma);
        Ok(Self {
            tiled_dhash,
            luma_means,
        })
    }
}

/// Computes an 8x8 `TiledDhash` (512 B) and 64x72 cell-luma-means sketch (4608 B)
/// in a single integer pass over RGBA using Rec.601 luma `(77*R + 150*G + 29*B) >> 8`.
pub fn compute_signature(rgba: &[u8], width: u32, height: u32) -> FrameSignature {
    let mut tiled_dhash = [0u64; DHASH_TILES];
    let mut luma_means = [0u8; LUMA_CELLS];
    if width == 0 || height == 0 {
        return FrameSignature {
            tiled_dhash,
            luma_means,
        };
    }
    let w = width as usize;
    let h = height as usize;
    if rgba.len() < w.saturating_mul(h).saturating_mul(4) {
        return FrameSignature {
            tiled_dhash,
            luma_means,
        };
    }

    // 72 columns (8 tiles * 9 cols) x 64 rows (8 tiles * 8 rows).
    let mut sums = [0u32; 72 * 64];
    let mut counts = [0u32; 72 * 64];

    // Precompute column -> global cell col (0..72) for contiguous scanline walks.
    let mut x_cell = [0u8; 4096];
    let use_stack = w <= x_cell.len();
    let x_cell_vec = if use_stack {
        for (x, slot) in x_cell.iter_mut().take(w).enumerate() {
            *slot = ((x * 72) / w).min(71) as u8;
        }
        Vec::new()
    } else {
        (0..w).map(|x| ((x * 72) / w).min(71) as u8).collect()
    };
    let x_map: &[u8] = if use_stack { &x_cell[..w] } else { &x_cell_vec };

    // Stride at most 2x2 when frame cells are large (>= 16 px wide and >= 12 px tall),
    // keeping every cell averaged over dozens of pixels while running < 0.2 ms in release.
    let step_x = if w >= 1152 { 2 } else { 1 };
    let step_y = if h >= 768 { 2 } else { 1 };

    let mut y = 0usize;
    while y < h {
        let cy = ((y * 64) / h).min(63);
        let row_cell_base = cy * 72;
        let row_px = &rgba[y * w * 4..(y + 1) * w * 4];
        let mut x = 0usize;
        while x < w {
            let off = x * 4;
            let r = u32::from(row_px[off]);
            let g = u32::from(row_px[off + 1]);
            let b = u32::from(row_px[off + 2]);
            let luma = (77 * r + 150 * g + 29 * b) >> 8;
            let idx = row_cell_base + usize::from(x_map[x]);
            sums[idx] += luma;
            counts[idx] += 1;
            x += step_x;
        }
        y += step_y;
    }

    for ty in 0..8 {
        for tx in 0..8 {
            let tile = ty * 8 + tx;
            let tile_base = tile * 72;
            let mut hash = 0u64;
            for r in 0..8 {
                let gy = ty * 8 + r;
                let mut row_means = [0u8; 9];
                for c in 0..9 {
                    let gx = tx * 9 + c;
                    let gidx = gy * 72 + gx;
                    let cnt = counts[gidx];
                    let mean = if cnt > 0 {
                        (sums[gidx] / cnt) as u8
                    } else {
                        // Tiny image (< 72px wide or < 64px tall): sample nearest pixel.
                        let sy = (gy * h / 64).min(h - 1);
                        let sx = (gx * w / 72).min(w - 1);
                        let off = (sy * w + sx) * 4;
                        ((77 * u32::from(rgba[off])
                            + 150 * u32::from(rgba[off + 1])
                            + 29 * u32::from(rgba[off + 2]))
                            >> 8) as u8
                    };
                    row_means[c] = mean;
                    luma_means[tile_base + r * 9 + c] = mean;
                }
                for c in 0..8 {
                    if row_means[c] > row_means[c + 1] {
                        hash |= 1u64 << (r * 8 + c);
                    }
                }
            }
            tiled_dhash[tile] = hash;
        }
    }

    FrameSignature {
        tiled_dhash,
        luma_means,
    }
}

/// Computes per-tile Hamming distance on the 8x8 dHash.
pub fn tile_dhash_distance(a: &FrameSignature, b: &FrameSignature, tile: usize) -> u32 {
    (a.tiled_dhash[tile] ^ b.tiled_dhash[tile]).count_ones()
}

/// Computes `(shifted_cells_ge_threshold, max_abs_delta, l1_sum)` for one tile's 72 luma cells.
pub fn tile_luma_diff(
    a: &FrameSignature,
    b: &FrameSignature,
    tile: usize,
    thresh: u8,
) -> (u32, u8, u32) {
    let base = tile * 72;
    let mut shifted = 0u32;
    let mut max_delta = 0u8;
    let mut l1 = 0u32;
    for i in 0..72 {
        let d = a.luma_means[base + i].abs_diff(b.luma_means[base + i]);
        if d >= thresh {
            shifted += 1;
        }
        if d > max_delta {
            max_delta = d;
        }
        l1 += u32::from(d);
    }
    (shifted, max_delta, l1)
}

/// Normalized visual distance in `[0.0, 1.0]` combining 8x8 `TiledDhash` Hamming and `luma_means` L1.
pub fn signature_distance(a: &FrameSignature, b: &FrameSignature) -> f64 {
    let mut hamming = 0u32;
    for t in 0..DHASH_TILES {
        hamming += (a.tiled_dhash[t] ^ b.tiled_dhash[t]).count_ones();
    }
    let dhash_norm = f64::from(hamming) / (DHASH_TILES as f64 * 64.0);
    let mut l1 = 0u64;
    for i in 0..LUMA_CELLS {
        l1 += u64::from(a.luma_means[i].abs_diff(b.luma_means[i]));
    }
    // Scale luma distance so a 20% screen-wide brightness shift registers meaningfully.
    let luma_norm = (l1 as f64 / (LUMA_CELLS as f64 * 64.0)).min(1.0);
    (0.5 * dhash_norm + 0.5 * luma_norm).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectDecision {
    Keep {
        reason: &'static str,
        dirty_rect: Option<DirtyRect>,
    },
    DropStatic,
    DropBlinkOscillation,
}

impl DetectDecision {
    pub fn should_keep(self) -> bool {
        matches!(self, Self::Keep { .. })
    }
}

pub const BLINK_MAX_INTERVAL_MS: i64 = 2_500;
pub const BLINK_MAX_CHANGED_TILES: usize = 2;

#[derive(Clone, Debug)]
pub struct VisualDetector {
    prev2: Option<(i64, FrameSignature)>,
    prev1: Option<(i64, FrameSignature)>,
    last_kept: Option<(i64, FrameSignature)>,
    mask_clock_tile: bool,
}

impl Drop for VisualDetector {
    fn drop(&mut self) {
        if let Some((_, ref mut s)) = self.prev2 {
            s.zeroize();
        }
        if let Some((_, ref mut s)) = self.prev1 {
            s.zeroize();
        }
        if let Some((_, ref mut s)) = self.last_kept {
            s.zeroize();
        }
    }
}

impl Default for VisualDetector {
    fn default() -> Self {
        Self::new(true)
    }
}

impl VisualDetector {
    pub fn new(mask_clock_tile: bool) -> Self {
        Self {
            prev2: None,
            prev1: None,
            last_kept: None,
            mask_clock_tile,
        }
    }

    /// Purges and zeroizes any cached frame signatures falling inside `[t0_ms, t1_ms]`.
    pub fn purge_range(&mut self, t0_ms: i64, t1_ms: i64) {
        if let Some((ts, ref mut sig)) = self.prev2
            && ts >= t0_ms
            && ts <= t1_ms
        {
            sig.zeroize();
            self.prev2 = None;
        }
        if let Some((ts, ref mut sig)) = self.prev1
            && ts >= t0_ms
            && ts <= t1_ms
        {
            sig.zeroize();
            self.prev1 = None;
        }
        if let Some((ts, ref mut sig)) = self.last_kept
            && ts >= t0_ms
            && ts <= t1_ms
        {
            sig.zeroize();
            self.last_kept = None;
        }
    }

    /// Evaluates `curr` at timestamp `ts_ms` against rolling history `(prev2, prev1)` and
    /// `last_kept`. Rejects localized 2-frame blink/spinner oscillations (`curr ≈ prev2`,
    /// `<= BLINK_MAX_CHANGED_TILES` differing tiles vs `prev1`, within `BLINK_MAX_INTERVAL_MS`)
    /// so real `A -> B -> A` modal/app switches are never suppressed, while subtle flat-color /
    /// contrast / checkbox edits trigger via the 4.5 KiB cell-luma sketch.
    pub fn evaluate(
        &mut self,
        ts_ms: i64,
        curr: FrameSignature,
        width: u32,
        height: u32,
        ax_delta: f64,
        force_keep: bool,
    ) -> DetectDecision {
        let older_than_prev1 = self.prev1.as_ref().is_some_and(|(t1, _)| ts_ms < *t1);
        let older_than_last_kept = self.last_kept.as_ref().is_some_and(|(tk, _)| ts_ms < *tk);

        let is_blink = if !older_than_prev1
            && let (Some((t2, p2)), Some((_, p1))) = (&self.prev2, &self.prev1)
        {
            let dt = ts_ms.saturating_sub(*t2);
            let localized_tiles = self.changed_tile_count(&curr, p1);
            (0..=BLINK_MAX_INTERVAL_MS).contains(&dt)
                && localized_tiles > 0
                && localized_tiles <= BLINK_MAX_CHANGED_TILES
                && self.matches_within_blink(&curr, p2)
                && !self.matches_within_blink(&curr, p1)
        } else {
            false
        };

        let decision = if force_keep || self.last_kept.is_none() {
            let rect = if older_than_last_kept {
                None
            } else {
                self.last_kept
                    .as_ref()
                    .and_then(|(_, ref_sig)| self.changed_tile_rect(ref_sig, &curr, width, height))
            };
            if !older_than_last_kept {
                self.last_kept = Some((ts_ms, curr.clone()));
            }
            DetectDecision::Keep {
                reason: if force_keep { "forced" } else { "initial" },
                dirty_rect: rect,
            }
        } else if is_blink {
            DetectDecision::DropBlinkOscillation
        } else {
            let (_, ref_sig) = self.last_kept.as_ref().expect("last_kept checked");
            let (keep_reason, rect) = self.compare(ref_sig, &curr, width, height, ax_delta);
            if let Some(reason) = keep_reason {
                if !older_than_last_kept {
                    self.last_kept = Some((ts_ms, curr.clone()));
                }
                DetectDecision::Keep {
                    reason,
                    dirty_rect: if older_than_last_kept { None } else { rect },
                }
            } else {
                DetectDecision::DropStatic
            }
        };

        if !older_than_prev1 {
            self.prev2 = self.prev1.take();
            self.prev1 = Some((ts_ms, curr));
        } else {
            let mut curr = curr;
            curr.zeroize();
        }
        decision
    }

    fn changed_tile_count(&self, a: &FrameSignature, b: &FrameSignature) -> usize {
        let mut count = 0usize;
        for t in 0..DHASH_TILES {
            if self.mask_clock_tile && t == CLOCK_TILE {
                continue;
            }
            let dh = tile_dhash_distance(a, b, t);
            let (shifted, max_delta, _) = tile_luma_diff(a, b, t, 10);
            if dh > 2 || (shifted >= 2 && max_delta >= 12) {
                count += 1;
            }
        }
        count
    }

    fn matches_within_blink(&self, a: &FrameSignature, b: &FrameSignature) -> bool {
        for t in 0..DHASH_TILES {
            if self.mask_clock_tile && t == CLOCK_TILE {
                continue;
            }
            if tile_dhash_distance(a, b, t) > 2 {
                return false;
            }
            let (shifted, max_delta, _) = tile_luma_diff(a, b, t, 10);
            if shifted >= 3 && max_delta >= 12 {
                return false;
            }
        }
        true
    }

    fn compare(
        &self,
        a: &FrameSignature,
        b: &FrameSignature,
        width: u32,
        height: u32,
        ax_delta: f64,
    ) -> (Option<&'static str>, Option<DirtyRect>) {
        let mut max_dhash = 0u32;
        let mut multi_dhash_tiles = 0u32;
        let mut luma_triggered = false;
        let mut total_shifted_10 = 0u32;
        let mut global_max_luma = 0u8;

        for t in 0..DHASH_TILES {
            if self.mask_clock_tile && t == CLOCK_TILE {
                continue;
            }
            let dh = tile_dhash_distance(a, b, t);
            max_dhash = max_dhash.max(dh);
            if dh >= 2 {
                multi_dhash_tiles += 1;
            }
            let (shifted10, max_delta, _) = tile_luma_diff(a, b, t, 10);
            let (shifted8, _, _) = tile_luma_diff(a, b, t, 8);
            total_shifted_10 += shifted10;
            global_max_luma = global_max_luma.max(max_delta);
            // Catches 44x22 toggle switches, 14px CVC contrast shifts, checkboxes, and status pills
            // even when sign-only gradient dHash flips 0-2 bits.
            if (shifted10 >= 3 && max_delta >= 14)
                || (shifted8 >= 6 && max_delta >= 10)
                || (shifted10 >= 2 && max_delta >= 28)
            {
                luma_triggered = true;
            }
        }
        if total_shifted_10 >= 4 && global_max_luma >= 12 {
            luma_triggered = true;
        }

        let reason = if max_dhash >= 3 || multi_dhash_tiles >= 2 {
            Some("dhash")
        } else if luma_triggered {
            Some("luma_sketch")
        } else if ax_delta >= 0.02 {
            Some("ax_delta")
        } else {
            None
        };
        let rect = reason.and_then(|_| self.changed_tile_rect(a, b, width, height));
        (reason, rect)
    }

    fn changed_tile_rect(
        &self,
        a: &FrameSignature,
        b: &FrameSignature,
        width: u32,
        height: u32,
    ) -> Option<DirtyRect> {
        let (mut min_tx, mut min_ty) = (8u32, 8u32);
        let (mut max_tx, mut max_ty) = (0u32, 0u32);
        let mut any = false;
        for ty in 0..8u32 {
            for tx in 0..8u32 {
                let t = (ty * 8 + tx) as usize;
                if self.mask_clock_tile && t == CLOCK_TILE {
                    continue;
                }
                let dh = tile_dhash_distance(a, b, t);
                let (shifted, max_delta, _) = tile_luma_diff(a, b, t, 10);
                if dh >= 2 || (shifted >= 2 && max_delta >= 12) {
                    any = true;
                    min_tx = min_tx.min(tx);
                    min_ty = min_ty.min(ty);
                    max_tx = max_tx.max(tx);
                    max_ty = max_ty.max(ty);
                }
            }
        }
        if !any {
            return None;
        }
        let x0 = (min_tx * width) / 8;
        let y0 = (min_ty * height) / 8;
        let x1 = (((max_tx + 1) * width) / 8).min(width);
        let y1 = (((max_ty + 1) * height) / 8).min(height);
        Some(DirtyRect {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        })
    }
}

/// One raw RGBA frame kept in the 2-slot `Zeroizing` pre-click RAM ring.
pub struct RingFrame {
    pub ts_ms: i64,
    pub width: u32,
    pub height: u32,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub rgba: Zeroizing<Vec<u8>>,
    pub sig: FrameSignature,
}

impl Drop for RingFrame {
    fn drop(&mut self) {
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
        self.sig.zeroize();
    }
}

/// 2-slot `Zeroizing` pre-click ring buffer + clamped `512x512` click crop extractor.
#[derive(Default)]
pub struct PreClickRing {
    slots: VecDeque<RingFrame>,
}

impl PreClickRing {
    pub const CAPACITY: usize = 2;

    pub fn new() -> Self {
        Self {
            slots: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    pub fn push(&mut self, frame: RingFrame) {
        if self.slots.len() >= Self::CAPACITY {
            // Dropped slot zeroizes its RGBA bytes automatically via Zeroizing<Vec<u8>>.
            self.slots.pop_front();
        }
        self.slots.push_back(frame);
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Freezes the newest pre-click frame at or before `click_ts_ms`.
    pub fn freeze_before_click(&self, click_ts_ms: i64) -> Option<&RingFrame> {
        self.slots
            .iter()
            .rev()
            .find(|slot| slot.ts_ms <= click_ts_ms)
    }

    /// Extracts a clamped `<= 512x512` PNG crop centered on `(cursor_x, cursor_y)`.
    pub fn extract_click_crop(
        rgba: &[u8],
        width: u32,
        height: u32,
        cursor_x: i32,
        cursor_y: i32,
    ) -> Result<(DirtyRect, Zeroizing<Vec<u8>>), String> {
        let (x, y, cw, ch, crop_rgba) =
            crop_rgba_centered(rgba, width, height, cursor_x, cursor_y, CLICK_CROP_EDGE)?;
        let png = encode_stripped_png(&crop_rgba, cw, ch)?;
        Ok((
            DirtyRect {
                x,
                y,
                width: cw,
                height: ch,
            },
            png,
        ))
    }

    /// Drops any buffered ring frames falling inside a taint window `[t0, t1]`.
    pub fn purge_range(&mut self, t0_ms: i64, t1_ms: i64) -> usize {
        let before = self.slots.len();
        self.slots.retain(|f| f.ts_ms < t0_ms || f.ts_ms > t1_ms);
        before - self.slots.len()
    }
}

/// One compressed pre-click frame kept in the recorder's bounded `Zeroizing` RAM ring.
pub(crate) struct PngRingFrame {
    pub ts_ms: i64,
    pub width: u32,
    pub height: u32,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub png: Zeroizing<Vec<u8>>,
    pub sig: FrameSignature,
}

impl PngRingFrame {
    pub(crate) fn take_png(&mut self) -> Zeroizing<Vec<u8>> {
        std::mem::take(&mut self.png)
    }

    pub(crate) fn take_metadata(&mut self) -> (String, String, String, String) {
        (
            std::mem::take(&mut self.app),
            std::mem::take(&mut self.bundle),
            std::mem::take(&mut self.window_title),
            std::mem::take(&mut self.url),
        )
    }
}

impl Drop for PngRingFrame {
    fn drop(&mut self) {
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
        self.sig.zeroize();
    }
}

/// Bounded `Zeroizing` pre-click ring holding compressed PNG bytes for dropped visual frames
/// (decoded only when promoted on click, and moved without full-res clones).
#[derive(Default)]
pub(crate) struct PngPreClickRing {
    slots: VecDeque<PngRingFrame>,
}

impl PngPreClickRing {
    pub const CAPACITY: usize = 4;

    pub fn new() -> Self {
        Self {
            slots: VecDeque::with_capacity(Self::CAPACITY),
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Inserts a dropped frame, coalescing in-place with an existing slot when `same_interval`
    /// holds (keeping the freshest timestamp in that interval) so post-click ambient bursts
    /// cannot evict an earlier pre-click candidate.
    pub fn push_coalesced<F>(&mut self, frame: PngRingFrame, mut same_interval: F)
    where
        F: FnMut(&PngRingFrame, &PngRingFrame) -> bool,
    {
        if let Some(pos) = self
            .slots
            .iter()
            .position(|slot| same_interval(slot, &frame))
        {
            if frame.ts_ms >= self.slots[pos].ts_ms {
                self.slots[pos] = frame;
            }
            return;
        }
        if self.slots.len() >= Self::CAPACITY {
            if let Some((oldest_idx, _)) =
                self.slots.iter().enumerate().min_by_key(|(_, s)| s.ts_ms)
            {
                self.slots.remove(oldest_idx);
            } else {
                self.slots.pop_front();
            }
        }
        self.slots.push_back(frame);
    }

    /// Removes and returns the newest matching pre-click slot by value (zero PNG clone).
    pub fn take_before_click<F>(&mut self, mut predicate: F) -> Option<PngRingFrame>
    where
        F: FnMut(&PngRingFrame) -> bool,
    {
        let (best_idx, _) = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| predicate(slot))
            .max_by_key(|(idx, slot)| (slot.ts_ms, *idx))?;
        self.slots.remove(best_idx)
    }

    pub fn remove_matching<F>(&mut self, mut predicate: F) -> usize
    where
        F: FnMut(&PngRingFrame) -> bool,
    {
        let before = self.slots.len();
        self.slots.retain(|slot| !predicate(slot));
        before - self.slots.len()
    }

    pub fn purge_range(&mut self, t0_ms: i64, t1_ms: i64) -> usize {
        let before = self.slots.len();
        self.slots.retain(|f| f.ts_ms < t0_ms || f.ts_ms > t1_ms);
        before - self.slots.len()
    }
}

/// Candidate frame held in the 2.5 s RAM holdback before committing to `hot.db`.
pub struct PendingFrame {
    pub ts_ms: i64,
    pub trigger: String,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub cursor_x: Option<i32>,
    pub cursor_y: Option<i32>,
    pub dirty_rect_json: String,
    pub width: u32,
    pub height: u32,
    pub png_bytes: Zeroizing<Vec<u8>>,
    pub crop_png_bytes: Option<Zeroizing<Vec<u8>>>,
    pub signature: FrameSignature,
    pub ax_diff: Zeroizing<String>,
    pub user_pinned: bool,
}

impl Drop for PendingFrame {
    fn drop(&mut self) {
        self.trigger.zeroize();
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
        self.dirty_rect_json.zeroize();
        self.signature.zeroize();
    }
}

/// Candidate interaction event held in the 2.5 s RAM holdback.
pub struct PendingEvent {
    pub ts_ms: i64,
    pub kind: String,
    pub app: String,
    pub bundle: String,
    pub window_title: String,
    pub url: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub detail_json: Zeroizing<String>,
}

impl Drop for PendingEvent {
    fn drop(&mut self) {
        self.kind.zeroize();
        self.app.zeroize();
        self.bundle.zeroize();
        self.window_title.zeroize();
        self.url.zeroize();
    }
}

/// Candidate transcript word held in the 2.5 s RAM holdback.
pub struct PendingWord {
    pub start_ms: i64,
    pub end_ms: i64,
    pub word: Zeroizing<String>,
    pub confidence_bp: i64,
    pub pass: i64,
}

pub enum PendingItem {
    Frame(Box<PendingFrame>),
    Event(PendingEvent),
    Word(PendingWord),
}

impl PendingItem {
    pub fn ts_ms(&self) -> i64 {
        self.span_ms().0
    }

    pub fn end_ms(&self) -> i64 {
        self.span_ms().1
    }

    pub fn span_ms(&self) -> (i64, i64) {
        match self {
            Self::Frame(f) => (f.ts_ms, f.ts_ms),
            Self::Event(e) => (e.ts_ms, e.ts_ms),
            Self::Word(w) => (w.start_ms, w.end_ms.max(w.start_ms)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaintOutcome {
    pub t0_ms: i64,
    pub t1_ms: i64,
    pub dropped_from_ram: usize,
}

/// 2.5 s `Zeroizing` RAM holdback queue. Nothing enters `hot.db` until it ages past
/// `holdback_ms` untainted, and `taint()` retroactively scrubs items before they ever hit disk.
pub struct HoldbackBuffer {
    holdback_ms: i64,
    queue: VecDeque<PendingItem>,
    taint_windows: Vec<(i64, i64)>,
    omitted_frames: BTreeSet<i64>,
    pub secret_drops: usize,
    pub keystroke_rejects: usize,
    pub taint_drops: usize,
}

impl HoldbackBuffer {
    pub fn new(holdback_ms: i64) -> Self {
        Self {
            holdback_ms: holdback_ms.max(0),
            queue: VecDeque::new(),
            taint_windows: Vec::new(),
            omitted_frames: BTreeSet::new(),
            secret_drops: 0,
            keystroke_rejects: 0,
            taint_drops: 0,
        }
    }

    pub fn holdback_ms(&self) -> i64 {
        self.holdback_ms
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub(crate) fn is_span_tainted(&self, start_ms: i64, end_ms: i64) -> bool {
        let hi = end_ms.max(start_ms);
        self.taint_windows
            .iter()
            .any(|&(t0, t1)| hi >= t0 && start_ms <= t1)
    }

    pub(crate) fn record_taint_drop(&mut self) {
        self.taint_drops += 1;
    }

    /// The live filmstrip addresses pictures by capture time. Removing one
    /// must also keep a delayed copy out of the ring and the next batch.
    pub(crate) fn omit_picture(&mut self, ts_ms: i64) {
        self.omitted_frames.insert(ts_ms);
        self.queue
            .retain(|item| !matches!(item, PendingItem::Frame(f) if f.ts_ms == ts_ms));
    }

    pub(crate) fn excludes_picture(&self, ts_ms: i64) -> bool {
        self.omitted_frames.contains(&ts_ms) || self.is_span_tainted(ts_ms, ts_ms)
    }

    /// Removes a recorder-synthesized `before_click` frame still sitting in RAM holdback when a
    /// delayed explicit `before_click` arrives for the same click. Returns `Some(user_pinned)`
    /// when a synthetic frame was removed so a pending pin can be transferred.
    pub(crate) fn remove_synthetic_before_click(
        &mut self,
        ts_ms: i64,
        app: &str,
        bundle: &str,
        window_title: &str,
        url: &str,
    ) -> Option<bool> {
        let pos = self.queue.iter().rposition(|item| match item {
            PendingItem::Frame(f) => {
                f.ts_ms == ts_ms
                    && f.trigger == "before_click"
                    && f.ax_diff.is_empty()
                    && f.app == app
                    && f.bundle == bundle
                    && f.window_title == window_title
                    && f.url == url
            }
            _ => false,
        })?;
        match self.queue.remove(pos) {
            Some(PendingItem::Frame(f)) => Some(f.user_pinned),
            _ => None,
        }
    }

    /// Returns `(start_ms, end_ms)` spans of buffered transcript words overlapping `[lo_ms, hi_ms]`.
    pub(crate) fn word_spans_in(&self, lo_ms: i64, hi_ms: i64) -> Vec<(i64, i64)> {
        self.queue
            .iter()
            .filter_map(|item| match item {
                PendingItem::Word(w) => {
                    let s = w.start_ms;
                    let e = w.end_ms.max(w.start_ms);
                    (e >= lo_ms && s <= hi_ms).then_some((s, e))
                }
                _ => None,
            })
            .collect()
    }

    /// Drops buffered transcript words overlapping `[t0_ms, t1_ms]` without touching frames/events.
    pub(crate) fn purge_words_range(&mut self, t0_ms: i64, t1_ms: i64) -> usize {
        let before = self.queue.len();
        self.queue.retain(|item| match item {
            PendingItem::Word(w) => {
                let s = w.start_ms;
                let e = w.end_ms.max(w.start_ms);
                e < t0_ms || s > t1_ms
            }
            PendingItem::Frame(_) | PendingItem::Event(_) => true,
        });
        let dropped = before - self.queue.len();
        self.taint_drops += dropped;
        dropped
    }

    pub fn push_frame(&mut self, frame: PendingFrame) -> Result<bool, &'static str> {
        if contains_secret_anywhere(&[
            &frame.trigger,
            &frame.window_title,
            &frame.url,
            &frame.ax_diff,
            &frame.app,
            &frame.bundle,
            &frame.dirty_rect_json,
        ]) {
            self.secret_drops += 1;
            return Err("secret_detected");
        }
        if self.excludes_picture(frame.ts_ms) {
            self.taint_drops += 1;
            return Ok(false);
        }
        self.queue.push_back(PendingItem::Frame(Box::new(frame)));
        Ok(true)
    }

    pub fn push_event(&mut self, event: PendingEvent) -> Result<bool, &'static str> {
        if is_keystroke_event(&event.kind) {
            self.keystroke_rejects += 1;
            return Err("keystroke_event_rejected");
        }
        if [
            &event.kind,
            &event.window_title,
            &event.url,
            &event.detail_json,
            &event.app,
            &event.bundle,
        ]
        .iter()
        .any(|text| super::contains_sensitive_text(text))
        {
            self.secret_drops += 1;
            return Err("secret_detected");
        }
        if self.is_span_tainted(event.ts_ms, event.ts_ms) {
            self.taint_drops += 1;
            return Ok(false);
        }
        self.queue.push_back(PendingItem::Event(event));
        Ok(true)
    }

    pub fn push_word(&mut self, word: PendingWord) -> Result<bool, &'static str> {
        if contains_secret_anywhere(&[&word.word]) {
            self.secret_drops += 1;
            return Err("secret_detected");
        }
        if self.is_span_tainted(word.start_ms, word.end_ms) {
            self.taint_drops += 1;
            return Ok(false);
        }
        self.queue.push_back(PendingItem::Word(word));
        Ok(true)
    }

    /// Pins any buffered frame closest to `ts_ms` (within 2.5 s). Returns true if matched in RAM.
    pub fn pin_near(&mut self, ts_ms: i64) -> bool {
        let best = self
            .queue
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

    /// Retroactively drops every buffered frame/event/word overlapping `[ts_ms - window_ms, ts_ms]`.
    pub fn taint(&mut self, ts_ms: i64, window_ms: i64, _reason: &str) -> TaintOutcome {
        let t0_ms = ts_ms.saturating_sub(window_ms.max(0));
        let t1_ms = ts_ms;
        self.taint_windows.push((t0_ms, t1_ms));
        let before = self.queue.len();
        self.queue.retain(|item| {
            let (s, e) = item.span_ms();
            e < t0_ms || s > t1_ms
        });
        let dropped = before - self.queue.len();
        self.taint_drops += dropped;
        TaintOutcome {
            t0_ms,
            t1_ms,
            dropped_from_ram: dropped,
        }
    }

    /// Drains all items whose end timestamp has cleared the holdback window at `now_ms`.
    pub fn drain_ready(&mut self, now_ms: i64) -> Vec<PendingItem> {
        let cutoff = now_ms.saturating_sub(self.holdback_ms);
        let mut ready = Vec::new();
        let mut keep = VecDeque::with_capacity(self.queue.len());
        while let Some(item) = self.queue.pop_front() {
            let (s, e) = item.span_ms();
            if e <= cutoff {
                if self.is_span_tainted(s, e) {
                    self.taint_drops += 1;
                } else {
                    ready.push(item);
                }
            } else {
                keep.push_back(item);
            }
        }
        self.queue = keep;
        ready
    }

    /// Drains all remaining untainted items (used on clean `stop` / EOF).
    pub fn drain_all(&mut self) -> Vec<PendingItem> {
        let mut ready = Vec::with_capacity(self.queue.len());
        while let Some(item) = self.queue.pop_front() {
            let (s, e) = item.span_ms();
            if self.is_span_tainted(s, e) {
                self.taint_drops += 1;
            } else {
                ready.push(item);
            }
        }
        ready
    }
}

#[cfg(test)]
mod tests;
