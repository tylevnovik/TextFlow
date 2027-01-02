//! Fixed, single-sequence ALBERT and duration path. Style vectors are
//! indexed by phoneme count, excluding the two boundary tokens.
use super::matrix::{Mat, Weights};
use anyhow::{Result, ensure};
use rayon::prelude::*;

fn norm(x: &mut Mat, g: &[f32], b: &[f32], eps: f32, delta: f32) {
    norm_leaky(x, g, b, eps, delta, None);
}
fn norm_leaky(x: &mut Mat, g: &[f32], b: &[f32], eps: f32, delta: f32, slope: Option<f32>) {
    let c = x.c;
    let apply = |row: &mut [f32]| {
        let mu = row.iter().sum::<f32>() / row.len() as f32;
        let var = row.iter().map(|v| (v - mu) * (v - mu)).sum::<f32>() / row.len() as f32;
        let inv = 1. / (var + eps).sqrt();
        if let Some(sl) = slope {
            for (i, y) in row.iter_mut().enumerate() {
                let v = (*y - mu) * inv * (g[i] + delta) + b[i];
                *y = v.max(sl * v);
            }
        } else {
            for (i, y) in row.iter_mut().enumerate() {
                *y = (*y - mu) * inv * (g[i] + delta) + b[i];
            }
        }
    };
    if x.t() >= 32 {
        x.v.par_chunks_mut(c).for_each(apply);
    } else {
        for row in x.rows() {
            apply(row);
        }
    }
}
fn attention(q: &Mat, k: &Mat, v: &Mat) -> Mat {
    let mut z = Mat::zeros(q.t(), 768);
    z.v.par_chunks_mut(768).enumerate().for_each_init(
        || vec![0.; q.t()],
        |logits, (t, row)| {
            for h in (0..768).step_by(64) {
                let query = &q.row(t)[h..h + 64];
                let mut max = f32::NEG_INFINITY;
                for (i, l) in logits.iter_mut().enumerate() {
                    let key = &k.row(i)[h..h + 64];
                    *l = query.iter().zip(key).map(|(a, b)| a * b).sum::<f32>() * 0.125;
                    max = max.max(*l);
                }
                let mut sum = 0.;
                for a in logits.iter_mut() {
                    *a = (*a - max).exp();
                    sum += *a;
                }
                for (i, a) in logits.iter().enumerate() {
                    let value = &v.row(i)[h..h + 64];
                    let p = a / sum;
                    for (y, b) in row[h..h + 64].iter_mut().zip(value) {
                        *y += p * b;
                    }
                }
            }
        },
    );
    z
}
const L: &str = "bert/encoder/albert_layer_groups.0/albert_layers.0";
pub(super) fn language(w: &Weights, ids: &[usize]) -> Mat {
    let word = w.a("bert.embeddings.word_embeddings.weight");
    let pos = w.a("bert.embeddings.position_embeddings.weight");
    let tok = w.a("bert.embeddings.token_type_embeddings.weight");
    let mut e = Mat::zeros(ids.len(), 128);
    for (t, row) in e.rows().enumerate() {
        for (i, y) in row.iter_mut().enumerate() {
            *y = word[ids[t] * 128 + i] + pos[t * 128 + i] + tok[i];
        }
    }
    let normalize = |x: &mut Mat, p: &str| {
        norm(
            x,
            w.a(&format!("{p}.weight")),
            w.a(&format!("{p}.bias")),
            1e-12,
            0.,
        );
    };
    normalize(&mut e, "bert.embeddings.LayerNorm");
    let mut x = w.linear("bert/encoder/embedding_hidden_mapping_in", &e);
    let path = L.replace('/', ".");
    let linear = |name: &str, m: &Mat| w.linear(&format!("{L}/{name}"), m);
    for _ in 0..12 {
        let (q, (k, v)) = rayon::join(
            || linear("attention/query", &x),
            || {
                rayon::join(
                    || linear("attention/key", &x),
                    || linear("attention/value", &x),
                )
            },
        );
        let ctx = attention(&q, &k, &v);
        x = w.linear_fused(&format!("{L}/attention/dense"), &ctx, Some(&x.v), 1.0);
        normalize(&mut x, &format!("{path}.attention.LayerNorm"));
        let mut f = linear("ffn", &x);
        if f.v.len() >= 16384 {
            f.v.par_chunks_mut(4096).for_each(|chunk| {
                for v in chunk {
                    *v *= 0.5 * (1. + (0.7978846 * (*v + 0.044715 * *v * *v * *v)).tanh());
                }
            });
        } else {
            for v in &mut f.v {
                *v *= 0.5 * (1. + (0.7978846 * (*v + 0.044715 * *v * *v * *v)).tanh());
            }
        }
        x = w.linear_fused(&format!("{L}/ffn_output"), &f, Some(&x.v), 1.0);
        normalize(&mut x, &format!("{path}.full_layer_layer_norm"));
    }
    w.linear("bert_encoder", &x)
}

