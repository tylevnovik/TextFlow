//! Batch variational inference for LDA on nonnegative, fractional term
//! weights. Use the same sparse TF-IDF input as the saved workflow. Work over
//! documents in the E-step and columns in the M-step, never an N×V matrix.
use super::{
    Fit, Training,
    sparse::{Csr, initial},
};
use rayon::prelude::*;
use std::ops::Range;
use textflow_kernels::runtime;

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

/// Pure-safe 4-lane `ln(x)` using IEEE-754 exponent extraction and degree-15
/// odd series on `z = (m - 1) / (m + 1)` for `m in [sqrt(0.5), sqrt(2)]` (`|err| < 2e-15`).
#[inline]
fn ln4(x: [f64; 4]) -> [f64; 4] {
    const LN2: f64 = std::f64::consts::LN_2;
    const SQRT_HALF: f64 = std::f64::consts::FRAC_1_SQRT_2;
    let mut out = [0.0f64; 4];
    for lane in 0..4 {
        let bits = x[lane].to_bits();
        let mut exp = ((bits >> 52) & 0x7ff) as i32 - 1023;
        let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
        if m < SQRT_HALF {
            m *= 2.0;
            exp -= 1;
        } else if m > std::f64::consts::SQRT_2 {
            m *= 0.5;
            exp += 1;
        }
        let z = (m - 1.0) / (m + 1.0);
        let t = z * z;
        let p = 1.0 / 15.0;
        let p = p * t + 1.0 / 13.0;
        let p = p * t + 1.0 / 11.0;
        let p = p * t + 1.0 / 9.0;
        let p = p * t + 1.0 / 7.0;
        let p = p * t + 1.0 / 5.0;
        let p = p * t + 1.0 / 3.0;
        let p = p * t + 1.0;
        out[lane] = (exp as f64) * LN2 + 2.0 * z * p;
    }
    out
}

/// Pure-safe 4-lane `exp(x)` using Cody-Waite range reduction and degree-11
/// Horner polynomial (`rel_err < 2e-15` for `|x| <= 700`).
#[inline]
fn exp4(x: [f64; 4]) -> [f64; 4] {
    const LOG2_E: f64 = std::f64::consts::LOG2_E;
    const LN2_HI: f64 = std::f64::consts::LN_2;
    const LN2_LO: f64 = 2.319_046_813_846_299_6e-17;
    let mut out = [0.0f64; 4];
    for lane in 0..4 {
        let v = x[lane];
        if !(-700.0..=700.0).contains(&v) {
            out[lane] = v.exp();
            continue;
        }
        let kf = (v * LOG2_E).round_ties_even();
        let ki = kf as i64;
        let r = (v - kf * LN2_HI) - kf * LN2_LO;
        let p = 1.0 / 39_916_800.0;
        let p = p * r + 1.0 / 3_628_800.0;
        let p = p * r + 1.0 / 362_880.0;
        let p = p * r + 1.0 / 40_320.0;
        let p = p * r + 1.0 / 5_040.0;
        let p = p * r + 1.0 / 720.0;
        let p = p * r + 1.0 / 120.0;
        let p = p * r + 1.0 / 24.0;
        let p = p * r + 1.0 / 6.0;
        let p = p * r + 0.5;
        let p = p * r + 1.0;
        let p = p * r + 1.0;
        let pow2 = f64::from_bits(((ki + 1023) as u64) << 52);
        out[lane] = p * pow2;
    }
    out
}

