//! Shared AVX-512 primitives, 64-byte aligned buffers, and L1-resident fused
//! LayerNorm / quantization helpers for x86-64 Zen 4+ CPUs.
use anyhow::{Result, ensure};
use std::arch::x86_64::*;

#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub(super) struct Align64(pub [u8; 64]);

const ZERO_ALIGN64: Align64 = Align64([0u8; 64]);

pub(super) struct AlignedI8 {
    blocks: Vec<Align64>,
    len: usize,
}

impl AlignedI8 {
    pub(super) fn zeroed(len: usize) -> Self {
        let blocks = vec![ZERO_ALIGN64; len.div_ceil(64)];
        Self { blocks, len }
    }

    #[inline]
    pub(super) fn as_ptr(&self) -> *const i8 {
        self.blocks.as_ptr().cast()
    }

    #[inline]
    pub(super) fn as_mut_slice(&mut self) -> &mut [i8] {
        // SAFETY: Align64 is 64-byte aligned array of 64 u8s, identical layout
        // to 64 i8s. blocks holds at least self.len bytes.
        unsafe { std::slice::from_raw_parts_mut(self.blocks.as_mut_ptr().cast(), self.len) }
    }
}

pub(super) struct AlignedF32 {
    blocks: Vec<Align64>,
    len: usize,
}

impl AlignedF32 {
    pub(super) fn zeroed(len: usize) -> Self {
        let byte_len = len.checked_mul(4).expect("AlignedF32 size overflow");
        let blocks = vec![ZERO_ALIGN64; byte_len.div_ceil(64)];
        Self { blocks, len }
    }

    #[inline]
    pub(super) fn as_ptr(&self) -> *const f32 {
        self.blocks.as_ptr().cast()
    }

    #[inline]
    pub(super) fn as_mut_slice(&mut self) -> &mut [f32] {
        // SAFETY: Align64 is 64-byte aligned (divisible by align_of::<f32>())
        // and blocks holds at least self.len * 4 bytes.
        unsafe { std::slice::from_raw_parts_mut(self.blocks.as_mut_ptr().cast(), self.len) }
    }
}

#[inline]
pub(super) fn avx512_base_supported() -> bool {
    is_x86_feature_detected!("avx512f")
        && is_x86_feature_detected!("avx512bw")
        && is_x86_feature_detected!("avx512vl")
}

#[inline]
pub(super) fn avx512_bf16_supported() -> bool {
    avx512_base_supported() && is_x86_feature_detected!("avx512bf16")
}

/// Fast Cody-Waite expf on AVX-512 using hardware `vscalefps` (< 1e-6 rel error).
#[inline(always)]
#[target_feature(enable = "avx512f")]
pub(super) unsafe fn exp512_ps(x_orig: __m512) -> __m512 {
    let hi = _mm512_set1_ps(88.376_26_f32);
    let lo = _mm512_set1_ps(-87.336_55_f32);
    let x = _mm512_min_ps(_mm512_max_ps(x_orig, lo), hi);
    let log2e = _mm512_set1_ps(std::f32::consts::LOG2_E);
    let ln2_hi = _mm512_set1_ps(0.693_145_75_f32);
    let ln2_lo = _mm512_set1_ps(1.428_606_8e-6_f32);
    let z = _mm512_roundscale_ps(
        _mm512_mul_ps(x, log2e),
        _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC,
    );
    let r = _mm512_fnmadd_ps(z, ln2_lo, _mm512_fnmadd_ps(z, ln2_hi, x));
    let c6 = _mm512_set1_ps(1.388_888_9e-3_f32);
    let c5 = _mm512_set1_ps(8.333_333e-3_f32);
    let c4 = _mm512_set1_ps(4.166_666_8e-2_f32);
    let c3 = _mm512_set1_ps(1.666_666_7e-1_f32);
    let c2 = _mm512_set1_ps(0.5);
    let one = _mm512_set1_ps(1.0);
    let p = _mm512_fmadd_ps(c6, r, c5);
    let p = _mm512_fmadd_ps(p, r, c4);
    let p = _mm512_fmadd_ps(p, r, c3);
    let p = _mm512_fmadd_ps(p, r, c2);
    let p = _mm512_fmadd_ps(p, r, one);
    let p = _mm512_fmadd_ps(p, r, one);
    let res = _mm512_scalef_ps(p, z);
    // Flush underflowing lanes (including -inf masked attention scores) to exact 0.0
    // so downstream scaling never generates subnormal floats.
    let active = _mm512_cmp_ps_mask(x_orig, lo, _CMP_GE_OQ);
    _mm512_maskz_mov_ps(active, res)
}

