//! Alternating nonnegative least squares with cyclic coordinate descent.
//! Each row update has an independent right hand side. Reductions and the
//! convergence test keep their row order across thread counts.
use super::{
    Fit, Training,
    sparse::{Csr, initial},
};
use rayon::prelude::*;
use std::ops::Range;
use textflow_kernels::runtime;

#[inline]
fn gram_accumulate_const<const K: usize>(chunk: &[f64], local: &mut [f64]) {
    local.fill(0.0);
    for row in chunk.as_chunks::<K>().0.iter() {
        for i in 0..K {
            let ri = row[i];
            let out = &mut local[i * K + i..i * K + K];
            for (dst, &rj) in out.iter_mut().zip(&row[i..K]) {
                *dst += ri * rj;
            }
        }
    }
}

fn gram_accumulate(chunk: &[f64], k: usize, local: &mut [f64]) {
    macro_rules! dispatch {
        ($($n:literal),+) => {
            match k {
                $($n => gram_accumulate_const::<$n>(chunk, local),)+
                _ => {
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
                }
            }
        };
    }
    dispatch!(2, 3, 4, 5, 6, 8, 10, 12, 16);
}

fn gram(matrix: &[f64], k: usize, scratch: &mut [f64], result: &mut [f64], allow_par: bool) {
    let kk = k * k;
    let out = &mut result[..kk];
    out.fill(0.0);
    let rows = matrix.len() / k;
    if rows >= 1024 {
        let block = 512 * k;
        let n_blocks = rows.div_ceil(512);
        let used = &mut scratch[..n_blocks * kk];
        // Parallelize Gram accumulation only when work outweighs Rayon sync overhead.
        if allow_par && rows * kk >= 262_144 {
            matrix
                .par_chunks(block)
                .zip(used.par_chunks_exact_mut(kk))
                .for_each(|(chunk, local)| gram_accumulate(chunk, k, local));
        } else {
            matrix
                .chunks(block)
                .zip(used.chunks_exact_mut(kk))
                .for_each(|(chunk, local)| gram_accumulate(chunk, k, local));
        }
        // Reduce in fixed block order so 1T and NT produce bit-identical results.
        for part in used.chunks_exact(kk) {
            for (dst, &v) in out.iter_mut().zip(part) {
                *dst += v;
            }
        }
    } else {
        gram_accumulate(matrix, k, out);
    }
    for i in 0..k {
        for j in 0..i {
            out[i * k + j] = out[j * k + i];
        }
    }
}

#[inline]
fn update_row_const<const K: usize>(
    x: &Csr,
    i: usize,
    rhs_rows: &[[f64; K]],
    g_rows: &[[f64; K]],
    inv_diag: &[f64],
    row: &mut [f64],
) -> f64 {
    let start = x.ends[i];
    let end = x.ends[i + 1];
    if start == end {
        row.fill(0.);
        return 0.;
    }
    let mut right = [0.0f64; K];
    for (&col, &value) in x.cols[start..end].iter().zip(&x.values[start..end]) {
        let w = &rhs_rows[col as usize];
        for t in 0..K {
            right[t] += value * w[t];
        }
    }
    let mut w_row = [0.0f64; K];
    w_row.copy_from_slice(&row[..K]);
    let mut residual = 0.;
    for a in 0..K {
        let inv = inv_diag[a];
        if inv == 0. {
            w_row[a] = 0.;
            continue;
        }
        let g_row = &g_rows[a];
        let mut gradient = -right[a];
        for t in 0..K {
            gradient += w_row[t] * g_row[t];
        }
        if w_row[a] > 0. || gradient < 0. {
            residual += gradient.abs();
        }
        w_row[a] = (w_row[a] - gradient * inv).max(0.);
    }
    row.copy_from_slice(&w_row);
    residual
}

