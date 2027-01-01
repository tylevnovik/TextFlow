//! Prepacked encoder projections. ONNX weights arrive as [output, input].
//! Token-local activation ranges make the integer result independent of the
//! other sentences in a batch, including after the attention mask is removed.
use super::weights::Matrix;
use anyhow::{Result, ensure};
use rayon::prelude::*;
use rten_gemm::{
    BiasVector, GemmExecutor as Gemm, GemmInputA as A, GemmInputB as B, GemmOptions, PackedBMatrix,
    QuantParams,
};
use rten_simd::{SimdOp, SimdUnaryOp};
use rten_tensor::Matrix as View;
use rten_vecmath::{Gelu, MinMax};

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod avx2_f32;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod avx2_i8;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod avx512_f32;
#[cfg(target_arch = "aarch64")]
mod neon;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod vnni;

#[cfg(test)]
mod tests;

// BGE M3 has the widest FFN. These limits also bound every i32 dot product,
// including the zero-point correction, to at most 4096 * 255 * 128 in magnitude.
const MAX_WIDTH: usize = 4096;
const MAX_ROWS: usize = 32_768;

/// Reusable per-lane quantization buffer to avoid per-projection allocations.
#[derive(Default)]
pub(super) struct QuantBuf {
    pub(super) codes: Vec<u8>,
    pub(super) zeros: Vec<u8>,
    pub(super) scales: Vec<f32>,
    dots: Vec<i32>,
    split_hi: Vec<u8>,
    split_zeros: Vec<u8>,
}

impl QuantBuf {
    pub(super) fn prepare(&mut self, rows: usize, width: usize) {
        let total = rows * width;
        if self.codes.len() < total {
            self.codes.resize(total, 0);
        }
        self.codes.truncate(total);
        if self.zeros.len() < rows {
            self.zeros.resize(rows, 0);
        }
        self.zeros.truncate(rows);
        if self.scales.len() < rows {
            self.scales.resize(rows, 0.0);
        }
        self.scales.truncate(rows);
    }

