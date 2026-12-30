use super::super::{Matrix, normalize};
use rayon::prelude::*;
use textflow_kernels::runtime;

/// CSR storage is O(nnz). No dense document by vocabulary allocation.
pub(super) struct Csr {
    pub ends: Vec<usize>,
    pub cols: Vec<u32>,
    pub values: Vec<f64>,
    pub width: usize,
}
impl Csr {
    pub fn project<'a>(
        src: &Matrix<'a>,
        columns: Option<&std::collections::HashSet<&str>>,
    ) -> (Self, Vec<&'a str>) {
        let mut terms = vec![];
        let mut map = vec![u32::MAX; src.terms.len()];
        for (col, &term) in src.terms.iter().enumerate() {
            if columns.is_none_or(|v| v.contains(term)) {
                assert!(terms.len() < u32::MAX as usize, "vocabulary exceeds u32");
                map[col] = terms.len() as u32;
                terms.push(term);
            }
        }
        let est_nnz = if columns.is_none() {
            src.values.len()
        } else {
            src.values.len() / 2
        };
        let mut data = Self {
            ends: Vec::with_capacity(src.offsets.len()),
            cols: Vec::with_capacity(est_nnz),
            values: Vec::with_capacity(est_nnz),
            width: terms.len(),
        };
        data.ends.push(0);
        for row in src.offsets.windows(2) {
            let start = data.values.len();
            for i in row[0]..row[1] {
                let col = map[src.indices[i]];
                if col != u32::MAX && src.values[i] > 0. {
                    data.cols.push(col);
                    data.values.push(src.values[i]);
                }
            }
            if columns.is_some() {
                normalize(&mut data.values[start..]);
            }
            data.ends.push(data.values.len());
        }
        (data, terms)
    }
    #[inline]
    pub fn len(&self) -> usize {
        self.ends.len() - 1
    }
    #[inline]
    pub fn row(&self, i: usize) -> impl Iterator<Item = (usize, f64)> + '_ {
        (self.ends[i]..self.ends[i + 1]).map(|j| (self.cols[j] as usize, self.values[j]))
    }
    pub fn transpose(&self) -> Self {
        assert!(self.len() < u32::MAX as usize, "row count exceeds u32");
        let mut ends = vec![0usize; self.width + 1];
        for &c in &self.cols {
            ends[c as usize + 1] += 1;
        }
        for i in 0..self.width {
            ends[i + 1] += ends[i]
        }
        let mut cursor = ends.clone();
        let mut cols = vec![0u32; self.cols.len()];
        let mut values = vec![0.; self.cols.len()];
        for i in 0..self.len() {
            let ri = i as u32;
            for (j, v) in self.row(i) {
                let at = &mut cursor[j];
                cols[*at] = ri;
                values[*at] = v;
                *at += 1;
            }
        }
        Self {
            ends,
            cols,
            values,
            width: self.len(),
        }
    }
    /// Partition rows into balanced non-zero ranges so power-law columns
    /// don't stall a single Rayon worker.
    pub fn apply_balanced(
        &self,
        rows: &mut [f64],
        k: usize,
        work: impl Fn(usize, &mut [f64]) + Sync + Send,
    ) {
        debug_assert_eq!(rows.len(), k * self.len());
        let nnz = self.values.len();
        let threads = runtime::threads();
        if nnz * k < 48_000 || threads <= 1 || self.len() < 2 {
            for (i, row) in rows.chunks_mut(k).enumerate() {
                work(i, row);
            }
            return;
        }
        let target_chunks = (threads * 4).min(self.len());
        let target_nnz = nnz.div_ceil(target_chunks).max(1);
        let mut ranges = Vec::with_capacity(target_chunks);
        let mut start = 0usize;
        let mut start_nnz = 0usize;
        for i in 1..=self.len() {
            let cur_nnz = self.ends[i];
            if i == self.len() || cur_nnz - start_nnz >= target_nnz {
                ranges.push(start..i);
                start = i;
                start_nnz = cur_nnz;
            }
        }
        let mut slices = Vec::with_capacity(ranges.len());
        let mut rest = rows;
        for range in &ranges {
            let len = (range.end - range.start) * k;
            let (head, tail) = rest.split_at_mut(len);
            slices.push((range.start, head));
            rest = tail;
        }
        runtime::install(|| {
            slices.into_par_iter().for_each(|(r0, chunk)| {
                for (off, row) in chunk.chunks_mut(k).enumerate() {
                    work(r0 + off, row);
                }
            });
        });
    }
}

/// A repeatable positive initialization. Values are generated in fixed cell order.
pub(super) fn initial(n: usize, seed: u32) -> Vec<f64> {
    let mut x = u64::from(seed);
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 32) as f64 / (u32::MAX as f64 + 1.)
        })
        .collect()
}
