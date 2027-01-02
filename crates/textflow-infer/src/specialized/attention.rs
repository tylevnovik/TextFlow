//! Sentence-local scaled dot product attention. Uses zero-allocation AVX-512
//! BF16 FlashAttention (INT8/Q8) or AVX-512 FP32 multi-query kernels when
//! available, with portable RTen fallback for other architectures.
use super::Profile;
use anyhow::Result;
use rayon::prelude::*;
use rten_gemm::{GemmExecutor as Gemm, GemmInputA as A, GemmInputB as B, GemmOptions};
use rten_simd::SimdOp;
use rten_tensor::Matrix;
use rten_vecmath::Softmax;
use std::{cell::RefCell, thread::LocalKey};

#[cfg(target_arch = "x86_64")]
pub(super) use super::attention_avx512::AttnScratch;

#[cfg(not(target_arch = "x86_64"))]
#[derive(Default)]
pub(super) struct AttnScratch;

#[derive(Default)]
struct PortableScratch {
    k: Vec<f32>,
    v: Vec<f32>,
    q: Vec<f32>,
    scores: Vec<f32>,
    values: Vec<f32>,
}

thread_local! {
    static PORTABLE_SCRATCH: RefCell<PortableScratch> = RefCell::new(PortableScratch::default());
}

const TILE: usize = 128;
const DIRECT_LIMIT: usize = 16;

#[cfg(target_arch = "x86_64")]
thread_local! {
    static HEAD_SCRATCH: RefCell<AttnScratch> = RefCell::new(AttnScratch::default());
}

// While waiting for the serial GEMM pool, Rayon can run another sentence
// or head on this same worker. Leave the slot available to that nested call.
fn with_scratch<T: Default + 'static, R>(
    slot: &'static LocalKey<RefCell<T>>,
    run: impl FnOnce(&mut T) -> R,
) -> R {
    let mut scratch = slot.take();
    let result = run(&mut scratch);
    slot.set(scratch);
    result
}

pub(super) struct Attention {
    gemm: Gemm,
    width: usize,
    heads: usize,
    head: usize,
    input_scale: Option<f32>,
    score_scale: f32,
    use_bf16: bool,
}

impl Attention {
    pub(super) fn new(p: Profile) -> Self {
        let head = p.width / p.heads;
        let scale = (head as f32).sqrt().recip();
        #[cfg(target_arch = "x86_64")]
        let use_bf16 = p.quantize && head != 36 && super::simd_avx512::avx512_bf16_supported();
        #[cfg(not(target_arch = "x86_64"))]
        let use_bf16 = false;
        Self {
            gemm: Gemm::new(),
            width: p.width,
            heads: p.heads,
            head,
            input_scale: p.scale_qk.then(|| scale.sqrt()),
            score_scale: if p.scale_qk { 1. } else { scale },
            use_bf16,
        }
    }

    #[cfg(test)]
    fn run(
        &self,
        spans: &[(usize, usize)],
        proj: &[f32],
        cls: Option<&[f32]>,
        out_len: usize,
    ) -> Result<Vec<f32>> {
        let mut out = vec![f32::NAN; out_len];
        let mut sc = AttnScratch::default();
        self.run_into(spans, proj, cls, &mut out, &mut sc, false)?;
        Ok(out)
    }

