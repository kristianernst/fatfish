//! Carbon H6 $4\times 4$ tiled `dHash` (`[u64; 16]`, 128 B) + hybrid AX token-delta dedup.
//!
//! Each of the 16 tiles (`4x4` grid) computes a 64-bit `9x8` horizontal gradient hash
//! without heap allocation. Isolated corner/chrome clock ticks and single-caret blinks are
//! suppressed while 1-line terminal changes, modals, and AX text deltas trigger capture.

use std::collections::HashMap;

/// Number of tiles along each axis (`4x4 = 16` tiles, 128 bytes total).
pub const TILE_GRID: usize = 4;
pub const TILE_COUNT: usize = TILE_GRID * TILE_GRID;
/// `9x8` samples per tile yield `8x8 = 64` horizontal gradient bits.
const SAMPLE_COLS: usize = 9;
const SAMPLE_ROWS: usize = 8;
/// Cap sub-samples per cell axis so any frame up to `1568x1568` finishes in `< 0.15 ms`.
const MAX_CELL_SAMPLES: usize = 6;

/// $4\times 4$ tiled perceptual difference hash (`[u64; 16]`, 128 bytes).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TiledDhash(pub [u64; TILE_COUNT]);

impl TiledDhash {
    /// Computes the $4\times 4$ tiled `dHash` directly from an 8-bit grayscale luma buffer.
    pub fn from_luma(luma: &[u8], width: u32, height: u32) -> Result<Self, &'static str> {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || luma.len() != w.saturating_mul(h) {
            return Err("invalid_image");
        }
        Ok(Self(compute_tiles(w, h, |x, y| u32::from(luma[y * w + x]))))
    }

    /// Computes the $4\times 4$ tiled `dHash` directly from an RGBA8 buffer without allocating
    /// a grayscale copy (integer Rec.601 luma `(77*R + 150*G + 29*B) >> 8`).
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32) -> Result<Self, &'static str> {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || rgba.len() != w.saturating_mul(h).saturating_mul(4) {
            return Err("invalid_image");
        }
        Ok(Self(compute_tiles(w, h, |x, y| {
            let off = (y * w + x) * 4;
            (77 * u32::from(rgba[off])
                + 150 * u32::from(rgba[off + 1])
                + 29 * u32::from(rgba[off + 2]))
                >> 8
        })))
    }

    /// Serializes as 128 little-endian bytes for `appshot_meta.tiled_dhash`.
    pub fn to_bytes(&self) -> [u8; 128] {
        let mut out = [0u8; 128];
        for (i, &word) in self.0.iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    /// Deserializes from 128 little-endian bytes.
    pub fn from_bytes(bytes: &[u8; 128]) -> Self {
        let mut tiles = [0u64; TILE_COUNT];
        for (i, slot) in tiles.iter_mut().enumerate() {
            let chunk: [u8; 8] = bytes[i * 8..i * 8 + 8].try_into().expect("8 bytes");
            *slot = u64::from_le_bytes(chunk);
        }
        Self(tiles)
    }

    /// Per-tile Hamming distances (`0..=64` each).
    pub fn tile_distances(&self, other: &Self) -> [u32; TILE_COUNT] {
        let mut dist = [0u32; TILE_COUNT];
        for (d, (a, b)) in dist.iter_mut().zip(self.0.iter().zip(other.0.iter())) {
            *d = (a ^ b).count_ones();
        }
        dist
    }

    /// Total Hamming distance across all 16 tiles (`0..=1024`).
    pub fn total_distance(&self, other: &Self) -> u32 {
        self.0
            .iter()
            .zip(other.0.iter())
            .map(|(a, b)| (a ^ b).count_ones())
            .sum()
    }

    /// Normalized visual distance in `[0.0, 1.0]`.
    pub fn normalized_distance(&self, other: &Self) -> f64 {
        f64::from(self.total_distance(other)) / 1024.0
    }
}

