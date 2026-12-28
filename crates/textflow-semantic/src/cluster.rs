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

fn groups(labels: &[usize], k: usize) -> Vec<Vec<usize>> {
    let mut members = vec![Vec::new(); k];
    for (id, &cluster) in labels.iter().enumerate() {
        members[cluster].push(id);
    }
    members.retain(|g| !g.is_empty());
    members.sort_unstable_by_key(|group| group[0]);
    members
}

fn seeds(matrix: &[Unit<'_>], k: usize, check: &Check<'_>) -> Result<(usize, Vec<usize>)> {
    let n = matrix.len();
    let mut labels = vec![0; n];
    let mut distance = vec![f32::NEG_INFINITY; n];
    let mut count = 0;
    let mut seed = 0;
    while count < k {
        let pivot = matrix[seed];
        let next = if n >= 1024 && rayon::current_num_threads() > 1 {
            let candidates: Vec<Option<(usize, f32)>> = labels
                .par_chunks_mut(512)
                .zip(distance.par_chunks_mut(512))
                .zip(matrix.par_chunks(512))
                .enumerate()
                .map(|(bi, ((l_chunk, d_chunk), m_chunk))| -> Result<_> {
                    check()?;
                    let mut best: Option<(usize, f32)> = None;
                    let base = bi * 512;
                    for (j, &row) in m_chunk.iter().enumerate() {
                        let score = row.similarity(pivot);
                        let d = &mut d_chunk[j];
                        if score > *d {
                            l_chunk[j] = count;
                            *d = score;
                        }
                        let limit = best.map_or(1. - 1e-6, |(_, w)| w);
                        if *d < limit {
                            best = Some((base + j, *d));
                        }
                    }
                    Ok(best)
                })
                .collect::<Result<_>>()?;
            let mut worst = 1. - 1e-6;
            let mut chosen = None;
            for cand in candidates.into_iter().flatten() {
                if cand.1 < worst {
                    worst = cand.1;
                    chosen = Some(cand.0);
                }
            }
            chosen
        } else {
            let mut worst = 1. - 1e-6;
            let mut next = None;
            for (i, &row) in matrix.iter().enumerate() {
                if i % 512 == 0 {
                    check()?;
                }
                let score = row.similarity(pivot);
                if score > distance[i] {
                    labels[i] = count;
                    distance[i] = score;
                }
                if distance[i] < worst {
                    next = Some(i);
                    worst = distance[i];
                }
            }
            next
        };
        count += 1;
        if let Some(x) = next {
            seed = x;
        } else {
            break;
        }
    }
    Ok((count, labels))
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
    if count > 0 {
        for step in 1..=max_iterations {
            check()?;
            let members = groups(&labels, count);
            count = members.len();
            let vectors: Vec<Vec<f32>> = if members.len() > 1 && rayon::current_num_threads() > 1 {
                members
                    .par_iter()
                    .map(|group| center(matrix, group, check).map(|v| v.0))
                    .collect::<Result<_>>()?
            } else {
                members
                    .iter()
                    .map(|group| center(matrix, group, check).map(|v| v.0))
                    .collect::<Result<_>>()?
            };
            let dirs: Vec<_> = vectors
                .iter()
                .map(|v| Unit::new(v, "聚类中心"))
                .collect::<Result<_>>()?;
            let (d_quads, d_rem) = dirs.as_chunks::<4>();
            let mut next = vec![0; matrix.len()];
            let assign_block = |(block, rows): (usize, &mut [usize])| -> Result<()> {
                check()?;
                for (slot, row) in rows.iter_mut().zip(&matrix[block * 64..]) {
                    let mut best = f32::NEG_INFINITY;
                    for (qi, quad) in d_quads.iter().enumerate() {
                        let sims = row.similarity_4(*quad);
                        let base = qi * 4;
                        for (t, &sim) in sims.iter().enumerate() {
                            if sim > best {
                                best = sim;
                                *slot = base + t;
                            }
                        }
                    }
                    let rem_base = d_quads.len() * 4;
                    for (t, &dir) in d_rem.iter().enumerate() {
                        let sim = row.similarity(dir);
                        if sim > best {
                            best = sim;
                            *slot = rem_base + t;
                        }
                    }
                }
                Ok(())
            };
            if rayon::current_num_threads() > 1 {
                next.par_chunks_mut(64)
                    .enumerate()
                    .try_for_each(assign_block)?;
            } else {
                next.chunks_mut(64).enumerate().try_for_each(assign_block)?;
            }
            iterations = step;
            if next == labels {
                converged = true;
                break;
            }
            labels = next;
        }
    }
    let members = groups(&labels, count);
    let mut scores = vec![0.; matrix.len()];
    let mut representatives = Vec::with_capacity(members.len());
    let mut sizes = Vec::with_capacity(members.len());
    let mut degenerate = 0;
    if members.len() > 1 && rayon::current_num_threads() > 1 {
        let eval_cluster = |group: &Vec<usize>| -> Result<(bool, usize, Vec<f32>)> {
            let (avg, fallback) = center(matrix, group, check)?;
            let mean = Unit::new(&avg, "聚类中心")?;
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
            Ok((fallback, group[best_idx], g_scores))
        };
        let final_stats: Vec<(bool, usize, Vec<f32>)> = members
            .par_iter()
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
        for (j, group) in members.iter().enumerate() {
            let (avg, fallback) = center(matrix, group, check)?;
            let mean = Unit::new(&avg, "聚类中心")?;
            degenerate += usize::from(fallback);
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