    pub(super) fn run_into(
        &self,
        spans: &[(usize, usize)],
        proj: &[f32],
        cls: Option<&[f32]>,
        mut remaining: &mut [f32],
        scratch: &mut AttnScratch,
        parallel: bool,
    ) -> Result<()> {
        let d = self.width;
        let stride = if cls.is_some() { 2 * d } else { 3 * d };
        let jobs: Vec<_> = spans
            .iter()
            .enumerate()
            .map(|(i, &(start, n))| {
                let q = cls.map(|q| &q[i * d..][..d]);
                let len = if q.is_some() { d } else { n * d };
                let (dst, rest) = std::mem::take(&mut remaining).split_at_mut(len);
                remaining = rest;
                let src = &proj[start * stride..][..n * stride];
                (src, q, dst, n)
            })
            .collect();
        debug_assert!(remaining.is_empty());

        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        #[cfg(target_arch = "x86_64")]
        if threads > 1 && jobs.len() < threads && matches!(self.head, 32 | 36 | 64) {
            if super::simd_avx512::avx512_base_supported() {
                super::attention_avx512::run_heads_parallel(
                    jobs,
                    d,
                    self.heads,
                    self.head,
                    self.use_bf16,
                    self.input_scale,
                    self.score_scale,
                    &HEAD_SCRATCH,
                );
                return Ok(());
            } else if super::simd_avx2::avx2_fma_supported() {
                super::attention_avx2::run_heads_parallel(
                    jobs,
                    d,
                    self.heads,
                    self.head,
                    self.input_scale,
                    self.score_scale,
                );
                return Ok(());
            }
        }

        if threads > 1 && jobs.len() > 1 {
            #[cfg(target_arch = "x86_64")]
            {
                return jobs.into_par_iter().try_for_each(|(src, q, dst, n)| {
                    with_scratch(&HEAD_SCRATCH, |sc| self.sentence(src, q, dst, n, sc, false))
                });
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                return jobs.into_par_iter().try_for_each(|(src, q, dst, n)| {
                    let mut sc = AttnScratch::default();
                    self.sentence(src, q, dst, n, &mut sc, false)
                });
            }
        }

        for (src, q, dst, n) in jobs {
            self.sentence(src, q, dst, n, scratch, parallel)?;
        }
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    #[inline]
    fn run_head_avx512(
        &self,
        src: &[f32],
        cls: Option<&[f32]>,
        dst: &mut [f32],
        n: usize,
        head_offset: usize,
        scratch: &mut AttnScratch,
    ) {
        super::attention_avx512::run_head(
            self.head,
            self.use_bf16,
            n,
            self.width,
            src.len() / n,
            head_offset,
            self.input_scale,
            self.score_scale,
            src,
            cls,
            dst,
            scratch,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn run_head_portable(
        &self,
        src: &[f32],
        cls: Option<&[f32]>,
        dst: &mut [f32],
        dst_stride: usize,
        dst_col: usize,
        n: usize,
        queries: usize,
        stride: usize,
        start: usize,
        sc: &mut PortableScratch,
        parallel: bool,
    ) -> Result<()> {
        let d = self.width;
        let h = self.head;
        let tile = TILE.min(queries);
        sc.k.resize(n * h, 0.0);
        sc.v.resize(n * h, 0.0);
        sc.q.resize(tile * h, 0.0);
        sc.scores.resize(tile * n, 0.0);
        sc.values.resize(tile * h, 0.0);
        let k = &mut sc.k[..n * h];
        let v = &mut sc.v[..n * h];
        for (row, kv) in src.chunks_exact(stride).enumerate() {
            k[row * h..][..h].copy_from_slice(&kv[start..][..h]);
            v[row * h..][..h].copy_from_slice(&kv[d + start..][..h]);
        }
        if let Some(scale) = self.input_scale {
            k.iter_mut().for_each(|x| *x *= scale);
        }
        let keys = Matrix::from_data([n, h], &*k);
        let vals = Matrix::from_data([n, h], &*v);
        for offset in (0..queries).step_by(tile) {
            let count = tile.min(queries - offset);
            let q = &mut sc.q[..count * h];
            if let Some(cls) = cls {
                q.copy_from_slice(&cls[start..][..h]);
            } else {
                for (row, out) in q.chunks_exact_mut(h).enumerate() {
                    let pos = (offset + row) * stride + 2 * d + start;
                    out.copy_from_slice(&src[pos..][..h]);
                }
            }
            if let Some(scale) = self.input_scale {
                q.iter_mut().for_each(|x| *x *= scale);
            }
            let scores = &mut sc.scores[..count * n];
            let score_scale = self.score_scale;
            let gemm = &self.gemm;
            super::linear::run_serial_if_needed(parallel, || {
                gemm.gemm(
                    scores,
                    A::Unpacked(Matrix::from_data([count, h], &*q)),
                    B::Unpacked(keys.transposed()),
                    GemmOptions {
                        alpha: score_scale,
                        ..Default::default()
                    },
                )
            })?;
            for row in scores.chunks_exact_mut(n) {
                Softmax::new_mut(row).dispatch();
            }
            let values = &mut sc.values[..count * h];
            super::linear::run_serial_if_needed(parallel, || {
                gemm.gemm(
                    values,
                    A::Unpacked(Matrix::from_data([count, n], &*scores)),
                    B::Unpacked(vals.view()),
                    Default::default(),
                )
            })?;
            for (row, data) in values.chunks_exact(h).enumerate() {
                dst[(offset + row) * dst_stride + dst_col..][..h].copy_from_slice(data);
            }
        }
        Ok(())
    }

    fn sentence(
        &self,
        src: &[f32],
        cls: Option<&[f32]>,
        dst: &mut [f32],
        n: usize,
        _scratch: &mut AttnScratch,
        parallel: bool,
    ) -> Result<()> {
        #[cfg(target_arch = "x86_64")]
        if matches!(self.head, 32 | 36 | 64) {
            if super::simd_avx512::avx512_base_supported() {
                for hi in 0..self.heads {
                    self.run_head_avx512(src, cls, dst, n, hi * self.head, _scratch);
                }
                return Ok(());
            } else if super::simd_avx2::avx2_fma_supported() {
                let stride = src.len() / n;
                for hi in 0..self.heads {
                    super::attention_avx2::run_head(
                        self.head,
                        n,
                        self.width,
                        stride,
                        hi * self.head,
                        self.input_scale,
                        self.score_scale,
                        src,
                        cls,
                        dst,
                    );
                }
                return Ok(());
            }
        }

        if (cls.is_some() || n <= DIRECT_LIMIT) && matches!(self.head, 32 | 36 | 64) {
            Direct {
                attn: self,
                src,
                cls,
                dst,
                n,
            }
            .dispatch();
            return Ok(());
        }
        let d = self.width;
        let h = self.head;
        let stride = src.len() / n;
        let queries = dst.len() / d;
        if parallel && self.heads > 1 && queries * n >= 1024 {
            let head_outputs: Vec<Vec<f32>> = (0..self.heads)
                .into_par_iter()
                .map(|hi| {
                    let mut buf = vec![0.0f32; queries * h];
                    with_scratch(&PORTABLE_SCRATCH, |sc| {
                        self.run_head_portable(
                            src,
                            cls,
                            &mut buf,
                            h,
                            0,
                            n,
                            queries,
                            stride,
                            hi * h,
                            sc,
                            false,
                        )
                    })?;
                    Ok(buf)
                })
                .collect::<Result<Vec<_>>>()?;
            for (hi, buf) in head_outputs.iter().enumerate() {
                let col = hi * h;
                for (row, data) in buf.chunks_exact(h).enumerate() {
                    dst[row * d + col..][..h].copy_from_slice(data);
                }
            }
            return Ok(());
        }
        with_scratch(&PORTABLE_SCRATCH, |sc| {
            for hi in 0..self.heads {
                self.run_head_portable(
                    src,
                    cls,
                    dst,
                    d,
                    hi * h,
                    n,
                    queries,
                    stride,
                    hi * h,
                    sc,
                    parallel,
                )?;
            }
            Ok(())
        })
    }
}

struct Direct<'a> {
    attn: &'a Attention,
    src: &'a [f32],
    cls: Option<&'a [f32]>,
    dst: &'a mut [f32],
    n: usize,
}

impl SimdOp for Direct<'_> {
    type Output = ();

    #[inline(always)]
    fn eval<I: rten_simd::Isa>(self, isa: I) {
        match self.attn.head {
            32 => self.compute::<32, _>(isa),
            36 => self.compute::<36, _>(isa),
            64 => self.compute::<64, _>(isa),
            _ => unreachable!(),
        }
    }
}

impl Direct<'_> {
    #[inline(always)]
    fn compute<const H: usize, I: rten_simd::Isa>(self, isa: I) {
        use rten_simd::ops::{BitOps, NumOps};
        let Self {
            attn,
            src,
            dst,
            cls,
            n,
        } = self;
        let f = isa.f32();
        let lanes = f.len();
        debug_assert!(matches!(lanes, 4 | 8 | 16));
        let d = attn.width;
        let stride = src.len() / n;
        const MAX_VECTORS: usize = 64 / 4;
        let mut scores = vec![0.; n];
        let scale = f.splat(attn.input_scale.unwrap_or(1.));
        let load = |xs: &[f32]| {
            if xs.len() >= lanes {
                f.load(xs)
            } else {
                f.load_pad(xs).0
            }
        };
        for head in (0..d).step_by(H) {
            for (row, out) in dst.chunks_exact_mut(d).enumerate() {
                let q = cls.unwrap_or_else(|| &src[row * stride + 2 * d..][..d]);
                let q = &q[head..][..H];
                let mut qv = [f.zero(); MAX_VECTORS];
                for (j, i) in (0..H).step_by(lanes).enumerate() {
                    qv[j] = f.mul(load(&q[i..]), scale);
                }
                for (s, kv) in scores.iter_mut().zip(src.chunks_exact(stride)) {
                    let k = &kv[head..][..H];
                    let mut dot = f.zero();
                    for (j, i) in (0..H).step_by(lanes).enumerate() {
                        let key = f.mul(load(&k[i..]), scale);
                        dot = f.mul_add(qv[j], key, dot);
                    }
                    *s = f.sum(dot) * attn.score_scale;
                }
                Softmax::new_mut(&mut scores).eval(isa);

                let mut acc = [f.zero(); MAX_VECTORS];
                for (&s, kv) in scores.iter().zip(src.chunks_exact(stride)) {
                    let weight = f.splat(s);
                    for (j, i) in (0..H).step_by(lanes).enumerate() {
                        let i = i.min(H - lanes);
                        let v = f.load(&kv[d + head + i..]);
                        acc[j] = f.mul_add(weight, v, acc[j]);
                    }
                }
                for (j, i) in (0..H).step_by(lanes).enumerate() {
                    f.store(acc[j], &mut out[head + i.min(H - lanes)..]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_attention(
        n: usize,
        d: usize,
        h: usize,
        scale_qk: bool,
        src: &[f32],
        cls: Option<&[f32]>,
    ) -> Vec<f32> {
        let stride = if cls.is_some() { 2 * d } else { 3 * d };
        let queries = if cls.is_some() { 1 } else { n };
        let scale = (h as f32).sqrt().recip();
        let in_scale = if scale_qk { scale.sqrt() } else { 1.0 };
        let score_scale = if scale_qk { 1.0 } else { scale };
        let mut out = vec![0.0f32; queries * d];
        for r in 0..queries {
            for j in 0..d {
                let hoff = (j / h) * h;
                let mut exps = Vec::with_capacity(n);
                let mut mx = f32::NEG_INFINITY;
                for t in 0..n {
                    let mut dot = 0.0f32;
                    for c in 0..h {
                        let qv = cls
                            .map_or_else(|| src[r * stride + 2 * d + hoff + c], |q| q[hoff + c])
                            * in_scale;
                        let kv = src[t * stride + hoff + c] * in_scale;
                        dot += qv * kv;
                    }
                    let s = dot * score_scale;
                    mx = mx.max(s);
                    exps.push(s);
                }
                let sum: f32 = exps.iter().map(|s| (s - mx).exp()).sum();
                let mut acc = 0.0f32;
                for t in 0..n {
                    acc += ((exps[t] - mx).exp() / sum) * src[t * stride + d + hoff + (j - hoff)];
                }
                out[r * d + j] = acc;
            }
        }
        out
    }

    #[test]
    fn mixed_lengths_heads_and_cls_match_an_independent_reference() {
        for (h, scale_qk) in [(32, true), (36, false), (64, false)] {
            let d = h * 2;
            let attn = Attention::new(Profile {
                width: d,
                heads: 2,
                depth: 1,
                roberta: false,
                scale_qk,
                cls: false,
                quantize: false,
            });
            let n = DIRECT_LIMIT + TILE + 2;
            let spans = [(0, DIRECT_LIMIT), (DIRECT_LIMIT, TILE + 1), (n - 1, 1)];
            let data: Vec<_> = (0..n * 3 * d)
                .map(|i| ((i * 19 % 113) as f32 - 56.) / 70.)
                .collect();
            let kv: Vec<_> = data
                .chunks_exact(3 * d)
                .flat_map(|x| x[..2 * d].iter().copied())
                .collect();
            let q: Vec<_> = spans
                .iter()
                .flat_map(|&(s, _)| data[s * 3 * d + 2 * d..][..d].iter().copied())
                .collect();
            let all = attn.run(&spans, &data, None, n * d).unwrap();
            let cls = attn.run(&spans, &kv, Some(&q), spans.len() * d).unwrap();
            for (i, &(s, len)) in spans.iter().enumerate() {
                let inputs = &data[s * 3 * d..][..len * 3 * d];
                let keys_values = &kv[s * 2 * d..][..len * 2 * d];
                let query = &q[i * d..][..d];
                let sentence = attn.run(&[(0, len)], inputs, None, len * d).unwrap();
                let first = attn.run(&[(0, len)], keys_values, Some(query), d).unwrap();
                assert_eq!(sentence, all[s * d..][..len * d]);
                assert_eq!(first, cls[i * d..][..d]);
                let ref_all = reference_attention(len, d, h, scale_qk, inputs, None);
                let ref_cls = reference_attention(len, d, h, scale_qk, keys_values, Some(query));
                for j in 0..d {
                    assert!((first[j] - ref_cls[j]).abs() < 2e-6);
                }
                for r in [0, len - 1] {
                    for j in 0..d {
                        assert!((sentence[r * d + j] - ref_all[r * d + j]).abs() < 2e-6);
                    }
                }
            }
        }
    }

    #[test]
    fn bf16_and_fp32_avx512_attention_match_reference() {
        for (h, scale_qk) in [
            (32, false),
            (32, true),
            (36, false),
            (64, false),
            (64, true),
        ] {
            let d = h * 2;
            for &n in &[1usize, 3, 16, 33, 64, 128] {
                let data: Vec<f32> = (0..n * 3 * d)
                    .map(|i| ((i * 23 % 127) as f32 - 63.) / 80.)
                    .collect();
                let ref_out = reference_attention(n, d, h, scale_qk, &data, None);
                for quantize in [false, true] {
                    let attn = Attention::new(Profile {
                        width: d,
                        heads: 2,
                        depth: 1,
                        roberta: false,
                        scale_qk,
                        cls: false,
                        quantize,
                    });
                    let actual = attn.run(&[(0, n)], &data, None, n * d).unwrap();
                    let tol = if quantize { 1e-2 } else { 3e-6 };
                    let max_err = actual
                        .iter()
                        .zip(&ref_out)
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0f32, f32::max);
                    assert!(
                        max_err < tol,
                        "h={h} scale_qk={scale_qk} n={n} q={quantize} max_err={max_err}"
                    );
                }
            }
        }
        // Verify odd multi-block online-softmax (n=513 crosses 4 BC=128 blocks + tail 1).
        let h = 64usize;
        let d = h * 2;
        let n = 513usize;
        let data: Vec<f32> = (0..n * 3 * d)
            .map(|i| ((i * 23 % 127) as f32 - 63.) / 80.)
            .collect();
        let sampled_rows = [0usize, 1, 5, 6, 256, 512];
        let ref_rows: Vec<(usize, Vec<f32>)> = sampled_rows
            .iter()
            .map(|&r| {
                let mut out = vec![0.0f32; d];
                let scale = (h as f32).sqrt().recip();
                for j in 0..d {
                    let hoff = (j / h) * h;
                    let mut exps = Vec::with_capacity(n);
                    let mut mx = f32::NEG_INFINITY;
                    for t in 0..n {
                        let mut dot = 0.0f32;
                        for c in 0..h {
                            dot += data[r * 3 * d + 2 * d + hoff + c] * data[t * 3 * d + hoff + c];
                        }
                        let s = dot * scale;
                        mx = mx.max(s);
                        exps.push(s);
                    }
                    let sum: f32 = exps.iter().map(|s| (s - mx).exp()).sum();
                    let mut acc = 0.0f32;
                    for t in 0..n {
                        acc +=
                            ((exps[t] - mx).exp() / sum) * data[t * 3 * d + d + hoff + (j - hoff)];
                    }
                    out[j] = acc;
                }
                (r, out)
            })
            .collect();
        for quantize in [false, true] {
            let attn = Attention::new(Profile {
                width: d,
                heads: 2,
                depth: 1,
                roberta: false,
                scale_qk: false,
                cls: false,
                quantize,
            });
            let actual = attn.run(&[(0, n)], &data, None, n * d).unwrap();
            let tol = if quantize { 1e-2 } else { 3e-6 };
            let mut max_err = 0.0f32;
            for (r, ref_row) in &ref_rows {
                for (a, b) in actual[r * d..(r + 1) * d].iter().zip(ref_row) {
                    max_err = max_err.max((a - b).abs());
                }
            }
            assert!(max_err < tol, "n=513 q={quantize} max_err={max_err}");
        }
    }

    #[test]
    fn portable_attention_handles_more_sentences_and_heads_than_workers() {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let d = 48 * 4; // Force the portable kernel even on AVX-512 machines.
        let attn = Attention::new(Profile {
            width: d,
            heads: 4,
            depth: 1,
            roberta: false,
            scale_qk: false,
            cls: false,
            quantize: false,
        });
        let n = 64;
        let data: Vec<_> = (0..n * 3 * d)
            .map(|i| ((i * 19 % 113) as f32 - 56.) / 70.)
            .collect();
        // Several sentences use worker-local head scratch. A single long
        // sentence splits by head and uses worker-local portable scratch.
        for spans in [&[(0, 7), (7, 18), (25, 17), (42, 22)][..], &[(0, n)]] {
            let serial = attn.run(spans, &data, None, n * d).unwrap();
            let mut parallel = vec![f32::NAN; n * d];
            pool.install(|| {
                attn.run_into(
                    spans,
                    &data,
                    None,
                    &mut parallel,
                    &mut AttnScratch::default(),
                    true,
                )
            })
            .unwrap();
            assert_eq!(serial, parallel);
        }
    }

    #[test]
    fn portable_attention_serial_and_parallel_match_reference() {
        let h = 48usize;
        let d = h * 4;
        let n = 64usize;
        let data: Vec<f32> = (0..n * 3 * d)
            .map(|i| ((i * 29 % 131) as f32 - 65.) / 90.)
            .collect();
        let ref_out = reference_attention(n, d, h, false, &data, None);
        let attn = Attention::new(Profile {
            width: d,
            heads: 4,
            depth: 1,
            roberta: false,
            scale_qk: false,
            cls: false,
            quantize: false,
        });
        let mut out_ser = vec![f32::NAN; n * d];
        let mut out_par = vec![f32::NAN; n * d];
        let mut sc = AttnScratch::default();
        attn.run_into(&[(0, n)], &data, None, &mut out_ser, &mut sc, false)
            .unwrap();
        attn.run_into(&[(0, n)], &data, None, &mut out_par, &mut sc, true)
            .unwrap();
        assert_eq!(out_ser, out_par);
        let max_err = out_ser
            .iter()
            .zip(&ref_out)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 3e-6, "max_err={max_err}");
    }
}