/// Four independent documents share each Gram row load. Vectorize across
/// documents, never across the ordered sum or successive coordinate updates.
fn update_four<const K: usize>(
    x: &Csr,
    first: usize,
    rhs: &[[f64; K]],
    gram: &[[f64; K]],
    inverse: &[f64],
    output: &mut [[f64; K]],
    violations: &mut [f64],
) {
    let mut right = [[0.; 4]; K];
    let mut weights = [[0.; 4]; K];
    let mut residual = [0.; 4];
    for lane in 0..4 {
        let i = first + lane;
        let span = x.ends[i]..x.ends[i + 1];
        if span.is_empty() {
            continue;
        }
        let mut sum = [0.; K];
        for (&col, &value) in x.cols[span.clone()].iter().zip(&x.values[span]) {
            let row = &rhs[col as usize];
            for t in 0..K {
                sum[t] += value * row[t];
            }
        }
        for t in 0..K {
            right[t][lane] = sum[t];
            weights[t][lane] = output[lane][t];
        }
    }
    for a in 0..K {
        if inverse[a] == 0. {
            weights[a].fill(0.);
            continue;
        }
        let mut gradient = right[a].map(|x| -x);
        for (w, &g) in weights.iter().zip(&gram[a]) {
            for lane in 0..4 {
                gradient[lane] += w[lane] * g;
            }
        }
        for lane in 0..4 {
            let g = gradient[lane];
            let old = weights[a][lane];
            residual[lane] += if old > 0. || g < 0. { g.abs() } else { 0. };
            weights[a][lane] = (old - g * inverse[a]).max(0.);
        }
    }
    for lane in 0..4 {
        for t in 0..K {
            output[lane][t] = weights[t][lane];
        }
        violations[lane] = residual[lane];
    }
}

fn update_row_generic(
    x: &Csr,
    i: usize,
    k: usize,
    rhs: &[f64],
    g: &[f64],
    inv_diag: &[f64],
    row: &mut [f64],
) -> f64 {
    let start = x.ends[i];
    let end = x.ends[i + 1];
    if start == end {
        row.fill(0.);
        return 0.;
    }
    let mut right = [0.; 32];
    for (&col, &value) in x.cols[start..end].iter().zip(&x.values[start..end]) {
        let off = col as usize * k;
        let w = &rhs[off..off + k];
        for t in 0..k {
            right[t] += value * w[t];
        }
    }
    let mut residual = 0.;
    for a in 0..k {
        let inv = inv_diag[a];
        if inv == 0. {
            row[a] = 0.;
            continue;
        }
        let g_row = &g[a * k..a * k + k];
        let mut gradient = -right[a];
        for t in 0..k {
            gradient += row[t] * g_row[t];
        }
        if row[a] > 0. || gradient < 0. {
            residual += gradient.abs();
        }
        row[a] = (row[a] - gradient * inv).max(0.);
    }
    residual
}

