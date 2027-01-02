//! Deterministic spherical k-means. Rows and centroids are sparse; a single
//! dense feature-sized scratch vector is reused for the inner products.
//! There is no document-by-document or term-by-term distance matrix.
use crate::ClusterInfo;
use rayon::prelude::*;
use textflow_kernels::runtime;

pub(crate) type Row = Vec<(usize, f64)>;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Vectors {
    #[serde(skip)]
    pub control: crate::RunControl,
    pub rows: Vec<Row>,
    pub width: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CenterRule {
    Mean,
    Medoid,
}

impl CenterRule {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mean => "spherical_kmeans",
            Self::Medoid => "cosine_kmedoids",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Mean, Self::Medoid]
            .into_iter()
            .find(|c| c.name() == name)
    }
}

pub(crate) struct Partition {
    pub labels: Vec<Option<usize>>,
    /// An entry per occupied group for medoids, empty for means.
    pub medoids: Vec<usize>,
    pub initial: Option<usize>,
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

pub(crate) fn dot(row: &Row, v: &[f64]) -> f64 {
    row.iter().map(|&(c, w)| w * v[c]).sum()
}

impl Vectors {
    pub fn normalize(&mut self) {
        if self.rows.len() >= 256 && runtime::threads() > 1 {
            runtime::install(|| self.rows.par_iter_mut().for_each(unit));
        } else {
            for row in &mut self.rows {
                unit(row)
            }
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
        if self.rows.len() >= 512 && runtime::threads() > 1 {
            let dense: &[f64] = scratch;
            runtime::install(|| {
                self.rows
                    .par_chunks(256)
                    .zip(best.par_chunks_mut(256))
                    .zip(labels.par_chunks_mut(256))
                    .for_each(|((rows, b_chunk), l_chunk)| {
                        for ((row, b), l) in rows.iter().zip(b_chunk).zip(l_chunk) {
                            if row.is_empty() {
                                continue;
                            }
                            let s = dot(row, dense).clamp(-1., 1.);
                            if s > *b {
                                *b = s;
                                *l = Some(group);
                            }
                        }
                    });
            });
        } else {
            for (i, row) in self.rows.iter().enumerate() {
                if row.is_empty() {
                    continue;
                }
                let s = dot(row, scratch).clamp(-1., 1.);
                if s > best[i] {
                    best[i] = s;
                    labels[i] = Some(group);
                }
            }
        }
        for &(c, _) in candidate {
            scratch[c] = 0.;
        }
    }

    fn assign_all(
        &self,
        centers: &[Row],
        best: &mut [f64],
        labels: &mut [Option<usize>],
        scratch: &mut Vec<f64>,
    ) {
        // An exactly opposite vector has cosine -1 and is still a real
        // observation. Only empty rows retain an unassigned sentinel.
        best.fill(-2.);
        labels.fill(None);
        if centers.is_empty() || self.width == 0 {
            return;
        }
        let max_b = (2_097_152 / self.width).clamp(1, 8);
        let b_cap = centers.len().min(max_b);
        if b_cap <= 1 {
            if scratch.len() < self.width {
                scratch.resize(self.width, 0.);
            }
            for (id, c) in centers.iter().enumerate() {
                self.offer(c, id, best, labels, &mut scratch[..self.width]);
            }
            return;
        }
        let buf_len = self.width * b_cap;
        if scratch.len() < buf_len {
            scratch.resize(buf_len, 0.);
        }
        let buf = &mut scratch[..buf_len];
        let parallel = self.rows.len() >= 512 && runtime::threads() > 1;
        for block_start in (0..centers.len()).step_by(b_cap) {
            let block = &centers[block_start..(block_start + b_cap).min(centers.len())];
            let bn = block.len();
            for (k, c) in block.iter().enumerate() {
                for &(col, v) in c {
                    buf[col * bn + k] = v;
                }
            }
            let dense: &[f64] = &buf[..self.width * bn];
            type AssignChunk<'a> = (&'a [Row], (&'a mut [f64], &'a mut [Option<usize>]));
            fn scan_chunk_const<const BN: usize>(
                (rows, (b_chunk, l_chunk)): AssignChunk<'_>,
                dense: &[f64],
                block_start: usize,
            ) {
                for ((row, b), l) in rows.iter().zip(b_chunk).zip(l_chunk) {
                    if row.is_empty() {
                        continue;
                    }
                    let mut acc = [0.0f64; BN];
                    for &(col, w) in row {
                        let base = col * BN;
                        let slice = &dense[base..base + BN];
                        for (a, &cv) in acc.iter_mut().zip(slice) {
                            *a += w * cv;
                        }
                    }
                    for (k, &raw) in acc.iter().enumerate() {
                        let s = raw.clamp(-1., 1.);
                        if s > *b {
                            *b = s;
                            *l = Some(block_start + k);
                        }
                    }
                }
            }
            let scan_chunk = |pair: AssignChunk<'_>| match bn {
                1 => scan_chunk_const::<1>(pair, dense, block_start),
                2 => scan_chunk_const::<2>(pair, dense, block_start),
                3 => scan_chunk_const::<3>(pair, dense, block_start),
                4 => scan_chunk_const::<4>(pair, dense, block_start),
                5 => scan_chunk_const::<5>(pair, dense, block_start),
                6 => scan_chunk_const::<6>(pair, dense, block_start),
                7 => scan_chunk_const::<7>(pair, dense, block_start),
                8 => scan_chunk_const::<8>(pair, dense, block_start),
                _ => unreachable!("bn bounded to 1..=8"),
            };
            if parallel {
                runtime::install(|| {
                    self.rows
                        .par_chunks(256)
                        .zip(best.par_chunks_mut(256).zip(labels.par_chunks_mut(256)))
                        .for_each(scan_chunk);
                });
            } else {
                for pair in self
                    .rows
                    .chunks(256)
                    .zip(best.chunks_mut(256).zip(labels.chunks_mut(256)))
                {
                    scan_chunk(pair);
                }
            }
            for c in block {
                for &(col, _) in c {
                    let base = col * bn;
                    buf[base..base + bn].fill(0.0);
                }
            }
        }
    }