fn sigmoid(x: f32) -> f32 {
    1. / (1. + (-x).exp())
}
fn lstm(w: &Weights, path: &str, x: &Mat) -> Mat {
    let direction = |rev: usize| {
        let p = format!("{path}{rev}");
        let r = w.f(&format!("{p}.r"));
        let mut gates = w.linear(&p, x);
        let mut h = [0.; 256];
        let mut cell = [0.; 256];
        let mut y = Mat::zeros(x.t(), 256);
        for i in 0..x.t() {
            let t = if rev == 0 { i } else { x.t() - 1 - i };
            let g = &mut gates.v[t * 1024..(t + 1) * 1024];
            r.accumulate(&h, g);
            // ONNX bidirectional LSTM stores input, output, forget, candidate.
            for j in 0..256 {
                cell[j] = sigmoid(g[j + 512]) * cell[j] + sigmoid(g[j]) * g[j + 768].tanh();
                h[j] = sigmoid(g[j + 256]) * cell[j].tanh();
            }
            y.v[t * 256..(t + 1) * 256].copy_from_slice(&h);
        }
        y
    };
    let (f, b) = rayon::join(|| direction(0), || direction(1));
    Mat::cat(&[&f, &b])
}
fn phones(w: &Weights, ids: &[usize]) -> Mat {
    let e = w.a("text_encoder.embedding.weight");
    let mut x = Mat::zeros(ids.len(), 512);
    for (&id, row) in ids.iter().zip(x.rows()) {
        row.copy_from_slice(&e[id * 512..(id + 1) * 512]);
    }
    for j in 0..3 {
        x = w.conv(&format!("text_encoder/cnn.{j}/cnn.{j}.0"), &x, 1, 1);
        let p = format!("text_encoder.cnn.{j}.1");
        norm_leaky(
            &mut x,
            w.a(&format!("{p}.gamma")),
            w.a(&format!("{p}.beta")),
            1e-5,
            0.,
            Some(0.2),
        );
    }
    lstm(w, "text_encoder/lstm", &x)
}
pub(super) fn encode(
    w: &Weights,
    ids: &[usize],
    style: &Mat,
    speed: f32,
) -> Result<(Mat, Mat, usize, usize)> {
    encode_with_gpu(w, ids, style, speed, None)
}
pub(super) fn encode_with_gpu(
    w: &Weights,
    ids: &[usize],
    style: &Mat,
    speed: f32,
    gpu: Option<&mut super::gpu::GpuVocoder>,
) -> Result<(Mat, Mat, usize, usize)> {
    let (ling, phon) = if let Some(gpu) = gpu {
        let (l, p) = rayon::join(|| gpu.run_albert(w, ids), || phones(w, ids));
        (l?, p)
    } else {
        rayon::join(|| language(w, ids), || phones(w, ids))
    };
    let s = Mat {
        v: style.v.repeat(ids.len()),
        c: 128,
    };
    let mut x = Mat::cat(&[&ling, &s]);
    for i in [0, 2, 4] {
        x = lstm(w, &format!("text_encoder/lstms.{i}"), &x);
        let affine = w.linear(&format!("text_encoder/lstms.{}/fc", i + 1), style);
        norm(&mut x, &affine.v[..512], &affine.v[512..], 1e-5, 1.);
        x = Mat::cat(&[&x, &s]);
    }
    let hid = lstm(w, "lstm", &x);
    let dur = w
        .f("duration_proj/linear_layer.w")
        .dense(&hid, w.a("predictor.duration_proj.linear_layer.bias"));
    let repeats: Vec<_> = dur
        .v
        .as_chunks::<50>()
        .0
        .iter()
        .map(|r| {
            (r.iter().map(|v| sigmoid(*v)).sum::<f32>() / speed)
                .round_ties_even()
                .max(1.) as usize
        })
        .collect();
    let frames: usize = repeats.iter().sum();
    ensure!(frames <= 1600, "语音过长，请按句拆分");
    let align = |x: &Mat| {
        let mut v = Vec::with_capacity(frames * x.c);
        for (t, n) in repeats.iter().enumerate() {
            for _ in 0..*n {
                v.extend_from_slice(x.row(t));
            }
        }
        Mat { v, c: x.c }
    };
    // Keep all predicted durations through the prosody and decoder blocks.
    // Only unvoiced guard regions of the boundary/punctuation tokens
    // can be trimmed before the substantially larger waveform network.
    let lead = repeats[0].saturating_sub(4);
    let tail = if matches!(ids[ids.len() - 2], 1..=6) {
        (repeats[ids.len() - 2] + repeats[ids.len() - 1]).saturating_sub(8)
    } else {
        0
    };
    Ok((align(&phon), lstm(w, "shared", &align(&x)), lead, tail))
}