#[allow(clippy::too_many_arguments)]
fn update(
    x: &Csr,
    ranges: &[Range<usize>],
    k: usize,
    rhs: &[f64],
    output: &mut [f64],
    violations: &mut [f64],
    gram_scratch: &mut [f64],
    g_buf: &mut [f64],
    allow_par: bool,
) {
    gram(rhs, k, gram_scratch, g_buf, allow_par);
    let g = &g_buf[..k * k];
    let mut inv_diag = [0.0f64; 32];
    for a in 0..k {
        let diag = g[a * k + a];
        if diag >= 1e-20 {
            inv_diag[a] = diag.recip();
        }
    }
    let work = |i: usize, row: &mut [f64]| -> f64 {
        macro_rules! dispatch {
            ($($n:literal),+) => {
                match k {
                    $($n => update_row_const::<$n>(x, i, rhs.as_chunks::<$n>().0, g.as_chunks::<$n>().0, &inv_diag, row),)+
                    _ => update_row_generic(x, i, k, rhs, g, &inv_diag, row),
                }
            };
        }
        dispatch!(2, 3, 4, 5, 6, 8, 10, 12, 16)
    };
    let block = |start: usize, out: &mut [f64], residual: &mut [f64]| {
        let mut offset = 0;
        // Keep the scalar path for tails and small problems.
        if k == 8 && residual.len() >= 16 {
            let rows = out.as_chunks_mut::<8>().0;
            for (chunk, v) in rows
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(residual.as_chunks_mut::<4>().0)
            {
                update_four(
                    x,
                    start + offset,
                    rhs.as_chunks::<8>().0,
                    g.as_chunks::<8>().0,
                    &inv_diag,
                    chunk,
                    v,
                );
                offset += 4;
            }
        }
        for (i, (row, v)) in out[offset * k..]
            .chunks_mut(k)
            .zip(&mut residual[offset..])
            .enumerate()
        {
            *v = work(start + offset + i, row);
        }
    };
    if !ranges.is_empty() {
        let mut slices = Vec::with_capacity(ranges.len());
        let mut rest_out = output;
        let mut rest_v = violations;
        for range in ranges {
            let rows_n = range.end - range.start;
            let (ho, to) = rest_out.split_at_mut(rows_n * k);
            let (hv, tv) = rest_v.split_at_mut(rows_n);
            slices.push((range.start, ho, hv));
            rest_out = to;
            rest_v = tv;
        }
        slices
            .into_par_iter()
            .for_each(|(r0, chunk_out, chunk_v)| block(r0, chunk_out, chunk_v));
    } else {
        block(0, output, violations);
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
    let row_ranges = x.balanced_ranges(k);
    let col_ranges = transposed.balanced_ranges(k);
    let use_par = runtime::threads() > 1 && (!row_ranges.is_empty() || !col_ranges.is_empty());
    let mut v = vec![0.; x.len() + x.width];
    let max_blocks = x.len().max(x.width).div_ceil(512);
    let mut gram_scratch = vec![0.; max_blocks * k * k];
    let mut g_buf = [0.0f64; 32 * 32];
    let mut initial = 0.;
    let mut iterations = 0;
    let mut converged = false;
    let mut run_loop = || -> anyhow::Result<()> {
        for i in 1..=training.iterations {
            control.check()?;
            update(
                x,
                &row_ranges,
                k,
                &h,
                &mut w,
                &mut v[..x.len()],
                &mut gram_scratch,
                &mut g_buf,
                use_par,
            );
            update(
                &transposed,
                &col_ranges,
                k,
                &w,
                &mut h,
                &mut v[x.len()..],
                &mut gram_scratch,
                &mut g_buf,
                use_par,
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
        Ok(())
    };
    if use_par {
        runtime::install(run_loop)?;
    } else {
        run_loop()?;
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
    fn four_rows_match_the_ordered_scalar_path_including_empty_rows() {
        let x = Csr {
            width: 3,
            ends: vec![0, 2, 2, 3, 6],
            cols: vec![0, 1, 2, 0, 1, 2],
            values: vec![0.6, 0.8, 1., 0.6, 0.8, 0.2],
        };
        let rhs = initial(3 * 8, 10);
        let g = initial(8 * 8, 11);
        let mut inv = initial(8, 12);
        inv[2] = 0.;
        let mut rows = initial(4 * 8, 13);
        let mut expected = rows.clone();
        let mut v = [0.; 4];
        update_four(
            &x,
            0,
            rhs.as_chunks::<8>().0,
            g.as_chunks::<8>().0,
            &inv,
            rows.as_chunks_mut::<8>().0,
            &mut v,
        );
        for (i, row) in expected.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            assert_eq!(
                v[i].to_bits(),
                update_row_generic(&x, i, 8, &rhs, &g, &inv, row).to_bits()
            );
        }
        assert!(
            rows.iter()
                .zip(expected)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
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
        for k in [4usize, 6, 8, 13] {
            let run = |t| {
                textflow_kernels::runtime::with_threads(t, || {
                    fit(&x, k, training, &Default::default()).unwrap()
                })
                .unwrap()
            };
            let f1 = run(1);
            let f6 = run(6);
            assert_eq!(f1.iterations, f6.iterations, "iterations mismatch k={k}");
            assert_eq!(f1.converged, f6.converged, "converged mismatch k={k}");
            assert_eq!(
                f1.w.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                f6.w.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "w mismatch k={k}"
            );
            assert_eq!(
                f1.h.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                f6.h.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                "h mismatch k={k}"
            );
        }
    }
}
