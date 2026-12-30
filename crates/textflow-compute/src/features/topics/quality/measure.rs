//! All statistics refer to the same nonempty rows and ranked columns as the fit.
use super::{Matrix, Model, TopicDiagnostics, round};
use crate::features::topics::sparse::Csr;
use crate::match_topics;
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use textflow_kernels::runtime;

#[derive(Default)]
struct Counts {
    df: [usize; 32],
    pairs: Vec<usize>,
}
impl Counts {
    fn record(&mut self, mut mask: u32) {
        while mask != 0 {
            let first = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            self.df[first] += 1;
            let mut rest = mask;
            while rest != 0 {
                let second = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                self.pairs[first * 32 + second] += 1;
            }
        }
    }

    fn merge(&mut self, other: &Self) {
        for (d, &s) in self.df.iter_mut().zip(&other.df) {
            *d += s;
        }
        for (d, &s) in self.pairs.iter_mut().zip(&other.pairs) {
            *d += s;
        }
    }

    fn coherence(&self, total: usize, size: usize) -> (usize, Option<f64>) {
        let mut sum = 0.;
        let mut measured = 0;
        for i in 0..size {
            for j in i + 1..size {
                let (a, b, pair) = (self.df[i], self.df[j], self.pairs[i * 32 + j]);
                if a == 0 || b == 0 || pair == total {
                    continue;
                }
                // The probability of a never-observed pair tends to zero:
                // NPMI tends to -1. A ubiquitous pair has zero self-information.
                let score = if pair == 0 {
                    -1.
                } else {
                    let pmi = (pair as f64 * total as f64 / (a as f64 * b as f64)).ln();
                    (pmi / (total as f64 / pair as f64).ln()).clamp(-1., 1.)
                };
                measured += 1;
                sum += score;
            }
        }
        (
            measured,
            (measured > 0).then(|| round(sum / measured as f64)),
        )
    }
}

pub(super) fn coherence(
    matrix: &Matrix<'_>,
    model: &Model,
    rows: &mut [TopicDiagnostics],
) -> Result<usize> {
    // At most 32×32 postings. Dense u16 lookup table by column index avoids
    // HashMap hashing on every nonzero in the document scan.
    let mut raw_postings = Vec::<(usize, u8, u32)>::new();
    let mut col_counts = vec![0u16; matrix.terms.len()];
    let mut slots = 0;
    for (t, (top, row)) in model.ranked.iter().zip(rows.iter()).enumerate() {
        for (j, &col) in top.iter().take(row.topic_term_count).enumerate() {
            raw_postings.push((col, t as u8, 1u32 << j));
            col_counts[col] += 1;
            slots += 1;
        }
    }
    let unique_cols = col_counts.iter().filter(|&&c| c > 0).count();
    let diversity = (slots > 0).then(|| round(unique_cols as f64 / slots as f64));
    let mut offsets = vec![0u16; matrix.terms.len() + 1];
    for i in 0..matrix.terms.len() {
        offsets[i + 1] = offsets[i] + col_counts[i];
    }
    let mut cursor = offsets[..matrix.terms.len()].to_vec();
    let mut postings = vec![(0u8, 0u32); raw_postings.len()];
    for (col, topic, bit) in raw_postings {
        let pos = cursor[col] as usize;
        postings[pos] = (topic, bit);
        cursor[col] += 1;
    }
    let num_topics = rows.len();
    let make_counts = || {
        (0..num_topics)
            .map(|_| Counts {
                pairs: vec![0; 32 * 32],
                ..Default::default()
            })
            .collect::<Vec<_>>()
    };
    let n_docs = matrix.offsets.len() - 1;
    let scan_chunk = |r0: usize, r1: usize| -> Result<(Vec<Counts>, usize)> {
        let mut counts = make_counts();
        let mut total = 0usize;
        for r in r0..r1 {
            if r % 256 == 0 {
                matrix.control.check()?;
            }
            let start = matrix.offsets[r];
            let end = matrix.offsets[r + 1];
            let mut masks = [0u32; 32];
            let mut nonempty = false;
            let mut touched = 0u32;
            for i in start..end {
                if matrix.values[i] <= 0. {
                    continue;
                }
                nonempty = true;
                let col = matrix.indices[i];
                let ps = offsets[col] as usize;
                let pe = offsets[col + 1] as usize;
                for &(topic, bit) in &postings[ps..pe] {
                    masks[topic as usize] |= bit;
                    touched |= 1u32 << topic;
                }
            }
            total += usize::from(nonempty);
            while touched != 0 {
                let t = touched.trailing_zeros() as usize;
                touched &= touched - 1;
                counts[t].record(masks[t]);
            }
        }
        Ok((counts, total))
    };
    let (counts, total) = if n_docs >= 1024 && runtime::threads() > 1 {
        let block = n_docs.div_ceil(runtime::threads() * 2).max(256);
        let parts: Vec<(Vec<Counts>, usize)> = runtime::install(|| {
            (0..n_docs)
                .step_by(block)
                .collect::<Vec<_>>()
                .into_par_iter()
                .map(|r0| scan_chunk(r0, (r0 + block).min(n_docs)))
                .collect::<Result<_>>()
        })?;
        let mut counts = make_counts();
        let mut total = 0usize;
        for (part_counts, part_total) in parts {
            total += part_total;
            for (dst, src) in counts.iter_mut().zip(&part_counts) {
                dst.merge(src);
            }
        }
        (counts, total)
    } else {
        scan_chunk(0, n_docs)?
    };
    for ((top, count), row) in model.ranked.iter().zip(counts).zip(rows.iter_mut()) {
        let size = row.topic_term_count;
        (row.topic_pair_count, row.topic_coherence_npmi) = count.coherence(total, size);
        row.topic_diversity = diversity;
        row.topic_exclusivity = (size > 0).then(|| {
            let unique = top
                .iter()
                .take(size)
                .filter(|&&col| col_counts[col] == 1)
                .count();
            round(unique as f64 / size as f64)
        });
    }
    Ok(total)
}

