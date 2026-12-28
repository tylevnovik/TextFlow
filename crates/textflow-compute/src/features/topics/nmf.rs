//! Alternating nonnegative least squares with cyclic coordinate descent.
//! Each row update has an independent right hand side. Reductions and the
//! convergence test keep their row order across thread counts.
use super::{
    Fit, Training,
    sparse::{Csr, initial},
};

fn gram(matrix: &[f64], k: usize) -> Vec<f64> {
    let mut result = vec![0.; k * k];
    for row in matrix.chunks_exact(k) {
        for i in 0..k {
            for j in i..k {
                result[i * k + j] += row[i] * row[j]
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

fn update(x: &Csr, k: usize, rhs: &[f64], output: &mut [f64], violations: &mut [f64]) {
    let g = gram(rhs, k);
    let work = |i: usize, row: &mut [f64]| -> f64 {
        let mut right = [0.; 32];
        for (col, value) in x.row(i) {
            for (cell, &weight) in right[..k].iter_mut().zip(&rhs[col * k..(col + 1) * k]) {
                *cell += value * weight;
            }
        }
        let mut residual = 0.;
        for a in 0..k {
            let diag = g[a * k + a];
            if diag < 1e-20 {
                row[a] = 0.;
                continue;
            }
            let gradient = row
                .iter()
                .zip(&g[a * k..(a + 1) * k])
                .fold(-right[a], |t, (v, s)| t + v * s);
            if row[a] > 0. || gradient < 0. {
                residual += gradient.abs();
            }
            row[a] = (row[a] - gradient / diag).max(0.);
        }
        residual
    };
    if x.values.len() * k >= 48_000 && textflow_kernels::runtime::threads() > 1 {
        use rayon::prelude::*;
        textflow_kernels::runtime::install(|| {
            output
                .par_chunks_mut(k)
                .zip(violations.par_iter_mut())
                .with_min_len(64)
                .enumerate()
                .for_each(|(i, (row, v))| *v = work(i, row))
        })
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
    let mut initial = 0.;
    let mut iterations = 0;
    let mut converged = false;
    for i in 1..=training.iterations {
        control.check()?;
        update(x, k, &h, &mut w, &mut v[..x.len()]);
        update(&transposed, k, &w, &mut h, &mut v[x.len()..]);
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
    for t in 0..k {
        let norm = h
            .iter()
            .skip(t)
            .step_by(k)
            .map(|v| v * v)
            .sum::<f64>()
            .sqrt();
        if norm > 1e-12 {
            for weight in h.iter_mut().skip(t).step_by(k) {
                *weight /= norm
            }
            for weight in w.iter_mut().skip(t).step_by(k) {
                *weight *= norm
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
}
