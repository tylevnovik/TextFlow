//! Duration-expanded prosody, style transfer, and two-stage iSTFTNet.
use super::matrix::{Mat, Weights};
use rayon::prelude::*;
use std::f32::consts::{FRAC_1_SQRT_2, PI, TAU};

fn leaky(x: &mut Mat, slope: f32) {
    if x.v.len() >= 16384 {
        x.v.par_chunks_mut(4096).for_each(|chunk| {
            for v in chunk {
                *v = v.max(*v * slope);
            }
        });
    } else {
        for v in &mut x.v {
            *v = v.max(*v * slope);
        }
    }
}

// sin² is pi-periodic. Reducing to [-pi/2, pi/2] avoids scalar libm on
// the hottest pointwise path. The remaining polynomial is vectorizable.
#[inline(always)]
fn sin2(x: f32) -> f32 {
    // The trained activation stays small. The bias trick rounds to
    // the nearest integer with plain SIMD arithmetic, even without SSE4.1.
    let m = (x * (1. / PI) + 12582912.) - 12582912.;
    let a = x - m * PI;
    let s = a * a;
    let y = a
        * (1.
            + s * (-0.16666667
                + s * (0.008333331 + s * (-0.0001984087 + s * (2.7525562e-6 - s * 2.3889859e-8)))));
    y * y
}

fn activate(w: &Weights, path: &str, x: &Mat, s: &Mat, alpha: Option<&[f32]>) -> Mat {
    activate_inner(w, path, x, s, alpha, false).0
}

fn activate_with_max(w: &Weights, path: &str, x: &Mat, s: &Mat, alpha: &[f32]) -> (Mat, f32) {
    activate_inner(w, path, x, s, Some(alpha), true)
}

fn activate_inner(
    w: &Weights,
    path: &str,
    x: &Mat,
    s: &Mat,
    alpha: Option<&[f32]>,
    track_max: bool,
) -> (Mat, f32) {
    let c = x.c;
    let mut affine = w.linear(&format!("{path}/fc"), s);
    let (scale, bias) = affine.v.split_at_mut(c);
    let scale = &mut scale[..c];
    let bias = &mut bias[..c];
    let inv = 1. / x.t() as f32;
    let (mut mean, var) = if x.v.len() >= 16384 {
        let partial_means: Vec<Vec<f32>> =
            x.v.par_chunks(c * 256)
                .map(|chunk| {
                    let mut acc = vec![0.; c];
                    for row in chunk.chunks_exact(c) {
                        for i in 0..c {
                            acc[i] += row[i];
                        }
                    }
                    acc
                })
                .collect();
        let mut mean = vec![0.; c];
        for p in partial_means {
            for i in 0..c {
                mean[i] += p[i];
            }
        }
        for m in &mut mean {
            *m *= inv;
        }
        let partial_vars: Vec<Vec<f32>> =
            x.v.par_chunks(c * 256)
                .map(|chunk| {
                    let mut acc = vec![0.; c];
                    for row in chunk.chunks_exact(c) {
                        for i in 0..c {
                            let a = row[i] - mean[i];
                            acc[i] += a * a;
                        }
                    }
                    acc
                })
                .collect();
        let mut var = vec![0.; c];
        for p in partial_vars {
            for i in 0..c {
                var[i] += p[i];
            }
        }
        (mean, var)
    } else {
        let mut mean = vec![0.; c];
        let mut var = vec![0.; c];
        for row in x.v.chunks_exact(c) {
            for i in 0..c {
                mean[i] += row[i];
            }
        }
        for m in &mut mean {
            *m *= inv;
        }
        for row in x.v.chunks_exact(c) {
            for i in 0..c {
                let a = row[i] - mean[i];
                var[i] += a * a;
            }
        }
        (mean, var)
    };
    for i in 0..c {
        scale[i] = (1. + scale[i]) / (var[i] * inv + 1e-5).sqrt();
        bias[i] -= mean[i] * scale[i];
    }
    mean.clear();
    let mut out = Mat::zeros(x.t(), c);
    let mut peak = 0.0f32;
    if let Some(a) = alpha {
        let a = &a[..c];
        let recip_vec: Vec<f32> = a.iter().map(|x| 1. / x).collect();
        let recip = &recip_vec[..c];
        if track_max {
            peak = out
                .v
                .par_chunks_mut(c * 128)
                .zip(x.v.par_chunks(c * 128))
                .map(|(dst, src)| {
                    let mut local_max = 0.0f32;
                    for (row, input) in dst.chunks_exact_mut(c).zip(src.chunks_exact(c)) {
                        for i in 0..c {
                            let v = input[i] * scale[i] + bias[i];
                            let y = v + sin2(a[i] * v) * recip[i];
                            row[i] = y;
                            local_max = local_max.max(y.abs());
                        }
                    }
                    local_max
                })
                .reduce(|| 0.0f32, f32::max);
        } else {
            out.v
                .par_chunks_mut(c * 128)
                .zip(x.v.par_chunks(c * 128))
                .for_each(|(dst, src)| {
                    for (row, input) in dst.chunks_exact_mut(c).zip(src.chunks_exact(c)) {
                        for i in 0..c {
                            let v = input[i] * scale[i] + bias[i];
                            row[i] = v + sin2(a[i] * v) * recip[i];
                        }
                    }
                });
        }
    } else if x.v.len() >= 16384 {
        out.v
            .par_chunks_mut(c * 128)
            .zip(x.v.par_chunks(c * 128))
            .for_each(|(dst, src)| {
                for (row, input) in dst.chunks_exact_mut(c).zip(src.chunks_exact(c)) {
                    for i in 0..c {
                        let v = input[i] * scale[i] + bias[i];
                        row[i] = v.max(0.2 * v);
                    }
                }
            });
    } else {
        for (row, input) in out.rows().zip(x.v.chunks_exact(c)) {
            for i in 0..c {
                let v = input[i] * scale[i] + bias[i];
                row[i] = v.max(0.2 * v);
            }
        }
    }
    (out, peak)
}