#[inline(always)]
fn compute_tiles(w: usize, h: usize, sample: impl Fn(usize, usize) -> u32) -> [u64; TILE_COUNT] {
    let mut hashes = [0u64; TILE_COUNT];
    for ty in 0..TILE_GRID {
        let tile_y0 = ty * h / TILE_GRID;
        let tile_y1 = ((ty + 1) * h / TILE_GRID).max(tile_y0 + 1).min(h);
        let tile_h = tile_y1 - tile_y0;
        for tx in 0..TILE_GRID {
            let tile_x0 = tx * w / TILE_GRID;
            let tile_x1 = ((tx + 1) * w / TILE_GRID).max(tile_x0 + 1).min(w);
            let tile_w = tile_x1 - tile_x0;
            let mut hash = 0u64;
            let mut bit = 0u32;
            for r in 0..SAMPLE_ROWS {
                let y0 = tile_y0 + r * tile_h / SAMPLE_ROWS;
                let y1 = (tile_y0 + (r + 1) * tile_h / SAMPLE_ROWS)
                    .max(y0 + 1)
                    .min(h);
                let step_y = ((y1 - y0) / MAX_CELL_SAMPLES).max(1);
                let mut row_means = [0u32; SAMPLE_COLS];
                for (c, mean) in row_means.iter_mut().enumerate() {
                    let x0 = tile_x0 + c * tile_w / SAMPLE_COLS;
                    let x1 = (tile_x0 + (c + 1) * tile_w / SAMPLE_COLS)
                        .max(x0 + 1)
                        .min(w);
                    let step_x = ((x1 - x0) / MAX_CELL_SAMPLES).max(1);
                    let mut sum = 0u32;
                    let mut count = 0u32;
                    let mut y = y0;
                    while y < y1 {
                        let mut x = x0;
                        while x < x1 {
                            sum += sample(x, y);
                            count += 1;
                            x += step_x;
                        }
                        y += step_y;
                    }
                    *mean = sum / count.max(1);
                }
                for c in 0..8 {
                    if row_means[c] > row_means[c + 1] {
                        hash |= 1u64 << bit;
                    }
                    bit += 1;
                }
            }
            hashes[ty * TILE_GRID + tx] = hash;
        }
    }
    hashes
}

/// Hybrid visual + AX text dedup thresholds.
#[derive(Clone, Copy, Debug)]
pub struct DedupConfig {
    /// Minimum Hamming distance for a tile to count as changed.
    pub tile_hamming_threshold: u32,
    /// Number of changed tiles that triggers capture regardless of position.
    pub min_changed_tiles: usize,
    /// Higher Hamming threshold for a single non-chrome content tile (rows 1..=3) to trigger alone.
    pub single_content_tile_threshold: u32,
    /// Multiset Jaccard token-delta threshold on AX text (`0.0..=1.0`).
    pub ax_token_delta_threshold: f64,
}

impl Default for DedupConfig {
    fn default() -> Self {
        Self {
            tile_hamming_threshold: 3,
            min_changed_tiles: 2,
            single_content_tile_threshold: 6,
            ax_token_delta_threshold: 0.03,
        }
    }
}

/// Dedup evaluation result with exact diagnostics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DedupDecision {
    pub capture: bool,
    pub changed_tiles: usize,
    pub max_content_tile_distance: u32,
    pub total_distance: u32,
    pub ax_token_delta: f64,
}

/// Multiset Jaccard token delta between two AX text snapshots (`0.0` identical, `1.0` disjoint).
pub fn ax_token_delta(prev: &str, curr: &str) -> f64 {
    let prev_map = token_counts(prev);
    let curr_map = token_counts(curr);
    if prev_map.is_empty() && curr_map.is_empty() {
        return 0.0;
    }
    let mut intersection = 0usize;
    let mut union = 0usize;
    for (tok, &p) in &prev_map {
        let c = curr_map.get(tok).copied().unwrap_or(0);
        intersection += p.min(c);
        union += p.max(c);
    }
    for (tok, &c) in &curr_map {
        if !prev_map.contains_key(tok) {
            union += c;
        }
    }
    if union == 0 {
        0.0
    } else {
        1.0 - (intersection as f64 / union as f64)
    }
}

fn token_counts(text: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    let mut token = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            for lower in ch.to_lowercase() {
                token.push(lower);
            }
        } else if !token.is_empty() {
            *counts.entry(std::mem::take(&mut token)).or_insert(0) += 1;
        }
    }
    if !token.is_empty() {
        *counts.entry(token).or_insert(0) += 1;
    }
    counts
}

