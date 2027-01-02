//! Time-major activations and output-blocked filters. A convolution uses
//! contiguous runs of input frames without a whole-utterance im2col buffer.
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Mutex};

pub(super) struct RawConvWeight {
    pub(super) rows: usize,
    pub(super) cols: usize,
    pub(super) scales: Vec<f32>,
    pub(super) codes: Option<Vec<i8>>,
    pub(super) f32_data: Option<Vec<f32>>,
}

pub struct Weights {
    arrays: HashMap<String, Vec<f32>>,
    filters: HashMap<String, Filter>,
}
pub fn floats(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|v| f32::from_le_bytes(*v))
        .collect()
}

const N: usize = 32;
const M: usize = 12;

static SHORT_POOL: Mutex<Vec<Vec<u32>>> = Mutex::new(Vec::new());
static F32_POOL: Mutex<Vec<Vec<f32>>> = Mutex::new(Vec::new());

struct PooledShort(Vec<u32>);

pub(super) struct PooledF32(pub(super) Vec<f32>);

impl PooledF32 {
    pub(super) fn take(len: usize) -> Self {
        let mut v = F32_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_default();
        if v.len() < len {
            v.resize(len, 0.0);
        } else {
            v.truncate(len);
        }
        Self(v)
    }
}

impl Drop for PooledF32 {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.0);
        if v.capacity() <= 16 * 1024 * 1024 {
            let mut pool = F32_POOL.lock().unwrap_or_else(|e| e.into_inner());
            if pool.len() < 8 {
                pool.push(v);
            }
        }
    }
}

impl PooledShort {
    fn take(len: usize) -> Self {
        let mut v = SHORT_POOL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_default();
        v.resize(len, 0);
        Self(v)
    }
}

impl Drop for PooledShort {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.0);
        if v.capacity() <= 8 * 1024 * 1024 {
            let mut pool = SHORT_POOL.lock().unwrap_or_else(|e| e.into_inner());
            if pool.len() < 4 {
                pool.push(v);
            }
        }
    }
}

