//! Spherical k-means on dense unit directions. Only assignments and k means
//! are materialized. Accumulation stays in input order regardless of threads.
use super::{Check, Document, matrix::Unit};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};

pub(super) const DEFAULT_ITERATIONS: usize = 48;

pub(super) struct Assignment {
    labels: Vec<usize>,
    scores: Vec<f32>,
    representatives: Vec<usize>,
    sizes: Vec<usize>,
    iterations: usize,
    converged: bool,
    degenerate: usize,
}

impl Assignment {
    pub fn audit(&self) -> Value {
        json!({"method":"spherical_kmeans","initialization":"farthest_first",
            "iterations":self.iterations,"converged":self.converged,"groups":self.sizes.len(),
            "degenerate_centroids":self.degenerate})
    }
    pub fn labels(self) -> Vec<usize> {
        self.labels
    }
    pub fn rows(
        &self,
        docs: &[Document<'_>],
        budget: &super::budget::Budget,
        check: &Check<'_>,
    ) -> Result<Vec<Value>> {
        let mut rows = Vec::with_capacity(docs.len());
        for (i, d) in docs.iter().enumerate() {
            if i % 512 == 0 {
                check()?;
            }
            let id = self.labels[i];
            budget.push(
                "语义聚类",
                &mut rows,
                json!({
                    "doc_id":d.id, "title":d.title, "cluster_id":id,
                    "similarity":self.scores[i], "size":self.sizes[id-1],
                    "representative":self.representatives[id-1]==i,
                }),
            )?;
        }
        Ok(rows)
    }
}

/// Zero resultant (opposite directions) has no spherical mean. For that
/// cluster use its first member's direction and report the fallback.
pub(super) fn center(
    matrix: &[Unit<'_>],
    ids: &[usize],
    check: &Check<'_>,
) -> Result<(Vec<f32>, bool)> {
    let dim = matrix[0].row.len();
    let v = if ids.len() >= 1024 && rayon::current_num_threads() > 1 {
        let partials: Vec<Vec<f64>> = ids
            .par_chunks(512)
            .map(|chunk| -> Result<Vec<f64>> {
                check()?;
                let mut acc = vec![0.0f64; dim];
                for &id in chunk {
                    let row = matrix[id];
                    for (a, b) in acc.iter_mut().zip(row.iter()) {
                        *a += b;
                    }
                }
                Ok(acc)
            })
            .collect::<Result<_>>()?;
        let mut total = vec![0.0f64; dim];
        for p in partials {
            for (a, b) in total.iter_mut().zip(p) {
                *a += b;
            }
        }
        total
    } else if ids.len() >= 1024 {
        let mut acc = vec![0.0f64; dim];
        let mut total = vec![0.0f64; dim];
        for chunk in ids.chunks(512) {
            check()?;
            acc.fill(0.0);
            for &id in chunk {
                let row = matrix[id];
                for (a, b) in acc.iter_mut().zip(row.iter()) {
                    *a += b;
                }
            }
            for (t, &a) in total.iter_mut().zip(&acc) {
                *t += a;
            }
        }
        total
    } else {
        let mut v = vec![0.; dim];
        for (i, &id) in ids.iter().enumerate() {
            if i % 512 == 0 {
                check()?;
            }
            for (a, b) in v.iter_mut().zip(matrix[id].iter()) {
                *a += b;
            }
        }
        v
    };
    let norm = v.iter().map(|&x| x * x).sum::<f64>().sqrt();
    if norm < 1e-12 {
        Ok((matrix[ids[0]].iter().map(|v| v as f32).collect(), true))
    } else {
        Ok((v.into_iter().map(|x| (x / norm) as f32).collect(), false))
    }
}

fn groups(labels: &[usize], k: usize) -> (Vec<Vec<usize>>, bool) {
    let mut members = vec![Vec::new(); k];
    for (id, &cluster) in labels.iter().enumerate() {
        members[cluster].push(id);
    }
    let preserved =
        members.iter().all(|g| !g.is_empty()) && members.windows(2).all(|w| w[0][0] < w[1][0]);
    members.retain(|g| !g.is_empty());
    members.sort_unstable_by_key(|group| group[0]);
    (members, preserved)
}

fn seeds(matrix: &[Unit<'_>], k: usize, check: &Check<'_>) -> Result<(usize, Vec<usize>)> {
    let n = matrix.len();
    let mut labels = vec![0; n];
    let mut distance = vec![f32::NEG_INFINITY; n];
    let mut count = 0;
    let mut seed = 0;
    while count < k {
        let pivot = matrix[seed];
        let update = |base: usize,
                      labels: &mut [usize],
                      distances: &mut [f32],
                      rows: &[Unit<'_>]|
         -> Result<Option<(usize, f32)>> {
            check()?;
            let mut best = None;
            let mut worst = 1. - 1e-6;
            let mut visit = |i: usize, score: f32| {
                if score > distances[i] {
                    labels[i] = count;
                    distances[i] = score;
                }
                if distances[i] < worst {
                    worst = distances[i];
                    best = Some((base + i, worst));
                }
            };
            let (quads, rem) = rows.as_chunks::<4>();
            for (i, &quad) in quads.iter().enumerate() {
                for (j, score) in pivot.similarity_4(quad).into_iter().enumerate() {
                    visit(i * 4 + j, score);
                }
            }
            for (j, &row) in rem.iter().enumerate() {
                visit(quads.len() * 4 + j, row.similarity(pivot));
            }
            Ok(best)
        };
        let mut worst = 1. - 1e-6;
        let mut next = None;
        let mut choose = |candidate: Option<(usize, f32)>| {
            if let Some((i, score)) = candidate
                && score < worst
            {
                worst = score;
                next = Some(i);
            }
        };
        if n >= 1024 && rayon::current_num_threads() > 1 {
            let candidates: Vec<_> = labels
                .par_chunks_mut(512)
                .zip(distance.par_chunks_mut(512))
                .zip(matrix.par_chunks(512))
                .enumerate()
                .map(|(i, ((l, d), rows))| update(i * 512, l, d, rows))
                .collect::<Result<_>>()?;
            for cand in candidates {
                choose(cand);
            }
        } else {
            for (i, ((l, d), rows)) in labels
                .chunks_mut(512)
                .zip(distance.chunks_mut(512))
                .zip(matrix.chunks(512))
                .enumerate()
            {
                choose(update(i * 512, l, d, rows)?);
            }
        }
        count += 1;
        if let Some(x) = next {
            seed = x;
        } else {
            break;
        }
    }
    Ok((count, labels))
}

fn upper(score: f32) -> f32 {
    (2.0 * (1.0 - score) + 4e-6).max(0.).sqrt()
}

#[derive(Clone, Copy)]
struct Nearest {
    id: usize,
    best: f32,
    second: f32,
}

impl Nearest {
    fn new() -> Self {
        Self {
            id: 0,
            best: f32::NEG_INFINITY,
            second: f32::NEG_INFINITY,
        }
    }
    fn offer(&mut self, id: usize, score: f32) {
        if score > self.best {
            self.second = self.best;
            self.best = score;
            self.id = id;
        } else if score > self.second {
            self.second = score;
        }
    }

    fn bounds(self) -> (usize, f32, f32) {
        (
            self.id,
            upper(self.best),
            (2.0 * (1.0 - self.second) - 4e-6).max(0.).sqrt(),
        )
    }
}

// Visit centers in ascending order for both points. The first wins ties.
#[inline]
fn nearest_pair(a: Unit<'_>, b: Unit<'_>, dirs: &[Unit<'_>]) -> [Nearest; 2] {
    let mut nearest = [Nearest::new(); 2];
    let (quads, rem) = dirs.as_chunks::<4>();
    for (i, &quad) in quads.iter().enumerate() {
        for (row, scores) in nearest.iter_mut().zip(a.tile(b, quad)) {
            for (j, s) in scores.into_iter().enumerate() {
                row.offer(4 * i + j, s);
            }
        }
    }
    for (j, &dir) in rem.iter().enumerate() {
        let (sa, sb) = dir.similarity_2(a, b);
        nearest[0].offer(4 * quads.len() + j, sa);
        nearest[1].offer(4 * quads.len() + j, sb);
    }
    nearest
}

pub(super) fn fit(
    matrix: &[Unit<'_>],
    k: usize,
    max_iterations: usize,
    check: &Check<'_>,
) -> Result<Assignment> {
    let (mut count, mut labels) = seeds(matrix, k.min(matrix.len()), check)?;
    let mut iterations = 0;
    let mut converged = matrix.is_empty();
    let n = matrix.len();
    let mut prev_vectors: Vec<Vec<f32>> = Vec::new();
    let mut upper_d = vec![f32::INFINITY; n];
    let mut lower_d = vec![0.0f32; n];
    let mut next = vec![0usize; n];
    let mut last_members: Vec<Vec<usize>> = Vec::new();
    let mut last_centroids: Vec<(Vec<f32>, bool)> = Vec::new();
    if count > 0 {
        for step in 1..=max_iterations {
            check()?;
            let (members, preserved) = groups(&labels, count);
            let old_count = count;
            count = members.len();
            let computed: Vec<(Vec<f32>, bool)> =
                if members.len() > 1 && rayon::current_num_threads() > 1 {
                    members
                        .par_iter()
                        .map(|group| center(matrix, group, check))
                        .collect::<Result<_>>()?
                } else {
                    members
                        .iter()
                        .map(|group| center(matrix, group, check))
                        .collect::<Result<_>>()?
                };
            let dirs: Vec<_> = computed
                .iter()
                .map(|(v, _)| Unit::new(v, "聚类中心"))
                .collect::<Result<_>>()?;
            // Hamerly spherical triangle-inequality pruning with conservative
            // f64 centroid drifts, rounding-aware bounds, and order-preserving check.
            let can_prune =
                step > 1 && preserved && old_count == count && prev_vectors.len() == count;
            if can_prune {
                let mut d1 = 0.0f32;
                let mut d2 = 0.0f32;
                let mut drifts = Vec::with_capacity(count);
                for (old, &new_dir) in prev_vectors.iter().zip(&dirs) {
                    let old_u = Unit::new(old, "旧聚类中心")?;
                    let dr = old_u
                        .iter()
                        .zip(new_dir.iter())
                        .map(|(a, b)| {
                            let d = a - b;
                            d * d
                        })
                        .sum::<f64>()
                        .sqrt() as f32;
                    let dr = if dr > 0. { dr + 2e-7 } else { dr };
                    if dr >= d1 {
                        d2 = d1;
                        d1 = dr;
                    } else if dr > d2 {
                        d2 = dr;
                    }
                    drifts.push(dr);
                }
                for i in 0..n {
                    let own = labels[i];
                    upper_d[i] += drifts[own];
                    lower_d[i] = (lower_d[i] - if drifts[own] == d1 { d2 } else { d1 }).max(0.0);
                }
            } else {
                upper_d.fill(f32::INFINITY);
                lower_d.fill(0.0);
            }
            let mut separation = vec![0f32; count];
            if can_prune && count <= 64 && n >= count * 16 {
                separation.fill(f32::INFINITY);
                for (i, &a) in dirs.iter().enumerate() {
                    for (j, &b) in dirs[..i].iter().enumerate() {
                        let half = 0.5 * (2.0 * (1.0 - a.similarity(b)) - 4e-6).max(0.0).sqrt();
                        separation[i] = separation[i].min(half);
                        separation[j] = separation[j].min(half);
                    }
                }
            }
            type AssignSlice<'a> = (&'a mut [usize], (&'a mut [f32], &'a mut [f32]));
            let assign_block = |(block, (rows, (up, lo))): (usize, AssignSlice<'_>)| -> Result<()> {
                check()?;
                let base_i = block * 64;
                let mut pending = None;
                for off in 0..rows.len() {
                    let i = base_i + off;
                    if can_prune {
                        let own = labels[i];
                        // A point inside half the closest inter-center distance
                        // cannot switch centers. If the drift bound only just
                        // misses, tighten it with the actual current score.
                        let bound = lo[off].max(separation[own]);
                        if up[off] + 1e-5 >= bound && up[off] < bound + 0.125 {
                            up[off] = upper(matrix[i].similarity(dirs[own]));
                        }
                        if up[off] + 1e-5 < bound {
                            rows[off] = own;
                            continue;
                        }
                    }
                    if let Some(prev) = pending.take() {
                        let a = matrix[base_i + prev];
                        let b = matrix[i];
                        let [first, second] = nearest_pair(a, b, &dirs);
                        for (out, best) in [(prev, first), (off, second)] {
                            (rows[out], up[out], lo[out]) = best.bounds();
                        }
                    } else {
                        pending = Some(off);
                    }
                }
                if let Some(off) = pending {
                    let mut best = Nearest::new();
                    let row = matrix[base_i + off];
                    for (j, &dir) in dirs.iter().enumerate() {
                        best.offer(j, row.similarity(dir));
                    }
                    (rows[off], up[off], lo[off]) = best.bounds();
                }
                Ok(())
            };
            if rayon::current_num_threads() > 1 {
                next.par_chunks_mut(64)
                    .zip(upper_d.par_chunks_mut(64).zip(lower_d.par_chunks_mut(64)))
                    .enumerate()
                    .try_for_each(assign_block)?;
            } else {
                next.chunks_mut(64)
                    .zip(upper_d.chunks_mut(64).zip(lower_d.chunks_mut(64)))
                    .enumerate()
                    .try_for_each(assign_block)?;
            }
            iterations = step;
            if next == labels {
                converged = true;
                last_members = members;
                last_centroids = computed;
                break;
            }
            std::mem::swap(&mut labels, &mut next);
            prev_vectors = computed.into_iter().map(|(v, _)| v).collect();
        }
    }
    let (members, centroids) = if converged && last_centroids.len() == last_members.len() {
        (last_members, last_centroids)
    } else {
        let (members, _) = groups(&labels, count);
        let centroids = if members.len() > 1 && rayon::current_num_threads() > 1 {
            members
                .par_iter()
                .map(|group| center(matrix, group, check))
                .collect::<Result<_>>()?
        } else {
            members
                .iter()
                .map(|group| center(matrix, group, check))
                .collect::<Result<_>>()?
        };
        (members, centroids)
    };
    let mut scores = vec![0.; n];
    let mut representatives = Vec::with_capacity(members.len());
    let mut sizes = Vec::with_capacity(members.len());
    let mut degenerate = 0;
    // Always evaluate exact final-centroid similarities and representatives so
    // Hamerly-pruned samples never keep stale scores from earlier iterations.
    if members.len() > 1 && rayon::current_num_threads() > 1 {
        let eval_cluster =
            |(group, (avg, fallback)): (&Vec<usize>, &(Vec<f32>, bool))| -> Result<(bool, usize, Vec<f32>)> {
                let mean = Unit::new(avg, "聚类中心")?;
                let mut g_scores = Vec::with_capacity(group.len());
                let mut best_idx = 0usize;
                let mut best_score = f32::NEG_INFINITY;
                for (pos, &id) in group.iter().enumerate() {
                    if pos % 512 == 0 {
                        check()?;
                    }
                    let s = matrix[id].similarity(mean);
                    if s > best_score {
                        best_score = s;
                        best_idx = pos;
                    }
                    g_scores.push(s);
                }
                Ok((*fallback, group[best_idx], g_scores))
            };
        let final_stats: Vec<(bool, usize, Vec<f32>)> = members
            .par_iter()
            .zip(&centroids)
            .map(eval_cluster)
            .collect::<Result<_>>()?;
        for (j, (group, (fallback, repr, g_scores))) in members.iter().zip(final_stats).enumerate()
        {
            degenerate += usize::from(fallback);
            for (&id, s) in group.iter().zip(g_scores) {
                labels[id] = j + 1;
                scores[id] = s;
            }
            representatives.push(repr);
            sizes.push(group.len());
        }
    } else {
        for (j, (group, (avg, fallback))) in members.iter().zip(&centroids).enumerate() {
            let mean = Unit::new(avg, "聚类中心")?;
            degenerate += usize::from(*fallback);
            let mut repr = group[0];
            for (t, &id) in group.iter().enumerate() {
                if t % 512 == 0 {
                    check()?;
                }
                labels[id] = j + 1;
                scores[id] = matrix[id].similarity(mean);
                if scores[id] > scores[repr] {
                    repr = id;
                }
            }
            representatives.push(repr);
            sizes.push(group.len());
        }
    }
    Ok(Assignment {
        labels,
        scores,
        representatives,
        sizes,
        iterations,
        converged,
        degenerate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matrix::Sequence;

    fn fit_unpruned(matrix: &[Unit<'_>], k: usize, max_iterations: usize) -> Result<Assignment> {
        let check = || Ok(());
        let (mut count, mut labels) = seeds(matrix, k.min(matrix.len()), &check)?;
        let mut iterations = 0;
        let mut converged = matrix.is_empty();
        if count > 0 {
            for step in 1..=max_iterations {
                let (members, _) = groups(&labels, count);
                count = members.len();
                let mut vectors = Vec::with_capacity(members.len());
                for group in &members {
                    vectors.push(center(matrix, group, &check)?.0);
                }
                let dirs: Vec<_> = vectors
                    .iter()
                    .map(|v| Unit::new(v, "聚类中心"))
                    .collect::<Result<_>>()?;
                let mut next = vec![0usize; matrix.len()];
                for (i, row) in matrix.iter().enumerate() {
                    let mut best = f32::NEG_INFINITY;
                    let mut best_id = 0usize;
                    for (t, &dir) in dirs.iter().enumerate() {
                        let sim = row.similarity(dir);
                        if sim > best {
                            best = sim;
                            best_id = t;
                        }
                    }
                    next[i] = best_id;
                }
                iterations = step;
                if next == labels {
                    converged = true;
                    break;
                }
                labels = next;
            }
        }
        let (members, _) = groups(&labels, count);
        let mut scores = vec![0.; matrix.len()];
        let mut representatives = Vec::with_capacity(members.len());
        let mut sizes = Vec::with_capacity(members.len());
        let mut degenerate = 0;
        for (j, group) in members.iter().enumerate() {
            let (avg, fallback) = center(matrix, group, &check)?;
            let mean = Unit::new(&avg, "聚类中心")?;
            degenerate += usize::from(fallback);
            let mut repr = group[0];
            for &id in group {
                labels[id] = j + 1;
                scores[id] = matrix[id].similarity(mean);
                if scores[id] > scores[repr] {
                    repr = id;
                }
            }
            representatives.push(repr);
            sizes.push(group.len());
        }
        Ok(Assignment {
            labels,
            scores,
            representatives,
            sizes,
            iterations,
            converged,
            degenerate,
        })
    }

    fn assert_assignment_eq(got: &Assignment, want: &Assignment, units: &[Unit<'_>], tag: &str) {
        assert_eq!(got.iterations, want.iterations, "{tag} iterations");
        assert_eq!(got.converged, want.converged, "{tag} converged");
        assert_eq!(got.sizes, want.sizes, "{tag} sizes");
        assert_eq!(got.degenerate, want.degenerate, "{tag} degenerate");
        assert_eq!(got.labels, want.labels, "{tag} labels");
        assert_eq!(
            got.representatives, want.representatives,
            "{tag} representatives"
        );
        assert_eq!(got.scores.len(), want.scores.len(), "{tag} score len");
        for (i, (&g, &w)) in got.scores.iter().zip(&want.scores).enumerate() {
            assert_eq!(
                g.to_bits(),
                w.to_bits(),
                "{tag} score[{i}] got={g} want={w} diff={}",
                (g - w).abs()
            );
            assert!((g - w).abs() <= 1e-6, "{tag} score[{i}] err > 1e-6");
        }
        // Independently recompute final centroid similarities for every member.
        let (members, _) = groups(
            &got.labels.iter().map(|&c| c - 1).collect::<Vec<_>>(),
            got.sizes.len(),
        );
        for (j, group) in members.iter().enumerate() {
            let (avg, _) = center(units, group, &|| Ok(())).unwrap();
            let mean = Unit::new(&avg, "复核中心").unwrap();
            let mut exact_repr = group[0];
            let mut exact_best = f32::NEG_INFINITY;
            for &id in group {
                let s = units[id].similarity(mean);
                assert_eq!(
                    got.scores[id].to_bits(),
                    s.to_bits(),
                    "{tag} final centroid score[{id}] got={} exact={s}",
                    got.scores[id]
                );
                if s > exact_best {
                    exact_best = s;
                    exact_repr = id;
                }
            }
            assert_eq!(got.representatives[j], exact_repr, "{tag} repr cluster {j}");
        }
    }

    fn clustered_vectors(
        n: usize,
        dim: usize,
        centers: usize,
        spread: f32,
        seed: u64,
    ) -> Vec<Vec<f32>> {
        let mut rng = Sequence::new(seed);
        let bases: Vec<Vec<f32>> = (0..centers)
            .map(|_| (0..dim).map(|_| (rng.uniform() - 0.5) as f32).collect())
            .collect();
        (0..n)
            .map(|i| {
                let base = &bases[i % centers];
                base.iter()
                    .map(|&v| v + ((rng.uniform() - 0.5) as f32) * spread)
                    .collect()
            })
            .collect()
    }

    fn run_with_threads(
        units: &[Unit<'_>],
        k: usize,
        max_iter: usize,
        threads: usize,
    ) -> Assignment {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| fit(units, k, max_iter, &|| Ok(())).unwrap())
    }

    #[test]
    fn pruned_converged_scores_and_representatives_match_unpruned_exact() {
        // Choose spread and seed that trigger Hamerly pruning across multiple iterations before convergence.
        let vecs = clustered_vectors(240, 64, 6, 1.5, 20261231);
        let units: Vec<Unit<'_>> = vecs.iter().map(|v| Unit::new(v, "vec").unwrap()).collect();
        let want = fit_unpruned(&units, 6, DEFAULT_ITERATIONS).unwrap();
        assert!(
            want.converged && want.iterations >= 3,
            "fixture must converge after pruning activates: iters={} conv={}",
            want.iterations,
            want.converged
        );
        let got_1t = run_with_threads(&units, 6, DEFAULT_ITERATIONS, 1);
        let got_4t = run_with_threads(&units, 6, DEFAULT_ITERATIONS, 4);
        assert_assignment_eq(&got_1t, &want, &units, "240x64 k=6 1T");
        assert_assignment_eq(&got_4t, &want, &units, "240x64 k=6 4T");
    }

    #[test]
    fn pruning_handles_cluster_swap_non_converged_and_large_n() {
        // 1) Non-converged paths (max_iterations=1 and 2) and near-centroid cluster swap risk.
        let mut rng = Sequence::new(77);
        let mut swap_vecs: Vec<Vec<f32>> = (0..180)
            .map(|i| {
                let mut v = vec![0.0f32; 32];
                let axis = i % 6;
                v[axis] = 1.0 + ((rng.uniform() - 0.5) as f32) * 0.25;
                v[(axis + 1) % 6] = 0.65 + ((rng.uniform() - 0.5) as f32) * 0.25;
                for x in v.iter_mut().skip(6) {
                    *x = ((rng.uniform() - 0.5) as f32) * 0.35;
                }
                v
            })
            .collect();
        // Force two clusters' minimal indices close together by reordering leading points.
        swap_vecs.swap(1, 7);
        let swap_units: Vec<Unit<'_>> = swap_vecs
            .iter()
            .map(|v| Unit::new(v, "swap").unwrap())
            .collect();
        for max_iter in [1, 2, DEFAULT_ITERATIONS] {
            let want = fit_unpruned(&swap_units, 6, max_iter).unwrap();
            let got_1t = run_with_threads(&swap_units, 6, max_iter, 1);
            let got_4t = run_with_threads(&swap_units, 6, max_iter, 4);
            assert_assignment_eq(
                &got_1t,
                &want,
                &swap_units,
                &format!("swap iter={max_iter} 1T"),
            );
            assert_assignment_eq(
                &got_4t,
                &want,
                &swap_units,
                &format!("swap iter={max_iter} 4T"),
            );
        }

        // 2) Identical vectors collapse to a single cluster.
        let same_vecs = vec![vec![1.0f32, 2.0, 3.0, 4.0]; 32];
        let same_units: Vec<Unit<'_>> = same_vecs
            .iter()
            .map(|v| Unit::new(v, "same").unwrap())
            .collect();
        let want_same = fit_unpruned(&same_units, 6, DEFAULT_ITERATIONS).unwrap();
        assert_eq!(want_same.sizes.len(), 1);
        assert_assignment_eq(
            &run_with_threads(&same_units, 6, DEFAULT_ITERATIONS, 1),
            &want_same,
            &same_units,
            "identical 1T",
        );
        assert_assignment_eq(
            &run_with_threads(&same_units, 6, DEFAULT_ITERATIONS, 4),
            &want_same,
            &same_units,
            "identical 4T",
        );

        // 3) Large N >= 1024 exercising parallel seeds() and center().
        let large_vecs = clustered_vectors(1200, 32, 6, 0.45, 99123);
        let large_units: Vec<Unit<'_>> = large_vecs
            .iter()
            .map(|v| Unit::new(v, "large").unwrap())
            .collect();
        let want_large = fit_unpruned(&large_units, 6, DEFAULT_ITERATIONS).unwrap();
        let got_l1 = run_with_threads(&large_units, 6, DEFAULT_ITERATIONS, 1);
        let got_l4 = run_with_threads(&large_units, 6, DEFAULT_ITERATIONS, 4);
        assert_assignment_eq(&got_l1, &want_large, &large_units, "1200x32 k=6 1T");
        assert_assignment_eq(&got_l4, &want_large, &large_units, "1200x32 k=6 4T");
    }

    #[test]
    fn identical_and_nearly_coincident_points_keep_exact_assignments() -> Result<()> {
        let mut rng = Sequence::new(3321);
        let near: Vec<Vec<_>> = (0..197)
            .map(|i| {
                (0..65)
                    .map(|j| {
                        if j == i % 3 {
                            1.
                        } else {
                            (rng.uniform() as f32 - 0.5) * 1e-4
                        }
                    })
                    .collect()
            })
            .collect();
        for data in [
            near,
            vec![vec![1.; 65]; 197],
            clustered_vectors(321, 129, 6, 0.75, 7191),
        ] {
            let units: Vec<_> = data
                .iter()
                .map(|v| Unit::new(v, "point"))
                .collect::<Result<_>>()?;
            for steps in [1, 2, DEFAULT_ITERATIONS] {
                let want = fit_unpruned(&units, 7, steps)?;
                for threads in [1, 4] {
                    let got = run_with_threads(&units, 7, steps, threads);
                    assert_assignment_eq(&got, &want, &units, "odd batch");
                }
            }
        }
        Ok(())
    }
}
