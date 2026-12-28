//! Deterministic spherical k-means. Rows and centroids are sparse; a single
//! dense feature-sized scratch vector is reused for the inner products.
//! There is no document-by-document or term-by-term distance matrix.
use crate::ClusterInfo;

pub(super) type Row = Vec<(usize, f64)>;

pub(super) struct Vectors {
    pub control: crate::RunControl,
    pub rows: Vec<Row>,
    pub width: usize,
}

pub(super) struct Partition {
    pub labels: Vec<Option<usize>>,
    pub centers: Vec<Row>,
    pub cosine: Vec<f64>,
    pub info: ClusterInfo,
}

fn unit(row: &mut Row) {
    let norm = row.iter().map(|&(_, w)| w * w).sum::<f64>().sqrt();
    if norm > 0. {
        for (_, v) in row {
            *v /= norm;
        }
    }
}

fn dot(row: &Row, v: &[f64]) -> f64 {
    row.iter().map(|&(c, w)| w * v[c]).sum()
}

impl Vectors {
    pub fn normalize(&mut self) {
        for row in &mut self.rows {
            unit(row)
        }
    }

    // New rows may be empty after feature selection. They have no meaningful
    // direction and are excluded from both the fit and the visualization.
    fn offer(
        &self,
        candidate: &Row,
        group: usize,
        best: &mut [f64],
        labels: &mut [Option<usize>],
        scratch: &mut [f64],
    ) {
        for &(c, v) in candidate {
            scratch[c] = v;
        }
        for (i, row) in self.rows.iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let s = dot(row, scratch).clamp(0., 1.);
            if s > best[i] {
                best[i] = s;
                labels[i] = Some(group);
            }
        }
        for &(c, _) in candidate {
            scratch[c] = 0.;
        }
    }

    fn means(&self, assignments: &[Option<usize>], count: usize) -> Vec<Row> {
        // Bucket the row references, retaining the exact order of additions
        // within each group. Reuse one column-to-slot array across centers.
        let mut members = vec![Vec::new(); count];
        for (row, &group) in self.rows.iter().zip(assignments) {
            if let Some(id) = group {
                members[id].push(row);
            }
        }
        let mut slots = vec![usize::MAX; self.width];
        let mut centers = Vec::with_capacity(count);
        for members in members {
            let mut center = Row::new();
            for row in members {
                for &(column, value) in row {
                    let slot = &mut slots[column];
                    if *slot == usize::MAX {
                        *slot = center.len();
                        center.push((column, value));
                    } else {
                        center[*slot].1 += value;
                    }
                }
            }
            if !center.is_empty() {
                for &(c, _) in &center {
                    slots[c] = usize::MAX;
                }
                unit(&mut center);
                centers.push(center);
            }
        }
        centers
    }

    pub fn fit(&self, requested: usize, max_iterations: usize) -> Partition {
        let n = self.rows.len();
        let mut labels = vec![None; n];
        let mut cosine = vec![-1.; n];
        let mut scratch = vec![0.; self.width];
        // Choose the richest row, then the farthest remaining direction.
        // Identical inputs must never produce arbitrary extra classes.
        let mut first = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.is_empty())
            .max_by_key(|(i, r)| (r.len(), std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        let mut groups = 0;
        while let Some(seed) = first {
            self.offer(
                &self.rows[seed],
                groups,
                &mut cosine,
                &mut labels,
                &mut scratch,
            );
            groups += 1;
            if groups >= requested || self.control.should_abort_work() {
                break;
            }
            first = cosine
                .iter()
                .enumerate()
                .filter(|(_, s)| **s >= 0. && **s < 1. - 1e-12)
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i);
        }
        let mut centers = Vec::new();
        let mut iterations = 0;
        let mut converged = groups == 0;
        for step in 1..=max_iterations {
            if groups == 0 || self.control.should_abort_work() {
                break;
            }
            iterations = step;
            centers = self.means(&labels, groups);
            groups = centers.len();
            let mut next = vec![None; n];
            cosine.fill(-1.);
            for (id, c) in centers.iter().enumerate() {
                self.offer(c, id, &mut cosine, &mut next, &mut scratch);
            }
            converged = next == labels;
            labels = next;
            if converged {
                break;
            }
        }
        if !converged {
            // Finish with means and distances for the assignments we report.
            let mut mapping = vec![None; groups];
            for &group in labels.iter().flatten() {
                mapping[group] = Some(0);
            }
            for (id, entry) in mapping.iter_mut().flatten().enumerate() {
                *entry = id;
            }
            centers = self.means(&labels, groups);
            for g in labels.iter_mut().flatten() {
                *g = mapping[*g].unwrap();
            }
            for (id, c) in centers.iter().enumerate() {
                for &(col, v) in c {
                    scratch[col] = v;
                }
                for (i, row) in self.rows.iter().enumerate() {
                    if labels[i] == Some(id) {
                        cosine[i] = dot(row, &scratch).clamp(0., 1.);
                    }
                }
                for &(col, _) in c {
                    scratch[col] = 0.;
                }
            }
        }
        let info = ClusterInfo {
            method: "spherical_kmeans",
            requested,
            groups: centers.len(),
            zero_rows: labels.iter().filter(|g| g.is_none()).count(),
            iterations,
            converged,
        };
        Partition {
            labels,
            centers,
            cosine,
            info,
        }
    }

    /// Approximate the leading two principal components by sparse matrix-vector
    /// products. Center scores on the eligible rows and orthogonalize each axis.
    /// A rank-deficient matrix produces a zero axis, never synthetic jitter.
    pub fn coordinates(&self) -> Vec<(f64, f64)> {
        let n = self.rows.iter().filter(|r| !r.is_empty()).count();
        if n < 2 {
            return vec![(0., 0.); self.rows.len()];
        }
        let mut scores = vec![0.; self.rows.len()];
        let mut axes = Vec::<Vec<f64>>::new();
        let mut result = vec![(0., 0.); self.rows.len()];
        for component in 0..2 {
            let mut seed = 137u64 + component;
            let mut axis = (0..self.width)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (seed >> 32) as f64 / 4294967296. - 0.5
                })
                .collect::<Vec<_>>();
            for _ in 0..24 {
                if self.control.should_abort_work() {
                    break;
                }
                for (row, s) in self.rows.iter().zip(&mut scores) {
                    *s = dot(row, &axis);
                }
                let average = scores.iter().sum::<f64>() / n as f64;
                axis.fill(0.);
                for (row, &value) in self.rows.iter().zip(&scores) {
                    for &(c, v) in row {
                        axis[c] += v * (value - average);
                    }
                }
                for basis in &axes {
                    let share = axis.iter().zip(basis).map(|(a, b)| a * b).sum::<f64>();
                    for (value, b) in axis.iter_mut().zip(basis) {
                        *value -= share * b;
                    }
                }
                let norm = axis.iter().map(|a| a * a).sum::<f64>().sqrt();
                if norm < 1e-10 {
                    axis.fill(0.);
                    break;
                }
                for value in &mut axis {
                    *value /= norm;
                }
            }
            for (row, s) in self.rows.iter().zip(&mut scores) {
                *s = dot(row, &axis);
            }
            let average = scores.iter().sum::<f64>() / n as f64;
            for (i, p) in result.iter_mut().enumerate() {
                if self.rows[i].is_empty() {
                    continue;
                }
                let v = scores[i] - average;
                let v = if v.abs() < 1e-10 { 0. } else { v };
                if component == 0 {
                    p.0 = v;
                } else {
                    p.1 = v;
                }
            }
            axes.push(axis);
        }
        result
    }
}