fn sets(model: &Model, limit: usize) -> Vec<BTreeSet<usize>> {
    model
        .ranked
        .iter()
        .map(|r| r.iter().copied().take(limit).collect())
        .collect()
}

pub(super) fn stability(
    matrix: &Matrix<'_>,
    model: &Model,
    rows: &mut [TopicDiagnostics],
    limit: usize,
    runs: usize,
) -> Result<Vec<Value>> {
    if runs == 0 || rows.is_empty() {
        return Ok(vec![]);
    }
    let baseline = sets(model, limit);
    let (csr, terms) = Csr::project(matrix, None);
    let mut sums = vec![0.; rows.len()];
    let mut trials = Vec::with_capacity(runs);
    let fit_one = |iteration: usize| -> Result<(u32, Model)> {
        matrix.control.check()?;
        let mut training = model.training;
        training.seed = training.seed.wrapping_add(iteration as u32);
        let other = Model::fit_csr(&csr, &terms, model.spec, training, &matrix.control)?;
        Ok((training.seed, other))
    };
    let fitted: Vec<(u32, Model)> = if runs > 1
        && csr.values.len() * model.spec.topic_model_k < 48_000
        && runtime::threads() > 1
    {
        runtime::install(|| {
            (1..=runs)
                .into_par_iter()
                .map(fit_one)
                .collect::<Result<_>>()
        })?
    } else {
        (1..=runs).map(fit_one).collect::<Result<_>>()?
    };
    for (seed, other) in fitted {
        let lists = sets(&other, limit);
        let scores = baseline
            .iter()
            .map(|a| {
                lists
                    .iter()
                    .map(|b| {
                        let common = a.intersection(b).count();
                        common as f64 / (a.len() + b.len() - common).max(1) as f64
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut result = vec![];
        for (i, mapped) in match_topics(&scores).into_iter().enumerate() {
            let score = mapped.map_or(0., |j| scores[i][j]);
            sums[i] += score;
            rows[i].topic_matched_runs += usize::from(mapped.is_some());
            result.push(json!({"topic_id":i,"mapped_topic_id":mapped,"similarity":round(score)}));
        }
        trials.push(json!({"seed":seed,"iterations":other.details["iterations"],"matches":result}));
    }
    for (row, sum) in rows.iter_mut().zip(sums) {
        row.topic_stability_runs = trials.len();
        // A missing match contributes zero. A baseline without any words is undefined.
        row.topic_stability = (row.topic_term_count > 0).then(|| round(sum / trials.len() as f64));
    }
    Ok(trials)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn npmi_distinguishes_no_pair_undefined_and_joint_presence() {
        let mut c = Counts {
            pairs: vec![0; 32 * 32],
            ..Default::default()
        };
        c.record(3);
        c.record(3);
        assert_eq!(c.coherence(2, 2), (0, None));
        assert_eq!(c.coherence(5, 2), (1, Some(1.)));
        c.record(4);
        assert_eq!(c.coherence(3, 3), (3, Some(-0.333333)));
        assert_eq!(c.coherence(3, 1), (0, None));
        let mut full = Counts {
            pairs: vec![0; 32 * 32],
            ..Default::default()
        };
        full.record(u32::MAX);
        assert_eq!(full.coherence(2, 32), (496, Some(1.)));
    }
}
