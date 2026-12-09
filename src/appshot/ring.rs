//! 512 MiB rolling image ring eviction utility $U(i)$.
//!
//! When total unpinned image payload bytes exceed the ring cap (`512 MiB` by default),
//! unpinned images are greedily evicted in ascending retention utility order:
//!
//! $$U(i) = w_R R(i) + w_S \min(S(i), 2.0) + w_N N(i)$$
//!
//! - Pinned images ($p_i = 1$) are never evicted ($U = +\infty$), yet still act as
//!   surviving neighbors for spacing and visual novelty of adjacent unpinned frames.
//! - Dense bursts thin logarithmically as removing alternate frames doubles surviving
//!   neighbors' spacing $\Delta t_i$, preserving timeline anchors and recent moments.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};

use super::dhash::TiledDhash;

/// Default rolling cap on unpinned image payload bytes (`512 MiB`).
pub const DEFAULT_IMAGE_RING_BYTES: u64 = 512 * 1024 * 1024;

const RECENCY_SCALE_SECS: f64 = 3600.0;
const MIN_SPACING_SECS: f64 = 60.0;
const LOG_THIN_ALPHA: f64 = 0.05;
const WEIGHT_RECENCY: f64 = 0.40;
const WEIGHT_SPACING: f64 = 0.40;
const WEIGHT_NOVELTY: f64 = 0.20;

/// One retained image entry eligible for ring accounting.
#[derive(Clone, Debug)]
pub struct RingEntry {
    pub observation_id: String,
    pub payload_id: String,
    pub encoded_bytes: u64,
    /// Capture wall timestamp in seconds since Unix epoch.
    pub captured_secs: f64,
    /// Pinned frames ($p_i = 1$) are never evicted.
    pub pinned: bool,
    /// Optional $4\times 4$ tiled `dHash` for visual novelty scoring.
    pub dhash: Option<TiledDhash>,
}

/// Computes the retention utility $U(i)$ for entry `idx` among currently surviving items
/// sorted chronologically. Returns `f64::INFINITY` for pinned items.
#[cfg(test)]
pub fn retention_utility(entries: &[RingEntry], alive: &[bool], idx: usize, now_secs: f64) -> f64 {
    utility_at(entries.len(), |i| &entries[i], alive, idx, now_secs)
}

fn utility_with_neighbors(
    item: &RingEntry,
    prev: Option<&RingEntry>,
    next: Option<&RingEntry>,
    now_secs: f64,
) -> f64 {
    if item.pinned {
        return f64::INFINITY;
    }
    let age = (now_secs - item.captured_secs).max(0.0);
    let recency = 1.0 / (1.0 + (1.0 + age / RECENCY_SCALE_SECS).ln());

    // Removing `idx` merges `[prev, idx]` and `[idx, next]` into a gap of `left + right`.
    // Scoring by half that resulting hole `(left + right) / 2` makes greedy eviction thin
    // dense bursts evenly (alternating frames) instead of collapsing them from one edge.
    let dt = match (prev, next) {
        (Some(p), Some(n)) => {
            let left = (item.captured_secs - p.captured_secs).max(0.0);
            let right = (n.captured_secs - item.captured_secs).max(0.0);
            0.5 * (left + right)
        }
        (Some(p), None) => (item.captured_secs - p.captured_secs).max(0.0),
        (None, Some(n)) => (n.captured_secs - item.captured_secs).max(0.0),
        (None, None) => f64::MAX,
    };

    let spacing = if dt == f64::MAX {
        2.0
    } else {
        let target = MIN_SPACING_SECS + LOG_THIN_ALPHA * age;
        let denom = (1.0 + target / MIN_SPACING_SECS).ln().max(1e-6);
        ((1.0 + dt / MIN_SPACING_SECS).ln() / denom).min(2.0)
    };

    let novelty = match (prev, next) {
        (Some(p), Some(n)) => {
            pair_novelty(item.dhash, p.dhash).min(pair_novelty(item.dhash, n.dhash))
        }
        (Some(p), None) => pair_novelty(item.dhash, p.dhash),
        (None, Some(n)) => pair_novelty(item.dhash, n.dhash),
        (None, None) => 1.0,
    };

    WEIGHT_RECENCY * recency + WEIGHT_SPACING * spacing + WEIGHT_NOVELTY * novelty
}

#[cfg(test)]
fn utility_at<'a>(
    len: usize,
    entry_at: impl Fn(usize) -> &'a RingEntry,
    alive: &[bool],
    idx: usize,
    now_secs: f64,
) -> f64 {
    let item = entry_at(idx);
    if item.pinned {
        return f64::INFINITY;
    }
    let prev = (0..idx).rev().find(|&j| alive[j]).map(&entry_at);
    let next = (idx + 1..len).find(|&j| alive[j]).map(&entry_at);
    utility_with_neighbors(item, prev, next, now_secs)
}