    fn means(&self, assignments: &[Option<usize>], count: usize) -> Vec<Row> {
        let mut members = vec![Vec::new(); count];
        let mut total_nnz = 0usize;
        for (row, &group) in self.rows.iter().zip(assignments) {
            if let Some(id) = group {
                members[id].push(row);
                total_nnz += row.len();
            }
        }
        let width = self.width;
        let build_one = |group_rows: Vec<&Row>, slots: &mut [u32]| -> Option<Row> {
            let first = group_rows.first().copied();
            let mut center = Row::new();
            for row in group_rows {
                for &(column, value) in row {
                    let slot = &mut slots[column];
                    if *slot == u32::MAX {
                        *slot = center.len() as u32;
                        center.push((column, value));
                    } else {
                        center[*slot as usize].1 += value;
                    }
                }
            }
            if center.is_empty() {
                None
            } else {
                for &(c, _) in &center {
                    slots[c] = u32::MAX;
                }
                // Exactly cancelling signed directions have no unique mean.
                // Use the first member deterministically instead of inventing
                // a zero centroid, which would beat valid negative matches.
                if center.iter().all(|v| v.1 == 0.) {
                    return first.cloned();
                }
                unit(&mut center);
                Some(center)
            }
        };
        if count >= 2 && total_nnz >= 16_384 && runtime::threads() > 1 && width <= u32::MAX as usize
        {
            runtime::install(|| {
                members
                    .into_par_iter()
                    .map_init(
                        || vec![u32::MAX; width],
                        |slots, group_rows| build_one(group_rows, slots),
                    )
                    .filter_map(|c| c)
                    .collect()
            })
        } else {
            let mut slots = vec![u32::MAX; width];
            members
                .into_iter()
                .filter_map(|group_rows| build_one(group_rows, &mut slots))
                .collect()
        }
    }

