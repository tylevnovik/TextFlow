//! Alternating nonnegative least squares with cyclic coordinate descent.
//! Each row update has an independent right hand side. Reductions and the
//! convergence test keep their row order across thread counts.
use super::{
    Fit, Training,
    sparse::{Csr, initial},
};

fn gram(matrix: &[f64], k: usize, scratch: &mut [f64]) -> Vec<f64> {
    let mut result = vec![0.; k * k];
    let rows = matrix.len() / k;
    let kk = k * k;
    if rows >= 1024 {
        let block = 512 * k;
        let n_blocks = rows.div_ceil(512);
        let used = &mut scratch[..n_blocks * kk];
        let accumulate = |(chunk, local): (&[f64], &mut [f64])| {
            local.fill(0.0);
            for row in chunk.chunks_exact(k) {
                for i in 0..k {
                    let ri = row[i];
                    let out = &mut local[i * k + i..i * k + k];
                    for (dst, &rj) in out.iter_mut().zip(&row[i..k]) {
                        *dst += ri * rj;
                    }
                }
            }
        };
        if textflow_kernels::runtime::threads() > 1 {
            use rayon::prelude::*;
            textflow_kernels::runtime::install(|| {
                matrix
                    .par_chunks(block)
                    .zip(used.par_chunks_exact_mut(kk))
                    .for_each(accumulate);
            });
        } else {
            matrix
                .chunks(block)
                .zip(used.chunks_exact_mut(kk))
                .for_each(accumulate);
        }
        // Reduce in fixed block order so 1T and NT produce bit-identical results.
        for part in used.chunks_exact(kk) {
            for (dst, &v) in result.iter_mut().zip(part) {
                *dst += v;
            }
        }
    } else {
        for row in matrix.chunks_exact(k) {
            for i in 0..k {
                let ri = row[i];
                let out = &mut result[i * k + i..i * k + k];
                for (dst, &rj) in out.iter_mut().zip(&row[i..k]) {
                    *dst += ri * rj;
                }
            }
        }
    }
    for i in 0..k {
        for j in 0..i {
            result[i * k + j] = result[j * k + i]
        }
    }
    result
}