/// Pure-safe 4-lane `digamma(x)` using shift-to-7 recurrence and asymptotic series.
#[inline]
fn digamma4(src: [f64; 4]) -> [f64; 4] {
    let mut x = src;
    let mut res = [0.0f64; 4];
    for lane in 0..4 {
        if !(1e-6..=1e8).contains(&x[lane]) || !x[lane].is_finite() {
            res[lane] = digamma(x[lane]);
            x[lane] = 1.0;
            continue;
        }
        let mut r = 0.0;
        let mut v = x[lane];
        while v < 7.0 {
            r -= (2.0 * v + 1.0) / (v * (v + 1.0));
            v += 2.0;
        }
        if v < 8.0 {
            r -= 1.0 / v;
            v += 1.0;
        }
        res[lane] = r;
        x[lane] = v;
    }
    let logs = ln4(x);
    let mut out = [0.0f64; 4];
    for lane in 0..4 {
        if !(1e-6..=1e8).contains(&src[lane]) || !src[lane].is_finite() {
            out[lane] = res[lane];
            continue;
        }
        let v = x[lane];
        let inv = 1.0 / v;
        let t = inv * inv;
        out[lane] = res[lane] + logs[lane]
            - 0.5 * inv
            - t * (1.0 / 12.0 - t * (1.0 / 120.0 - t * (1.0 / 252.0 - t / 240.0)));
    }
    out
}

#[inline]
fn digamma_exp_slice(src: &[f64], dst: &mut [f64]) {
    let (sc, st) = src.as_chunks::<4>();
    let (dc, dt) = dst.as_chunks_mut::<4>();
    for (s4, d4) in sc.iter().zip(dc.iter_mut()) {
        *d4 = exp4(digamma4(*s4));
    }
    for (&s, d) in st.iter().zip(dt.iter_mut()) {
        *d = digamma(s).exp();
    }
}

