//! $4\times 4$ tiled `dHash` (`[u64; 16]`, 128 B) for appshot ring similarity scoring.
//!
//! Each of the 16 tiles (`4x4` grid) computes a 64-bit `9x8` horizontal gradient hash
//! without heap allocation.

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn make_rgba_frame(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                let v = ((x / 7 + y / 4 + u32::from(seed)) % 256) as u8;
                rgba[off] = v;
                rgba[off + 1] = v.wrapping_add(17);
                rgba[off + 2] = v.wrapping_mul(3);
                rgba[off + 3] = 255;
            }
        }
        rgba
    }

    #[test]
    fn round_trip_128_byte_serialization_and_normalized_distance() {
        let frame = make_rgba_frame(640, 400, 1);
        let hash = TiledDhash::from_rgba(&frame, 640, 400).unwrap();
        let bytes = hash.to_bytes();
        assert_eq!(bytes.len(), 128);
        assert_eq!(TiledDhash::from_bytes(&bytes), hash);
        assert_eq!(hash.normalized_distance(&hash), 0.0);

        let inverted: Vec<u8> = frame
            .chunks_exact(4)
            .flat_map(|px| [255 - px[0], 255 - px[1], 255 - px[2], px[3]])
            .collect();
        let other = TiledDhash::from_rgba(&inverted, 640, 400).unwrap();
        let dist = hash.normalized_distance(&other);
        assert!(dist > 0.0 && dist <= 1.0, "unexpected distance {dist}");
    }

    #[test]
    fn tiled_dhash_frame_latency_is_fast() {
        let (w, h) = (1568u32, 980u32);
        let rgba = make_rgba_frame(w, h, 7);
        let iters = 200u32;
        let start = Instant::now();
        let mut acc = 0u64;
        for _ in 0..iters {
            let hash = TiledDhash::from_rgba(&rgba, w, h).unwrap();
            acc ^= hash.0[0];
        }
        let per_frame_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
        println!("[appshot dhash] 1568x980 rgba per-frame latency = {per_frame_ms:.4} ms");
        assert_ne!(acc, u64::MAX);
        // Release enforces the strict < 0.15 ms budget; debug builds run unoptimized.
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