pub struct Filter {
    pub rows: usize,
    cols: usize,
    data: Vec<f32>,
    packed8: Vec<u32>,
    scales: Vec<f32>,
    fix: Vec<i32>,
}
impl Weights {
    // The fixed catalog hash has already been checked against these bytes.
    #[allow(dead_code)]
    pub fn read(b: &[u8]) -> Result<Self> {
        Self::read_with_gpu(b, false).map(|(w, _)| w)
    }
    pub(super) fn read_with_gpu(
        mut b: &[u8],
        skip_cpu_vocoder: bool,
    ) -> Result<(Self, HashMap<String, RawConvWeight>)> {
        ensure!(b.starts_with(b"TFK1"), "Kokoro 权重格式错误");
        b = &b[4..];
        let mut arrays = HashMap::new();
        let mut pending = Vec::new();
        let mut raw_convs = HashMap::new();
        let is_gpu_weight = |key: &str| {
            if !key.ends_with(".w") || key.contains("/adain") || key.contains("/norm") {
                return false;
            }
            if key.starts_with("decoder/generator/") && !key.contains("m_source/") {
                return true;
            }
            if key.starts_with("decoder/decode.")
                || key.starts_with("decoder/encode/")
                || key.starts_with("decoder/asr_res/")
                || matches!(key, "decoder/F0_conv.w" | "decoder/N_conv.w")
            {
                return !key.ends_with("/pool.w");
            }
            if key.starts_with("F0.")
                || key.starts_with("N.")
                || matches!(key, "F0_proj.w" | "N_proj.w")
            {
                return !key.ends_with("/pool.w");
            }
            matches!(
                key,
                "bert/encoder/embedding_hidden_mapping_in.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/attention/query.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/attention/key.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/attention/value.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/attention/dense.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/ffn.w"
                    | "bert/encoder/albert_layer_groups.0/albert_layers.0/ffn_output.w"
                    | "bert_encoder.w"
            )
        };
        while !b.is_empty() {
            ensure!(b.len() >= 11, "Kokoro 权重头不完整");
            let n = u16::from_le_bytes(b[..2].try_into()?) as usize;
            let quant = b[2] == 1;
            let rows = u32::from_le_bytes(b[3..7].try_into()?) as usize;
            let cols = u32::from_le_bytes(b[7..11].try_into()?) as usize;
            ensure!(
                (1..=4096).contains(&rows) && (1..=262144).contains(&cols),
                "权重维度错误"
            );
            let len = rows * if quant { cols + 4 } else { 4 * cols };
            ensure!(b.len() >= 11 + n + len, "Kokoro 权重数据不完整");
            let key = std::str::from_utf8(&b[11..11 + n])?.to_string();
            b = &b[11 + n..];
            let x = &b[..len];
            b = &b[len..];
            if key.ends_with(".w") || key.ends_with(".r") {
                // Depthwise and transposed filters are consumed separately.
                if key.ends_with("/pool.w") || key.contains("/ups.") || key.contains("m_source/") {
                    let mut w = if quant {
                        let sc = floats(&x[..rows * 4]);
                        x[rows * 4..]
                            .iter()
                            .enumerate()
                            .map(|(i, &v)| sc[i / cols] * f32::from(v as i8))
                            .collect()
                    } else {
                        floats(x)
                    };
                    if key.contains("/ups.") {
                        let stride = if key.contains("ups.0") { 10 } else { 6 };
                        let c = cols / (stride * 2);
                        let mut transposed = vec![0.; w.len()];
                        for i in 0..rows {
                            for k in 0..stride * 2 {
                                let from = (i * 2 * stride + k) * c;
                                let to =
                                    ((k % stride * rows + i) * 2 + usize::from(k < stride)) * c;
                                transposed[to..to + c].copy_from_slice(&w[from..from + c]);
                            }
                        }
                        // The second half of a kernel multiplies the preceding frame.
                        w = transposed;
                        if skip_cpu_vocoder {
                            raw_convs.insert(
                                key,
                                RawConvWeight {
                                    rows: rows * stride,
                                    cols: 2 * c,
                                    scales: vec![1.0; rows * stride],
                                    codes: None,
                                    f32_data: Some(w),
                                },
                            );
                        } else {
                            pending.push((key, rows * stride, 2 * c, Source::Owned(w)));
                        }
                    } else {
                        arrays.insert(key, w);
                    }
                } else if skip_cpu_vocoder && is_gpu_weight(&key) {
                    if quant {
                        let scales = floats(&x[..rows * 4]);
                        let codes = x[rows * 4..].iter().map(|&v| v as i8).collect();
                        raw_convs.insert(
                            key,
                            RawConvWeight {
                                rows,
                                cols,
                                scales,
                                codes: Some(codes),
                                f32_data: None,
                            },
                        );
                    } else {
                        raw_convs.insert(
                            key,
                            RawConvWeight {
                                rows,
                                cols,
                                scales: vec![1.0; rows],
                                codes: None,
                                f32_data: Some(floats(x)),
                            },
                        );
                    }
                } else {
                    pending.push((key, rows, cols, Source::Raw(x, quant)));
                }
            } else {
                arrays.insert(key, floats(x));
            }
        }
        let use_w8a8 =
            textflow_neural::speech::kokoro_vocoder_w8a8(textflow_neural::speech::kokoro_kernel());
        let filters = pending
            .into_par_iter()
            .map(|(name, r, c, src)| {
                if let Source::Raw(bytes, true) = &src
                    && name.starts_with("decoder/generator/")
                    && name.contains("/convs")
                    && use_w8a8
                {
                    return (name, Filter::vnni(r, c, bytes));
                }
                (name, Filter::pack(r, c, src))
            })
            .collect();
        Ok((Self { arrays, filters }, raw_convs))
    }
    pub(super) fn get_a(&self, key: &str) -> Option<&[f32]> {
        self.arrays.get(key).map(Vec::as_slice)
    }
    pub fn a(&self, key: &str) -> &[f32] {
        &self.arrays[key]
    }
    pub fn f(&self, key: &str) -> &Filter {
        &self.filters[key]
    }
    pub fn linear(&self, key: &str, x: &Mat) -> Mat {
        let w = self.f(&format!("{key}.w"));
        let b = self
            .arrays
            .get(&format!("{key}.b"))
            .or_else(|| self.arrays.get(&format!("{}.bias", key.replace('/', "."))));
        w.apply(x, 1, 1, 0, x.t(), b.map_or(&[], Vec::as_slice))
    }
    pub(super) fn linear_fused(
        &self,
        key: &str,
        x: &Mat,
        residual: Option<&[f32]>,
        post_scale: f32,
    ) -> Mat {
        let w = self.f(&format!("{key}.w"));
        let b = self
            .arrays
            .get(&format!("{key}.b"))
            .or_else(|| self.arrays.get(&format!("{}.bias", key.replace('/', "."))));
        let mut y = Mat::zeros(x.t(), w.rows);
        w.apply_into(
            &x.v,
            x.c,
            1,
            1,
            0,
            x.t(),
            b.map_or(&[], Vec::as_slice),
            None,
            residual,
            post_scale,
            &mut y.v,
        );
        y
    }
    pub fn conv(&self, key: &str, x: &Mat, d: usize, s: usize) -> Mat {
        self.conv_with_max(key, x, d, s, None)
    }
    pub fn conv_with_max(
        &self,
        key: &str,
        x: &Mat,
        d: usize,
        s: usize,
        max_abs: Option<f32>,
    ) -> Mat {
        let w = self.f(&format!("{key}.w"));
        let k = w.cols / x.c;
        let pad = if s == 1 {
            k / 2 * d
        } else if k == 12 {
            3
        } else {
            1
        };
        w.apply_with_max(
            x,
            d,
            s,
            pad,
            (x.t() + 2 * pad - 1 - (k - 1) * d) / s + 1,
            self.arrays
                .get(&format!("{key}.b"))
                .map_or(&[], Vec::as_slice),
            max_abs,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn conv_fused_into(
        &self,
        key: &str,
        x_data: &[f32],
        x_c: usize,
        d: usize,
        s: usize,
        max_abs: Option<f32>,
        residual: Option<&[f32]>,
        post_scale: f32,
        dst: &mut [f32],
    ) {
        let w = self.f(&format!("{key}.w"));
        let k = w.cols / x_c;
        let pad = if s == 1 {
            k / 2 * d
        } else if k == 12 {
            3
        } else {
            1
        };
        let x_t = x_data.len() / x_c;
        let t_out = (x_t + 2 * pad - 1 - (k - 1) * d) / s + 1;
        debug_assert_eq!(dst.len(), t_out * w.rows);
        w.apply_into(
            x_data,
            x_c,
            d,
            s,
            pad,
            t_out,
            self.arrays
                .get(&format!("{key}.b"))
                .map_or(&[], Vec::as_slice),
            max_abs,
            residual,
            post_scale,
            dst,
        );
    }
}
enum Source<'a> {
    Raw(&'a [u8], bool),
    Owned(Vec<f32>),
}
impl Filter {
    // The residual vocoder convolutions are square at each tap. Preserve the
    // exact signed W8 bytes instead of first expanding and requantizing them.
    fn vnni(rows: usize, cols: usize, bytes: &[u8]) -> Self {
        assert!(rows.is_multiple_of(N) && cols.is_multiple_of(rows));
        let scales = floats(&bytes[..rows * 4]);
        let mut packed8 = vec![0; rows * cols / 4];
        let mut fix = vec![0; cols];
        for (i, row) in bytes[4 * rows..].chunks_exact(cols).enumerate() {
            for (j, v) in row.as_chunks::<4>().0.iter().enumerate() {
                packed8[(i / N * (cols / 4) + j) * N + i % N] = u32::from_le_bytes(*v);
                // VPDPBUSD multiplies unsigned input by signed weights. Remove
                // the +128 input offset separately for each non-padded tap.
                fix[(j * 4 / rows) * rows + i] -=
                    128 * v.iter().map(|&q| i32::from(q as i8)).sum::<i32>();
            }
        }
        Self {
            rows,
            cols,
            data: vec![],
            packed8,
            scales,
            fix,
        }
    }
    fn pack(rows: usize, cols: usize, src: Source<'_>) -> Self {
        let mut data = vec![0.; rows.next_multiple_of(N) * cols];
        let mut pack = |r: usize, i: usize, v: f32| data[(r / N * cols + i) * N + r % N] = v;
        match src {
            Source::Raw(bytes, true) => {
                let scales = floats(&bytes[..4 * rows]);
                for (r, x) in bytes[4 * rows..].chunks_exact(cols).enumerate() {
                    for (i, &v) in x.iter().enumerate() {
                        pack(r, i, f32::from(v as i8) * scales[r]);
                    }
                }
            }
            other => {
                let all = match other {
                    Source::Raw(b, _) => floats(b),
                    Source::Owned(w) => w,
                };
                for (r, x) in all.chunks_exact(cols).enumerate() {
                    for (i, &v) in x.iter().enumerate() {
                        pack(r, i, v);
                    }
                }
            }
        }
        Self {
            rows,
            cols,
            data,
            packed8: vec![],
            scales: vec![],
            fix: vec![],
        }
    }
    pub fn dense(&self, x: &Mat, bias: &[f32]) -> Mat {
        self.apply(x, 1, 1, 0, x.t(), bias)
    }
    fn apply(&self, x: &Mat, d: usize, s: usize, pad: usize, t: usize, bias: &[f32]) -> Mat {
        self.apply_with_max(x, d, s, pad, t, bias, None)
    }
    #[allow(clippy::too_many_arguments)]
    fn apply_with_max(
        &self,
        x: &Mat,
        d: usize,
        s: usize,
        pad: usize,
        t: usize,
        bias: &[f32],
        pre_max_abs: Option<f32>,
    ) -> Mat {
        let mut y = Mat::zeros(t, self.rows);
        self.apply_into(
            &x.v,
            x.c,
            d,
            s,
            pad,
            t,
            bias,
            pre_max_abs,
            None,
            1.0,
            &mut y.v,
        );
        y
    }
    #[allow(clippy::too_many_arguments)]
    fn apply_into(
        &self,
        x_data: &[f32],
        x_c: usize,
        d: usize,
        s: usize,
        pad: usize,
        t: usize,
        bias: &[f32],
        pre_max_abs: Option<f32>,
        residual: Option<&[f32]>,
        post_scale: f32,
        dst: &mut [f32],
    ) {
        let c = self.rows;
        let x_t = x_data.len() / x_c;
        assert!(self.cols.is_multiple_of(x_c));
        assert_eq!(dst.len(), t * c);
        if let Some(res) = residual {
            assert_eq!(res.len(), t * c);
        }
        let k = self.cols / x_c;
        let mut gain = 1.;
        let pooled_short = if self.packed8.is_empty() {
            None
        } else {
            assert_eq!(x_c, self.rows);
            let peak = pre_max_abs.unwrap_or_else(|| max_abs_parallel(x_data));
            gain = peak.max(1e-8) / 127.;
            let fac = 1. / gain;
            let mut packed = PooledShort::take(x_data.len() / 4);
            quantize_u8_pack_parallel(x_data, fac, &mut packed.0);
            Some(packed)
        };
        let short: &[u32] = pooled_short.as_ref().map_or(&[], |p| p.0.as_slice());
        let block = if t < 640 { M } else { M * 8 };
        let run = |(start, out): (usize, &mut [f32])| {
            let mut scratch = [0.; M * N];
            for b in 0..self.rows.div_ceil(N) {
                let col = b * N;
                let nc = N.min(c - col);
                for (i, chunk) in out.chunks_mut(M * c).enumerate() {
                    let len = chunk.len() / c;
                    for row in scratch[..len * N].as_chunks_mut::<N>().0.iter_mut() {
                        if bias.is_empty() {
                            row.fill(0.)
                        } else {
                            row[..nc].copy_from_slice(&bias[col..col + nc]);
                        }
                    }
                    let pos = (start * block + i * M) * s;
                    for j in 0..k {
                        let origin = pos + j * d;
                        let skip = pad.saturating_sub(origin).div_ceil(s);
                        if skip >= len {
                            continue;
                        }
                        let off = origin + skip * s - pad;
                        if off >= x_t {
                            continue;
                        }
                        let count = (len - skip).min((x_t - off).div_ceil(s));
                        let input = &x_data[off * x_c..];

                        if !short.is_empty() {
                            let st = (b * self.cols + j * x_c) * N / 4;
                            let slice = &self.packed8[st..st + x_c * N / 4];
                            let active = &short[off * x_c / 4..];
                            let step = x_c * s / 4;
                            let out = &mut scratch[skip * N..];
                            assert!(
                                count > 0
                                    && count <= M
                                    && out.len() >= count * N
                                    && active.len() >= (count - 1) * step + x_c / 4
                            );
                            let scale = &self.scales[col..col + N];
                            let fix = &self.fix[j * c + col..j * c + col + N];
                            dispatch_quant(active, step, slice, out, count, gain, scale, fix);
                            continue;
                        }
                        let base = (b * self.cols + j * x_c) * N;
                        dot(
                            input,
                            x_c * s,
                            &self.data[base..base + x_c * N],
                            &mut scratch[skip * N..],
                            count,
                        );
                    }
                    match (residual, post_scale == 1.0) {
                        (None, true) => {
                            for (r, row) in chunk.chunks_exact_mut(c).enumerate() {
                                row[col..col + nc].copy_from_slice(&scratch[r * N..r * N + nc]);
                            }
                        }
                        (Some(res), true) => {
                            let base_row = start * block + i * M;
                            for (r, row) in chunk.chunks_exact_mut(c).enumerate() {
                                let ro = (base_row + r) * c + col;
                                let rslice = &res[ro..ro + nc];
                                let dst_s = &mut row[col..col + nc];
                                let src_s = &scratch[r * N..r * N + nc];
                                for q in 0..nc {
                                    dst_s[q] = src_s[q] + rslice[q];
                                }
                            }
                        }
                        (Some(res), false) => {
                            let base_row = start * block + i * M;
                            for (r, row) in chunk.chunks_exact_mut(c).enumerate() {
                                let ro = (base_row + r) * c + col;
                                let rslice = &res[ro..ro + nc];
                                let dst_s = &mut row[col..col + nc];
                                let src_s = &scratch[r * N..r * N + nc];
                                for q in 0..nc {
                                    dst_s[q] = (src_s[q] + rslice[q]) * post_scale;
                                }
                            }
                        }
                        (None, false) => {
                            for (r, row) in chunk.chunks_exact_mut(c).enumerate() {
                                let dst_s = &mut row[col..col + nc];
                                let src_s = &scratch[r * N..r * N + nc];
                                for q in 0..nc {
                                    dst_s[q] = src_s[q] * post_scale;
                                }
                            }
                        }
                    }
                }
            }
        };
        if t <= block || t * self.cols * c < 180_000 {
            dst.chunks_mut(block * c).enumerate().for_each(run);
        } else {
            dst.par_chunks_mut(block * c).enumerate().for_each(run);
        }
    }
    pub fn accumulate(&self, x: &[f32], y: &mut [f32]) {
        assert_eq!(x.len(), self.cols);
        assert_eq!(y.len(), self.rows);
        for (out, w) in y
            .as_chunks_mut::<N>()
            .0
            .iter_mut()
            .zip(self.data.chunks_exact(self.cols * N))
        {
            dot(x, x.len(), w, out, 1);
        }
    }
}

#[derive(Clone)]
pub struct Mat {
    pub v: Vec<f32>,
    pub c: usize,
}
impl Mat {
    pub fn zeros(t: usize, c: usize) -> Self {
        Self {
            v: vec![0.; t * c],
            c,
        }
    }
    pub fn t(&self) -> usize {
        self.v.len() / self.c
    }
    pub fn row(&self, t: usize) -> &[f32] {
        &self.v[t * self.c..(t + 1) * self.c]
    }
    pub fn rows(&mut self) -> std::slice::ChunksExactMut<'_, f32> {
        self.v.chunks_exact_mut(self.c)
    }
    pub fn plus(mut self, rhs: &Self) -> Self {
        assert_eq!(self.v.len(), rhs.v.len());
        if self.v.len() >= 16384 {
            self.v
                .par_chunks_mut(4096)
                .zip(rhs.v.par_chunks(4096))
                .for_each(|(a, b)| {
                    for i in 0..a.len() {
                        a[i] += b[i];
                    }
                });
        } else {
            for (v, r) in self.v.iter_mut().zip(&rhs.v) {
                *v += r;
            }
        }
        self
    }
    pub fn cat(xs: &[&Self]) -> Self {
        let c = xs.iter().map(|x| x.c).sum();
        let mut v = Vec::with_capacity(xs[0].t() * c);
        for t in 0..xs[0].t() {
            for x in xs {
                v.extend_from_slice(x.row(t));
            }
        }
        Self { v, c }
    }
}

fn max_abs_chunk(ch: &[f32]) -> f32 {
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx512f") {
        // SAFETY: feature flag checked above.
        return unsafe { max_abs_avx512(ch) };
    }
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: feature flag checked above.
        return unsafe { max_abs_avx2(ch) };
    }
    #[cfg(target_arch = "aarch64")]
    #[allow(unsafe_code)]
    {
        // SAFETY: NEON is mandatory on aarch64.
        return unsafe { max_abs_neon(ch) };
    }
    #[allow(unreachable_code)]
    ch.iter().map(|v| v.abs()).fold(0f32, f32::max)
}

