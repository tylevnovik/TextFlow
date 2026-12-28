use super::super::{Matrix, normalize};
use rayon::prelude::*;
use textflow_kernels::runtime;

/// CSR storage is O(nnz). No dense document by vocabulary allocation.
pub(super) struct Csr {
    pub ends: Vec<usize>,
    pub cols: Vec<usize>,
    pub values: Vec<f64>,
    pub width: usize,
}
impl Csr {
    pub fn project<'a>(
        src: &Matrix<'a>,
        columns: Option<&std::collections::HashSet<&str>>,
    ) -> (Self, Vec<&'a str>) {
        let mut terms = vec![];
        let mut map = vec![usize::MAX; src.terms.len()];
        for (col, &term) in src.terms.iter().enumerate() {
            if columns.is_none_or(|v| v.contains(term)) {
                map[col] = terms.len();
                terms.push(term);
            }
        }
        let mut data = Self {
            ends: vec![0],
            cols: vec![],
            values: vec![],
            width: terms.len(),
        };
        for row in src.offsets.windows(2) {
            let start = data.values.len();
            for i in row[0]..row[1] {
                let col = map[src.indices[i]];
                if col != usize::MAX && src.values[i] > 0. {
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
    pub fn len(&self) -> usize {
        self.ends.len() - 1
    }
    pub fn row(&self, i: usize) -> impl Iterator<Item = (usize, f64)> + '_ {
        (self.ends[i]..self.ends[i + 1]).map(|j| (self.cols[j], self.values[j]))
    }
    pub fn transpose(&self) -> Self {
        let mut ends = vec![0usize; self.width + 1];
        for &c in &self.cols {
            ends[c + 1] += 1;
        }
        for i in 0..self.width {
            ends[i + 1] += ends[i]
        }
        let mut cursor = ends.clone();
        let mut cols = vec![0; self.cols.len()];
        let mut values = vec![0.; self.cols.len()];
        for i in 0..self.len() {
            for (j, v) in self.row(i) {
                let at = &mut cursor[j];
                cols[*at] = i;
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
    pub fn apply(
        &self,
        rows: &mut [f64],
        k: usize,
        work: impl Fn(usize, &mut [f64]) + Sync + Send,
    ) {
        debug_assert_eq!(rows.len(), k * self.len());
        if self.values.len() * k >= 48_000 && runtime::threads() > 1 {
            runtime::install(|| {
                rows.par_chunks_mut(k)
                    .with_min_len(64)
                    .enumerate()
                    .for_each(|(i, row)| work(i, row))
            })
        } else {
            for (i, row) in rows.chunks_mut(k).enumerate() {
                work(i, row)
            }
        }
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