fn update(
    x: &Csr,
    k: usize,
    rhs: &[f64],
    output: &mut [f64],
    violations: &mut [f64],
    gram_scratch: &mut [f64],
) {
    let g = gram(rhs, k, gram_scratch);
    let mut inv_diag = [0.0f64; 32];
    for a in 0..k {
        let diag = g[a * k + a];
        if diag >= 1e-20 {
            inv_diag[a] = diag.recip();
        }
    }
    let work = |i: usize, row: &mut [f64]| -> f64 {
        if x.ends[i] == x.ends[i + 1] {
            row.fill(0.);
            return 0.;
        }
        let mut right = [0.; 32];
        for (col, value) in x.row(i) {
            for (cell, &weight) in right[..k].iter_mut().zip(&rhs[col * k..col * k + k]) {
                *cell += value * weight;
            }
        }
        let mut residual = 0.;
        for a in 0..k {
            let inv = inv_diag[a];
            if inv == 0. {
                row[a] = 0.;
                continue;
            }
            let gradient = row
                .iter()
                .zip(&g[a * k..a * k + k])
                .fold(-right[a], |t, (v, s)| t + v * s);
            if row[a] > 0. || gradient < 0. {
                residual += gradient.abs();
            }
            row[a] = (row[a] - gradient * inv).max(0.);
        }
        residual
    };
    if x.values.len() * k >= 48_000 && textflow_kernels::runtime::threads() > 1 {
        use rayon::prelude::*;
        let nnz = x.values.len();
        let target_chunks = (textflow_kernels::runtime::threads() * 4).min(x.len().max(1));
        let target_nnz = nnz.div_ceil(target_chunks).max(1);
        let mut ranges = Vec::with_capacity(target_chunks);
        let mut start = 0usize;
        let mut start_nnz = 0usize;
        for i in 1..=x.len() {
            let cur_nnz = x.ends[i];
            if i == x.len() || cur_nnz - start_nnz >= target_nnz {
                ranges.push(start..i);
                start = i;
                start_nnz = cur_nnz;
            }
        }
        let mut slices = Vec::with_capacity(ranges.len());
        let mut rest_out = output;
        let mut rest_v = violations;
        for range in &ranges {
            let rows_n = range.end - range.start;
            let (ho, to) = rest_out.split_at_mut(rows_n * k);
            let (hv, tv) = rest_v.split_at_mut(rows_n);
            slices.push((range.start, ho, hv));
            rest_out = to;
            rest_v = tv;
        }
        textflow_kernels::runtime::install(|| {
            slices.into_par_iter().for_each(|(r0, chunk_out, chunk_v)| {
                for (off, (row, v)) in chunk_out.chunks_mut(k).zip(chunk_v).enumerate() {
                    *v = work(r0 + off, row);
                }
            });
        });
    } else {
        for (i, row) in output.chunks_mut(k).enumerate() {
            violations[i] = work(i, row);
        }
    }
}
pub(super) fn fit(
    x: &Csr,
    k: usize,
    training: Training,
    control: &crate::RunControl,
) -> anyhow::Result<Fit> {
    let mut w = vec![0.; x.len() * k];
    let mut h = initial(x.width * k, training.seed);
    let scale = (x.width as f64).sqrt().max(1.);
    for v in &mut h {
        *v = (*v + 0.05) / scale
    }
    let transposed = x.transpose();
    let mut v = vec![0.; x.len() + x.width];
    let max_blocks = x.len().max(x.width).div_ceil(512);
    let mut gram_scratch = vec![0.; max_blocks * k * k];
    let mut initial = 0.;
    let mut iterations = 0;
    let mut converged = false;
    for i in 1..=training.iterations {
        control.check()?;
        update(x, k, &h, &mut w, &mut v[..x.len()], &mut gram_scratch);
        update(
            &transposed,
            k,
            &w,
            &mut h,
            &mut v[x.len()..],
            &mut gram_scratch,
        );
        let error = v.iter().sum::<f64>();
        if i == 1 {
            initial = error;
        }
        iterations = i;
        if error <= initial * 1e-4 {
            converged = true;
            break;
        }
    }
    // Remove scale ambiguity before choosing a document's dominant topic.
    // Row-major passes avoid strided column accesses.
    let mut norms = vec![0.; k];
    for row in h.chunks_exact(k) {
        for (n, &v) in norms.iter_mut().zip(row) {
            *n += v * v;
        }
    }
    let mut inv_norms = vec![0.; k];
    for t in 0..k {
        let norm = norms[t].sqrt();
        norms[t] = norm;
        if norm > 1e-12 {
            inv_norms[t] = norm.recip();
        }
    }
    for row in h.chunks_exact_mut(k) {
        for t in 0..k {
            if norms[t] > 1e-12 {
                row[t] *= inv_norms[t];
            }
        }
    }
    for row in w.chunks_exact_mut(k) {
        for t in 0..k {
            if norms[t] > 1e-12 {
                row[t] *= norms[t];
            }
        }
    }
    Ok(Fit {
        w,
        h,
        k,
        iterations,
        converged: Some(converged),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconstructs_orthogonal_topics() {
        let data = Csr {
            width: 3,
            ends: vec![0, 1, 3, 4, 6],
            cols: vec![0, 1, 2, 0, 1, 2],
            values: vec![1., 0.6, 0.8, 1., 0.6, 0.8],
        };
        let training = Training::new(crate::Algorithm::Nmf, &Default::default());
        let fit = fit(&data, 2, training, &Default::default()).unwrap();
        let mut residual = 0.;
        for i in 0..4 {
            for j in 0..3 {
                let expected = data.row(i).find(|(col, _)| *col == j).map_or(0., |p| p.1);
                let actual = (0..2)
                    .map(|t| fit.w[i * 2 + t] * fit.h[j * 2 + t])
                    .sum::<f64>();
                residual += (actual - expected).powi(2);
            }
        }
        assert!(fit.converged == Some(true) && residual < 1e-5, "{residual}");
        assert!(fit.h.iter().chain(&fit.w).all(|&v| v >= 0.));
    }

    #[test]
    fn nmf_is_bitwise_identical_across_threads_above_1024_rows() {
        let rows = 1200usize;
        let width = 1050usize;
        let mut ends = Vec::with_capacity(rows + 1);
        ends.push(0);
        let mut cols = Vec::new();
        let mut values = Vec::new();
        for i in 0..rows {
            if i % 19 == 0 {
                ends.push(cols.len());
                continue;
            }
            for j in 0..5 {
                cols.push(((i * 17 + j * 211) % width) as u32);
                values.push(0.2 + ((i + j) % 7) as f64 * 0.13);
            }
            ends.push(cols.len());
        }
        let x = Csr {
            width,
            ends,
            cols,
            values,
        };
        let training = Training::new(crate::Algorithm::Nmf, &Default::default());
        let run = |t| {
            textflow_kernels::runtime::with_threads(t, || {
                fit(&x, 6, training, &Default::default()).unwrap()
            })
            .unwrap()
        };
        let f1 = run(1);
        let f6 = run(6);
        assert_eq!(f1.iterations, f6.iterations);
        assert_eq!(f1.converged, f6.converged);
        assert_eq!(
            f1.w.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            f6.w.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
        assert_eq!(
            f1.h.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            f6.h.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
    }
}