/// Exact-erf GELU on AVX-512 (Abramowitz & Stegun 7.1.26, < 5e-7 abs error).
/// Uses `rcp14` + 1 Newton-Raphson step instead of slow `vdivps`.
#[inline(always)]
#[target_feature(enable = "avx512f")]
pub(super) unsafe fn gelu512_ps(x: __m512) -> __m512 {
    let inv_sqrt2 = _mm512_set1_ps(std::f32::consts::FRAC_1_SQRT_2);
    let sign_mask = _mm512_set1_epi32(0x7fff_ffff_u32 as i32);
    let u = _mm512_mul_ps(x, inv_sqrt2);
    let abs_u = _mm512_castsi512_ps(_mm512_and_si512(_mm512_castps_si512(u), sign_mask));
    let p = _mm512_set1_ps(0.327_591_1_f32);
    let one = _mm512_set1_ps(1.0);
    let two = _mm512_set1_ps(2.0);
    let denom = _mm512_fmadd_ps(p, abs_u, one);
    let r = _mm512_rcp14_ps(denom);
    let t = _mm512_mul_ps(r, _mm512_fnmadd_ps(denom, r, two));
    let a5 = _mm512_set1_ps(1.061_405_4_f32);
    let a4 = _mm512_set1_ps(-1.453_152_f32);
    let a3 = _mm512_set1_ps(1.421_413_7_f32);
    let a2 = _mm512_set1_ps(-0.284_496_72_f32);
    let a1 = _mm512_set1_ps(0.254_829_6_f32);
    let poly = _mm512_fmadd_ps(a5, t, a4);
    let poly = _mm512_fmadd_ps(poly, t, a3);
    let poly = _mm512_fmadd_ps(poly, t, a2);
    let poly = _mm512_fmadd_ps(poly, t, a1);
    let poly = _mm512_mul_ps(poly, t);
    let neg_u2 = _mm512_mul_ps(_mm512_set1_ps(-1.0), _mm512_mul_ps(abs_u, abs_u));
    // SAFETY: avx512f is enabled on caller.
    let e = unsafe { exp512_ps(neg_u2) };
    let erf_abs = _mm512_fnmadd_ps(poly, e, one);
    let sign_bit = _mm512_and_si512(_mm512_castps_si512(x), _mm512_set1_epi32(i32::MIN));
    let erf_x = _mm512_castsi512_ps(_mm512_or_si512(_mm512_castps_si512(erf_abs), sign_bit));
    _mm512_mul_ps(
        _mm512_mul_ps(_mm512_set1_ps(0.5), x),
        _mm512_add_ps(one, erf_x),
    )
}

/// Update integer-sorted `(pos, neg)` magnitude bounds for a vector of f32s.
/// Any NaN or +/-Inf bit pattern outranks all finite values.
#[inline(always)]
#[target_feature(enable = "avx512f")]
pub(super) unsafe fn update_range_bits(v: __m512, pos: &mut __m512i, neg: &mut __m512i) {
    let sign = _mm512_set1_epi32(i32::MIN);
    let bits = _mm512_castps_si512(v);
    *pos = _mm512_max_epi32(*pos, bits);
    *neg = _mm512_max_epi32(*neg, _mm512_xor_si512(bits, sign));
}

#[inline(always)]
#[target_feature(enable = "avx512f")]
unsafe fn reduce_range_bits(pos: __m512i, neg: __m512i) -> (f32, f32) {
    let p = f32::from_bits(_mm512_reduce_max_epi32(pos) as u32);
    let n = f32::from_bits(_mm512_reduce_max_epi32(neg) as u32);
    (p, n)
}