fn residual(w: &Weights, path: &str, mut x: Mat, s: &Mat, up: bool, project: bool) -> Mat {
    let mut y = activate(w, &format!("{path}/norm1"), &x, s, None);
    if up {
        let c = x.c;
        let filter = w.a(&format!("{path}/pool.w"));
        let bias = w.a(&format!("{path}/pool.b"));
        let mut expanded = Mat::zeros(x.t() * 2, c);
        let mut skip = Mat::zeros(x.t() * 2, c);
        for i in 0..x.t() {
            for j in 0..c {
                let offset = i * c + j;
                expanded.v[2 * i * c + j] = bias[j] + y.v[offset] * filter[j * 3 + 1];
                let next = y.v.get(offset + c).copied().unwrap_or(0.);
                expanded.v[(2 * i + 1) * c + j] =
                    bias[j] + y.v[offset] * filter[j * 3 + 2] + next * filter[j * 3];
            }
            for h in 0..2 {
                skip.v[(2 * i + h) * c..(2 * i + h + 1) * c].copy_from_slice(x.row(i));
            }
        }
        x = skip;
        y = expanded;
    }
    if project {
        x = w.linear(&format!("{path}/conv1x1"), &x);
    }
    y = w.conv(&format!("{path}/conv1"), &y, 1, 1);
    y = activate(w, &format!("{path}/norm2"), &y, s, None);
    y = w.conv(&format!("{path}/conv2"), &y, 1, 1).plus(&x);
    for v in &mut y.v {
        *v *= FRAC_1_SQRT_2;
    }
    y
}
pub(super) fn decode(w: &Weights, asr: &Mat, h: &Mat, style: &Mat, s: &Mat) -> (Mat, Mat) {
    let predict = |name: &str| {
        let mut x = h.clone();
        for j in 0..3 {
            x = residual(w, &format!("{name}.{j}"), x, style, j == 1, j == 1);
        }
        w.linear(&format!("{name}_proj"), &x)
    };
    let (f0, noise) = rayon::join(|| predict("F0"), || predict("N"));
    let f = w.conv("decoder/F0_conv", &f0, 1, 2);
    let n = w.conv("decoder/N_conv", &noise, 1, 2);
    let mut x = residual(
        w,
        "decoder/encode",
        Mat::cat(&[asr, &f, &n]),
        s,
        false,
        true,
    );
    let r = w.linear("decoder/asr_res/asr_res.0", asr);
    for i in 0..4 {
        x = residual(
            w,
            &format!("decoder/decode.{i}"),
            Mat::cat(&[&x, &r, &f, &n]),
            s,
            i == 3,
            true,
        );
    }
    (x, f0)
}