#[inline]
fn expected_terms_batch(row: &[f64], digamma_sums: &[f64], out: &mut [f64]) {
    let (rc, rt) = row.as_chunks::<4>();
    let (sc, st) = digamma_sums.as_chunks::<4>();
    let (oc, ot) = out.as_chunks_mut::<4>();
    for ((r4, s4), o4) in rc.iter().zip(sc.iter()).zip(oc.iter_mut()) {
        let dg = digamma4(*r4);
        let diff = [dg[0] - s4[0], dg[1] - s4[1], dg[2] - s4[2], dg[3] - s4[3]];
        *o4 = exp4(diff);
    }
    for ((&r, &s), o) in rt.iter().zip(st.iter()).zip(ot.iter_mut()) {
        *o = (digamma(r) - s).exp();
    }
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
    let dg_sums = &sum[..k];
    let work = |(row, out): (&[f64], &mut [f64])| {
        expected_terms_batch(row, dg_sums, out);
    };
    if lambda.len() >= 16_384 && runtime::threads() > 1 {
        runtime::install(|| {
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

#[inline]
#[allow(clippy::too_many_arguments)]
fn expectation_doc_const<const K: usize>(
    x: &Csr,
    i: usize,
    prior: f64,
    beta: &[f64],
    theta: &mut [f64],
    exp_out: bool,
    init_score: f64,
    gathered: &mut Vec<f64>,
    masses: &mut Vec<f64>,
) {
    let start = x.ends[i];
    let end = x.ends[i + 1];
    if start == end {
        theta.fill(if exp_out { init_score } else { 1. });
        return;
    }
    theta.fill(1.);
    let mut scores = [0.0f64; K];
    let mut prods = [0.0f64; K];
    let row_len = end - start;
    let use_gather = row_len <= 512;
    if use_gather {
        gathered.clear();
        masses.clear();
        let need_g = row_len * K;
        if gathered.capacity() < need_g {
            gathered.reserve(need_g - gathered.len());
        }
        if masses.capacity() < row_len {
            masses.reserve(row_len - masses.len());
        }
        for (&col, &mass) in x.cols[start..end].iter().zip(&x.values[start..end]) {
            let off = col as usize * K;
            gathered.extend_from_slice(&beta[off..off + K]);
            masses.push(mass);
        }
    }
    let cols = &x.cols[start..end];
    let vals = &x.values[start..end];
    for iter in 0..100 {
        if iter == 0 {
            scores = [init_score; K];
        } else {
            digamma_exp_slice(&theta[..K], &mut scores);
        }
        let mut next = [prior; K];
        if use_gather {
            for (row, &mass) in gathered.as_chunks::<K>().0.iter().zip(masses.iter()) {
                let mut denom = 0.0f64;
                for t in 0..K {
                    let p = row[t] * scores[t];
                    prods[t] = p;
                    denom += p;
                }
                let weight = mass / denom.max(1e-100);
                for t in 0..K {
                    next[t] += prods[t] * weight;
                }
            }
        } else {
            for (&col, &mass) in cols.iter().zip(vals) {
                let off = col as usize * K;
                let row = &beta[off..off + K];
                let mut denom = 0.0f64;
                for t in 0..K {
                    let p = row[t] * scores[t];
                    prods[t] = p;
                    denom += p;
                }
                let weight = mass / denom.max(1e-100);
                for t in 0..K {
                    next[t] += prods[t] * weight;
                }
            }
        }
        let mut change = 0.;
        for t in 0..K {
            change += (next[t] - theta[t]).abs();
            theta[t] = next[t];
        }
        if change < 0.001 * K as f64 {
            break;
        }
    }
    if exp_out {
        digamma_exp_slice(&theta[..K], &mut scores);
        theta[..K].copy_from_slice(&scores);
    }
}

#[allow(clippy::too_many_arguments)]
fn expectation_doc_generic(
    x: &Csr,
    i: usize,
    k: usize,
    prior: f64,
    beta: &[f64],
    theta: &mut [f64],
    exp_out: bool,
    init_score: f64,
    gathered: &mut Vec<f64>,
    masses: &mut Vec<f64>,
) {
    let start = x.ends[i];
    let end = x.ends[i + 1];
    if start == end {
        theta.fill(if exp_out { init_score } else { 1. });
        return;
    }
    theta.fill(1.);
    let mut scores = [0.; 32];
    let mut next = [0.; 32];
    let mut prods = [0.; 32];
    let row_len = end - start;
    let use_gather = row_len <= 512;
    if use_gather {
        gathered.clear();
        masses.clear();
        let need_g = row_len * k;
        if gathered.capacity() < need_g {
            gathered.reserve(need_g - gathered.len());
        }
        if masses.capacity() < row_len {
            masses.reserve(row_len - masses.len());
        }
        for (&col, &mass) in x.cols[start..end].iter().zip(&x.values[start..end]) {
            let off = col as usize * k;
            gathered.extend_from_slice(&beta[off..off + k]);
            masses.push(mass);
        }
    }
    let cols = &x.cols[start..end];
    let vals = &x.values[start..end];
    for iter in 0..100 {
        if iter == 0 {
            scores[..k].fill(init_score);
        } else {
            digamma_exp_slice(&theta[..k], &mut scores[..k]);
        }
        next[..k].fill(prior);
        if use_gather {
            for (row, &mass) in gathered.chunks_exact(k).zip(masses.iter()) {
                let mut denom = 0.0f64;
                for t in 0..k {
                    let p = row[t] * scores[t];
                    prods[t] = p;
                    denom += p;
                }
                let weight = mass / denom.max(1e-100);
                for t in 0..k {
                    next[t] += prods[t] * weight;
                }
            }
        } else {
            for (&col, &mass) in cols.iter().zip(vals) {
                let off = col as usize * k;
                let row = &beta[off..off + k];
                let mut denom = 0.0f64;
                for t in 0..k {
                    let p = row[t] * scores[t];
                    prods[t] = p;
                    denom += p;
                }
                let weight = mass / denom.max(1e-100);
                for t in 0..k {
                    next[t] += prods[t] * weight;
                }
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
    if exp_out {
        digamma_exp_slice(&theta[..k], &mut scores[..k]);
        theta[..k].copy_from_slice(&scores[..k]);
    }
}

#[allow(clippy::too_many_arguments)]
fn expectation_doc(
    x: &Csr,
    i: usize,
    k: usize,
    prior: f64,
    beta: &[f64],
    theta: &mut [f64],
    exp_out: bool,
    init_score: f64,
    gathered: &mut Vec<f64>,
    masses: &mut Vec<f64>,
) {
    macro_rules! dispatch {
        ($($n:literal),+) => {
            match k {
                $($n => expectation_doc_const::<$n>(x, i, prior, beta, theta, exp_out, init_score, gathered, masses),)+
                _ => expectation_doc_generic(x, i, k, prior, beta, theta, exp_out, init_score, gathered, masses),
            }
        };
    }
    dispatch!(2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32);
}

#[allow(clippy::too_many_arguments)]
fn expectation_with_ranges(
    x: &Csr,
    ranges: &[Range<usize>],
    k: usize,
    prior: f64,
    beta: &[f64],
    gamma: &mut [f64],
    exp_out: bool,
) {
    static DIGAMMA_1_EXP: std::sync::LazyLock<f64> = std::sync::LazyLock::new(|| digamma(1.).exp());
    let init_score = *DIGAMMA_1_EXP;
    if ranges.is_empty() {
        let mut gathered = Vec::new();
        let mut masses = Vec::new();
        for (i, theta) in gamma.chunks_mut(k).enumerate() {
            expectation_doc(
                x,
                i,
                k,
                prior,
                beta,
                theta,
                exp_out,
                init_score,
                &mut gathered,
                &mut masses,
            );
        }
        return;
    }
    let mut slices = Vec::with_capacity(ranges.len());
    let mut rest = gamma;
    for range in ranges {
        let len = (range.end - range.start) * k;
        let (head, tail) = rest.split_at_mut(len);
        slices.push((range.start, head));
        rest = tail;
    }
    runtime::install(|| {
        slices.into_par_iter().for_each_init(
            || (Vec::new(), Vec::new()),
            |(gathered, masses), (r0, chunk)| {
                for (off, theta) in chunk.chunks_mut(k).enumerate() {
                    expectation_doc(
                        x,
                        r0 + off,
                        k,
                        prior,
                        beta,
                        theta,
                        exp_out,
                        init_score,
                        gathered,
                        masses,
                    );
                }
            },
        );
    });
}

#[inline]
fn mstep_word_const<const K: usize>(
    transposed: &Csr,
    word: usize,
    prior: f64,
    beta: &[f64],
    gamma: &[f64],
    weights: &mut [f64],
) {
    let mut b = [0.0f64; K];
    b.copy_from_slice(&beta[word * K..word * K + K]);
    let mut acc = [prior; K];
    let start = transposed.ends[word];
    let end = transposed.ends[word + 1];
    for (&doc, &mass) in transposed.cols[start..end]
        .iter()
        .zip(&transposed.values[start..end])
    {
        let off = doc as usize * K;
        let scores = &gamma[off..off + K];
        let mut den = 0.0f64;
        for t in 0..K {
            den += scores[t] * b[t];
        }
        let inv = mass / den.max(1e-100);
        for t in 0..K {
            // Preserve exact left-to-right association: (inv * scores[t]) * b[t].
            acc[t] += (inv * scores[t]) * b[t];
        }
    }
    weights.copy_from_slice(&acc);
}

fn mstep_word_generic(
    transposed: &Csr,
    word: usize,
    k: usize,
    prior: f64,
    beta: &[f64],
    gamma: &[f64],
    weights: &mut [f64],
) {
    weights.fill(prior);
    let b = &beta[word * k..word * k + k];
    let start = transposed.ends[word];
    let end = transposed.ends[word + 1];
    for (&doc, &mass) in transposed.cols[start..end]
        .iter()
        .zip(&transposed.values[start..end])
    {
        let off = doc as usize * k;
        let scores = &gamma[off..off + k];
        let mut den = 0.0f64;
        for t in 0..k {
            den += scores[t] * b[t];
        }
        let inv = mass / den.max(1e-100);
        for t in 0..k {
            weights[t] += (inv * scores[t]) * b[t];
        }
    }
}

fn mstep_with_ranges(
    transposed: &Csr,
    ranges: &[Range<usize>],
    k: usize,
    prior: f64,
    beta: &[f64],
    gamma: &[f64],
    lambda: &mut [f64],
) {
    let run_word = |word: usize, weights: &mut [f64]| {
        macro_rules! dispatch {
            ($($n:literal),+) => {
                match k {
                    $($n => mstep_word_const::<$n>(transposed, word, prior, beta, gamma, weights),)+
                    _ => mstep_word_generic(transposed, word, k, prior, beta, gamma, weights),
                }
            };
        }
        dispatch!(2, 3, 4, 5, 6, 8, 10, 12, 16, 20, 24, 32);
    };
    if ranges.is_empty() {
        for (word, weights) in lambda.chunks_mut(k).enumerate() {
            run_word(word, weights);
        }
        return;
    }
    let mut slices = Vec::with_capacity(ranges.len());
    let mut rest = lambda;
    for range in ranges {
        let len = (range.end - range.start) * k;
        let (head, tail) = rest.split_at_mut(len);
        slices.push((range.start, head));
        rest = tail;
    }
    runtime::install(|| {
        slices.into_par_iter().for_each(|(w0, chunk)| {
            for (off, weights) in chunk.chunks_mut(k).enumerate() {
                run_word(w0 + off, weights);
            }
        });
    });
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
    let e_ranges = x.balanced_ranges(k);
    let m_ranges = transposed.balanced_ranges(k);
    let iterations = training.iterations;
    for _ in 0..iterations {
        control.check()?;
        expected_terms(&lambda, k, &mut beta);
        expectation_with_ranges(x, &e_ranges, k, prior, &beta, &mut gamma, true);
        mstep_with_ranges(&transposed, &m_ranges, k, prior, &beta, &gamma, &mut lambda);
    }
    expected_terms(&lambda, k, &mut beta);
    expectation_with_ranges(x, &e_ranges, k, prior, &beta, &mut gamma, false);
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

    #[test]
    fn digamma_exp_batch_matches_scalar() {
        let xs = [
            1e-4, 1e-2, 0.1, 0.5, 1.0, 2.3, 6.99, 7.0, 7.5, 8.0, 15.0, 100.0, 1e5,
        ];
        let mut out = [0.0f64; 13];
        digamma_exp_slice(&xs, &mut out);
        for (&x, &got) in xs.iter().zip(&out) {
            let want = digamma(x).exp();
            let rel = (got - want).abs() / want.abs().max(1e-30);
            assert!(
                rel < 1e-12,
                "x={x}: got={got:.16e} want={want:.16e} rel={rel:.3e}"
            );
        }
    }

    #[test]
    fn lda_is_bitwise_identical_across_threads_and_row_lengths() {
        let rows = 600usize;
        let width = 700usize;
        let mut ends = Vec::with_capacity(rows + 1);
        ends.push(0);
        let mut cols = Vec::new();
        let mut values = Vec::new();
        for i in 0..rows {
            if i % 29 == 0 {
                ends.push(cols.len());
                continue;
            }
            // Include one row exceeding the 512-term gather threshold.
            let len = if i == 17 { 540 } else { 14 + (i % 9) };
            for j in 0..len {
                let c = (i * 11 + j * 13) % width;
                if j == 0 || !cols[ends[i]..].contains(&(c as u32)) {
                    cols.push(c as u32);
                    values.push(0.15 + ((i + j) % 11) as f64 * 0.09);
                }
            }
            ends.push(cols.len());
        }
        let x = Csr {
            width,
            ends,
            cols,
            values,
        };
        let training = Training {
            seed: 42,
            iterations: 5,
        };
        for k in [2usize, 4, 8, 12, 17] {
            let run = |t| {
                textflow_kernels::runtime::with_threads(t, || {
                    fit(&x, k, training, &Default::default()).unwrap()
                })
                .unwrap()
            };
            let f1 = run(1);
            let f6 = run(6);
            assert_eq!(
                f1.w.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                f6.w.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "w mismatch for k={k}"
            );
            assert_eq!(
                f1.h.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                f6.h.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "h mismatch for k={k}"
            );
        }
    }
}