#[inline(always)]
fn finalize_quant_params(pos: f32, neg: f32) -> Result<(u8, f32)> {
    ensure!(pos.is_finite() && neg.is_finite(), "投影层输入含非有限数值");
    let scale = ((pos + neg) / 255.0).max(f32::MIN_POSITIVE);
    ensure!(scale.is_finite(), "投影层动态量化范围溢出");
    let z = (neg / scale).round_ties_even() as u8;
    Ok((z, scale))
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
unsafe fn quantize_pass2_avx512(row: &[f32], dst: &mut [u8], inv: f32, z: u8) {
    debug_assert_eq!(row.len(), dst.len());
    let zero_v = _mm512_setzero_si512();
    let max_v = _mm512_set1_epi32(255);
    let inv_v = _mm512_set1_ps(inv);
    let zv = _mm512_set1_epi32(i32::from(z));
    let len = row.len();
    let mut i = 0;
    // SAFETY: loops check bounds strictly before pointer access.
    unsafe {
        let sp = row.as_ptr();
        let dp = dst.as_mut_ptr();
        while i + 32 <= len {
            let f0 = _mm512_mul_ps(_mm512_loadu_ps(sp.add(i)), inv_v);
            let i0 = _mm512_add_epi32(_mm512_cvtps_epi32(f0), zv);
            let c0 = _mm512_max_epi32(zero_v, _mm512_min_epi32(max_v, i0));
            _mm_storeu_si128(dp.add(i).cast(), _mm512_cvtusepi32_epi8(c0));

            let f1 = _mm512_mul_ps(_mm512_loadu_ps(sp.add(i + 16)), inv_v);
            let i1 = _mm512_add_epi32(_mm512_cvtps_epi32(f1), zv);
            let c1 = _mm512_max_epi32(zero_v, _mm512_min_epi32(max_v, i1));
            _mm_storeu_si128(dp.add(i + 16).cast(), _mm512_cvtusepi32_epi8(c1));

            i += 32;
        }
        while i + 16 <= len {
            let f0 = _mm512_mul_ps(_mm512_loadu_ps(sp.add(i)), inv_v);
            let i0 = _mm512_add_epi32(_mm512_cvtps_epi32(f0), zv);
            let c0 = _mm512_max_epi32(zero_v, _mm512_min_epi32(max_v, i0));
            _mm_storeu_si128(dp.add(i).cast(), _mm512_cvtusepi32_epi8(c0));
            i += 16;
        }
    }
    let zi = i32::from(z);
    for (v, &x) in dst[i..].iter_mut().zip(&row[i..]) {
        let code = (x * inv).round_ties_even() as i32 + zi;
        *v = code.clamp(0, 255) as u8;
    }
}

/// Quantize a single row with precomputed `(pos, neg)` integer-sorted bounds.
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn quantize_from_ranges_avx512(
    row: &[f32],
    dst: &mut [u8],
    pos: f32,
    neg: f32,
) -> Result<(u8, f32)> {
    let (z, scale) = finalize_quant_params(pos, neg)?;
    // SAFETY: target features match.
    unsafe {
        quantize_pass2_avx512(row, dst, 1.0 / scale, z);
    }
    Ok((z, scale))
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn quantize_row_avx512(row: &[f32], dst: &mut [u8]) -> Result<(u8, f32)> {
    debug_assert_eq!(row.len(), dst.len());
    let sign = _mm512_set1_epi32(i32::MIN);
    let mut pos0 = _mm512_setzero_si512();
    let mut neg0 = _mm512_setzero_si512();
    let mut pos1 = _mm512_setzero_si512();
    let mut neg1 = _mm512_setzero_si512();
    let len = row.len();
    let mut i = 0;
    // SAFETY: bounds checked before loads; tail uses masked load.
    unsafe {
        let sp = row.as_ptr();
        while i + 32 <= len {
            let b0 = _mm512_loadu_si512(sp.add(i).cast());
            let b1 = _mm512_loadu_si512(sp.add(i + 16).cast());
            pos0 = _mm512_max_epi32(pos0, b0);
            neg0 = _mm512_max_epi32(neg0, _mm512_xor_si512(b0, sign));
            pos1 = _mm512_max_epi32(pos1, b1);
            neg1 = _mm512_max_epi32(neg1, _mm512_xor_si512(b1, sign));
            i += 32;
        }
        if i + 16 <= len {
            let b0 = _mm512_loadu_si512(sp.add(i).cast());
            pos0 = _mm512_max_epi32(pos0, b0);
            neg0 = _mm512_max_epi32(neg0, _mm512_xor_si512(b0, sign));
            i += 16;
        }
        if i < len {
            let mask = (1u16 << (len - i)) - 1;
            let b0 = _mm512_maskz_loadu_epi32(mask, sp.add(i).cast());
            pos0 = _mm512_max_epi32(pos0, b0);
            neg0 = _mm512_max_epi32(neg0, _mm512_xor_si512(b0, sign));
        }
    }
    pos0 = _mm512_max_epi32(pos0, pos1);
    neg0 = _mm512_max_epi32(neg0, neg1);
    let pmax = f32::from_bits(_mm512_reduce_max_epi32(pos0) as u32);
    let nmax = f32::from_bits(_mm512_reduce_max_epi32(neg0) as u32);
    // SAFETY: target features match.
    unsafe { quantize_from_ranges_avx512(row, dst, pmax, nmax) }
}

#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn quantize_rows_avx512(
    x: &[f32],
    k: usize,
    codes: &mut [u8],
    zeros: &mut [u8],
    scales: &mut [f32],
) -> Result<()> {
    for (((row, dst), z), s) in x
        .chunks_exact(k)
        .zip(codes.chunks_exact_mut(k))
        .zip(zeros.iter_mut())
        .zip(scales.iter_mut())
    {
        // SAFETY: caller ensured avx512f, bw, vl.
        let (zero, scale) = unsafe { quantize_row_avx512(row, dst)? };
        *z = zero;
        *s = scale;
    }
    Ok(())
}

/// Quantize a weight row using exact IEEE division to preserve ties-to-even.
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn quantize_weight_row_avx512(row: &[f32], dst: &mut [i8], scale: f32) {
    debug_assert_eq!(row.len(), dst.len());
    let sv = _mm512_set1_ps(scale);
    let len = row.len();
    let mut i = 0;
    // SAFETY: bounds checked before loads/stores.
    unsafe {
        let sp = row.as_ptr();
        let dp = dst.as_mut_ptr();
        while i + 16 <= len {
            let v = _mm512_div_ps(_mm512_loadu_ps(sp.add(i)), sv);
            let q = _mm512_cvtps_epi32(v);
            _mm_storeu_si128(dp.add(i).cast(), _mm512_cvtsepi32_epi8(q));
            i += 16;
        }
    }
    for (v, &x) in dst[i..].iter_mut().zip(&row[i..]) {
        *v = (x / scale).round_ties_even() as i8;
    }
}

/// L1-resident single-row residual add + LayerNorm (+ optional fused INT8 quant).
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn residual_layernorm_row_avx512(
    y: &mut [f32],
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    let d = y.len();
    debug_assert_eq!(x.len(), d);
    debug_assert_eq!(weight.len(), d);
    debug_assert_eq!(bias.len(), d);
    let df = d as f32;
    let mut sum_v = _mm512_setzero_ps();
    let mut i = 0;
    // SAFETY: all slices have length d.
    unsafe {
        let yp = y.as_mut_ptr();
        let xp = x.as_ptr();
        while i + 16 <= d {
            let v = _mm512_add_ps(_mm512_loadu_ps(yp.add(i)), _mm512_loadu_ps(xp.add(i)));
            _mm512_storeu_ps(yp.add(i), v);
            sum_v = _mm512_add_ps(sum_v, v);
            i += 16;
        }
    }
    let mut sum = _mm512_reduce_add_ps(sum_v);
    for j in i..d {
        y[j] += x[j];
        sum += y[j];
    }
    let mean = sum / df;
    let mean_v = _mm512_set1_ps(mean);
    let mut var_v = _mm512_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_ptr();
        while i + 16 <= d {
            let diff = _mm512_sub_ps(_mm512_loadu_ps(yp.add(i)), mean_v);
            var_v = _mm512_fmadd_ps(diff, diff, var_v);
            i += 16;
        }
    }
    let mut var = _mm512_reduce_add_ps(var_v);
    for &v in &y[i..] {
        let diff = v - mean;
        var += diff * diff;
    }
    let inv_std = (var / df + eps).sqrt().recip();
    let inv_v = _mm512_set1_ps(inv_std);
    let mut pos = _mm512_setzero_si512();
    let mut neg = _mm512_setzero_si512();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let wp = weight.as_ptr();
        let bp = bias.as_ptr();
        while i + 16 <= d {
            let diff = _mm512_sub_ps(_mm512_loadu_ps(yp.add(i)), mean_v);
            let scaled = _mm512_mul_ps(diff, inv_v);
            let out = _mm512_fmadd_ps(
                scaled,
                _mm512_loadu_ps(wp.add(i)),
                _mm512_loadu_ps(bp.add(i)),
            );
            _mm512_storeu_ps(yp.add(i), out);
            if q_dst.is_some() {
                update_range_bits(out, &mut pos, &mut neg);
            }
            i += 16;
        }
    }
    let mut pmax = f32::from_bits(_mm512_reduce_max_epi32(pos) as u32);
    let mut nmax = f32::from_bits(_mm512_reduce_max_epi32(neg) as u32);
    for j in i..d {
        let out = (y[j] - mean) * inv_std * weight[j] + bias[j];
        y[j] = out;
        if q_dst.is_some() {
            let bits = out.to_bits() as i32;
            if bits > pmax.to_bits() as i32 {
                pmax = out;
            }
            let nbits = bits ^ i32::MIN;
            if nbits > nmax.to_bits() as i32 {
                nmax = f32::from_bits(nbits as u32);
            }
        }
    }
    if let Some(dst) = q_dst {
        // SAFETY: target features match.
        let qp = unsafe { quantize_from_ranges_avx512(y, dst, pmax, nmax)? };
        Ok(Some(qp))
    } else {
        Ok(None)
    }
}