fn max_abs_parallel(x: &[f32]) -> f32 {
    if x.len() < 16384 {
        return max_abs_chunk(x);
    }
    x.par_chunks(16384)
        .map(max_abs_chunk)
        .reduce(|| 0., f32::max)
}

fn quantize_u8_pack_chunk(src: &[f32], fac: f32, dest: &mut [u32]) {
    assert_eq!(src.len(), dest.len() * 4);
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx512f") {
        // SAFETY: length invariant asserted above and avx512f detected.
        unsafe { quantize_u8_pack_avx512(src, fac, dest) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: length invariant asserted above and avx2 detected.
        unsafe { quantize_u8_pack_avx2(src, fac, dest) };
        return;
    }
    quantize_u8_pack_scalar(src, fac, dest);
}

fn quantize_u8_pack_scalar(src: &[f32], fac: f32, dest: &mut [u32]) {
    for (o, v) in dest.iter_mut().zip(src.as_chunks::<4>().0) {
        // Adding 1.5 * 2^23 rounds [-127,127] to integer mantissa units.
        // Flip the low byte sign bit for the unsigned operand.
        *o = u32::from_le_bytes(v.map(|f| {
            let clamped = (f * fac).clamp(-127., 127.);
            ((clamped + 12_582_912.).to_bits() as u8) ^ 128
        }));
    }
}

