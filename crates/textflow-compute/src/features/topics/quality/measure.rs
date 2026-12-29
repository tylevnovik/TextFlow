//! All statistics refer to the same nonempty rows and ranked columns as the fit.
use super::{Matrix, Model, TopicDiagnostics, round};
use crate::match_topics;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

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
    // At most 32×32 postings. No corpus-wide V² matrix and no pair map per document.
    let mut columns = HashMap::<usize, Vec<(usize, u32)>>::new();
    let mut slots = 0;
    for (t, (top, row)) in model.ranked.iter().zip(rows.iter()).enumerate() {
        for (j, &col) in top.iter().take(row.topic_term_count).enumerate() {
            columns.entry(col).or_default().push((t, 1u32 << j));
            slots += 1;
        }
    }
    let diversity = (slots > 0).then(|| round(columns.len() as f64 / slots as f64));
    let mut counts = (0..rows.len())
        .map(|_| Counts {
            pairs: vec![0; 32 * 32],
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let mut total = 0;
    for (r, ends) in matrix.offsets.windows(2).enumerate() {
        if r % 256 == 0 {
            matrix.control.check()?
        }
        let mut masks = [0u32; 32];
        let mut nonempty = false;
        let mut touched = 0u32;
        for i in ends[0]..ends[1] {
            if matrix.values[i] <= 0. {
                continue;
            }
            nonempty = true;
            if let Some(postings) = columns.get(&matrix.indices[i]) {
                for &(topic, bit) in postings {
                    masks[topic] |= bit;
                    touched |= 1u32 << topic;
                }
            }
        }
        total += usize::from(nonempty);
        while touched != 0 {
            let t = touched.trailing_zeros() as usize;
            touched &= touched - 1;
            counts[t].record(masks[t]);
        }
    }
    for ((top, count), row) in model.ranked.iter().zip(counts).zip(rows.iter_mut()) {
        let size = row.topic_term_count;
        (row.topic_pair_count, row.topic_coherence_npmi) = count.coherence(total, size);
        row.topic_diversity = diversity;
        row.topic_exclusivity = (size > 0).then(|| {
            let unique = top
                .iter()
                .take(size)
                .filter(|&&col| columns[&col].len() == 1)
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
    let mut sums = vec![0.; rows.len()];
    let mut trials = Vec::with_capacity(runs);
    for iteration in 1..=runs {
        matrix.control.check()?;
        let mut training = model.training;
        training.seed = training.seed.wrapping_add(iteration as u32);
        let other = Model::fit(matrix, model.spec, training, None)?;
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
        trials.push(
            json!({"seed":training.seed,"iterations":other.details["iterations"],"matches":result}),
        );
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