/// Fused embedding sum (`y += pos + kind`) + LayerNorm (+ optional INT8 quant).
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn embedding_layernorm_row_avx512(
    y: &mut [f32],
    pos_emb: &[f32],
    kind_emb: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    let d = y.len();
    debug_assert_eq!(pos_emb.len(), d);
    debug_assert_eq!(kind_emb.len(), d);
    let df = d as f32;
    let mut sum_v = _mm512_setzero_ps();
    let mut i = 0;
    // SAFETY: all slices have length d.
    unsafe {
        let yp = y.as_mut_ptr();
        let pp = pos_emb.as_ptr();
        let kp = kind_emb.as_ptr();
        while i + 16 <= d {
            // Preserve original order: y[j] = y[j] + kind[j] + pos[j]
            let v = _mm512_add_ps(
                _mm512_add_ps(_mm512_loadu_ps(yp.add(i)), _mm512_loadu_ps(kp.add(i))),
                _mm512_loadu_ps(pp.add(i)),
            );
            _mm512_storeu_ps(yp.add(i), v);
            sum_v = _mm512_add_ps(sum_v, v);
            i += 16;
        }
    }
    let mut sum = _mm512_reduce_add_ps(sum_v);
    for j in i..d {
        y[j] = y[j] + kind_emb[j] + pos_emb[j];
        sum += y[j];
    }
    let mean = sum / df;
    let mean_v = _mm512_set1_ps(mean);
    let mut var_v = _mm512_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_ptr();
        while i + 16 <= d {
            let diff = _mm512_sub_ps(_mm512_loadu_ps(yp.add(i)), mean_v);
            var_v = _mm512_fmadd_ps(diff, diff, var_v);
            i += 16;
        }
    }
    let mut var = _mm512_reduce_add_ps(var_v);
    for &v in &y[i..] {
        let diff = v - mean;
        var += diff * diff;
    }
    let inv_std = (var / df + eps).sqrt().recip();
    let inv_v = _mm512_set1_ps(inv_std);
    let mut pos = _mm512_setzero_si512();
    let mut neg = _mm512_setzero_si512();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let wp = weight.as_ptr();
        let bp = bias.as_ptr();
        while i + 16 <= d {
            let diff = _mm512_sub_ps(_mm512_loadu_ps(yp.add(i)), mean_v);
            let scaled = _mm512_mul_ps(diff, inv_v);
            let out = _mm512_fmadd_ps(
                scaled,
                _mm512_loadu_ps(wp.add(i)),
                _mm512_loadu_ps(bp.add(i)),
            );
            _mm512_storeu_ps(yp.add(i), out);
            if q_dst.is_some() {
                update_range_bits(out, &mut pos, &mut neg);
            }
            i += 16;
        }
    }
    let mut pmax = f32::from_bits(_mm512_reduce_max_epi32(pos) as u32);
    let mut nmax = f32::from_bits(_mm512_reduce_max_epi32(neg) as u32);
    for j in i..d {
        let out = (y[j] - mean) * inv_std * weight[j] + bias[j];
        y[j] = out;
        if q_dst.is_some() {
            let bits = out.to_bits() as i32;
            if bits > pmax.to_bits() as i32 {
                pmax = out;
            }
            let nbits = bits ^ i32::MIN;
            if nbits > nmax.to_bits() as i32 {
                nmax = f32::from_bits(nbits as u32);
            }
        }
    }
    if let Some(dst) = q_dst {
        // SAFETY: target features match.
        let qp = unsafe { quantize_from_ranges_avx512(y, dst, pmax, nmax)? };
        Ok(Some(qp))
    } else {
        Ok(None)
    }
}

