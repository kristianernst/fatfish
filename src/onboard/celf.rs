//! Bounded-ground-set 2-pass submodular greedy keyframe selector.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::contains_secret_anywhere;
use super::detector::{FrameSignature, signature_distance};
use super::hot::HotFrameRow;

pub const DEFAULT_TARGET_FRAMES: usize = 16;
pub const MIN_TARGET_FRAMES: usize = 8;
pub const MAX_TARGET_FRAMES: usize = 25;
pub const DEFAULT_SOFT_BYTE_BUDGET: usize = 3 * 1024 * 1024;
pub const MAX_SOFT_CANDIDATES: usize = 384;
/// Upper bound on automatic deictic-only mandatory frames per session.
pub const MAX_MANDATORY_DEICTIC_FRAMES: usize = 12;

/// Maximum number of deictic-only mandatory frames permitted for a given keyframe budget,
/// leaving headroom for explicit pins/citations and greedy visual/scene coverage.
pub fn max_mandatory_deictic(target_frames: usize, pinned_or_cited: usize) -> usize {
    let target = target_frames.clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
    (target / 2)
        .min(MAX_MANDATORY_DEICTIC_FRAMES)
        .min(target.saturating_sub(pinned_or_cited))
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

/// Bounded-ground-set 2-pass submodular greedy selector.
///
/// Invariants:
/// - `100%` of explicit `user_pinned ∪ agent_cited` frames survive even past `target_frames`.
/// - Automatic `deictic_peaks` (not already pinned/cited) are capped at
///   [`max_mandatory_deictic`] highest-scoring frames so long sessions cannot blow past the
///   keyframe budget; overflow peaks remain eligible soft candidates with their `deictic_score`
///   boost in `anchor_weight`.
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
    let mut pinned_or_cited = Vec::new();
    let mut deictic_only = Vec::new();
    let mut soft_indices = Vec::new();
    for (idx, f) in eligible.iter().enumerate() {
        if f.user_pinned || f.agent_cited {
            pinned_or_cited.push(idx);
        } else if deictic_peaks.contains(&f.seq) {
            deictic_only.push(idx);
        } else {
            soft_indices.push(idx);
        }
    }
    let deictic_cap = max_mandatory_deictic(target, pinned_or_cited.len());
    if deictic_only.len() > deictic_cap {
        deictic_only.sort_by(|&a, &b| {
            eligible[b]
                .deictic_score
                .total_cmp(&eligible[a].deictic_score)
                .then_with(|| eligible[a].seq.cmp(&eligible[b].seq))
        });
        soft_indices.extend(deictic_only.drain(deictic_cap..));
        soft_indices.sort_unstable();
    }
    let mut mandatory_indices = pinned_or_cited;
    mandatory_indices.extend(deictic_only);
    mandatory_indices.sort_unstable();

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

    // Bound soft candidates to MAX_SOFT_CANDIDATES while never thinning mandatory frames.
    let active_soft = if soft_indices.len() <= MAX_SOFT_CANDIDATES {
        soft_indices
    } else {
        thin_soft_candidates(&soft_indices, &eligible, &frame_scene, &anchor_weight)
    };

    // Build the compact ground set `active` = sorted union of mandatory + active soft indices.
    let mut active = Vec::with_capacity(mandatory_indices.len() + active_soft.len());
    let mut local_mandatory = Vec::with_capacity(mandatory_indices.len());
    let mut local_soft = Vec::with_capacity(active_soft.len());
    let (mut mi, mut si) = (0usize, 0usize);
    while mi < mandatory_indices.len() && si < active_soft.len() {
        if mandatory_indices[mi] < active_soft[si] {
            local_mandatory.push(active.len());
            active.push(mandatory_indices[mi]);
            mi += 1;
        } else {
            local_soft.push(active.len());
            active.push(active_soft[si]);
            si += 1;
        }
    }
    while mi < mandatory_indices.len() {
        local_mandatory.push(active.len());
        active.push(mandatory_indices[mi]);
        mi += 1;
    }
    while si < active_soft.len() {
        local_soft.push(active.len());
        active.push(active_soft[si]);
        si += 1;
    }

    let m = active.len();
    let active_sigs: Vec<Option<&FrameSignature>> = active
        .iter()
        .map(|&idx| sigs.get(&eligible[idx].seq))
        .collect();
    let active_slot: Vec<usize> = active.iter().map(|&idx| frame_slot[idx]).collect();
    let active_anchor: Vec<f64> = active.iter().map(|&idx| anchor_weight[idx]).collect();
    let active_bytes: Vec<usize> = active.iter().map(|&idx| frame_bytes[idx]).collect();
    let active_seqs: Vec<i64> = active.iter().map(|&idx| eligible[idx].seq).collect();

    // Early exit above similarity-matrix construction when mandatory frames alone fill the target.
    let (chosen_local, utility_score, winning_pass) = if local_mandatory.len() >= target
        || local_soft.is_empty()
    {
        let u = eval_mandatory_only(
            &local_mandatory,
            &local_soft,
            num_scenes,
            &active_slot,
            &active_anchor,
            &active_sigs,
        );
        (local_mandatory.clone(), u, "mandatory_only")
    } else {
        // Flat symmetric pairwise visual similarity matrix `sim[u * m + v] in [0, 1]`.
        let mut sim = vec![0.0f64; m * m];
        for i in 0..m {
            sim[i * m + i] = 1.0;
            if let Some(sa) = active_sigs[i] {
                for j in (i + 1)..m {
                    if let Some(sb) = active_sigs[j] {
                        let s = (1.0 - signature_distance(sa, sb)).clamp(0.0, 1.0);
                        sim[i * m + j] = s;
                        sim[j * m + i] = s;
                    }
                }
            }
        }
        let ctx = SubmodCtx {
            m,
            num_scenes,
            sim: &sim,
            frame_slot: &active_slot,
            anchor_weight: &active_anchor,
            frame_bytes: &active_bytes,
            seqs: &active_seqs,
        };
        // Pass 1: unit-cost greedy respecting the same byte budget.
        let (a1, u1) =
            ctx.greedy_pass(&local_mandatory, &local_soft, target, max_soft_bytes, false);
        // Pass 2: cost-normalized greedy (gain / byte_cost) under the same byte budget.
        let (a2, u2) = ctx.greedy_pass(&local_mandatory, &local_soft, target, max_soft_bytes, true);
        if u2 > u1 + 1e-9 {
            (a2, u2, "celf_cost_normalized")
        } else {
            (a1, u1, "celf_unit_cost")
        }
    };

    let mut selected_seqs: Vec<i64> = chosen_local.iter().map(|&i| active_seqs[i]).collect();
    selected_seqs.sort_unstable();
    let mut mandatory_seqs: Vec<i64> = mandatory_indices.iter().map(|&i| eligible[i].seq).collect();
    mandatory_seqs.sort_unstable();

    let covered: BTreeSet<usize> = chosen_local.iter().map(|&i| active_slot[i]).collect();
    let bytes_est: usize = chosen_local
        .iter()
        .map(|&i| eligible[active[i]].png_len)
        .sum();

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

fn thin_soft_candidates(
    soft: &[usize],
    eligible: &[&HotFrameRow],
    frame_scene: &[i64],
    anchor_weight: &[f64],
) -> Vec<usize> {
    // Keep per-scene highest anchor_weight soft frame (ties to lower seq).
    let mut per_scene_best: BTreeMap<i64, usize> = BTreeMap::new();
    for &idx in soft {
        let sid = frame_scene[idx];
        per_scene_best
            .entry(sid)
            .and_modify(|best| {
                let ord = anchor_weight[idx]
                    .total_cmp(&anchor_weight[*best])
                    .then_with(|| eligible[*best].seq.cmp(&eligible[idx].seq));
                if ord == Ordering::Greater {
                    *best = idx;
                }
            })
            .or_insert(idx);
    }
    let mut kept: Vec<usize> = per_scene_best.into_values().collect();
    if kept.len() > MAX_SOFT_CANDIDATES {
        kept.sort_by(|&a, &b| {
            anchor_weight[b]
                .total_cmp(&anchor_weight[a])
                .then_with(|| eligible[a].seq.cmp(&eligible[b].seq))
        });
        kept.truncate(MAX_SOFT_CANDIDATES);
        kept.sort_unstable();
        return kept;
    }

    let mut is_kept = vec![false; eligible.len()];
    for &idx in &kept {
        is_kept[idx] = true;
    }
    let mut rest: Vec<usize> = soft.iter().copied().filter(|&idx| !is_kept[idx]).collect();
    rest.sort_by_key(|&idx| eligible[idx].seq);

    let quota = MAX_SOFT_CANDIDATES - kept.len();
    if quota >= rest.len() {
        kept.extend(rest);
    } else if quota == 1 {
        kept.push(rest[0]);
    } else if quota > 1 {
        let m = rest.len();
        for i in 0..quota {
            let pos = i * (m - 1) / (quota - 1);
            kept.push(rest[pos]);
        }
    }
    kept.sort_unstable();
    kept
}

fn eval_mandatory_only(
    local_mandatory: &[usize],
    local_soft: &[usize],
    num_scenes: usize,
    active_slot: &[usize],
    active_anchor: &[f64],
    active_sigs: &[Option<&FrameSignature>],
) -> f64 {
    if local_mandatory.is_empty() {
        return 0.0;
    }
    let mut scene_counts = vec![0usize; num_scenes];
    let mut anchor_sum = 0.0;
    for &j in local_mandatory {
        scene_counts[active_slot[j]] += 1;
        anchor_sum += active_anchor[j];
    }
    let scene_term: f64 = scene_counts
        .iter()
        .map(|&c| {
            if c == 0 {
                0.0
            } else {
                SubmodCtx::W_SCENE_FIRST + SubmodCtx::W_SCENE_SQRT * (c as f64).sqrt()
            }
        })
        .sum();
    // Every mandatory frame covers itself with similarity 1.0 (zero pairwise distances needed).
    let mut vis_sum = local_mandatory.len() as f64;
    for &u in local_soft {
        let Some(su) = active_sigs[u] else {
            continue;
        };
        let mut best = 0.0f64;
        for &j in local_mandatory {
            if let Some(sj) = active_sigs[j] {
                let s = (1.0 - signature_distance(su, sj)).clamp(0.0, 1.0);
                if s > best {
                    best = s;
                }
            }
        }
        vis_sum += best;
    }
    scene_term + vis_sum * SubmodCtx::W_VIS + SubmodCtx::W_ANCHOR * anchor_sum
}

struct SubmodCtx<'a> {
    m: usize,
    num_scenes: usize,
    sim: &'a [f64],
    frame_slot: &'a [usize],
    anchor_weight: &'a [f64],
    frame_bytes: &'a [usize],
    seqs: &'a [i64],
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
        let mut max_sim = vec![0.0f64; self.m];
        let mut anchor_sum = 0.0;
        for &j in selected {
            scene_counts[self.frame_slot[j]] += 1;
            anchor_sum += self.anchor_weight[j];
            let row = &self.sim[j * self.m..(j + 1) * self.m];
            for (ms, &s) in max_sim.iter_mut().zip(row) {
                if s > *ms {
                    *ms = s;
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
        let row = &self.sim[cand * self.m..(cand + 1) * self.m];
        for (&ms, &s) in max_sim.iter().zip(row) {
            if s > ms {
                vis_gain += s - ms;
            }
        }
        scene_gain + Self::W_VIS * vis_gain + Self::W_ANCHOR * self.anchor_weight[cand]
    }

    fn greedy_pass(
        &self,
        mandatory: &[usize],
        soft: &[usize],
        target: usize,
        max_soft_bytes: Option<usize>,
        cost_normalized: bool,
    ) -> (Vec<usize>, f64) {
        let mut selected = mandatory.to_vec();
        let mut scene_counts = vec![0usize; self.num_scenes];
        let mut max_sim = vec![0.0f64; self.m];
        for &j in &selected {
            scene_counts[self.frame_slot[j]] += 1;
            let row = &self.sim[j * self.m..(j + 1) * self.m];
            for (ms, &s) in max_sim.iter_mut().zip(row) {
                if s > *ms {
                    *ms = s;
                }
            }
        }
        let mut soft_bytes_used = 0usize;
        let mut chosen = vec![false; self.m];

        while selected.len() < target {
            let mut best: Option<(f64, i64, usize)> = None;
            for &cand in soft {
                if chosen[cand] {
                    continue;
                }
                if let Some(cap) = max_soft_bytes
                    && soft_bytes_used.saturating_add(self.frame_bytes[cand]) > cap
                {
                    continue;
                }
                let gain = self.marginal_gain(cand, &scene_counts, &max_sim);
                let score = if cost_normalized {
                    gain / (self.frame_bytes[cand] as f64)
                } else {
                    gain
                };
                let seq = self.seqs[cand];
                let better = match best {
                    None => true,
                    Some((best_score, best_seq, _)) => match score.total_cmp(&best_score) {
                        Ordering::Greater => true,
                        Ordering::Equal => seq < best_seq,
                        Ordering::Less => false,
                    },
                };
                if better {
                    best = Some((score, seq, cand));
                }
            }
            let Some((_, _, cand)) = best else {
                break;
            };
            chosen[cand] = true;
            selected.push(cand);
            soft_bytes_used = soft_bytes_used.saturating_add(self.frame_bytes[cand]);
            scene_counts[self.frame_slot[cand]] += 1;
            let row = &self.sim[cand * self.m..(cand + 1) * self.m];
            for (ms, &s) in max_sim.iter_mut().zip(row) {
                if s > *ms {
                    *ms = s;
                }
            }
        }
        let utility = self.eval(&selected);
        (selected, utility)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onboard::detector::{DHASH_TILES, LUMA_CELLS};

    fn xorshift64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
        for &b in bytes {
            *hash ^= u64::from(b);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn synthetic_sig(rng: &mut u64, cluster_base: Option<&FrameSignature>) -> FrameSignature {
        match cluster_base {
            Some(base) => {
                let mut sig = base.clone();
                // Perturb a few tiles and cells slightly so near-duplicates exist.
                for _ in 0..4 {
                    let t = (xorshift64(rng) as usize) % DHASH_TILES;
                    sig.tiled_dhash[t] ^= 1u64 << ((xorshift64(rng) as u32) % 64);
                }
                for _ in 0..16 {
                    let c = (xorshift64(rng) as usize) % LUMA_CELLS;
                    sig.luma_means[c] = sig.luma_means[c].wrapping_add((xorshift64(rng) & 7) as u8);
                }
                sig
            }
            None => {
                let mut tiled_dhash = [0u64; DHASH_TILES];
                for d in &mut tiled_dhash {
                    *d = xorshift64(rng);
                }
                let mut luma_means = [0u8; LUMA_CELLS];
                for chunk in luma_means.chunks_exact_mut(8) {
                    chunk.copy_from_slice(&xorshift64(rng).to_le_bytes());
                }
                FrameSignature {
                    tiled_dhash,
                    luma_means,
                }
            }
        }
    }

    fn run_seeded_instances(count: u64) -> (u64, usize, usize, usize) {
        let mut rng = 0xCAFE_BABE_1234_5678u64;
        let mut digest = 0xcbf2_9ce4_8422_2325u64;
        let mut unit_wins = 0usize;
        let mut norm_wins = 0usize;
        let mut mand_wins = 0usize;

        for inst in 0..count {
            let n = 20 + (xorshift64(&mut rng) as usize % 281); // 20..=300
            let num_scenes = 1 + (xorshift64(&mut rng) as i64 % 10);
            let target = 8 + (xorshift64(&mut rng) as usize % 18); // 8..=25
            let budget = match inst % 4 {
                0 => None,
                1 => Some(350_000 + (xorshift64(&mut rng) as usize % 600_000)),
                2 => Some(1_000_000 + (xorshift64(&mut rng) as usize % 1_500_000)),
                _ => Some(DEFAULT_SOFT_BYTE_BUDGET),
            };
            let force_many_mandatory = inst.is_multiple_of(15);

            let mut cluster_sigs = Vec::new();
            for _ in 0..6 {
                cluster_sigs.push(synthetic_sig(&mut rng, None));
            }

            let mut frames = Vec::with_capacity(n);
            let mut sigs = BTreeMap::new();
            let mut deictic_peaks = BTreeSet::new();
            let mut word_times = Vec::new();

            for i in 0..n {
                let seq = (i as i64) * 2 + 1;
                let ts_ms = 10_000 + (i as i64) * 750;
                let scene_id = Some(1 + ((i as i64) * num_scenes / n as i64));
                let tainted = xorshift64(&mut rng).is_multiple_of(40);
                let user_pinned = if force_many_mandatory {
                    xorshift64(&mut rng).is_multiple_of(6)
                } else {
                    xorshift64(&mut rng).is_multiple_of(50)
                };
                let agent_cited = xorshift64(&mut rng).is_multiple_of(60);
                if xorshift64(&mut rng).is_multiple_of(45) {
                    deictic_peaks.insert(seq);
                }
                if xorshift64(&mut rng).is_multiple_of(3) {
                    word_times.push(ts_ms + ((xorshift64(&mut rng) % 400) as i64) - 200);
                }
                let trigger = match xorshift64(&mut rng) % 5 {
                    0 => "click",
                    1 => "before_click",
                    2 => "dwell",
                    3 => "settle",
                    _ => "visual",
                };
                let png_len = if xorshift64(&mut rng).is_multiple_of(4) {
                    // Wide byte spread so cost-normalized pass beats unit-cost pass on some instances.
                    450_000 + (xorshift64(&mut rng) as usize % 300_000)
                } else {
                    15_000 + (xorshift64(&mut rng) as usize % 120_000)
                };
                let deictic_score = ((xorshift64(&mut rng) % 101) as f64) / 100.0;
                let ax_diff = if xorshift64(&mut rng).is_multiple_of(3) {
                    "button clicked".to_owned()
                } else {
                    String::new()
                };
                frames.push(HotFrameRow {
                    seq,
                    ts_ms,
                    trigger: trigger.to_owned(),
                    app: "Code".to_owned(),
                    bundle: "com.microsoft.VSCode".to_owned(),
                    window_title: format!("file-{i}.rs"),
                    url: String::new(),
                    cursor_x: None,
                    cursor_y: None,
                    dirty_rect_json: "{}".to_owned(),
                    width: 1280,
                    height: 800,
                    png_len,
                    has_crop: false,
                    ax_diff,
                    tainted,
                    user_pinned,
                    agent_cited,
                    deictic_score,
                    scene_id,
                });
                // 95% have signatures (cluster or random); 5% omitted to cover missing-sig branch.
                let r = xorshift64(&mut rng) % 20;
                if r < 14 {
                    let base = &cluster_sigs[(xorshift64(&mut rng) as usize) % cluster_sigs.len()];
                    sigs.insert(seq, synthetic_sig(&mut rng, Some(base)));
                } else if r < 19 {
                    sigs.insert(seq, synthetic_sig(&mut rng, None));
                }
            }
            word_times.sort_unstable();

            let plan =
                select_keyframes_celf(&frames, &sigs, &deictic_peaks, &word_times, target, budget);
            let pinned_or_cited_seqs: BTreeSet<i64> = frames
                .iter()
                .filter(|f| !f.tainted && (f.user_pinned || f.agent_cited))
                .map(|f| f.seq)
                .collect();
            let deictic_only_mandatory = plan
                .mandatory_seqs
                .iter()
                .filter(|s| !pinned_or_cited_seqs.contains(s))
                .count();
            assert!(
                deictic_only_mandatory <= max_mandatory_deictic(target, pinned_or_cited_seqs.len()),
                "inst {inst}: deictic-only mandatory {deictic_only_mandatory} exceeded cap"
            );
            assert!(
                plan.selected_seqs.len() <= target.max(pinned_or_cited_seqs.len()),
                "inst {inst}: deictic frames blew past target {target}"
            );
            for &seq in &pinned_or_cited_seqs {
                assert!(
                    plan.mandatory_seqs.contains(&seq) && plan.selected_seqs.contains(&seq),
                    "inst {inst}: explicit pinned/cited seq {seq} must always survive"
                );
            }
            match plan.winning_pass.as_str() {
                "celf_unit_cost" => unit_wins += 1,
                "celf_cost_normalized" => norm_wins += 1,
                "mandatory_only" => mand_wins += 1,
                other => panic!("unexpected winning_pass: {other}"),
            }

            fnv1a_update(&mut digest, &inst.to_le_bytes());
            fnv1a_update(
                &mut digest,
                &(plan.mandatory_seqs.len() as u64).to_le_bytes(),
            );
            for s in &plan.mandatory_seqs {
                fnv1a_update(&mut digest, &s.to_le_bytes());
            }
            fnv1a_update(
                &mut digest,
                &(plan.selected_seqs.len() as u64).to_le_bytes(),
            );
            for s in &plan.selected_seqs {
                fnv1a_update(&mut digest, &s.to_le_bytes());
            }
            fnv1a_update(&mut digest, plan.winning_pass.as_bytes());
        }
        (digest, unit_wins, norm_wins, mand_wins)
    }

    #[test]
    fn seeded_instances_stay_deterministic_and_enforce_deictic_cap() {
        // Verifies deterministic selection and D5 mandatory-deictic cap invariants across
        // seeded instances (200 in release, 20-instance prefix in debug) exercising all 3 passes.
        #[cfg(not(debug_assertions))]
        {
            let (digest, unit_wins, norm_wins, mand_wins) = run_seeded_instances(200);
            let (digest2, _, _, _) = run_seeded_instances(200);
            assert_eq!(digest, digest2);
            assert!(unit_wins > 0 && norm_wins > 0 && mand_wins > 0);
            eprintln!(
                "seeded-200 digest=0x{digest:016x} wins=({unit_wins}, {norm_wins}, {mand_wins})"
            );
        }
        #[cfg(debug_assertions)]
        {
            const EXPECTED_D5_HASH_20: u64 = 0x7a40_ee23_4069_ebc0;
            let (digest, unit_wins, norm_wins, mand_wins) = run_seeded_instances(20);
            assert_eq!(digest, EXPECTED_D5_HASH_20);
            assert_eq!((unit_wins, norm_wins, mand_wins), (14, 3, 3));
        }
    }

    #[test]
    fn caps_mandatory_deictic_frames_and_demotes_overflow_to_soft() {
        let mut rng = 0xD5_C490_1234_5678u64;
        let mut frames = Vec::new();
        let mut sigs = BTreeMap::new();
        let mut deictic_peaks = BTreeSet::new();

        // 40 frames across 10 scenes; 30 of them marked as deictic peaks with distinct scores.
        for i in 1..=40i64 {
            let scene_id = Some(1 + ((i - 1) / 4));
            let is_peak = i <= 30;
            if is_peak {
                deictic_peaks.insert(i);
            }
            frames.push(HotFrameRow {
                seq: i,
                ts_ms: i * 5_000,
                trigger: if is_peak { "click" } else { "visual" }.to_owned(),
                app: "Code".to_owned(),
                bundle: "com.microsoft.VSCode".to_owned(),
                window_title: format!("file-{i}.rs"),
                url: String::new(),
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}".to_owned(),
                width: 1280,
                height: 800,
                png_len: 40_000,
                has_crop: false,
                ax_diff: String::new(),
                tainted: false,
                user_pinned: false,
                agent_cited: false,
                // Strictly increasing scores so top peaks are deterministic (30, 29, ...).
                deictic_score: if is_peak {
                    0.40 + (i as f64) * 0.015
                } else {
                    0.0
                },
                scene_id,
            });
            sigs.insert(i, synthetic_sig(&mut rng, None));
        }

        // Case 1: target=16 -> cap is 8 mandatory deictic frames (top 8: seq 23..=30);
        // remaining 8 slots go to greedy scene/visual coverage so all 10 scenes are covered.
        let plan16 = select_keyframes_celf(&frames, &sigs, &deictic_peaks, &[], 16, None);
        assert_eq!(plan16.mandatory_seqs, (23..=30).collect::<Vec<_>>());
        assert_eq!(plan16.selected_seqs.len(), 16);
        assert_eq!(plan16.scenes_covered, 10);
        assert_ne!(plan16.winning_pass, "mandatory_only");

        // Case 2: target=8 (min) -> cap is 4 mandatory deictic frames (top 4: seq 27..=30).
        let plan8 = select_keyframes_celf(&frames, &sigs, &deictic_peaks, &[], 8, None);
        assert_eq!(plan8.mandatory_seqs, (27..=30).collect::<Vec<_>>());
        assert_eq!(plan8.selected_seqs.len(), 8);

        // Case 3: explicit user_pinned takes 14 of 16 slots -> deictic cap shrinks to 2 so
        // deictic frames still never push total selected past target=16.
        let mut frames_pinned = frames.clone();
        for f in frames_pinned.iter_mut().skip(30).take(10) {
            f.user_pinned = true;
        }
        for f in frames_pinned.iter_mut().take(4) {
            f.agent_cited = true;
        }
        let plan_tight =
            select_keyframes_celf(&frames_pinned, &sigs, &deictic_peaks, &[], 16, None);
        assert_eq!(plan_tight.mandatory_seqs.len(), 16);
        assert_eq!(plan_tight.selected_seqs.len(), 16);
        assert!(plan_tight.mandatory_seqs.contains(&30));
        assert!(plan_tight.mandatory_seqs.contains(&29));
        assert!(!plan_tight.mandatory_seqs.contains(&28));

        // Case 4: 18 explicit user_pinned frames > target=16 -> all 18 explicit pins survive,
        // and 0 extra deictic-only frames are forced mandatory on top.
        let mut frames_over = frames;
        for f in frames_over.iter_mut().skip(22) {
            f.user_pinned = true; // seq 23..=40 (18 frames)
        }
        let plan_over = select_keyframes_celf(&frames_over, &sigs, &deictic_peaks, &[], 16, None);
        assert_eq!(plan_over.mandatory_seqs, (23..=40).collect::<Vec<_>>());
        assert_eq!(plan_over.selected_seqs, (23..=40).collect::<Vec<_>>());
        assert_eq!(plan_over.winning_pass, "mandatory_only");
    }

    #[test]
    fn select_4000_frames_bounded_and_fast() {
        let mut rng = 0x4000_BEEF_DEAD_1234u64;
        let n = 4_000usize;
        let num_scenes = 20i64;
        let mut frames = Vec::with_capacity(n);
        let mut sigs = BTreeMap::new();
        let mut deictic_peaks = BTreeSet::new();
        let mut word_times = Vec::new();
        let mut mandatory_expected = Vec::new();

        for i in 0..n {
            let seq = (i as i64) + 1;
            let ts_ms = 1_000 + (i as i64) * 500;
            let scene_id = Some(1 + ((i as i64) * num_scenes / n as i64));
            let user_pinned = i % 600 == 17;
            let agent_cited = i % 900 == 42;
            let is_peak = i % 1_000 == 250;
            if is_peak {
                deictic_peaks.insert(seq);
            }
            if user_pinned || agent_cited || is_peak {
                mandatory_expected.push(seq);
            }
            if i.is_multiple_of(4) {
                word_times.push(ts_ms);
            }
            frames.push(HotFrameRow {
                seq,
                ts_ms,
                trigger: if i.is_multiple_of(25) {
                    "click".to_owned()
                } else {
                    "visual".to_owned()
                },
                app: "Code".to_owned(),
                bundle: "com.microsoft.VSCode".to_owned(),
                window_title: format!("window-{i}"),
                url: String::new(),
                cursor_x: None,
                cursor_y: None,
                dirty_rect_json: "{}".to_owned(),
                width: 1568,
                height: 980,
                png_len: 120_000 + (i % 50) * 1_000,
                has_crop: false,
                ax_diff: if i.is_multiple_of(10) {
                    "changed".to_owned()
                } else {
                    String::new()
                },
                tainted: false,
                user_pinned,
                agent_cited,
                deictic_score: ((i % 100) as f64) / 100.0,
                scene_id,
            });
            sigs.insert(seq, synthetic_sig(&mut rng, None));
        }

        let start = std::time::Instant::now();
        let plan = select_keyframes_celf(
            &frames,
            &sigs,
            &deictic_peaks,
            &word_times,
            25,
            Some(DEFAULT_SOFT_BYTE_BUDGET),
        );
        let elapsed = start.elapsed();
        eprintln!(
            "4000-frame selection: {:.2} ms (selected={}, mandatory={}, scenes={}/{}, pass={})",
            elapsed.as_secs_f64() * 1e3,
            plan.selected_seqs.len(),
            plan.mandatory_seqs.len(),
            plan.scenes_covered,
            plan.total_scenes,
            plan.winning_pass
        );

        assert_eq!(plan.total_eligible, n);
        assert_eq!(plan.total_scenes, num_scenes as usize);
        assert_eq!(plan.mandatory_seqs, mandatory_expected);
        for &mseq in &mandatory_expected {
            assert!(plan.selected_seqs.contains(&mseq));
        }
        assert!(plan.selected_seqs.len() <= 25);
        assert_eq!(plan.scenes_covered, num_scenes as usize);
        // Deterministic repeat.
        let plan2 = select_keyframes_celf(
            &frames,
            &sigs,
            &deictic_peaks,
            &word_times,
            25,
            Some(DEFAULT_SOFT_BYTE_BUDGET),
        );
        assert_eq!(plan.selected_seqs, plan2.selected_seqs);
        assert_eq!(plan.winning_pass, plan2.winning_pass);
        if !cfg!(debug_assertions) {
            assert!(
                elapsed < std::time::Duration::from_secs(1),
                "4000-frame release selection took {:?} (must be < 1 s)",
                elapsed
            );
        }
    }
}