#[derive(Clone, Copy, Debug)]
struct HeapItem {
    utility: f64,
    pos: usize,
    version: u32,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.utility.to_bits() == other.utility.to_bits()
            && self.pos == other.pos
            && self.version == other.version
    }
}

impl Eq for HeapItem {}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.utility
            .total_cmp(&other.utility)
            .then_with(|| self.pos.cmp(&other.pos))
            .then_with(|| self.version.cmp(&other.version))
    }
}

fn pair_novelty(a: Option<TiledDhash>, b: Option<TiledDhash>) -> f64 {
    match (a, b) {
        (Some(ha), Some(hb)) => ha.normalized_distance(&hb),
        _ => 0.5,
    }
}

struct PayloadAccounting {
    bytes: u64,
    pinned_refs: usize,
    unpinned_refs: usize,
}

/// Selects `observation_id`s whose `image` payloads should be evicted so total unpinned image
/// bytes fall at or below `cap_bytes`. Pinned entries are never returned.
pub fn select_evictions(entries: &[RingEntry], now_secs: f64, cap_bytes: u64) -> Vec<String> {
    if entries.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| {
        entries[a]
            .captured_secs
            .total_cmp(&entries[b].captured_secs)
            .then_with(|| entries[a].observation_id.cmp(&entries[b].observation_id))
    });

    // Track bytes and pinned/unpinned ref counts per payload_id in one map so deduplicated
    // image payloads only count against the unpinned quota when no pinned reference survives.
    let mut payloads: HashMap<&str, PayloadAccounting> = HashMap::with_capacity(entries.len());
    for &idx in &order {
        let entry = &entries[idx];
        let acc = payloads
            .entry(entry.payload_id.as_str())
            .or_insert(PayloadAccounting {
                bytes: entry.encoded_bytes,
                pinned_refs: 0,
                unpinned_refs: 0,
            });
        acc.bytes = entry.encoded_bytes;
        if entry.pinned {
            acc.pinned_refs += 1;
        } else {
            acc.unpinned_refs += 1;
        }
    }

    let mut unpinned_total: u64 = payloads
        .values()
        .filter(|acc| acc.unpinned_refs > 0 && acc.pinned_refs == 0)
        .map(|acc| acc.bytes)
        .sum();

    if unpinned_total <= cap_bytes {
        return Vec::new();
    }

    let effective_now = entries
        .iter()
        .map(|e| e.captured_secs)
        .fold(now_secs, f64::max);
    let len = order.len();
    let mut alive = vec![true; len];
    let mut prev: Vec<Option<usize>> = (0..len).map(|i| i.checked_sub(1)).collect();
    let mut next: Vec<Option<usize>> = (0..len).map(|i| (i + 1 < len).then_some(i + 1)).collect();
    let mut version = vec![0u32; len];

    let mut initial = Vec::with_capacity(len);
    for pos in 0..len {
        let item = &entries[order[pos]];
        if item.pinned {
            continue;
        }
        let u = utility_with_neighbors(
            item,
            prev[pos].map(|p| &entries[order[p]]),
            next[pos].map(|n| &entries[order[n]]),
            effective_now,
        );
        initial.push(Reverse(HeapItem {
            utility: u,
            pos,
            version: 0,
        }));
    }
    let mut heap = BinaryHeap::from(initial);
    let mut evicted = Vec::new();

    while unpinned_total > cap_bytes {
        let pos = loop {
            let Some(Reverse(top)) = heap.pop() else {
                break None;
            };
            if alive[top.pos] && version[top.pos] == top.version {
                break Some(top.pos);
            }
        };
        let Some(pos) = pos else {
            break;
        };
        alive[pos] = false;
        let p = prev[pos];
        let n = next[pos];
        if let Some(p_idx) = p {
            next[p_idx] = n;
        }
        if let Some(n_idx) = n {
            prev[n_idx] = p;
        }
        for neighbor in [p, n].into_iter().flatten() {
            let n_item = &entries[order[neighbor]];
            if n_item.pinned {
                continue;
            }
            version[neighbor] = version[neighbor].wrapping_add(1);
            let u = utility_with_neighbors(
                n_item,
                prev[neighbor].map(|lp| &entries[order[lp]]),
                next[neighbor].map(|rn| &entries[order[rn]]),
                effective_now,
            );
            heap.push(Reverse(HeapItem {
                utility: u,
                pos: neighbor,
                version: version[neighbor],
            }));
        }

        let entry = &entries[order[pos]];
        evicted.push(entry.observation_id.clone());

        if let Some(acc) = payloads.get_mut(entry.payload_id.as_str()) {
            acc.unpinned_refs = acc.unpinned_refs.saturating_sub(1);
            if acc.unpinned_refs == 0 && acc.pinned_refs == 0 {
                unpinned_total = unpinned_total.saturating_sub(acc.bytes);
            }
        }
    }

    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_from_seed(seed: u64) -> TiledDhash {
        let mut tiles = [0u64; 16];
        for (i, slot) in tiles.iter_mut().enumerate() {
            *slot = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((i as u64 + 1) << 3);
        }
        TiledDhash(tiles)
    }

    #[test]
    fn ring_eviction_preserves_all_pinned_and_thins_dense_bursts_logarithmically() {
        let now = 10.0 * 86_400.0; // Day 10
        let mut entries = Vec::new();

        // 5 pinned images spread across 6 days (1000 B each).
        for i in 0..5u32 {
            entries.push(RingEntry {
                observation_id: format!("pin-{i}"),
                payload_id: format!("p-pin-{i}"),
                encoded_bytes: 1_000,
                captured_secs: now - f64::from(i + 1) * 86_400.0,
                pinned: true,
                dhash: Some(hash_from_seed(100 + u64::from(i))),
            });
        }

        // Dense burst of 40 visually near-identical frames 2 seconds apart, 3 days ago.
        let burst_base = hash_from_seed(777);
        for i in 0..40u32 {
            let mut h = burst_base;
            h.0[0] ^= u64::from(i % 2); // tiny 1-bit jitter
            entries.push(RingEntry {
                observation_id: format!("burst-{i:02}"),
                payload_id: format!("p-burst-{i:02}"),
                encoded_bytes: 1_000,
                captured_secs: now - 3.0 * 86_400.0 + f64::from(i) * 2.0,
                pinned: false,
                dhash: Some(h),
            });
        }

        // 6 isolated anchor frames 12 hours apart with distinct visuals.
        for i in 0..6u32 {
            entries.push(RingEntry {
                observation_id: format!("anchor-{i}"),
                payload_id: format!("p-anchor-{i}"),
                encoded_bytes: 1_000,
                captured_secs: now - (5.0 * 86_400.0) + f64::from(i) * 12.0 * 3600.0,
                pinned: false,
                dhash: Some(hash_from_seed(2000 + u64::from(i) * 97)),
            });
        }

        // 8 recent high-value frames in the last 16 minutes (120 s apart).
        for i in 0..8u32 {
            entries.push(RingEntry {
                observation_id: format!("recent-{i}"),
                payload_id: format!("p-recent-{i}"),
                encoded_bytes: 1_000,
                captured_secs: now - f64::from(8 - i) * 120.0,
                pinned: false,
                dhash: Some(hash_from_seed(5000 + u64::from(i) * 31)),
            });
        }

        // Cap unpinned images to 20 KB (20 unpinned survivors out of 54 unpinned).
        let evicted = select_evictions(&entries, now, 20_000);
        assert_eq!(evicted.len(), 34);

        // 100% of pinned images survive.
        for i in 0..5 {
            assert!(!evicted.contains(&format!("pin-{i}")), "pinned evicted");
        }
        // All 8 recent frames survive.
        let recent_kept = (0..8)
            .filter(|i| !evicted.contains(&format!("recent-{i}")))
            .count();
        assert_eq!(recent_kept, 8, "all recent frames should survive");

        // All 6 isolated anchors survive.
        let anchors_kept = (0..6)
            .filter(|i| !evicted.contains(&format!("anchor-{i}")))
            .count();
        assert_eq!(anchors_kept, 6, "all isolated anchors should survive");

        // The 40-frame burst thinned logarithmically down to 6 spread-out keyframes,
        // NOT leaving a contiguous lump at one edge.
        let mut burst_kept_indices: Vec<u32> = (0..40u32)
            .filter(|i| !evicted.contains(&format!("burst-{i:02}")))
            .collect();
        assert_eq!(burst_kept_indices.len(), 6);
        burst_kept_indices.sort();
        // Adjacent surviving burst indices are well spaced (min gap >= 3 frames instead of 1).
        let min_gap = burst_kept_indices
            .windows(2)
            .map(|w| w[1] - w[0])
            .min()
            .unwrap();
        assert!(
            min_gap >= 3,
            "burst should thin across time, kept indices: {burst_kept_indices:?}"
        );
    }

    #[test]
    fn pinned_images_never_evict_even_when_cap_is_zero() {
        let entries = vec![
            RingEntry {
                observation_id: "pinned".into(),
                payload_id: "p1".into(),
                encoded_bytes: 500_000,
                captured_secs: 100.0,
                pinned: true,
                dhash: None,
            },
            RingEntry {
                observation_id: "unpinned".into(),
                payload_id: "p2".into(),
                encoded_bytes: 1_000,
                captured_secs: 200.0,
                pinned: false,
                dhash: None,
            },
        ];
        assert_eq!(select_evictions(&entries, 300.0, 0), vec!["unpinned"]);
    }

    #[test]
    fn incremental_eviction_matches_quadratic_oracle_and_scales_to_8000() {
        // 1. Exact equivalence check against the naive O(E*N) oracle on mixed pinned/burst/dedup data.
        let now = 200_000.0;
        let mut mixed = Vec::new();
        for i in 0..80u32 {
            let pinned = i % 13 == 0;
            // Include intentional ties and shared payload_ids.
            let captured_secs = now - f64::from(80 - (i / 2) * 2) * 15.0;
            mixed.push(RingEntry {
                observation_id: format!("obs-{i:03}"),
                payload_id: format!("pay-{}", i % 60),
                encoded_bytes: 1_000,
                captured_secs,
                pinned,
                dhash: if i % 7 == 0 {
                    None
                } else {
                    Some(hash_from_seed(u64::from(i / 3)))
                },
            });
        }
        let fast = select_evictions(&mixed, now, 20_000);

        // Brute-force oracle.
        let mut order: Vec<usize> = (0..mixed.len()).collect();
        order.sort_by(|&a, &b| {
            mixed[a]
                .captured_secs
                .total_cmp(&mixed[b].captured_secs)
                .then_with(|| mixed[a].observation_id.cmp(&mixed[b].observation_id))
        });
        let mut payloads: HashMap<&str, PayloadAccounting> = HashMap::new();
        for &idx in &order {
            let e = &mixed[idx];
            let acc = payloads
                .entry(e.payload_id.as_str())
                .or_insert(PayloadAccounting {
                    bytes: e.encoded_bytes,
                    pinned_refs: 0,
                    unpinned_refs: 0,
                });
            acc.bytes = e.encoded_bytes;
            if e.pinned {
                acc.pinned_refs += 1;
            } else {
                acc.unpinned_refs += 1;
            }
        }
        let mut total: u64 = payloads
            .values()
            .filter(|a| a.unpinned_refs > 0 && a.pinned_refs == 0)
            .map(|a| a.bytes)
            .sum();
        let eff_now = mixed.iter().map(|e| e.captured_secs).fold(now, f64::max);
        let mut alive = vec![true; order.len()];
        let mut oracle = Vec::new();
        while total > 20_000 {
            let victim = (0..order.len())
                .filter(|&p| alive[p] && !mixed[order[p]].pinned)
                .map(|p| {
                    (
                        p,
                        utility_at(order.len(), |i| &mixed[order[i]], &alive, p, eff_now),
                    )
                })
                .min_by(|&(pa, ua), &(pb, ub)| {
                    let ea = &mixed[order[pa]];
                    let eb = &mixed[order[pb]];
                    ua.total_cmp(&ub)
                        .then_with(|| ea.captured_secs.total_cmp(&eb.captured_secs))
                        .then_with(|| ea.observation_id.cmp(&eb.observation_id))
                })
                .map(|(p, _)| p)
                .unwrap();
            alive[victim] = false;
            let e = &mixed[order[victim]];
            oracle.push(e.observation_id.clone());
            if let Some(acc) = payloads.get_mut(e.payload_id.as_str()) {
                acc.unpinned_refs = acc.unpinned_refs.saturating_sub(1);
                if acc.unpinned_refs == 0 && acc.pinned_refs == 0 {
                    total = total.saturating_sub(acc.bytes);
                }
            }
        }
        assert_eq!(
            fast, oracle,
            "heap eviction must match oracle order exactly"
        );

        // 2. Scale check at N = 8,000 evicting 80% (was 808 ms in release, now single-digit ms).
        let big: Vec<RingEntry> = (0..8_000u32)
            .map(|i| RingEntry {
                observation_id: format!("big-{i:05}"),
                payload_id: format!("bp-{i:05}"),
                encoded_bytes: 100_000,
                captured_secs: now - f64::from(8_000 - i) * 3.0,
                pinned: i % 50 == 0,
                dhash: Some(hash_from_seed(u64::from(i % 64))),
            })
            .collect();
        let t0 = std::time::Instant::now();
        let evicted = select_evictions(&big, now, 160_000_000);
        let elapsed = t0.elapsed();
        assert_eq!(evicted.len(), 6_240);
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "N=8000 ring eviction took {elapsed:?}"
        );
    }
}
