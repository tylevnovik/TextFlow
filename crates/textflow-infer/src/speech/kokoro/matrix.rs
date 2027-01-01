//! Time-major activations and output-blocked filters. A convolution uses
//! contiguous runs of input frames without a whole-utterance im2col buffer.
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::collections::HashMap;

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
    pub fn read(mut b: &[u8]) -> Result<Self> {
        ensure!(b.starts_with(b"TFK1"), "Kokoro 权重格式错误");
        b = &b[4..];
        let mut arrays = HashMap::new();
        let mut pending = Vec::new();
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
                        pending.push((key, rows * stride, 2 * c, Source::Owned(w)));
                    } else {
                        arrays.insert(key, w);
                    }
                } else {
                    pending.push((key, rows, cols, Source::Raw(x, quant)));
                }
            } else {
                arrays.insert(key, floats(x));
            }
        }
        let filters = pending
            .into_par_iter()
            .map(|(name, r, c, src)| {
                if let Source::Raw(bytes, true) = &src
                    && name.starts_with("decoder/generator/")
                    && name.contains("/convs")
                    && textflow_neural::speech::kokoro_kernel() == "avx512vnni"
                {
                    return (name, Filter::vnni(r, c, bytes));
                }
                (name, Filter::pack(r, c, src))
            })
            .collect();
        Ok(Self { arrays, filters })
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
    pub fn conv(&self, key: &str, x: &Mat, d: usize, s: usize) -> Mat {
        let w = self.f(&format!("{key}.w"));
        let k = w.cols / x.c;
        let pad = if s == 1 {
            k / 2 * d
        } else if k == 12 {
            3
        } else {
            1
        };
        w.apply(
            x,
            d,
            s,
            pad,
            (x.t() + 2 * pad - 1 - (k - 1) * d) / s + 1,
            self.arrays
                .get(&format!("{key}.b"))
                .map_or(&[], Vec::as_slice),
        )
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
        let c = self.rows;
        assert!(self.cols.is_multiple_of(x.c));
        let k = self.cols / x.c;
        let mut y = Mat::zeros(t, c);
        #[cfg(target_arch = "x86_64")]
        let mut gain = 1.;
        #[cfg(target_arch = "x86_64")]
        let short = if self.packed8.is_empty() {
            vec![]
        } else {
            assert_eq!(x.c, self.rows);
            gain =
                x.v.par_chunks(4096)
                    .map(|ch| ch.iter().map(|v| v.abs()).fold(0f32, f32::max))
                    .reduce(|| 0., f32::max)
                    .max(1e-8)
                    / 127.;
            let fac = 1. / gain;
            let mut packed = vec![0; x.v.len() / 4];
            packed
                .par_chunks_mut(4096)
                .zip(x.v.par_chunks(4096 * 4))
                .for_each(|(dest, src)| {
                    for (o, v) in dest.iter_mut().zip(src.as_chunks::<4>().0) {
                        // Adding 1.5 * 2^23 rounds [-127,127] to integer mantissa
                        // units. Flip the low byte sign bit for the unsigned operand.
                        *o = u32::from_le_bytes(
                            v.map(|f| ((f * fac + 12_582_912.).to_bits() as u8) ^ 128),
                        )
                    }
                });
            packed
        };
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
                        if off >= x.t() {
                            continue;
                        }
                        let count = (len - skip).min((x.t() - off).div_ceil(s));
                        let input = &x.v[off * x.c..];

                        #[cfg(target_arch = "x86_64")]
                        if !short.is_empty() {
                            let st = (b * self.cols + j * x.c) * N / 4;
                            let slice = &self.packed8[st..st + x.c * N / 4];
                            let active = &short[off * x.c / 4..];
                            let step = x.c * s / 4;
                            let out = &mut scratch[skip * N..];
                            assert!(
                                count > 0
                                    && count <= M
                                    && out.len() >= count * N
                                    && active.len() >= (count - 1) * step + x.c / 4
                            );
                            let scale = &self.scales[col..col + N];
                            let fix = &self.fix[j * c + col..j * c + col + N];
                            // SAFETY: only the VNNI dispatch packs this format. Slices
                            // bound both 16-lane loads. The check above bounds every
                            // strided read, and all count * N scratch stores.
                            #[allow(unsafe_code)]
                            unsafe {
                                if count == M {
                                    quant::<true>(
                                        active,
                                        step,
                                        slice,
                                        out,
                                        count,
                                        gain,
                                        (scale, fix),
                                    )
                                } else {
                                    quant::<false>(
                                        active,
                                        step,
                                        slice,
                                        out,
                                        count,
                                        gain,
                                        (scale, fix),
                                    )
                                }
                            };
                            continue;
                        }
                        let base = (b * self.cols + j * x.c) * N;
                        dot(
                            input,
                            x.c * s,
                            &self.data[base..base + x.c * N],
                            &mut scratch[skip * N..],
                            count,
                        );
                    }
                    for (r, row) in chunk.chunks_exact_mut(c).enumerate() {
                        row[col..col + nc].copy_from_slice(&scratch[r * N..r * N + nc]);
                    }
                }
            }
        };
        if t <= block || t * self.cols * c < 180_000 {
            y.v.chunks_mut(block * c).enumerate().for_each(run);
        } else {
            y.v.par_chunks_mut(block * c).enumerate().for_each(run);
        }
        y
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
        for (v, r) in self.v.iter_mut().zip(&rhs.v) {
            *v += r;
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
#[allow(unsafe_code)]
#[target_feature(enable = "avx512f")]
unsafe fn wide(x: &[f32], step: usize, w: &[f32], out: &mut [f32], n: usize) {
    use std::arch::x86_64::*;
    // SAFETY: dot verified the whole tile and hardware support. No aligned access.
    unsafe {
        if n == M {
            let mut a = [_mm512_setzero_ps(); M];
            let mut b = a;
            for r in 0..M {
                a[r] = _mm512_loadu_ps(out.as_ptr().add(r * N));
                b[r] = _mm512_loadu_ps(out.as_ptr().add(r * N + 16));
            }
            for i in 0..w.len() / N {
                let u = _mm512_loadu_ps(w.as_ptr().add(i * N));
                let v = _mm512_loadu_ps(w.as_ptr().add(i * N + 16));
                for r in 0..M {
                    let p = _mm512_set1_ps(*x.get_unchecked(r * step + i));
                    a[r] = _mm512_fmadd_ps(p, u, a[r]);
                    b[r] = _mm512_fmadd_ps(p, v, b[r]);
                }
            }
            for r in 0..M {
                _mm512_storeu_ps(out.as_mut_ptr().add(r * N), a[r]);
                _mm512_storeu_ps(out.as_mut_ptr().add(r * N + 16), b[r]);
            }
        } else {
            for r in 0..n {
                let o = out.as_mut_ptr().add(r * N);
                let mut a = _mm512_loadu_ps(o);
                let mut b = _mm512_loadu_ps(o.add(16));
                for i in 0..w.len() / N {
                    let p = _mm512_set1_ps(*x.get_unchecked(r * step + i));
                    a = _mm512_fmadd_ps(p, _mm512_loadu_ps(w.as_ptr().add(i * N)), a);
                    b = _mm512_fmadd_ps(p, _mm512_loadu_ps(w.as_ptr().add(i * N + 16)), b);
                }
                _mm512_storeu_ps(o, a);
                _mm512_storeu_ps(o.add(16), b);
            }
        }
    }
}
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
#[target_feature(enable = "avx512vnni")]
unsafe fn quant<const FULL: bool>(
    x: &[u32],
    step: usize,
    w: &[u32],
    out: &mut [f32],
    n: usize,
    gain: f32,
    (scale, fix): (&[f32], &[i32]),
) {
    use std::arch::x86_64::*;
    let n = if FULL { M } else { n };
    // SAFETY: Filter::apply verifies the input, output and weight tile spans.
    unsafe {
        let mut a = [_mm512_loadu_si512(fix.as_ptr().cast()); M];
        let mut b = [_mm512_loadu_si512(fix.as_ptr().add(16).cast()); M];
        for i in 0..w.len() / N {
            let u = _mm512_loadu_si512(w.as_ptr().add(i * N).cast());
            let v = _mm512_loadu_si512(w.as_ptr().add(i * N + 16).cast());
            for r in 0..M {
                if FULL || r < n {
                    let p = _mm512_set1_epi32(*x.get_unchecked(r * step + i) as i32);
                    a[r] = _mm512_dpbusd_epi32(a[r], p, u);
                    b[r] = _mm512_dpbusd_epi32(b[r], p, v);
                }
            }
        }
        let g = _mm512_set1_ps(gain);
        let s = _mm512_mul_ps(g, _mm512_loadu_ps(scale.as_ptr()));
        let t = _mm512_mul_ps(g, _mm512_loadu_ps(scale.as_ptr().add(16)));
        for r in 0..n {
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
        }
    }
    #[test]
    fn quantized_dilated_conv_preserves_edges_and_zero() {
        if textflow_neural::speech::kokoro_kernel() != "avx512vnni" {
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
    }
}