/// Vectorized AVX-512 GELU over a contiguous slice (fallback when not fused).
#[target_feature(enable = "avx512f")]
pub(super) unsafe fn gelu_slice_avx512(data: &mut [f32]) {
    let len = data.len();
    let mut i = 0;
    // SAFETY: bounds checked.
    unsafe {
        let p = data.as_mut_ptr();
        while i + 16 <= len {
            let v = _mm512_loadu_ps(p.add(i));
            _mm512_storeu_ps(p.add(i), gelu512_ps(v));
            i += 16;
        }
    }
    if i < len {
        // Tail uses exact Abramowitz & Stegun scalar or masked load.
        let mask = (1u16 << (len - i)) - 1;
        unsafe {
            let v = _mm512_maskz_loadu_ps(mask, data.as_ptr().add(i));
            _mm512_mask_storeu_ps(data.as_mut_ptr().add(i), mask, gelu512_ps(v));
        }
    }
}

/// L1-resident fused GELU + per-row INT8 quantization.
/// Reads `ff` once from L2, writes GELU results into a stack L1 buffer (never
/// dirties `ff`), tracks `(pos, neg)` in ZMM registers, and quantizes straight
/// from L1 into `codes`.
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn gelu_quantize_rows_avx512(
    ff: &[f32],
    width: usize,
    codes: &mut [u8],
    zeros: &mut [u8],
    scales: &mut [f32],
) -> Result<()> {
    debug_assert!(width <= 4096);
    let mut tmp = [0.0f32; 4096];
    let buf = &mut tmp[..width];
    for (((row, dst), z), s) in ff
        .chunks_exact(width)
        .zip(codes.chunks_exact_mut(width))
        .zip(zeros.iter_mut())
        .zip(scales.iter_mut())
    {
        let mut pos = _mm512_setzero_si512();
        let mut neg = _mm512_setzero_si512();
        let mut i = 0;
        // SAFETY: width <= 4096; row and buf have length `width`.
        unsafe {
            let sp = row.as_ptr();
            let bp = buf.as_mut_ptr();
            while i + 16 <= width {
                let g = gelu512_ps(_mm512_loadu_ps(sp.add(i)));
                _mm512_storeu_ps(bp.add(i), g);
                update_range_bits(g, &mut pos, &mut neg);
                i += 16;
            }
            if i < width {
                let mask = (1u16 << (width - i)) - 1;
                let g = gelu512_ps(_mm512_maskz_loadu_ps(mask, sp.add(i)));
                _mm512_mask_storeu_ps(bp.add(i), mask, g);
                let masked_g = _mm512_maskz_mov_ps(mask, g);
                update_range_bits(masked_g, &mut pos, &mut neg);
            }
            let (pmax, nmax) = reduce_range_bits(pos, neg);
            let (zero, scale) = quantize_from_ranges_avx512(buf, dst, pmax, nmax)?;
            *z = zero;
            *s = scale;
        }
    }
    Ok(())
}