    /// Alternate assignment and exact within-group medoid selection under
    /// cosine dissimilarity. For unit x_j in a group of size m, its total
    /// loss is m - dot(x_j, sum_i x_i). Visit each nonzero twice instead of
    /// building a pairwise distance matrix. Ties stay with the first member.
    fn recenter(
        &self,
        assignments: &[Option<usize>],
        count: usize,
        rule: CenterRule,
        medoids: &mut Vec<usize>,
        scratch: &mut [f64],
    ) -> Vec<Row> {
        if rule == CenterRule::Mean {
            return self.means(assignments, count);
        }
        medoids.clear();
        let mut members = vec![Vec::<usize>::new(); count];
        let mut total_nnz = 0usize;
        for (i, label) in assignments.iter().enumerate() {
            if let Some(g) = label {
                members[*g].push(i);
                total_nnz += self.rows[i].len();
            }
        }
        let nonempty: Vec<Vec<usize>> = members.into_iter().filter(|ids| !ids.is_empty()).collect();
        let width = self.width;
        let find_medoid = |ids: Vec<usize>, buf: &mut [f64]| -> usize {
            for &i in &ids {
                for &(j, v) in &self.rows[i] {
                    buf[j] += v;
                }
            }
            let mut best = ids[0];
            let mut score = f64::NEG_INFINITY;
            for &i in &ids {
                let s = dot(&self.rows[i], buf);
                if s > score {
                    score = s;
                    best = i;
                }
            }
            for i in ids {
                for &(j, _) in &self.rows[i] {
                    buf[j] = 0.;
                }
            }
            best
        };
        if nonempty.len() >= 2 && total_nnz >= 16_384 && runtime::threads() > 1 {
            medoids.extend(runtime::install(|| {
                nonempty
                    .into_par_iter()
                    .map_init(|| vec![0.0f64; width], |buf, ids| find_medoid(ids, buf))
                    .collect::<Vec<_>>()
            }));
        } else {
            for ids in nonempty {
                medoids.push(find_medoid(ids, scratch));
            }
        }
        medoids.iter().map(|&i| self.rows[i].clone()).collect()
    }

    pub fn fit(&self, requested: usize, max_iterations: usize) -> Partition {
        self.partition(requested, max_iterations, None, CenterRule::Mean)
    }

    /// Vary only the first nonempty direction. The remaining seeding,
    /// convergence, weighting and tie handling stay the same for both rules.
    fn seeded_row(&self, seed: u32) -> Option<usize> {
        let count = self.rows.iter().filter(|r| !r.is_empty()).count();
        // SplitMix64, with the modulo taken before casting on 32-bit hosts.
        let mut x = (seed as u64).wrapping_add(0x9e3779b97f4a7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        let target = ((x ^ (x >> 31)) % count.max(1) as u64) as usize;
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.is_empty())
            .nth(target)
            .map(|(i, _)| i)
    }