    pub(super) fn fill(&mut self, x: &[f32], input: usize, parallel: bool) -> Result<()> {
        let rows = x.len() / input;
        ensure!(
            (1..=MAX_ROWS).contains(&rows) && x.len().is_multiple_of(input),
            "投影层输入形状不正确"
        );
        self.prepare(rows, input);
        #[cfg(target_arch = "x86_64")]
        if let Some(res) = super::simd_avx512::try_quantize_rows(
            x,
            input,
            &mut self.codes,
            &mut self.zeros,
            &mut self.scales,
            parallel,
        ) {
            return res;
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = parallel;
        for (((row, dest), z), s) in x
            .chunks_exact(input)
            .zip(self.codes.chunks_exact_mut(input))
            .zip(self.zeros.iter_mut())
            .zip(self.scales.iter_mut())
        {
            let (zero, scale) = QuantizeToken { row, dest }.dispatch()?;
            *z = zero;
            *s = scale;
        }
        Ok(())
    }
}

pub(super) struct Linear {
    input: usize,
    bias: Vec<f32>,
    kernel: Kernel,
}

// Packed matrices are Send but RTen's executor is only Sync. Each thread
// selects the same native kernel once, without transferring the executor.
// A 1-thread Rayon pool prevents `rten-gemm` from spawning nested work when
// the caller explicitly asks for serial execution (`!parallel`).
thread_local! {
    static FP32: Gemm = Gemm::new();
    static INT8: Gemm<u8, i8, i32> = Gemm::new();
    pub(super) static SERIAL_RAYON: rayon::ThreadPool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("serial rayon pool");
}

pub(super) fn run_serial_if_needed<R: Send>(parallel: bool, f: impl FnOnce() -> R + Send) -> R {
    if !parallel && rayon::current_num_threads() > 1 {
        SERIAL_RAYON.with(|pool| pool.install(f))
    } else {
        f()
    }
}

enum Kernel {
    Float(PackedBMatrix<f32>),
    #[cfg(target_arch = "x86_64")]
    Avx512F32(avx512_f32::Packed),
    #[cfg(target_arch = "x86_64")]
    Avx2F32(avx2_f32::Packed),
    #[cfg(target_arch = "aarch64")]
    NeonF32(neon::PackedF32),
    Integer(Portable),
    #[cfg(target_arch = "x86_64")]
    Vnni(vnni::Packed),
    #[cfg(target_arch = "x86_64")]
    AvxVnni(avx2_i8::PackedVnni),
    #[cfg(target_arch = "x86_64")]
    Avx2I8(avx2_i8::PackedAvx2),
    #[cfg(target_arch = "aarch64")]
    NeonI8(neon::PackedI8),
}

impl Linear {
    pub(super) fn new(
        input: usize,
        weights: Matrix,
        bias: Vec<f32>,
        quantize: bool,
    ) -> Result<Self> {
        let output = bias.len();
        ensure!(
            (1..=MAX_WIDTH).contains(&input) && (1..=MAX_WIDTH).contains(&output),
            "投影层尺寸超出支持范围"
        );
        ensure!(finite(&bias), "投影层偏置含非有限数值");
        let len = input * output;
        let kernel = match weights {
            Matrix::F32(data) => {
                ensure!(data.len() == len && finite(&data), "浮点投影权重无效");
                if quantize {
                    let (codes, scales) = quantize_rows(input, &data);
                    Kernel::integer(input, &codes, scales)?
                } else {
                    Kernel::float(input, &data, output)
                }
            }
            Matrix::I8 { codes, scales } => {
                ensure!(
                    codes.len() == len
                        && scales.len() == output
                        && scales.iter().all(|s| s.is_finite() && *s > 0.),
                    "量化投影权重或缩放因子无效"
                );
                if quantize {
                    Kernel::integer(input, &codes, scales)?
                } else {
                    // Very narrow classifier heads can retain FP32 activations.
                    let mut data = Vec::with_capacity(len);
                    for (row, scale) in codes.chunks_exact(input).zip(scales) {
                        data.extend(row.iter().map(|&c| f32::from(c) * scale));
                    }
                    ensure!(finite(&data), "还原投影权重时数值溢出");
                    Kernel::float(input, &data, output)
                }
            }
        };
        Ok(Self {
            input,
            bias,
            kernel,
        })
    }

    pub(super) fn kernel_name(&self) -> &'static str {
        match &self.kernel {
            Kernel::Float(..) => "rten-f32",
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx512F32(..) => "avx512f",
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2F32(..) => "avx2fma",
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonF32(..) => "neonf32",
            Kernel::Integer(k) if k.split => "rten-i8-split",
            Kernel::Integer(_) => "rten-i8",
            #[cfg(target_arch = "x86_64")]
            Kernel::Vnni(_) => "avx512vnni",
            #[cfg(target_arch = "x86_64")]
            Kernel::AvxVnni(_) => "avxvnni",
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2I8(_) => "avx2i8",
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonI8(k) if k.is_dotprod() => "neondot",
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonI8(_) => "neoni8",
        }
    }

    pub(super) fn is_vnni(&self) -> bool {
        #[cfg(target_arch = "x86_64")]
        {
            matches!(
                self.kernel,
                Kernel::Vnni(_) | Kernel::AvxVnni(_) | Kernel::Avx2I8(_)
            )
        }
        #[cfg(target_arch = "aarch64")]
        {
            matches!(self.kernel, Kernel::NeonI8(_))
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            false
        }
    }

    pub(super) fn input_width(&self) -> usize {
        self.input
    }

    pub(super) fn output_width(&self) -> usize {
        self.bias.len()
    }

    #[cfg(test)]
    pub(super) fn run(&self, x: &[f32]) -> Result<Vec<f32>> {
        let rows = x.len() / self.input;
        ensure!(rows <= MAX_ROWS, "投影层输入行数超出范围");
        let mut result = vec![0.; rows * self.bias.len()];
        self.run_into(x, &mut result)?;
        Ok(result)
    }