// Generate the harmonic source at 24 kHz. Use a fixed noise sequence so
// the same utterance can be reproduced after the worker has exited.
pub(super) fn harmonics(w: &Weights, f0: &Mat) -> Mat {
    let weights = w.a("decoder/generator/m_source/l_linear.w");
    let bias = w.a("decoder.generator.m_source.l_linear.bias")[0];
    let mut phase = 0f64;
    let steps: Vec<_> =
        f0.v.iter()
            .map(|&f| {
                phase += f64::from(f) / 80.;
                phase
            })
            .collect();
    let mut source = vec![0.; steps.len() * 300];
    source
        .par_chunks_mut(300)
        .enumerate()
        .for_each(|(t, chunk)| {
            let mut seed = (t as u32 + 1).wrapping_mul(0x9e3779b9);
            let mut random = || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 * (2. / 4294967296.) - 1.) * 1.7320508
            };
            let voiced = f0.v[t] > 10.;
            let amp = if voiced { 0.003 } else { 0.1 / 3. };
            for (i, v) in chunk.iter_mut().enumerate() {
                let p = t as f64 + (i as f64 - 149.5) / 300.;
                let a = p.max(0.) as usize;
                let b = (a + 1).min(steps.len() - 1);
                let cycles = steps[a] + (steps[b] - steps[a]) * p.max(0.).fract();
                let (sn, cs) = (cycles.fract() as f32 * TAU).sin_cos();
                let (mut u, mut z) = (sn, cs);
                let mut y = bias;
                for weight in weights {
                    let signal = if voiced { 0.1 * u } else { 0. };
                    y += weight * (signal + amp * random());
                    (u, z) = (u * cs + z * sn, z * cs - u * sn);
                }
                *v = y.tanh();
            }
        });
    let re = w.a("decoder.generator.stft.weight_forward_real");
    let im = w.a("decoder.generator.stft.weight_forward_imag");
    let mut spec = Mat::zeros(source.len() / 5 + 1, 22);
    spec.v.par_chunks_mut(22).enumerate().for_each(|(t, row)| {
        let signal: [f32; 20] =
            std::array::from_fn(|k| source[(t * 5 + k).saturating_sub(10).min(source.len() - 1)]);
        for i in 0..11 {
            let (mut r, mut j) = (0., 0.);
            for k in 0..20 {
                r += re[i * 20 + k] * signal[k];
                j += im[i * 20 + k] * signal[k];
            }
            row[i] = (r * r + j * j).sqrt();
            row[i + 11] = j.atan2(r);
        }
    });
    spec
}
pub(super) fn istft(w: &Weights, x: Mat) -> Vec<f32> {
    let re = w.a("decoder.generator.stft.weight_backward_real");
    let im = w.a("decoder.generator.stft.weight_backward_imag");
    let frames: Vec<[f32; 20]> =
        x.v.as_chunks::<22>()
            .0
            .par_iter()
            .map(|row| {
                let mut acc = [0.0f32; 20];
                for i in 0..11 {
                    let mag = row[i].exp();
                    let (a, b) = row[i + 11].sin().sin_cos();
                    let re_i = &re[i * 20..(i + 1) * 20];
                    let im_i = &im[i * 20..(i + 1) * 20];
                    for k in 0..20 {
                        acc[k] += mag * (b * re_i[k] - a * im_i[k]);
                    }
                }
                acc
            })
            .collect();
    let mut y = vec![0.; (frames.len() - 1) * 5 + 20];
    for (t, frame) in frames.iter().enumerate() {
        let dst = &mut y[t * 5..t * 5 + 20];
        for k in 0..20 {
            dst[k] += frame[k];
        }
    }
    y[10..y.len() - 10].to_vec()
}
const G: &str = "decoder/generator";
fn upsample(w: &Weights, x: Mat, n: usize, stride: usize) -> Mat {
    let key = format!("{G}/ups.{n}");
    let mut pairs = Mat::zeros(x.t() + 1, x.c * 2);
    for (t, row) in pairs.rows().enumerate() {
        if t > 0 {
            row[..x.c].copy_from_slice(x.row(t - 1));
        }
        if t < x.t() {
            row[x.c..].copy_from_slice(x.row(t));
        }
    }
    let b = w.a(&format!("{key}.b"));
    let tmp = w.f(&format!("{key}.w")).dense(&pairs, &b.repeat(stride));
    let first = b.len() * (stride / 2);
    let extra = usize::from(n == 1);
    let mut out = Mat::zeros(x.t() * stride + extra, b.len());
    let len = out.v.len() - extra * b.len();
    out.v[extra * b.len()..].copy_from_slice(&tmp.v[first..first + len]);
    if n == 1 {
        out.v.copy_within(2 * b.len()..3 * b.len(), 0);
    }
    out
}
fn block(w: &Weights, name: &str, x_in: &Mat, s: &Mat) -> Mat {
    let mut owned = None;
    for (j, dilation) in [1, 3, 5].into_iter().enumerate() {
        let cur = owned.as_ref().unwrap_or(x_in);
        let layer = |n: usize, input: &Mat, d| {
            let a = w.a(&format!("decoder.generator.{name}.alpha{n}.{j}"));
            let (y, peak) = activate_with_max(w, &format!("{G}/{name}/adain{n}.{j}"), input, s, a);
            w.conv_with_max(&format!("{G}/{name}/convs{n}.{j}"), &y, d, 1, Some(peak))
        };
        let y = layer(1, cur, dilation);
        owned = Some(layer(2, &y, 1).plus(cur));
    }
    owned.unwrap()
}
pub(super) fn generate(w: &Weights, mut x: Mat, f0: &Mat, s: &Mat) -> Vec<f32> {
    let source = harmonics(w, f0);
    for (level, stride) in [10, 6].into_iter().enumerate() {
        leaky(&mut x, 0.1);
        let (up, noise) = rayon::join(
            || upsample(w, x, level, stride),
            || {
                let n0 = w.conv(
                    &format!("{G}/noise_convs.{level}"),
                    &source,
                    1,
                    if level == 0 { 6 } else { 1 },
                );
                block(w, &format!("noise_res.{level}"), &n0, s)
            },
        );
        let x_in = up.plus(&noise);
        let branch = |k: usize| block(w, &format!("resblocks.{}", level * 3 + k), &x_in, s);
        let (mut sum, (b1, b2)) =
            rayon::join(|| branch(0), || rayon::join(|| branch(1), || branch(2)));
        sum.v
            .par_chunks_mut(4096)
            .zip(b1.v.par_chunks(4096))
            .zip(b2.v.par_chunks(4096))
            .for_each(|((s, a), b)| {
                for i in 0..s.len() {
                    s[i] = (s[i] + a[i] + b[i]) * (1. / 3.);
                }
            });
        x = sum;
    }
    leaky(&mut x, 0.01);
    istft(w, w.conv("decoder/generator/conv_post", &x, 1, 1))
}