/// Hybrid $4\times 4$ tiled `dHash` + AX token-delta trigger decision.
///
/// Triggers when:
/// - `>= min_changed_tiles` tiles exceed `tile_hamming_threshold`, OR
/// - any non-chrome content tile (tiles `4..16`, excluding top chrome row `0..4`)
///   reaches `single_content_tile_threshold`, OR
/// - AX token-delta reaches `ax_token_delta_threshold`.
pub fn evaluate_dedup(
    prev_hash: &TiledDhash,
    curr_hash: &TiledDhash,
    prev_ax: &str,
    curr_ax: &str,
    config: DedupConfig,
) -> DedupDecision {
    let distances = prev_hash.tile_distances(curr_hash);
    let changed_tiles = distances
        .iter()
        .filter(|&&d| d >= config.tile_hamming_threshold)
        .count();
    let max_content_tile_distance = distances[TILE_GRID..].iter().copied().max().unwrap_or(0);
    let total_distance = distances.iter().sum();
    let delta = ax_token_delta(prev_ax, curr_ax);
    let capture = changed_tiles >= config.min_changed_tiles
        || max_content_tile_distance >= config.single_content_tile_threshold
        || delta >= config.ax_token_delta_threshold;
    DedupDecision {
        capture,
        changed_tiles,
        max_content_tile_distance,
        total_distance,
        ax_token_delta: delta,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn make_terminal_frame(w: u32, h: u32) -> Vec<u8> {
        // Dark terminal canvas with a subtle top chrome strip and existing prompt lines.
        let mut luma = vec![16u8; (w * h) as usize];
        for y in 0..28.min(h) {
            for x in 0..w {
                luma[(y * w + x) as usize] = 36;
            }
        }
        // Existing prompt lines in rows 1..10.
        for line in 0..10u32 {
            let y0 = 60 + line * 28;
            for y in y0..(y0 + 12).min(h) {
                for x in 32..(32 + 260 + (line % 4) * 90).min(w) {
                    if (x / 7 + y / 4) % 3 != 0 {
                        luma[(y * w + x) as usize] = 210;
                    }
                }
            }
        }
        luma
    }

    fn draw_clock_digits(luma: &mut [u8], w: u32, seed: u32) {
        // Top-right menu-bar clock inside tile 3 (last 70px horizontally, y=6..20).
        let x0 = w - 64;
        for dy in 0..12u32 {
            for dx in 0..48u32 {
                let on = (dx / 6 + dy / 3 + seed).is_multiple_of(2);
                luma[((6 + dy) * w + (x0 + dx)) as usize] = if on { 220 } else { 36 };
            }
        }
    }

    fn draw_blinking_caret(luma: &mut [u8], w: u32, x: u32, y: u32, on: bool) {
        // 2x14 px blinking cursor at the prompt.
        for dy in 0..14u32 {
            for dx in 0..2u32 {
                luma[((y + dy) * w + (x + dx)) as usize] = if on { 235 } else { 16 };
            }
        }
    }

    fn draw_terminal_output_line(luma: &mut [u8], w: u32, y0: u32, seed: u32) {
        // Realistic 1-line terminal output spanning ~640 px across multiple tiles with word gaps.
        let line_w = 560 + (seed % 320);
        for y in y0..y0 + 14 {
            for x in 24..(24 + line_w).min(w - 16) {
                let word_gap = ((x + seed * 13) % 78) > 64;
                let glyph = (x / 5 + y / 3 + seed).is_multiple_of(2);
                if !word_gap && glyph {
                    luma[(y * w + x) as usize] = 230;
                }
            }
        }
    }

    fn draw_modal(luma: &mut [u8], w: u32, h: u32, seed: u32) {
        let mw = 420 + (seed % 120);
        let mh = 220 + (seed % 80);
        let x0 = (w - mw) / 2;
        let y0 = (h - mh) / 2;
        for y in y0..y0 + mh {
            for x in x0..x0 + mw {
                let border = x < x0 + 3 || x + 3 >= x0 + mw || y < y0 + 3 || y + 3 >= y0 + mh;
                luma[(y * w + x) as usize] = if border { 240 } else { 64 };
            }
        }
    }

    #[test]
    fn round_trip_128_byte_serialization() {
        let frame = make_terminal_frame(640, 400);
        let hash = TiledDhash::from_luma(&frame, 640, 400).unwrap();
        let bytes = hash.to_bytes();
        assert_eq!(bytes.len(), 128);
        assert_eq!(TiledDhash::from_bytes(&bytes), hash);
    }

    #[test]
    fn synthetic_clock_caret_fpr_and_terminal_modal_fnr_meet_h6_gates() {
        let (w, h) = (1280u32, 800u32);
        let base = make_terminal_frame(w, h);
        let base_ax = "Terminal — cargo test\nrunning 42 tests\ntest result: ok.";
        let config = DedupConfig::default();

        // 240 synthetic negative frames: 120 clock ticks + 120 blinking carets (AX unchanged).
        let mut false_positives = 0usize;
        let total_neg = 240usize;
        for i in 0..120u32 {
            let mut prev = base.clone();
            let mut curr = base.clone();
            draw_clock_digits(&mut prev, w, i);
            draw_clock_digits(&mut curr, w, i + 1);
            let hp = TiledDhash::from_luma(&prev, w, h).unwrap();
            let hc = TiledDhash::from_luma(&curr, w, h).unwrap();
            if evaluate_dedup(&hp, &hc, base_ax, base_ax, config).capture {
                false_positives += 1;
            }
        }
        for i in 0..120u32 {
            let cx = 40 + (i * 9) % (w - 100);
            let cy = 340 + (i * 17) % (h - 380);
            let mut prev = base.clone();
            let mut curr = base.clone();
            draw_blinking_caret(&mut prev, w, cx, cy, false);
            draw_blinking_caret(&mut curr, w, cx, cy, true);
            let hp = TiledDhash::from_luma(&prev, w, h).unwrap();
            let hc = TiledDhash::from_luma(&curr, w, h).unwrap();
            if evaluate_dedup(&hp, &hc, base_ax, base_ax, config).capture {
                false_positives += 1;
            }
        }
        let fpr = false_positives as f64 / total_neg as f64;
        println!(
            "[appshot dhash] clock/caret FPR = {:.3}% ({false_positives}/{total_neg})",
            fpr * 100.0
        );
        assert!(
            fpr < 0.005,
            "clock/caret FPR {fpr:.4} ({false_positives}/{total_neg}) must be < 0.5%"
        );

        // 240 synthetic positive frames: 180 1-line terminal outputs (visual-only AND hybrid)
        // + 60 modal dialogs.
        let mut false_negatives = 0usize;
        let total_pos = 240usize;
        let base_hash = TiledDhash::from_luma(&base, w, h).unwrap();
        for i in 0..180u32 {
            let mut curr = base.clone();
            let y0 = 360 + (i * 19) % (h - 400);
            draw_terminal_output_line(&mut curr, w, y0, i);
            let hc = TiledDhash::from_luma(&curr, w, h).unwrap();
            // Even with unchanged AX (e.g. canvas terminal), visual tiled dHash must catch it.
            if !evaluate_dedup(&base_hash, &hc, base_ax, base_ax, config).capture {
                false_negatives += 1;
            }
        }
        for i in 0..60u32 {
            let mut curr = base.clone();
            draw_modal(&mut curr, w, h, i);
            let hc = TiledDhash::from_luma(&curr, w, h).unwrap();
            if !evaluate_dedup(&base_hash, &hc, base_ax, base_ax, config).capture {
                false_negatives += 1;
            }
        }
        let fnr = false_negatives as f64 / total_pos as f64;
        println!(
            "[appshot dhash] 1-line terminal/modal FNR = {:.3}% ({false_negatives}/{total_pos})",
            fnr * 100.0
        );
        assert!(
            fnr < 0.01,
            "1-line terminal/modal FNR {fnr:.4} ({false_negatives}/{total_pos}) must be < 1.0%"
        );

        // Hybrid AX token-delta alone also triggers when a short terminal line changes text.
        let next_ax = format!("{base_ax}\nerror[E0308]: mismatched types in src/appshot/dhash.rs");
        assert!(evaluate_dedup(&base_hash, &base_hash, base_ax, &next_ax, config).capture);
    }

    #[test]
    fn tiled_dhash_frame_latency_is_fast() {
        let (w, h) = (1568u32, 980u32);
        let luma = make_terminal_frame(w, h);
        let iters = 200u32;
        let start = Instant::now();
        let mut acc = 0u64;
        for _ in 0..iters {
            let hash = TiledDhash::from_luma(&luma, w, h).unwrap();
            acc ^= hash.0[0];
        }
        let per_frame_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        println!("[appshot dhash] 1568x980 luma per-frame latency = {per_frame_ms:.4} ms");
        assert_ne!(acc, u64::MAX);
        // Release enforces the strict Carbon H6 < 0.15 ms budget; debug builds run unoptimized.
        #[cfg(not(debug_assertions))]
        assert!(
            per_frame_ms < 0.15,
            "tiled dHash took {per_frame_ms:.4} ms/frame (budget < 0.15 ms)"
        );
        #[cfg(debug_assertions)]
        assert!(
            per_frame_ms < 10.0,
            "debug tiled dHash unexpectedly slow: {per_frame_ms:.4} ms/frame"
        );
    }
}