    pub fn partition(
        &self,
        requested: usize,
        max_iterations: usize,
        seed: Option<u32>,
        rule: CenterRule,
    ) -> Partition {
        let seed = seed.and_then(|s| self.seeded_row(s));
        let mut medoids = Vec::new();
        let n = self.rows.len();
        let mut labels = vec![None; n];
        let mut next = vec![None; n];
        let mut cosine = vec![-2.; n];
        let mut scratch = vec![0.; self.width];
        // Choose the richest row, then the farthest remaining direction.
        // Identical inputs must never produce arbitrary extra classes.
        let mut first = seed.or_else(|| {
            self.rows
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.is_empty())
                .max_by_key(|(i, r)| (r.len(), std::cmp::Reverse(*i)))
                .map(|(i, _)| i)
        });
        let initial = first;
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
                .filter(|(i, s)| labels[*i].is_some() && **s < 1. - 1e-12)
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
            centers = self.recenter(
                &labels,
                groups,
                rule,
                &mut medoids,
                &mut scratch[..self.width],
            );
            groups = centers.len();
            self.assign_all(&centers, &mut cosine, &mut next, &mut scratch);
            converged = next == labels;
            std::mem::swap(&mut labels, &mut next);
            if converged {
                break;
            }
        }
        if !converged {
            // Finish with centers and distances for the assignments we report.
            let mut mapping = vec![None; groups];
            for &group in labels.iter().flatten() {
                mapping[group] = Some(0);
            }
            for (id, entry) in mapping.iter_mut().flatten().enumerate() {
                *entry = id;
            }
            centers = self.recenter(
                &labels,
                groups,
                rule,
                &mut medoids,
                &mut scratch[..self.width],
            );
            for g in labels.iter_mut().flatten() {
                *g = mapping[*g].unwrap();
            }
            if scratch.len() < self.width {
                scratch.resize(self.width, 0.);
            }
            let mut by_group = vec![Vec::<usize>::new(); centers.len()];
            for (i, g) in labels.iter().enumerate() {
                if let Some(id) = *g {
                    by_group[id].push(i);
                }
            }
            for (c, members) in centers.iter().zip(by_group) {
                for &(col, v) in c {
                    scratch[col] = v;
                }
                for i in members {
                    cosine[i] = dot(&self.rows[i], &scratch[..self.width]).clamp(-1., 1.);
                }
                for &(col, _) in c {
                    scratch[col] = 0.;
                }
            }
        }
        let info = ClusterInfo {
            method: rule.name(),
            requested,
            groups: centers.len(),
            zero_rows: labels.iter().filter(|g| g.is_none()).count(),
            iterations,
            // The empty assignment is a fixed point only inside the fit
            // loop. There was no model fit to report as having converged.
            converged: groups > 0 && converged,
        };
        Partition {
            labels,
            medoids,
            initial,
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
        let total_nnz: usize = self.rows.iter().map(Vec::len).sum();
        let use_col_csr = total_nnz >= 16_384 && self.rows.len() <= u32::MAX as usize;
        let parallel = use_col_csr && self.rows.len() >= 512 && runtime::threads() > 1;
        // Build a single column-major transpose once instead of allocating
        // `n_blocks * self.width` dense scratch vectors on every iteration.
        let (col_ends, col_rows, col_vals) = if use_col_csr {
            let mut counts = vec![0usize; self.width + 1];
            for row in &self.rows {
                for &(c, _) in row {
                    counts[c + 1] += 1;
                }
            }
            for c in 0..self.width {
                counts[c + 1] += counts[c];
            }
            let total_nnz = counts[self.width];
            let mut cursor = counts[..self.width].to_vec();
            let mut col_rows = vec![0u32; total_nnz];
            let mut col_vals = vec![0.0f64; total_nnz];
            for (i, row) in self.rows.iter().enumerate() {
                let ri = i as u32;
                for &(c, v) in row {
                    let at = cursor[c];
                    col_rows[at] = ri;
                    col_vals[at] = v;
                    cursor[c] = at + 1;
                }
            }
            (counts, col_rows, col_vals)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let block = 512usize;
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
                if parallel {
                    let ax: &[f64] = &axis;
                    runtime::install(|| {
                        self.rows
                            .par_chunks(block)
                            .zip(scores.par_chunks_mut(block))
                            .for_each(|(rows, sc)| {
                                for (row, s) in rows.iter().zip(sc) {
                                    *s = dot(row, ax);
                                }
                            });
                    });
                } else {
                    for (row, s) in self.rows.iter().zip(&mut scores) {
                        *s = dot(row, &axis);
                    }
                }
                let average = scores.iter().sum::<f64>() / n as f64;
                for s in &mut scores {
                    *s -= average;
                }
                if use_col_csr {
                    let sc: &[f64] = &scores;
                    let col_fn = |(c, out): (usize, &mut f64)| {
                        let start = col_ends[c];
                        let end = col_ends[c + 1];
                        let mut acc = 0.0f64;
                        for (&ri, &v) in col_rows[start..end].iter().zip(&col_vals[start..end]) {
                            acc += v * sc[ri as usize];
                        }
                        *out = acc;
                    };
                    if parallel {
                        runtime::install(|| {
                            axis.par_iter_mut()
                                .enumerate()
                                .with_min_len(64)
                                .for_each(col_fn);
                        });
                    } else {
                        axis.iter_mut().enumerate().for_each(col_fn);
                    }
                } else {
                    axis.fill(0.);
                    for (row, &value) in self.rows.iter().zip(&scores) {
                        for &(c, v) in row {
                            axis[c] += v * value;
                        }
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
            if parallel {
                let ax: &[f64] = &axis;
                runtime::install(|| {
                    self.rows
                        .par_chunks(block)
                        .zip(scores.par_chunks_mut(block))
                        .for_each(|(rows, sc)| {
                            for (row, s) in rows.iter().zip(sc) {
                                *s = dot(row, ax);
                            }
                        });
                });
            } else {
                for (row, s) in self.rows.iter().zip(&mut scores) {
                    *s = dot(row, &axis);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposite_vectors_do_not_become_unassigned_or_orthogonal() {
        let v = Vectors {
            control: Default::default(),
            width: 2,
            rows: vec![vec![(0, 1.)], vec![(0, -1.)], vec![]],
        };
        let one = v.fit(1, 20);
        assert_eq!(one.labels, [Some(0), Some(0), None]);
        assert_eq!(one.cosine[1], -1.);
        let two = v.fit(2, 20);
        assert_eq!(two.info.groups, 2);
        assert_eq!(two.info.zero_rows, 1);
        assert_eq!(two.cosine[..2], [1., 1.]);
    }

    #[test]
    fn spherical_kmeans_and_pca_are_bitwise_identical_across_threads() {
        let mut s = 0x1357_9bdf_2468_ace0u64;
        let mut next = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 32) as usize
        };
        let width = 300;
        let rows: Vec<Row> = (0..700)
            .map(|_| {
                let mut r: Row = (0..12)
                    .map(|_| (next() % width, 1.0 + (next() % 5) as f64))
                    .collect();
                r.sort_unstable_by_key(|x| x.0);
                r.dedup_by_key(|x| x.0);
                r
            })
            .collect();
        let run = |t| {
            runtime::with_threads(t, || {
                let mut v = Vectors {
                    control: crate::RunControl::default(),
                    rows: rows.clone(),
                    width,
                };
                v.normalize();
                let part = v.fit(8, 12);
                let via_members = v.partition(8, 12, Some(41), CenterRule::Medoid);
                let coords = v.coordinates();
                (part.labels, part.cosine, coords, via_members)
            })
            .unwrap()
        };
        let (l1, s1, c1, m1) = run(1);
        let (l6, s6, c6, m6) = run(6);
        assert_eq!(m1.labels, m6.labels);
        assert_eq!(m1.medoids, m6.medoids);
        assert!(
            m1.cosine
                .iter()
                .zip(&m6.cosine)
                .all(|(x, y)| x.to_bits() == y.to_bits())
        );
        assert_eq!(l1, l6);
        assert_eq!(
            s1.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            s6.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
        assert_eq!(
            c1.iter()
                .map(|&(a, b)| (a.to_bits(), b.to_bits()))
                .collect::<Vec<_>>(),
            c6.iter()
                .map(|&(a, b)| (a.to_bits(), b.to_bits()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn assign_all_const_matches_sequential_offer_bitwise() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 32) as usize
        };
        let width = 128;
        let make_row = |next: &mut dyn FnMut() -> usize| {
            let mut r: Row = (0..10)
                .map(|_| (next() % width, 0.5 + (next() % 7) as f64 * 0.25))
                .collect();
            r.sort_unstable_by_key(|x| x.0);
            r.dedup_by_key(|x| x.0);
            unit(&mut r);
            r
        };
        let rows: Vec<Row> = (0..260).map(|_| make_row(&mut next)).collect();
        let all_centers: Vec<Row> = (0..12).map(|_| make_row(&mut next)).collect();
        let vecs = Vectors {
            control: crate::RunControl::default(),
            rows,
            width,
        };
        let mut scratch_ref = vec![0.0; width];
        let mut scratch_fast = Vec::new();
        for k in 1..=12 {
            let centers = &all_centers[..k];
            let mut best_ref = vec![-2.0; vecs.rows.len()];
            let mut labels_ref = vec![None; vecs.rows.len()];
            for (id, c) in centers.iter().enumerate() {
                vecs.offer(c, id, &mut best_ref, &mut labels_ref, &mut scratch_ref);
            }
            let mut best_fast = vec![-2.0; vecs.rows.len()];
            let mut labels_fast = vec![None; vecs.rows.len()];
            vecs.assign_all(centers, &mut best_fast, &mut labels_fast, &mut scratch_fast);
            assert_eq!(labels_ref, labels_fast, "labels mismatch k={k}");
            assert_eq!(
                best_ref.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                best_fast.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "best mismatch k={k}"
            );
        }
    }
}