    /// All kernels overwrite the entire destination (beta = 0). It can hold
    /// arbitrary values left by a previous layer or a different sentence.
    #[cfg(test)]
    pub(super) fn run_into(&self, x: &[f32], result: &mut [f32]) -> Result<()> {
        let mut q = QuantBuf::default();
        self.run_into_with_scratch(x, &mut q, result, true)
    }

    pub(super) fn run_into_with_scratch(
        &self,
        x: &[f32],
        q: &mut QuantBuf,
        result: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        let rows = x.len() / self.input;
        ensure!(
            (1..=MAX_ROWS).contains(&rows)
                && x.len().is_multiple_of(self.input)
                && result.len() == rows * self.bias.len(),
            "投影层输入形状不正确"
        );
        match &self.kernel {
            Kernel::Float(packed) => {
                ensure!(finite(x), "投影层输入含非有限数值");
                let input = self.input;
                let bias = &self.bias;
                run_serial_if_needed(parallel, || {
                    FP32.with(|exec| {
                        exec.gemm(
                            result,
                            A::Unpacked(View::from_data([rows, input], x)),
                            B::Packed(packed),
                            GemmOptions {
                                bias: Some(BiasVector::Row(bias)),
                                ..Default::default()
                            },
                        )
                    })
                })?;
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx512F32(k) => {
                k.run_into(x, &self.bias, result, parallel)?;
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2F32(k) => {
                k.run_into(x, &self.bias, result, parallel)?;
            }
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonF32(k) => {
                k.run_into(x, &self.bias, result, parallel)?;
            }
            Kernel::Integer(k) => {
                q.fill(x, self.input, parallel)?;
                k.run(q, &self.bias, result, parallel)?;
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Vnni(k) => {
                q.fill(x, self.input, parallel)?;
                k.run(q, &self.bias, result, parallel);
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::AvxVnni(k) => {
                q.fill(x, self.input, parallel)?;
                k.run(q, &self.bias, result, parallel);
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2I8(k) => {
                q.fill(x, self.input, parallel)?;
                k.run(q, &self.bias, result, parallel);
            }
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonI8(k) => {
                q.fill(x, self.input, parallel)?;
                k.run(q, &self.bias, result, parallel);
            }
        }
        Ok(())
    }

    /// Execute an integer projection using a `QuantBuf` already populated by
    /// a fused upstream LayerNorm or GELU epilogue.
    pub(super) fn run_prequantized(
        &self,
        q: &QuantBuf,
        result: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        let rows = q.zeros.len();
        ensure!(
            (1..=MAX_ROWS).contains(&rows)
                && q.codes.len() == rows * self.input
                && result.len() == rows * self.bias.len(),
            "投影层量化输入形状不正确"
        );
        match &self.kernel {
            #[cfg(target_arch = "x86_64")]
            Kernel::Vnni(k) => {
                k.run(q, &self.bias, result, parallel);
                Ok(())
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::AvxVnni(k) => {
                k.run(q, &self.bias, result, parallel);
                Ok(())
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2I8(k) => {
                k.run(q, &self.bias, result, parallel);
                Ok(())
            }
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonI8(k) => {
                k.run(q, &self.bias, result, parallel);
                Ok(())
            }
            Kernel::Integer(k) => {
                if !k.split {
                    let mut scratch = QuantBuf::default();
                    return k.run_borrowed(
                        &q.codes,
                        &q.zeros,
                        &q.scales,
                        &mut scratch.dots,
                        &self.bias,
                        result,
                        parallel,
                    );
                }
                // Portable split modifies codes in place, so copy only when splitting.
                let mut tmp = QuantBuf {
                    codes: q.codes.clone(),
                    zeros: q.zeros.clone(),
                    scales: q.scales.clone(),
                    ..QuantBuf::default()
                };
                k.run(&mut tmp, &self.bias, result, parallel)
            }
            _ => anyhow::bail!("浮点线性层不支持预量化输入"),
        }
    }

    /// Fused FFN up-projection + GELU. On VNNI, also tracks exact `(pos, neg)`
    /// ranges inside the epilogue and runs single-pass quantization into `q_out`
    /// so the subsequent down-projection consumes `q_out` with zero re-scans.
    /// Returns `true` when `q_out` was populated for `down.run_prequantized`.
    pub(super) fn run_ffn_up_gelu(
        &self,
        x_f32: &[f32],
        q_in: Option<&QuantBuf>,
        q_tmp: &mut QuantBuf,
        ff_out: &mut [f32],
        q_out: &mut QuantBuf,
        parallel: bool,
    ) -> Result<bool> {
        let rows = x_f32.len() / self.input;
        let width = self.bias.len();
        ensure!(
            (1..=MAX_ROWS).contains(&rows)
                && x_f32.len().is_multiple_of(self.input)
                && ff_out.len() == rows * width,
            "前馈层输入形状不正确"
        );
        match &self.kernel {
            #[cfg(target_arch = "x86_64")]
            Kernel::Vnni(k) => {
                let q = if let Some(pre) = q_in {
                    pre
                } else {
                    q_tmp.fill(x_f32, self.input, parallel)?;
                    &*q_tmp
                };
                k.run_gelu_quantize(q, &self.bias, ff_out, q_out, parallel)?;
                Ok(true)
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::AvxVnni(k) => {
                let q = if let Some(pre) = q_in {
                    pre
                } else {
                    q_tmp.fill(x_f32, self.input, parallel)?;
                    &*q_tmp
                };
                k.run(q, &self.bias, ff_out, parallel);
                apply_gelu(ff_out, parallel);
                q_out.fill(ff_out, width, parallel)?;
                Ok(true)
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2I8(k) => {
                let q = if let Some(pre) = q_in {
                    pre
                } else {
                    q_tmp.fill(x_f32, self.input, parallel)?;
                    &*q_tmp
                };
                k.run(q, &self.bias, ff_out, parallel);
                apply_gelu(ff_out, parallel);
                q_out.fill(ff_out, width, parallel)?;
                Ok(true)
            }
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonI8(k) => {
                let q = if let Some(pre) = q_in {
                    pre
                } else {
                    q_tmp.fill(x_f32, self.input, parallel)?;
                    &*q_tmp
                };
                k.run(q, &self.bias, ff_out, parallel);
                apply_gelu(ff_out, parallel);
                q_out.fill(ff_out, width, parallel)?;
                Ok(true)
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx512F32(k) => {
                k.run_into_gelu(x_f32, &self.bias, ff_out, parallel)?;
                Ok(false)
            }
            #[cfg(target_arch = "x86_64")]
            Kernel::Avx2F32(k) => {
                k.run_into_gelu(x_f32, &self.bias, ff_out, parallel)?;
                Ok(false)
            }
            #[cfg(target_arch = "aarch64")]
            Kernel::NeonF32(k) => {
                k.run_into_gelu(x_f32, &self.bias, ff_out, parallel)?;
                Ok(false)
            }
            Kernel::Float(packed) => {
                ensure!(finite(x_f32), "投影层输入含非有限数值");
                let input = self.input;
                let bias = &self.bias;
                run_serial_if_needed(parallel, || {
                    FP32.with(|exec| {
                        exec.gemm(
                            ff_out,
                            A::Unpacked(View::from_data([rows, input], x_f32)),
                            B::Packed(packed),
                            GemmOptions {
                                bias: Some(BiasVector::Row(bias)),
                                ..Default::default()
                            },
                        )
                    })
                })?;
                apply_gelu(ff_out, parallel);
                Ok(false)
            }
            Kernel::Integer(k) => {
                q_tmp.fill(x_f32, self.input, parallel)?;
                k.run(q_tmp, &self.bias, ff_out, parallel)?;
                apply_gelu(ff_out, parallel);
                Ok(false)
            }
        }
    }
}

pub(super) fn apply_gelu(data: &mut [f32], parallel: bool) {
    let apply = |chunk: &mut [f32]| {
        #[cfg(target_arch = "x86_64")]
        if super::simd_avx512::try_gelu_slice(chunk) {
            return;
        }
        Gelu {}.map_mut(chunk);
    };
    if parallel && data.len() > 32768 && rayon::current_num_threads() > 1 {
        data.par_chunks_mut(16384).for_each(apply);
    } else {
        apply(data);
    }
}

impl Kernel {
    fn float(input: usize, data: &[f32], output: usize) -> Self {
        #[cfg(target_arch = "x86_64")]
        if avx512_f32::Packed::supported(input, output) {
            return Self::Avx512F32(avx512_f32::Packed::new(input, data, output));
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_f32::Packed::supported(input, output) {
            return Self::Avx2F32(avx2_f32::Packed::new(input, data, output));
        }
        #[cfg(target_arch = "aarch64")]
        if neon::PackedF32::supported(input, output) {
            return Self::NeonF32(neon::PackedF32::new(input, data, output));
        }
        let exec: Gemm = Gemm::new();
        let w = View::from_data([output, input], data);
        let packed = exec.prepack_b(w.transposed());
        Self::Float(packed)
    }

    fn integer(input: usize, codes: &[i8], scales: Vec<f32>) -> Result<Self> {
        #[cfg(target_arch = "x86_64")]
        if vnni::Packed::supported(input, scales.len()) {
            return Ok(Self::Vnni(vnni::Packed::new(input, codes, scales)));
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_i8::PackedVnni::supported(input, scales.len()) {
            return Ok(Self::AvxVnni(avx2_i8::PackedVnni::new(
                input, codes, scales,
            )));
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_i8::PackedAvx2::supported(input, scales.len()) {
            return Ok(Self::Avx2I8(avx2_i8::PackedAvx2::new(
                input, codes, scales,
            )));
        }
        #[cfg(target_arch = "aarch64")]
        if neon::PackedI8::supported(input, scales.len()) {
            return Ok(Self::NeonI8(neon::PackedI8::new(input, codes, scales)));
        }
        Ok(Self::Integer(Portable::new(input, codes, scales)?))
    }
}

// Integer reduction also detects NaN values that SIMD min/max may ignore.
fn finite(x: &[f32]) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        if super::simd_avx512::avx512_base_supported() {
            return super::simd_avx512::finite_avx512(x);
        }
        if is_x86_feature_detected!("avx2") {
            return avx2_f32::finite_avx2(x);
        }
    }
    x.iter()
        .map(|v| v.to_bits() & 0x7fff_ffff)
        .max()
        .is_none_or(|m| m < f32::INFINITY.to_bits())
}

fn quantize_rows(input: usize, data: &[f32]) -> (Vec<i8>, Vec<f32>) {
    let mut scales = Vec::with_capacity(data.len() / input);
    let mut codes = vec![0; data.len()];
    #[cfg(target_arch = "x86_64")]
    let use_avx512 = super::simd_avx512::avx512_base_supported();
    for (row, dest) in data.chunks_exact(input).zip(codes.chunks_exact_mut(input)) {
        let (lo, hi) = MinMax::new(row).dispatch();
        let scale = (hi.max(-lo) / 127.).max(f32::MIN_POSITIVE);
        scales.push(scale);
        #[cfg(target_arch = "x86_64")]
        if use_avx512 {
            super::simd_avx512::quantize_weight_row(row, dest, scale);
            continue;
        }
        WeightCodes { row, dest, scale }.dispatch();
    }
    (codes, scales)
}

// Use division even on SIMD lanes. Multiplying by a rounded reciprocal can
// change the ties-to-even result for weights near a quantization boundary.
struct WeightCodes<'a> {
    row: &'a [f32],
    dest: &'a mut [i8],
    scale: f32,
}

impl SimdOp for WeightCodes<'_> {
    type Output = ();

    #[inline(always)]
    fn eval<I: rten_simd::Isa>(self, isa: I) {
        use rten_simd::Simd;
        use rten_simd::ops::{BitOps, FloatOps};
        let f = isa.f32();
        let scale = f.splat(self.scale);
        let mut src = self.row.chunks_exact(f.len());
        let mut dst = self.dest.chunks_exact_mut(f.len());
        for (a, b) in src.by_ref().zip(dst.by_ref()) {
            let codes = f.to_int_round(f.div(f.load(a), scale));
            for (v, code) in b.iter_mut().zip(codes.to_array().as_ref()) {
                *v = *code as i8;
            }
        }
        for (v, x) in dst.into_remainder().iter_mut().zip(src.remainder()) {
            *v = (*x / self.scale).round_ties_even() as i8;
        }
    }
}

// Quantize one activation row. The integer ranges include zero, detect
// non-finite values and avoid a second validation pass over the input.
struct QuantizeToken<'a> {
    row: &'a [f32],
    dest: &'a mut [u8],
}

impl SimdOp for QuantizeToken<'_> {
    type Output = Result<(u8, f32)>;

    #[inline(always)]
    fn eval<I: rten_simd::Isa>(self, isa: I) -> Self::Output {
        use rten_simd::Simd;
        use rten_simd::ops::{BitOps, FloatOps, NumOps};

        let f = isa.f32();
        let i = isa.i32();
        let sign = i.splat(i32::MIN);
        let mut pos = i.zero();
        let mut neg = i.zero();
        for chunk in self.row.chunks(f.len()) {
            let x = if chunk.len() == f.len() {
                f.load(chunk)
            } else {
                f.load_pad(chunk).0
            };
            let bits = x.reinterpret_cast();
            pos = i.max(pos, bits);
            neg = i.max(neg, i.xor(bits, sign));
        }
        let pos = f32::from_bits(pos.to_array().into_iter().max().unwrap() as u32);
        let neg = f32::from_bits(neg.to_array().into_iter().max().unwrap() as u32);
        ensure!(pos.is_finite() && neg.is_finite(), "投影层输入含非有限数值");
        let scale = ((pos + neg) / 255.).max(f32::MIN_POSITIVE);
        ensure!(scale.is_finite(), "投影层动态量化范围溢出");
        let z = (neg / scale).round_ties_even() as u8;

        let inverse = 1. / scale;
        let factor = f.splat(inverse);
        let zero = i.splat(i32::from(z));
        let max = i.splat(255);
        let mut src = self.row.chunks_exact(f.len());
        let mut dst = self.dest.chunks_exact_mut(f.len());
        for (a, b) in src.by_ref().zip(dst.by_ref()) {
            let rounded = f.to_int_round(f.mul(f.load(a), factor));
            let shifted = i.add(rounded, zero);
            let codes = i.max(i.zero(), i.min(max, shifted));
            for (v, code) in b.iter_mut().zip(codes.to_array().as_ref()) {
                *v = *code as u8;
            }
        }
        for (v, x) in dst.into_remainder().iter_mut().zip(src.remainder()) {
            let code = (x * inverse).round_ties_even() as i32 + i32::from(z);
            *v = code.clamp(0, 255) as u8;
        }
        Ok((z, scale))
    }
}

struct Portable {
    packed: PackedBMatrix<i8>,
    scales: Vec<f32>,
    split: bool,
}
impl Portable {
    fn new(input: usize, codes: &[i8], scales: Vec<f32>) -> Result<Self> {
        let exec: Gemm<u8, i8, i32> = Gemm::new();
        let split = exec.may_saturate() && codes.iter().any(|w| w.unsigned_abs() > 64);
        let w = View::from_data([scales.len(), input], codes);
        let packed = exec.prepack_b_quantized(
            w.transposed(),
            QuantParams {
                zero_point: &vec![0; scales.len()],
            },
        )?;
        Ok(Self {
            packed,
            scales,
            split,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_borrowed(
        &self,
        codes: &[u8],
        zeros: &[u8],
        scales: &[f32],
        dots: &mut Vec<i32>,
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        if dots.len() < out.len() {
            dots.resize(out.len(), 0);
        }
        let dots = &mut dots[..out.len()];
        let packed = &self.packed;
        run_serial_if_needed(parallel, || {
            INT8.with(|exec| {
                exec.gemm(
                    dots,
                    A::Unpacked(View::from_data([zeros.len(), packed.rows()], codes)),
                    B::Packed(packed),
                    GemmOptions {
                        beta: 0,
                        a_quant: Some(QuantParams { zero_point: zeros }),
                        ..Default::default()
                    },
                )
            })
        })?;
        let cols = bias.len();
        for ((row, dst), &s) in dots
            .chunks_exact(cols)
            .zip(out.chunks_exact_mut(cols))
            .zip(scales)
        {
            for j in 0..cols {
                dst[j] = (row[j] as f32 * s) * self.scales[j] + bias[j];
            }
        }
        Ok(())
    }

    fn run(&self, x: &mut QuantBuf, bias: &[f32], out: &mut [f32], parallel: bool) -> Result<()> {
        if !self.split {
            return self.run_borrowed(
                &x.codes,
                &x.zeros,
                &x.scales,
                &mut x.dots,
                bias,
                out,
                parallel,
            );
        }
        if x.dots.len() < out.len() {
            x.dots.resize(out.len(), 0);
        }
        let dots = &mut x.dots[..out.len()];
        if x.split_hi.len() < x.codes.len() {
            x.split_hi.resize(x.codes.len(), 0);
        }
        x.split_hi.truncate(x.codes.len());
        if x.split_zeros.len() < x.zeros.len() {
            x.split_zeros.resize(x.zeros.len(), 0);
        }
        x.split_zeros.truncate(x.zeros.len());
        for (dst, &src) in x.split_hi.iter_mut().zip(&x.codes) {
            *dst = src >> 7;
        }
        for (dst, &src) in x.split_zeros.iter_mut().zip(&x.zeros) {
            *dst = src >> 7;
        }
        let packed = &self.packed;
        let hi: &[u8] = &x.split_hi;
        let hz: &[u8] = &x.split_zeros;
        run_serial_if_needed(parallel, || {
            INT8.with(|exec| {
                exec.gemm(
                    dots,
                    A::Unpacked(View::from_data([hz.len(), packed.rows()], hi)),
                    B::Packed(packed),
                    GemmOptions {
                        beta: 0,
                        a_quant: Some(QuantParams { zero_point: hz }),
                        ..Default::default()
                    },
                )
            })
        })?;
        for d in dots.iter_mut() {
            *d *= 128;
        }
        for v in x.codes.iter_mut().chain(&mut x.zeros) {
            *v &= 127;
        }
        let lo: &[u8] = &x.codes;
        let lz: &[u8] = &x.zeros;
        run_serial_if_needed(parallel, || {
            INT8.with(|exec| {
                exec.gemm(
                    dots,
                    A::Unpacked(View::from_data([lz.len(), packed.rows()], lo)),
                    B::Packed(packed),
                    GemmOptions {
                        beta: 1,
                        a_quant: Some(QuantParams { zero_point: lz }),
                        ..Default::default()
                    },
                )
            })
        })?;
        let cols = bias.len();
        for ((row, dst), &s) in dots
            .chunks_exact(cols)
            .zip(out.chunks_exact_mut(cols))
            .zip(&x.scales)
        {
            for j in 0..cols {
                dst[j] = (row[j] as f32 * s) * self.scales[j] + bias[j];
            }
        }
        Ok(())
    }
}
