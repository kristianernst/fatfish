//! Leskovec–Krause 2-pass CELF lazy-greedy submodular keyframe selector.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use serde::{Deserialize, Serialize};

use super::contains_secret_anywhere;
use super::detector::{FrameSignature, signature_distance};
use super::hot::HotFrameRow;

pub const DEFAULT_TARGET_FRAMES: usize = 16;
pub const MIN_TARGET_FRAMES: usize = 8;
pub const MAX_TARGET_FRAMES: usize = 25;
pub const DEFAULT_SOFT_BYTE_BUDGET: usize = 3 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct OrderedF64(f64);

impl PartialEq for OrderedF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}
impl Eq for OrderedF64 {}
impl PartialOrd for OrderedF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrderedF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompactionPlan {
    pub total_eligible: usize,
    pub mandatory_seqs: Vec<i64>,
    pub selected_seqs: Vec<i64>,
    pub scenes_covered: usize,
    pub total_scenes: usize,
    pub utility_score: f64,
    pub winning_pass: String,
    pub selected_bytes_estimate: usize,
}

/// Exact Leskovec–Krause 2-pass CELF lazy-greedy submodular selector.
///
/// Invariants:
/// - `100%` of `M = { user_pinned ∪ agent_cited ∪ deictic_peaks }` survives even if `|M| > target_frames`.
/// - Tainted or `looks_secret`-failing frames are excluded (`0%` survival).
/// - Deterministic across repeated runs (strict tie-breaking by `seq`).
pub fn select_keyframes_celf(
    frames: &[HotFrameRow],
    sigs: &BTreeMap<i64, FrameSignature>,
    deictic_peaks: &BTreeSet<i64>,
    word_times: &[i64],
    target_frames: usize,
    max_soft_bytes: Option<usize>,
) -> CompactionPlan {
    let target = target_frames.clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
    let eligible: Vec<&HotFrameRow> = frames
        .iter()
        .filter(|f| {
            !f.tainted && !contains_secret_anywhere(&[&f.window_title, &f.url, &f.ax_diff, &f.app])
        })
        .collect();

    if eligible.is_empty() {
        return CompactionPlan {
            total_eligible: 0,
            mandatory_seqs: Vec::new(),
            selected_seqs: Vec::new(),
            scenes_covered: 0,
            total_scenes: 0,
            utility_score: 0.0,
            winning_pass: "empty".to_owned(),
            selected_bytes_estimate: 0,
        };
    }

    let n = eligible.len();
    let mut mandatory_indices = Vec::new();
    let mut soft_indices = Vec::new();
    for (idx, f) in eligible.iter().enumerate() {
        if f.user_pinned || f.agent_cited || deictic_peaks.contains(&f.seq) {
            mandatory_indices.push(idx);
        } else {
            soft_indices.push(idx);
        }
    }

    // Precompute pairwise visual similarity matrix `sim[u][v] in [0, 1]` and per-frame metadata.
    let mut sim = vec![vec![0.0f64; n]; n];
    for i in 0..n {
        sim[i][i] = 1.0;
        for j in (i + 1)..n {
            let s = match (sigs.get(&eligible[i].seq), sigs.get(&eligible[j].seq)) {
                (Some(sa), Some(sb)) => (1.0 - signature_distance(sa, sb)).clamp(0.0, 1.0),
                _ => 0.0,
            };
            sim[i][j] = s;
            sim[j][i] = s;
        }
    }

    let mut scene_ids: BTreeSet<i64> = BTreeSet::new();
    let mut frame_scene = vec![0i64; n];
    let mut anchor_weight = vec![0.0f64; n];
    let mut frame_bytes = vec![1usize; n];
    for (i, f) in eligible.iter().enumerate() {
        let sid = f.scene_id.unwrap_or(1);
        scene_ids.insert(sid);
        frame_scene[i] = sid;
        let has_speech = word_times
            .binary_search_by(|&wt| {
                if wt < f.ts_ms - 1_500 {
                    Ordering::Less
                } else if wt > f.ts_ms + 1_500 {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .is_ok();
        let trigger_bonus = match f.trigger.as_str() {
            "click" | "before_click" | "after_click" => 0.35,
            "dwell" | "settle" => 0.25,
            _ => 0.05,
        };
        anchor_weight[i] = f.deictic_score
            + if has_speech { 0.30 } else { 0.0 }
            + if !f.ax_diff.is_empty() { 0.20 } else { 0.0 }
            + trigger_bonus;
        frame_bytes[i] = f.png_len.max(1);
    }

    let scene_list: Vec<i64> = scene_ids.iter().copied().collect();
    let scene_to_slot: BTreeMap<i64, usize> = scene_list
        .iter()
        .enumerate()
        .map(|(slot, &sid)| (sid, slot))
        .collect();
    let frame_slot: Vec<usize> = frame_scene.iter().map(|sid| scene_to_slot[sid]).collect();
    let num_scenes = scene_list.len();

    let ctx = SubmodCtx {
        n,
        num_scenes,
        sim: &sim,
        frame_slot: &frame_slot,
        anchor_weight: &anchor_weight,
        frame_bytes: &frame_bytes,
        eligible: &eligible,
    };

    let (chosen_indices, utility_score, winning_pass) =
        if mandatory_indices.len() >= target || soft_indices.is_empty() {
            let u = ctx.eval(&mandatory_indices);
            (mandatory_indices.clone(), u, "mandatory_only")
        } else {
            // Pass 1: unit-cost CELF lazy-greedy respecting the same byte budget.
            let (a1, u1) = ctx.celf_pass(
                &mandatory_indices,
                &soft_indices,
                target,
                max_soft_bytes,
                false,
            );
            // Pass 2: cost-normalized CELF lazy-greedy (gain / byte_cost) under the same byte budget.
            let (a2, u2) = ctx.celf_pass(
                &mandatory_indices,
                &soft_indices,
                target,
                max_soft_bytes,
                true,
            );
            if u2 > u1 + 1e-9 {
                (a2, u2, "celf_cost_normalized")
            } else {
                (a1, u1, "celf_unit_cost")
            }
        };

    let mut selected_seqs: Vec<i64> = chosen_indices.iter().map(|&i| eligible[i].seq).collect();
    selected_seqs.sort_unstable();
    let mut mandatory_seqs: Vec<i64> = mandatory_indices.iter().map(|&i| eligible[i].seq).collect();
    mandatory_seqs.sort_unstable();

    let covered: BTreeSet<usize> = chosen_indices.iter().map(|&i| frame_slot[i]).collect();
    let bytes_est: usize = chosen_indices.iter().map(|&i| eligible[i].png_len).sum();

    CompactionPlan {
        total_eligible: n,
        mandatory_seqs,
        selected_seqs,
        scenes_covered: covered.len(),
        total_scenes: num_scenes,
        utility_score,
        winning_pass: winning_pass.to_owned(),
        selected_bytes_estimate: bytes_est,
    }
}

struct SubmodCtx<'a> {
    n: usize,
    num_scenes: usize,
    sim: &'a [Vec<f64>],
    frame_slot: &'a [usize],
    anchor_weight: &'a [f64],
    frame_bytes: &'a [usize],
    eligible: &'a [&'a HotFrameRow],
}

impl SubmodCtx<'_> {
    const W_SCENE_FIRST: f64 = 25.0;
    const W_SCENE_SQRT: f64 = 12.0;
    const W_VIS: f64 = 1.0;
    const W_ANCHOR: f64 = 4.0;

    fn eval(&self, selected: &[usize]) -> f64 {
        if selected.is_empty() {
            return 0.0;
        }
        let mut scene_counts = vec![0usize; self.num_scenes];
        let mut max_sim = vec![0.0f64; self.n];
        let mut anchor_sum = 0.0;
        for &j in selected {
            scene_counts[self.frame_slot[j]] += 1;
            anchor_sum += self.anchor_weight[j];
            for (u, ms) in max_sim.iter_mut().enumerate() {
                if self.sim[u][j] > *ms {
                    *ms = self.sim[u][j];
                }
            }
        }
        let scene_term: f64 = scene_counts
            .iter()
            .map(|&c| {
                if c == 0 {
                    0.0
                } else {
                    Self::W_SCENE_FIRST + Self::W_SCENE_SQRT * (c as f64).sqrt()
                }
            })
            .sum();
        let vis_term: f64 = max_sim.iter().sum::<f64>() * Self::W_VIS;
        scene_term + vis_term + Self::W_ANCHOR * anchor_sum
    }

    fn marginal_gain(&self, cand: usize, scene_counts: &[usize], max_sim: &[f64]) -> f64 {
        let slot = self.frame_slot[cand];
        let c = scene_counts[slot];
        let scene_gain = if c == 0 {
            Self::W_SCENE_FIRST + Self::W_SCENE_SQRT
        } else {
            Self::W_SCENE_SQRT * (((c + 1) as f64).sqrt() - (c as f64).sqrt())
        };
        let mut vis_gain = 0.0;
        for (u, &ms) in max_sim.iter().enumerate() {
            let s = self.sim[u][cand];
            if s > ms {
                vis_gain += s - ms;
            }
        }
        scene_gain + Self::W_VIS * vis_gain + Self::W_ANCHOR * self.anchor_weight[cand]
    }

    fn celf_pass(
        &self,
        mandatory: &[usize],
        soft: &[usize],
        target: usize,
        max_soft_bytes: Option<usize>,
        cost_normalized: bool,
    ) -> (Vec<usize>, f64) {
        let mut selected = mandatory.to_vec();
        let mut scene_counts = vec![0usize; self.num_scenes];
        let mut max_sim = vec![0.0f64; self.n];
        for &j in &selected {
            scene_counts[self.frame_slot[j]] += 1;
            for (u, ms) in max_sim.iter_mut().enumerate() {
                if self.sim[u][j] > *ms {
                    *ms = self.sim[u][j];
                }
            }
        }
        let mut soft_bytes_used = 0usize;
        let mut heap: BinaryHeap<(OrderedF64, Reverse<i64>, usize, usize)> = BinaryHeap::new();
        for &cand in soft {
            let gain = self.marginal_gain(cand, &scene_counts, &max_sim);
            let score = if cost_normalized {
                gain / (self.frame_bytes[cand] as f64)
            } else {
                gain
            };
            heap.push((OrderedF64(score), Reverse(self.eligible[cand].seq), cand, 0));
        }

        let mut step = 1usize;
        while selected.len() < target {
            let Some((_, Reverse(seq), cand, last_iter)) = heap.pop() else {
                break;
            };
            if let Some(cap) = max_soft_bytes
                && soft_bytes_used.saturating_add(self.frame_bytes[cand]) > cap
            {
                continue;
            }
            if last_iter == step {
                selected.push(cand);
                soft_bytes_used = soft_bytes_used.saturating_add(self.frame_bytes[cand]);
                scene_counts[self.frame_slot[cand]] += 1;
                for (u, ms) in max_sim.iter_mut().enumerate() {
                    if self.sim[u][cand] > *ms {
                        *ms = self.sim[u][cand];
                    }
                }
                step += 1;
                continue;
            }
            let gain = self.marginal_gain(cand, &scene_counts, &max_sim);
            let score = if cost_normalized {
                gain / (self.frame_bytes[cand] as f64)
            } else {
                gain
            };
            heap.push((OrderedF64(score), Reverse(seq), cand, step));
        }
        let utility = self.eval(&selected);
        (selected, utility)
    }
}