// --- Safe feature-gated dispatch wrappers (keep callers 100% safe Rust) ---

pub(super) fn try_quantize_rows(
    x: &[f32],
    k: usize,
    codes: &mut [u8],
    zeros: &mut [u8],
    scales: &mut [f32],
    parallel: bool,
) -> Option<Result<()>> {
    if !avx512_base_supported() {
        return None;
    }
    if parallel && x.len() >= 32_768 && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        let chunk_rows = (x.len() / k).div_ceil(rayon::current_num_threads()).max(8);
        return Some(
            x.par_chunks(chunk_rows * k)
                .zip(codes.par_chunks_mut(chunk_rows * k))
                .zip(zeros.par_chunks_mut(chunk_rows))
                .zip(scales.par_chunks_mut(chunk_rows))
                .try_for_each(|(((xc, cc), zc), sc)| {
                    // SAFETY: avx512f/bw/vl verified.
                    unsafe { quantize_rows_avx512(xc, k, cc, zc, sc) }
                }),
        );
    }
    // SAFETY: avx512f/bw/vl verified.
    Some(unsafe { quantize_rows_avx512(x, k, codes, zeros, scales) })
}

pub(super) fn try_gelu_quantize_rows(
    ff: &[f32],
    width: usize,
    codes: &mut [u8],
    zeros: &mut [u8],
    scales: &mut [f32],
    parallel: bool,
) -> Option<Result<()>> {
    if !avx512_base_supported() || width > 4096 {
        return None;
    }
    if parallel && ff.len() >= 32_768 && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        let chunk_rows = (ff.len() / width)
            .div_ceil(rayon::current_num_threads())
            .max(8);
        return Some(
            ff.par_chunks(chunk_rows * width)
                .zip(codes.par_chunks_mut(chunk_rows * width))
                .zip(zeros.par_chunks_mut(chunk_rows))
                .zip(scales.par_chunks_mut(chunk_rows))
                .try_for_each(|(((fc, cc), zc), sc)| {
                    // SAFETY: avx512f/bw/vl verified and width <= 4096.
                    unsafe { gelu_quantize_rows_avx512(fc, width, cc, zc, sc) }
                }),
        );
    }
    // SAFETY: avx512f/bw/vl verified and width <= 4096.
    Some(unsafe { gelu_quantize_rows_avx512(ff, width, codes, zeros, scales) })
}

pub(super) fn quantize_weight_row(row: &[f32], dst: &mut [i8], scale: f32) {
    assert!(avx512_base_supported());
    // SAFETY: avx512f/bw/vl verified.
    unsafe { quantize_weight_row_avx512(row, dst, scale) }
}

pub(super) fn residual_layernorm_row(
    y: &mut [f32],
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    assert!(avx512_base_supported());
    // SAFETY: avx512f/bw/vl verified.
    unsafe { residual_layernorm_row_avx512(y, x, weight, bias, eps, q_dst) }
}

pub(super) fn embedding_layernorm_row(
    y: &mut [f32],
    pos_emb: &[f32],
    kind_emb: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    assert!(avx512_base_supported());
    // SAFETY: avx512f/bw/vl verified.
    unsafe { embedding_layernorm_row_avx512(y, pos_emb, kind_emb, weight, bias, eps, q_dst) }
}

pub(super) fn try_gelu_slice(data: &mut [f32]) -> bool {
    if !avx512_base_supported() {
        return false;
    }
    // SAFETY: avx512f verified.
    unsafe { gelu_slice_avx512(data) };
    true
}