fn quantize_u8_pack_parallel(src: &[f32], fac: f32, dest: &mut [u32]) {
    if dest.len() < 4096 {
        quantize_u8_pack_chunk(src, fac, dest);
        return;
    }
    dest.par_chunks_mut(4096)
        .zip(src.par_chunks(4096 * 4))
        .for_each(|(d, s)| quantize_u8_pack_chunk(s, fac, d));
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx512f")]
unsafe fn max_abs_avx512(x: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let abs_mask = _mm512_set1_epi32(0x7fff_ffff_u32 as i32);
    let mut mx = _mm512_setzero_ps();
    let mut i = 0;
    let len = x.len();
    unsafe {
        let p = x.as_ptr();
        while i + 16 <= len {
            let v = _mm512_loadu_ps(p.add(i));
            let a = _mm512_castsi512_ps(_mm512_and_si512(_mm512_castps_si512(v), abs_mask));
            mx = _mm512_max_ps(mx, a);
            i += 16;
        }
    }
    let mut best = _mm512_reduce_max_ps(mx);
    while i < len {
        best = best.max(x[i].abs());
        i += 1;
    }
    best
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx2")]
unsafe fn max_abs_avx2(x: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let abs_mask = _mm256_set1_epi32(0x7fff_ffff_u32 as i32);
    let mut mx = _mm256_setzero_ps();
    let mut i = 0;
    let len = x.len();
    unsafe {
        let p = x.as_ptr();
        while i + 8 <= len {
            let v = _mm256_loadu_ps(p.add(i));
            let a = _mm256_castsi256_ps(_mm256_and_si256(_mm256_castps_si256(v), abs_mask));
            mx = _mm256_max_ps(mx, a);
            i += 8;
        }
        let mut buf = [0.0f32; 8];
        _mm256_storeu_ps(buf.as_mut_ptr(), mx);
        let mut best = buf.into_iter().fold(0f32, f32::max);
        while i < len {
            best = best.max(x[i].abs());
            i += 1;
        }
        best
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx512f")]
unsafe fn quantize_u8_pack_avx512(src: &[f32], fac: f32, dest: &mut [u32]) {
    use std::arch::x86_64::*;
    let scale = _mm512_set1_ps(fac);
    let lo = _mm512_set1_ps(-127.0);
    let hi = _mm512_set1_ps(127.0);
    let bias = _mm512_set1_ps(12_582_912.0);
    let sign = _mm512_set1_epi32(0x8080_8080_u32 as i32);
    let mut i = 0;
    let n = dest.len();
    unsafe {
        let sp = src.as_ptr();
        let dp = dest.as_mut_ptr().cast::<u8>();
        while i + 4 <= n {
            let v = _mm512_loadu_ps(sp.add(i * 4));
            let clamped = _mm512_max_ps(lo, _mm512_min_ps(hi, _mm512_mul_ps(v, scale)));
            let magic = _mm512_castps_si512(_mm512_add_ps(clamped, bias));
            let bytes = _mm512_cvtepi32_epi8(magic);
            let u = _mm_xor_si128(bytes, _mm512_castsi512_si128(sign));
            _mm_storeu_si128(dp.add(i * 4).cast(), u);
            i += 4;
        }
    }
    if i < n {
        quantize_u8_pack_scalar(&src[i * 4..], fac, &mut dest[i..]);
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx2")]
unsafe fn quantize_u8_pack_avx2(src: &[f32], fac: f32, dest: &mut [u32]) {
    use std::arch::x86_64::*;
    let scale = _mm256_set1_ps(fac);
    let lo = _mm256_set1_ps(-127.0);
    let hi = _mm256_set1_ps(127.0);
    let bias = _mm256_set1_ps(12_582_912.0);
    let mask_lo8 = _mm256_set1_epi32(0xff);
    let sign = _mm_set1_epi8(0x80_u8 as i8);
    let mut i = 0;
    let n = dest.len();
    unsafe {
        let sp = src.as_ptr();
        let dp = dest.as_mut_ptr().cast::<u8>();
        while i + 4 <= n {
            let v0 = _mm256_loadu_ps(sp.add(i * 4));
            let v1 = _mm256_loadu_ps(sp.add(i * 4 + 8));
            let c0 = _mm256_max_ps(lo, _mm256_min_ps(hi, _mm256_mul_ps(v0, scale)));
            let c1 = _mm256_max_ps(lo, _mm256_min_ps(hi, _mm256_mul_ps(v1, scale)));
            let m0 = _mm256_castps_si256(_mm256_add_ps(c0, bias));
            let m1 = _mm256_castps_si256(_mm256_add_ps(c1, bias));
            // Sign-extend low byte to i16 safely before saturating packs.
            let b0 = _mm256_srai_epi32(_mm256_slli_epi32(_mm256_and_si256(m0, mask_lo8), 24), 24);
            let b1 = _mm256_srai_epi32(_mm256_slli_epi32(_mm256_and_si256(m1, mask_lo8), 24), 24);
            let p16 = _mm256_packs_epi32(b0, b1);
            let p16 = _mm256_permute4x64_epi64::<0xD8>(p16);
            let lo128 = _mm256_castsi256_si128(p16);
            let hi128 = _mm256_extracti128_si256::<1>(p16);
            let bytes = _mm_packs_epi16(lo128, hi128);
            let u = _mm_xor_si128(bytes, sign);
            _mm_storeu_si128(dp.add(i * 4).cast(), u);
            i += 4;
        }
    }
    if i < n {
        quantize_u8_pack_scalar(&src[i * 4..], fac, &mut dest[i..]);
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_quant(
    active: &[u32],
    step: usize,
    slice: &[u32],
    out: &mut [f32],
    count: usize,
    gain: f32,
    scale: &[f32],
    fix: &[i32],
) {
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512vnni") {
        // SAFETY: caller verified active/slice/out bounds and feature flags detected.
        unsafe { quant_avx512(active, step, slice, out, count, gain, scale, fix) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    #[allow(unsafe_code)]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: caller verified active/slice/out bounds and feature flags detected.
        unsafe { quant_avx2(active, step, slice, out, count, gain, scale) };
        return;
    }
    #[cfg(target_arch = "aarch64")]
    #[allow(unsafe_code)]
    if std::arch::is_aarch64_feature_detected!("dotprod") {
        // SAFETY: caller verified active/slice/out bounds and dotprod detected.
        unsafe { quant_neon_dotprod(active, step, slice, out, count, gain, scale) };
        return;
    }
    let _ = (active, step, slice, out, count, gain, scale, fix);
    unreachable!("Filter::vnni is only constructed when W8A8 is supported")
}

#[inline]
#[allow(unsafe_code)]
fn dot(x: &[f32], step: usize, w: &[f32], out: &mut [f32], count: usize) {
    let cols = w.len() / N;
    assert!(
        count > 0 && count <= M && out.len() >= count * N && x.len() >= (count - 1) * step + cols
    );
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx512f") {
        // SAFETY: the checks above bound all strided reads and full 32-wide stores.
        unsafe { wide(x, step, w, out, count) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: same bounds as wide. The final tile handles 1–3 rows.
        unsafe { narrow(x, step, w, out, count) };
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: bounds checked above; NEON is mandatory on aarch64.
        unsafe { dot_neon(x, step, w, out, count) };
        return;
    }
    #[allow(unreachable_code)]
    for (r, y) in out
        .as_chunks_mut::<N>()
        .0
        .iter_mut()
        .take(count)
        .enumerate()
    {
        for (a, b) in x[r * step..].iter().zip(w.as_chunks::<N>().0) {
            for j in 0..N {
                y[j] += a * b[j];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
#[allow(unsafe_code)]
#[target_feature(enable = "avx512f")]
unsafe fn wide_tile<const R: usize>(x: &[f32], step: usize, w: &[f32], out: &mut [f32]) {
    use std::arch::x86_64::*;
    let cols = w.len() / N;
    let mut a = [_mm512_setzero_ps(); R];
    let mut b = [_mm512_setzero_ps(); R];
    unsafe {
        for r in 0..R {
            let p = out.as_ptr().add(r * N);
            a[r] = _mm512_loadu_ps(p);
            b[r] = _mm512_loadu_ps(p.add(16));
        }
        let wp = w.as_ptr();
        for i in 0..cols {
            let wi = wp.add(i * N);
            _mm_prefetch::<_MM_HINT_T0>(wi.wrapping_add(4 * N).cast());
            let u = _mm512_loadu_ps(wi);
            let v = _mm512_loadu_ps(wi.add(16));
            for r in 0..R {
                let p = _mm512_set1_ps(*x.get_unchecked(r * step + i));
                a[r] = _mm512_fmadd_ps(p, u, a[r]);
                b[r] = _mm512_fmadd_ps(p, v, b[r]);
            }
        }
        for r in 0..R {
            let p = out.as_mut_ptr().add(r * N);
            _mm512_storeu_ps(p, a[r]);
            _mm512_storeu_ps(p.add(16), b[r]);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx512f")]
unsafe fn wide(x: &[f32], step: usize, w: &[f32], out: &mut [f32], n: usize) {
    // SAFETY: dot verified the whole tile and hardware support.
    unsafe {
        if n == M {
            wide_tile::<M>(x, step, w, out);
            return;
        }
        let mut r = 0;
        while r < n {
            let rem = n - r;
            let xs = &x[r * step..];
            let ys = &mut out[r * N..];
            let take = match rem {
                6.. => {
                    wide_tile::<6>(xs, step, w, ys);
                    6
                }
                5 => {
                    wide_tile::<5>(xs, step, w, ys);
                    5
                }
                4 => {
                    wide_tile::<4>(xs, step, w, ys);
                    4
                }
                3 => {
                    wide_tile::<3>(xs, step, w, ys);
                    3
                }
                2 => {
                    wide_tile::<2>(xs, step, w, ys);
                    2
                }
                1 => {
                    wide_tile::<1>(xs, step, w, ys);
                    1
                }
                _ => unreachable!(),
            };
            r += take;
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
#[allow(unsafe_code, clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512vnni")]
unsafe fn quant_tile<const R: usize>(
    x: &[u32],
    step: usize,
    w: &[u32],
    out: &mut [f32],
    gain: f32,
    scale: &[f32],
    fix: &[i32],
) {
    use std::arch::x86_64::*;
    let cols = w.len() / N;
    unsafe {
        let mut a = [_mm512_loadu_si512(fix.as_ptr().cast()); R];
        let mut b = [_mm512_loadu_si512(fix.as_ptr().add(16).cast()); R];
        let wp = w.as_ptr();
        for i in 0..cols {
            let wi = wp.add(i * N);
            _mm_prefetch::<_MM_HINT_T0>(wi.wrapping_add(4 * N).cast());
            let u = _mm512_loadu_si512(wi.cast());
            let v = _mm512_loadu_si512(wi.add(16).cast());
            for r in 0..R {
                let p = _mm512_set1_epi32(*x.get_unchecked(r * step + i) as i32);
                a[r] = _mm512_dpbusd_epi32(a[r], p, u);
                b[r] = _mm512_dpbusd_epi32(b[r], p, v);
            }
        }
        let g = _mm512_set1_ps(gain);
        let s = _mm512_mul_ps(g, _mm512_loadu_ps(scale.as_ptr()));
        let t = _mm512_mul_ps(g, _mm512_loadu_ps(scale.as_ptr().add(16)));
        for r in 0..R {
            let y = out.as_mut_ptr().add(r * N);
            _mm512_storeu_ps(
                y,
                _mm512_fmadd_ps(s, _mm512_cvtepi32_ps(a[r]), _mm512_loadu_ps(y)),
            );
            _mm512_storeu_ps(
                y.add(16),
                _mm512_fmadd_ps(t, _mm512_cvtepi32_ps(b[r]), _mm512_loadu_ps(y.add(16))),
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code, clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512vnni")]
unsafe fn quant_avx512(
    x: &[u32],
    step: usize,
    w: &[u32],
    out: &mut [f32],
    n: usize,
    gain: f32,
    scale: &[f32],
    fix: &[i32],
) {
    // SAFETY: Filter::apply verifies the input, output and weight tile spans.
    unsafe {
        if n == M {
            quant_tile::<M>(x, step, w, out, gain, scale, fix);
            return;
        }
        let mut r = 0;
        while r < n {
            let rem = n - r;
            let xs = &x[r * step..];
            let ys = &mut out[r * N..];
            let take = match rem {
                6.. => {
                    quant_tile::<6>(xs, step, w, ys, gain, scale, fix);
                    6
                }
                5 => {
                    quant_tile::<5>(xs, step, w, ys, gain, scale, fix);
                    5
                }
                4 => {
                    quant_tile::<4>(xs, step, w, ys, gain, scale, fix);
                    4
                }
                3 => {
                    quant_tile::<3>(xs, step, w, ys, gain, scale, fix);
                    3
                }
                2 => {
                    quant_tile::<2>(xs, step, w, ys, gain, scale, fix);
                    2
                }
                1 => {
                    quant_tile::<1>(xs, step, w, ys, gain, scale, fix);
                    1
                }
                _ => unreachable!(),
            };
            r += take;
        }
    }
}

/// Exact signed INT8xINT8 accumulation via AVX2 `vpmaddwd` (no 7-bit split,
/// no `fix` offset needed because activations are clamped to `[-127, 127]`,
/// so each pair sum `|a0*w0 + a1*w1| <= 2 * 127 * 128 = 32512 < i16::MAX`).
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx2,fma")]
unsafe fn quant_avx2(
    x: &[u32],
    step: usize,
    w: &[u32],
    out: &mut [f32],
    n: usize,
    gain: f32,
    scale: &[f32],
) {
    use std::arch::x86_64::*;
    let cols = w.len() / N;
    unsafe {
        let g = _mm256_set1_ps(gain);
        for base in (0..n).step_by(4) {
            let len = (n - base).min(4);
            for grp in (0..N).step_by(8) {
                let mut acc0 = [_mm256_setzero_si256(); 4];
                let mut acc1 = [_mm256_setzero_si256(); 4];
                for i in 0..cols {
                    let wp = w.as_ptr().add(i * N + grp).cast::<__m128i>();
                    let w0 = _mm256_cvtepi8_epi16(_mm_loadu_si128(wp));
                    let w1 = _mm256_cvtepi8_epi16(_mm_loadu_si128(wp.add(1)));
                    for r in 0..len {
                        let signed = (*x.get_unchecked((base + r) * step + i) ^ 0x8080_8080) as i32;
                        let av = _mm256_cvtepi8_epi16(_mm_set1_epi32(signed));
                        acc0[r] = _mm256_add_epi32(acc0[r], _mm256_madd_epi16(av, w0));
                        acc1[r] = _mm256_add_epi32(acc1[r], _mm256_madd_epi16(av, w1));
                    }
                }
                let s = _mm256_mul_ps(g, _mm256_loadu_ps(scale.as_ptr().add(grp)));
                for r in 0..len {
                    let sum = _mm256_permute4x64_epi64::<0xD8>(_mm256_hadd_epi32(acc0[r], acc1[r]));
                    let y = out.as_mut_ptr().add((base + r) * N + grp);
                    _mm256_storeu_ps(
                        y,
                        _mm256_fmadd_ps(s, _mm256_cvtepi32_ps(sum), _mm256_loadu_ps(y)),
                    );
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx2,fma")]
unsafe fn narrow(x: &[f32], step: usize, w: &[f32], out: &mut [f32], n: usize) {
    use std::arch::x86_64::*;
    // SAFETY: dot checks the tile spans. Each half tile uses two 8-lane
    // unaligned vectors, and the last group only touches the remaining rows.
    unsafe {
        for base in (0..n).step_by(4) {
            let len = (n - base).min(4);
            for half in [0, 16] {
                let mut a = [_mm256_setzero_ps(); 4];
                let mut b = a;
                for r in 0..len {
                    let p = out.as_ptr().add((base + r) * N + half);
                    a[r] = _mm256_loadu_ps(p);
                    b[r] = _mm256_loadu_ps(p.add(8));
                }
                for i in 0..w.len() / N {
                    let p = w.as_ptr().add(i * N + half);
                    let u = _mm256_loadu_ps(p);
                    let v = _mm256_loadu_ps(p.add(8));
                    for r in 0..len {
                        let value = _mm256_set1_ps(*x.get_unchecked((base + r) * step + i));
                        a[r] = _mm256_fmadd_ps(value, u, a[r]);
                        b[r] = _mm256_fmadd_ps(value, v, b[r]);
                    }
                }
                for r in 0..len {
                    let p = out.as_mut_ptr().add((base + r) * N + half);
                    _mm256_storeu_ps(p, a[r]);
                    _mm256_storeu_ps(p.add(8), b[r]);
                }
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
unsafe fn max_abs_neon(x: &[f32]) -> f32 {
    use std::arch::aarch64::*;
    let mut mx = vdupq_n_f32(0.0);
    let mut i = 0;
    let len = x.len();
    unsafe {
        let p = x.as_ptr();
        while i + 4 <= len {
            mx = vmaxq_f32(mx, vabsq_f32(vld1q_f32(p.add(i))));
            i += 4;
        }
        let mut best = vmaxvq_f32(mx);
        while i < len {
            best = best.max(x[i].abs());
            i += 1;
        }
        best
    }
}

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
unsafe fn dot_neon(x: &[f32], step: usize, w: &[f32], out: &mut [f32], n: usize) {
    use std::arch::aarch64::*;
    let cols = w.len() / N;
    unsafe {
        for base in (0..n).step_by(4) {
            let len = (n - base).min(4);
            for grp in (0..N).step_by(8) {
                let mut a0 = [vdupq_n_f32(0.0); 4];
                let mut a1 = [vdupq_n_f32(0.0); 4];
                for r in 0..len {
                    let p = out.as_ptr().add((base + r) * N + grp);
                    a0[r] = vld1q_f32(p);
                    a1[r] = vld1q_f32(p.add(4));
                }
                for i in 0..cols {
                    let p = w.as_ptr().add(i * N + grp);
                    let w0 = vld1q_f32(p);
                    let w1 = vld1q_f32(p.add(4));
                    for r in 0..len {
                        let s = *x.get_unchecked((base + r) * step + i);
                        a0[r] = vfmaq_n_f32(a0[r], w0, s);
                        a1[r] = vfmaq_n_f32(a1[r], w1, s);
                    }
                }
                for r in 0..len {
                    let p = out.as_mut_ptr().add((base + r) * N + grp);
                    vst1q_f32(p, a0[r]);
                    vst1q_f32(p.add(4), a1[r]);
                }
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
#[target_feature(enable = "dotprod")]
unsafe fn quant_neon_dotprod(
    x: &[u32],
    step: usize,
    w: &[u32],
    out: &mut [f32],
    n: usize,
    gain: f32,
    scale: &[f32],
) {
    use std::arch::aarch64::*;
    let cols = w.len() / N;
    unsafe {
        let g = vdupq_n_f32(gain);
        for base in (0..n).step_by(4) {
            let len = (n - base).min(4);
            for grp in (0..N).step_by(8) {
                let mut acc0 = [vdupq_n_s32(0); 4];
                let mut acc1 = [vdupq_n_s32(0); 4];
                for i in 0..cols {
                    let wp = w.as_ptr().add(i * N + grp).cast::<i8>();
                    let w0 = vld1q_s8(wp);
                    let w1 = vld1q_s8(wp.add(16));
                    for r in 0..len {
                        let signed = (*x.get_unchecked((base + r) * step + i) ^ 0x8080_8080) as i32;
                        let av = vreinterpretq_s8_s32(vdupq_n_s32(signed));
                        acc0[r] = vdotq_s32(acc0[r], av, w0);
                        acc1[r] = vdotq_s32(acc1[r], av, w1);
                    }
                }
                let s0 = vmulq_f32(g, vld1q_f32(scale.as_ptr().add(grp)));
                let s1 = vmulq_f32(g, vld1q_f32(scale.as_ptr().add(grp + 4)));
                for r in 0..len {
                    let p = out.as_mut_ptr().add((base + r) * N + grp);
                    vst1q_f32(p, vfmaq_f32(vld1q_f32(p), s0, vcvtq_f32_s32(acc0[r])));
                    vst1q_f32(
                        p.add(4),
                        vfmaq_f32(vld1q_f32(p.add(4)), s1, vcvtq_f32_s32(acc1[r])),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[allow(unsafe_code)]
    fn strided_tiles_match_scalar_including_tail() {
        let w: Vec<_> = (0..N * 27).map(|i| (i % 17) as f32 - 8.).collect();
        let x: Vec<_> = (0..M * 41).map(|i| (i % 7) as f32 - 3.).collect();
        for n in 1..=M {
            let mut expected = vec![4.; n * N];
            for r in 0..n {
                for j in 0..N {
                    for i in 0..27 {
                        expected[r * N + j] += w[i * N + j] * x[r * 41 + i];
                    }
                }
            }
            let mut y = vec![4.; n * N];
            dot(&x, 41, &w, &mut y, n);
            assert_eq!(expected, y);
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                y.fill(4.);
                // SAFETY: the same full tile bounds as in dot are used here.
                unsafe { narrow(&x, 41, &w, &mut y, n) };
                assert_eq!(expected, y);
            }
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx512f") {
                y.fill(4.);
                // SAFETY: same full tile bounds as in dot.
                unsafe { wide(&x, 41, &w, &mut y, n) };
                assert_eq!(expected, y);
            }
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn simd_quantize_and_max_abs_match_scalar() {
        let src: Vec<f32> = (0..37 * 4)
            .map(|i| ((i * 37) % 500 - 250) as f32 * 0.75)
            .collect();
        let expected_max = src.iter().map(|v| v.abs()).fold(0f32, f32::max);
        assert_eq!(max_abs_chunk(&src), expected_max);
        let fac = 127.0 / expected_max;
        let mut expected = vec![0u32; 37];
        quantize_u8_pack_scalar(&src, fac, &mut expected);
        let mut got = vec![0u32; 37];
        quantize_u8_pack_chunk(&src, fac, &mut got);
        assert_eq!(expected, got);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            let mut got_avx2 = vec![0u32; 37];
            // SAFETY: lengths match and avx2 detected.
            unsafe { quantize_u8_pack_avx2(&src, fac, &mut got_avx2) };
            assert_eq!(expected, got_avx2);
            // SAFETY: avx2 detected.
            assert_eq!(unsafe { max_abs_avx2(&src) }, expected_max);
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn quantized_dilated_conv_preserves_edges_and_zero() {
        let kernel = textflow_neural::speech::kokoro_kernel();
        if !textflow_neural::speech::kokoro_vocoder_w8a8(kernel) {
            return;
        }
        let rows = N * 2;
        let cols = rows * 3;
        let mut raw = 1f32.to_le_bytes().repeat(rows);
        raw.extend((0..rows * cols).map(|i| ((i % 23) as i8 - 11) as u8));
        let reference = Filter::pack(rows, cols, Source::Raw(&raw, true));
        let packed = Filter::vnni(rows, cols, &raw);
        let mut x = Mat::zeros(29, rows);
        for silent in [true, false] {
            if !silent {
                for (i, a) in x.v.iter_mut().enumerate() {
                    *a = (i % 255) as f32 - 127.;
                }
            }
            for stride in [1, 2] {
                let eval = |f: &Filter| {
                    f.apply(&x, 3, stride, 3, 29_usize.div_ceil(stride), &vec![7.; rows])
                        .v
                };
                assert_eq!(eval(&reference), eval(&packed));
            }
        }

        // Cross-check quant_avx2 directly against quant_avx512 and exact i32 reference.
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            let mut active = vec![0u32; M * 16];
            for (i, v) in active.iter_mut().enumerate() {
                let bytes = [
                    (((i * 13) % 255) as u8).clamp(1, 255),
                    (((i * 29 + 7) % 255) as u8).clamp(1, 255),
                    (((i * 43 + 3) % 255) as u8).clamp(1, 255),
                    (((i * 61 + 11) % 255) as u8).clamp(1, 255),
                ];
                *v = u32::from_le_bytes(bytes);
            }
            let mut w = vec![0u32; N * 16];
            let mut fix = vec![0i32; N];
            for col in 0..N {
                for i in 0..16 {
                    let b = [
                        ((col * 7 + i * 3) % 255) as i16 - 128,
                        ((col * 11 + i * 5) % 255) as i16 - 128,
                        ((col * 17 + i * 9) % 255) as i16 - 128,
                        ((col * 23 + i * 13) % 255) as i16 - 128,
                    ]
                    .map(|q| q as i8);
                    w[i * N + col] = u32::from_le_bytes(b.map(|q| q as u8));
                    fix[col] -= 128 * b.iter().map(|&q| i32::from(q)).sum::<i32>();
                }
            }
            let scale: Vec<f32> = (0..N).map(|i| 0.01 * (i + 1) as f32).collect();
            for n in 1..=M {
                let mut ref_out = vec![3.5f32; n * N];
                for r in 0..n {
                    for col in 0..N {
                        let mut acc = 0i32;
                        for i in 0..16 {
                            let ab = active[r * 16 + i].to_le_bytes();
                            let wb = w[i * N + col].to_le_bytes();
                            for lane in 0..4 {
                                acc +=
                                    i32::from((ab[lane] ^ 128) as i8) * i32::from(wb[lane] as i8);
                            }
                        }
                        ref_out[r * N + col] =
                            (0.25 * scale[col]).mul_add(acc as f32, ref_out[r * N + col]);
                    }
                }
                let mut avx2_out = vec![3.5f32; n * N];
                // SAFETY: bounds match and avx2+fma detected.
                unsafe { quant_avx2(&active, 16, &w, &mut avx2_out, n, 0.25, &scale) };
                assert_eq!(ref_out, avx2_out, "quant_avx2 mismatch at n={n}");
                if is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512vnni") {
                    let mut v_out = vec![3.5f32; n * N];
                    // SAFETY: bounds match and avx512f+avx512vnni detected.
                    unsafe { quant_avx512(&active, 16, &w, &mut v_out, n, 0.25, &scale, &fix) };
                    assert_eq!(ref_out, v_out, "quant_avx512 mismatch at n={n}");
                }
            }
        }
    }
}