#[test]
fn reduced_sine_tracks_snake_activation() {
    for i in -2048..=2048 {
        let x = i as f32 * 0.015625;
        assert!((sin2(x) - x.sin().powi(2)).abs() < 4e-6);
    }
}

#[test]
fn istft_parallel_matches_scalar_reference() {
    let t = 64usize;
    let re: Vec<f32> = (0..11 * 20)
        .map(|i| ((i % 13) as f32 - 6.) * 0.05)
        .collect();
    let im: Vec<f32> = (0..11 * 20)
        .map(|i| ((i % 11) as f32 - 5.) * 0.05)
        .collect();
    let spec = Mat {
        v: (0..t * 22).map(|i| ((i % 19) as f32 - 9.) * 0.1).collect(),
        c: 22,
    };
    let frames: Vec<[f32; 20]> = spec
        .v
        .as_chunks::<22>()
        .0
        .par_iter()
        .map(|row| {
            let mut acc = [0.0f32; 20];
            for i in 0..11 {
                let mag = row[i].exp();
                let (a, b) = row[i + 11].sin().sin_cos();
                for k in 0..20 {
                    acc[k] += mag * (b * re[i * 20 + k] - a * im[i * 20 + k]);
                }
            }
            acc
        })
        .collect();
    let mut par_y = vec![0.; (t - 1) * 5 + 20];
    for (ti, frame) in frames.iter().enumerate() {
        for k in 0..20 {
            par_y[ti * 5 + k] += frame[k];
        }
    }
    let mut ref_y = vec![0.; (t - 1) * 5 + 20];
    for (ti, row) in spec.v.as_chunks::<22>().0.iter().enumerate() {
        for i in 0..11 {
            let mag = row[i].exp();
            let (a, b) = row[i + 11].sin().sin_cos();
            for k in 0..20 {
                ref_y[ti * 5 + k] += mag * (b * re[i * 20 + k] - a * im[i * 20 + k]);
            }
        }
    }
    let max_err = par_y
        .iter()
        .zip(&ref_y)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(max_err <= 1e-5, "istft max_err={max_err}");
}

