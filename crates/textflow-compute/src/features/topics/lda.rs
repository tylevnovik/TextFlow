//! Batch variational inference for LDA on nonnegative, fractional term
//! weights. Use the same sparse TF-IDF input as the saved workflow. Work over
//! documents in the E-step and columns in the M-step, never an N×V matrix.
use super::{
    Fit, Training,
    sparse::{Csr, initial},
};

fn digamma(mut x: f64) -> f64 {
    let mut result = 0.;
    while x < 7. {
        result -= (2. * x + 1.) / (x * (x + 1.));
        x += 2.;
    }
    if x < 8. {
        result -= 1. / x;
        x += 1.;
    }
    let t = 1. / (x * x);
    result + x.ln() - 0.5 / x - t * (1. / 12. - t * (1. / 120. - t * (1. / 252. - t / 240.)))
}

fn expected_terms(lambda: &[f64], k: usize, beta: &mut [f64]) {
    let mut sum = [0.; 32];
    for row in lambda.chunks_exact(k) {
        for t in 0..k {
            sum[t] += row[t]
        }
    }
    for v in &mut sum[..k] {
        *v = digamma(*v)
    }
    let work = |(row, out): (&[f64], &mut [f64])| {
        for t in 0..k {
            out[t] = (digamma(row[t]) - sum[t]).exp()
        }
    };
    if lambda.len() >= 16_384 && textflow_kernels::runtime::threads() > 1 {
        use rayon::prelude::*;
        textflow_kernels::runtime::install(|| {
            lambda
                .par_chunks_exact(k)
                .zip(beta.par_chunks_exact_mut(k))
                .with_min_len(64)
                .for_each(work);
        });
    } else {
        lambda
            .chunks_exact(k)
            .zip(beta.chunks_exact_mut(k))
            .for_each(work);
    }
}

fn expectation(x: &Csr, k: usize, prior: f64, beta: &[f64], gamma: &mut [f64]) {
    x.apply(gamma, k, |i, theta| {
        theta.fill(1.);
        let mut scores = [0.; 32];
        let mut next = [0.; 32];
        for _ in 0..100 {
            for t in 0..k {
                scores[t] = digamma(theta[t]).exp();
            }
            next[..k].fill(prior);
            for (word, mass) in x.row(i) {
                let row = &beta[word * k..(word + 1) * k];
                let denom = row
                    .iter()
                    .zip(&scores)
                    .map(|(v, s)| v * s)
                    .sum::<f64>()
                    .max(1e-100);
                let weight = mass / denom;
                for t in 0..k {
                    next[t] += scores[t] * row[t] * weight;
                }
            }
            let mut change = 0.;
            for t in 0..k {
                change += (next[t] - theta[t]).abs();
                theta[t] = next[t];
            }
            if change < 0.001 * k as f64 {
                break;
            }
        }
    })
}

pub(super) fn fit(
    x: &Csr,
    k: usize,
    training: Training,
    control: &crate::RunControl,
) -> anyhow::Result<Fit> {
    let prior = 1. / k as f64;
    let mut lambda = initial(x.width * k, training.seed);
    for v in &mut lambda {
        *v = 0.8 + *v * 0.4;
    }
    let mut beta = vec![0.; x.width * k];
    let mut gamma = vec![0.; x.len() * k];
    let transposed = x.transpose();
    let iterations = training.iterations;
    for _ in 0..iterations {
        control.check()?;
        expected_terms(&lambda, k, &mut beta);
        expectation(x, k, prior, &beta, &mut gamma);
        if gamma.len() >= 16_384 && textflow_kernels::runtime::threads() > 1 {
            use rayon::prelude::*;
            textflow_kernels::runtime::install(|| {
                gamma.par_chunks_mut(256).for_each(|chunk| {
                    for cell in chunk {
                        *cell = digamma(*cell).exp();
                    }
                });
            });
        } else {
            for cell in &mut gamma {
                *cell = digamma(*cell).exp();
            }
        }
        transposed.apply(&mut lambda, k, |word, weights| {
            weights.fill(prior);
            let b = &beta[word * k..word * k + k];
            for (doc, mass) in transposed.row(word) {
                let scores = &gamma[doc * k..doc * k + k];
                let den = scores
                    .iter()
                    .zip(b)
                    .map(|(s, v)| s * v)
                    .sum::<f64>()
                    .max(1e-100);
                let inv = mass / den;
                for t in 0..k {
                    weights[t] += inv * scores[t] * b[t];
                }
            }
        })
    }
    expected_terms(&lambda, k, &mut beta);
    expectation(x, k, prior, &beta, &mut gamma);
    for (i, row) in gamma.chunks_mut(k).enumerate() {
        if x.ends[i] == x.ends[i + 1] {
            row.fill(0.);
            continue;
        }
        let sum = row.iter().sum::<f64>();
        for v in row {
            *v /= sum;
        }
    }
    Ok(Fit {
        w: gamma,
        h: lambda,
        k,
        iterations,
        converged: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_posterior_and_prior_mass() {
        assert!((digamma(0.5) + 1.963_510_026_021_423_5).abs() < 1e-9);
        let x = Csr {
            width: 2,
            ends: vec![0, 1, 2, 2],
            cols: vec![0, 1],
            values: vec![1., 1.],
        };
        let training = Training::new(crate::Algorithm::Lda, &Default::default());
        let f = fit(&x, 2, training, &Default::default()).unwrap();
        assert!(
            f.w[..4]
                .chunks(2)
                .all(|row| (row.iter().sum::<f64>() - 1.).abs() < 1e-9)
        );
        assert_eq!(&f.w[4..], &[0., 0.]);
        assert!((f.h.iter().sum::<f64>() - 4.).abs() < 1e-8);
        assert!(f.h.iter().all(|&v| v >= 0.5));
    }
}
