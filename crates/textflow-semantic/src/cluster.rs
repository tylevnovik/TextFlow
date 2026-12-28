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
    let mut v = vec![0.; matrix[0].row.len()];
    for (i, &id) in ids.iter().enumerate() {
        if i % 512 == 0 {
            check()?;
        }
        for (a, b) in v.iter_mut().zip(matrix[id].iter()) {
            *a += b;
        }
    }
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
    let mut labels = vec![0; matrix.len()];
    let mut distance = vec![f32::NEG_INFINITY; matrix.len()];
    let mut count = 0;
    let mut seed = 0;
    while count < k {
        let mut worst = 1. - 1e-6;
        let mut next = None;
        for (i, &row) in matrix.iter().enumerate() {
            if i % 512 == 0 {
                check()?;
            }
            let score = row.similarity(matrix[seed]);
            if score > distance[i] {
                labels[i] = count;
                distance[i] = score;
            }
            if distance[i] < worst {
                next = Some(i);
                worst = distance[i];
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
            let vectors: Vec<Vec<f32>> = members
                .iter()
                .map(|group| center(matrix, group, check).map(|v| v.0))
                .collect::<Result<_>>()?;
            let dirs: Vec<_> = vectors
                .iter()
                .map(|v| Unit::new(v, "聚类中心"))
                .collect::<Result<_>>()?;
            let mut next = vec![0; matrix.len()];
            next.par_chunks_mut(32)
                .enumerate()
                .try_for_each(|(block, rows)| -> Result<()> {
                    check()?;
                    for (slot, row) in rows.iter_mut().zip(&matrix[block * 32..]) {
                        let mut best = f32::NEG_INFINITY;
                        for (j, &dir) in dirs.iter().enumerate() {
                            let sim = row.similarity(dir);
                            if sim > best {
                                best = sim;
                                *slot = j;
                            }
                        }
                    }
                    Ok(())
                })?;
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