#[test]
fn activate_parallel_reduction_matches_scalar_reference() {
    let t = 512usize;
    let c = 64usize; // t*c = 32768 >= 16384 triggers parallel mean/var
    let x = Mat {
        v: (0..t * c)
            .map(|i| ((i * 17 % 251) as f32 - 125.) * 0.01)
            .collect(),
        c,
    };
    let inv = 1. / t as f32;
    let mut ref_mean = vec![0.; c];
    for row in x.v.chunks_exact(c) {
        for i in 0..c {
            ref_mean[i] += row[i];
        }
    }
    for m in &mut ref_mean {
        *m *= inv;
    }
    let mut ref_var = vec![0.; c];
    for row in x.v.chunks_exact(c) {
        for i in 0..c {
            let a = row[i] - ref_mean[i];
            ref_var[i] += a * a;
        }
    }
    let mut par_mean =
        x.v.par_chunks(c * 256)
            .fold(
                || vec![0.; c],
                |mut acc, chunk| {
                    for row in chunk.chunks_exact(c) {
                        for i in 0..c {
                            acc[i] += row[i];
                        }
                    }
                    acc
                },
            )
            .reduce(
                || vec![0.; c],
                |mut a, b| {
                    for i in 0..c {
                        a[i] += b[i];
                    }
                    a
                },
            );
    for m in &mut par_mean {
        *m *= inv;
    }
    let par_var =
        x.v.par_chunks(c * 256)
            .fold(
                || vec![0.; c],
                |mut acc, chunk| {
                    for row in chunk.chunks_exact(c) {
                        for i in 0..c {
                            let a = row[i] - par_mean[i];
                            acc[i] += a * a;
                        }
                    }
                    acc
                },
            )
            .reduce(
                || vec![0.; c],
                |mut a, b| {
                    for i in 0..c {
                        a[i] += b[i];
                    }
                    a
                },
            );
    for i in 0..c {
        assert!((ref_mean[i] - par_mean[i]).abs() <= 1e-6);
        assert!((ref_var[i] * inv - par_var[i] * inv).abs() <= 1e-6);
    }
}
