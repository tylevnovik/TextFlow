//! Shared AVX2+FMA fused LayerNorm, GELU, and single-pass INT8 quantization
//! kernels for non-AVX-512 x86-64 CPUs (Intel 12–14th gen, Zen 2/3, etc.).
use super::linear::avx2_f32::gelu256_ps;
use anyhow::{Result, ensure};
use std::arch::x86_64::*;

#[inline]
pub(super) fn avx2_fma_supported() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn hsum256_ps(v: __m256) -> f32 {
    let hi = _mm256_extractf128_ps::<1>(v);
    let lo = _mm256_castps256_ps128(v);
    let sum128 = _mm_add_ps(lo, hi);
    let shuf = _mm_movehdup_ps(sum128);
    let sums = _mm_add_ps(sum128, shuf);
    let shuf2 = _mm_movehl_ps(sums, sums);
    _mm_cvtss_f32(_mm_add_ss(sums, shuf2))
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn update_range_bits_256(v: __m256, pos: &mut __m256i, neg: &mut __m256i) {
    let sign = _mm256_set1_epi32(i32::MIN);
    let bits = _mm256_castps_si256(v);
    *pos = _mm256_max_epi32(*pos, bits);
    *neg = _mm256_max_epi32(*neg, _mm256_xor_si256(bits, sign));
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn hmax256_epi32(v: __m256i) -> i32 {
    let hi = _mm256_extracti128_si256::<1>(v);
    let lo = _mm256_castsi256_si128(v);
    let m1 = _mm_max_epi32(lo, hi);
    let m2 = _mm_max_epi32(m1, _mm_shuffle_epi32::<0b01_00_11_10>(m1));
    let m3 = _mm_max_epi32(m2, _mm_shuffle_epi32::<0b00_00_00_01>(m2));
    _mm_cvtsi128_si32(m3)
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn reduce_range_bits_256(pos: __m256i, neg: __m256i) -> (f32, f32) {
    let p = f32::from_bits(unsafe { hmax256_epi32(pos) } as u32);
    let n = f32::from_bits(unsafe { hmax256_epi32(neg) } as u32);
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

#[target_feature(enable = "avx2")]
unsafe fn quantize_pass2_avx2(row: &[f32], dst: &mut [u8], inv: f32, z: u8) {
    let zero_v = _mm256_setzero_si256();
    let max_v = _mm256_set1_epi32(255);
    let inv_v = _mm256_set1_ps(inv);
    let zv = _mm256_set1_epi32(i32::from(z));
    let len = row.len();
    let mut i = 0;
    // SAFETY: loops check bounds strictly before pointer access.
    unsafe {
        let sp = row.as_ptr();
        let dp = dst.as_mut_ptr();
        while i + 16 <= len {
            let f0 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), inv_v);
            let i0 = _mm256_add_epi32(_mm256_cvtps_epi32(f0), zv);
            let c0 = _mm256_max_epi32(zero_v, _mm256_min_epi32(max_v, i0));

            let f1 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i + 8)), inv_v);
            let i1 = _mm256_add_epi32(_mm256_cvtps_epi32(f1), zv);
            let c1 = _mm256_max_epi32(zero_v, _mm256_min_epi32(max_v, i1));

            let p16 = _mm256_packs_epi32(c0, c1);
            let p16 = _mm256_permute4x64_epi64::<0b11_01_10_00>(p16);
            let p8 = _mm256_packus_epi16(p16, p16);
            let lo = _mm256_castsi256_si128(p8);
            let hi = _mm256_extracti128_si256::<1>(p8);
            _mm_storel_epi64(dp.add(i).cast(), lo);
            _mm_storel_epi64(dp.add(i + 8).cast(), hi);
            i += 16;
        }
        while i + 8 <= len {
            let f0 = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), inv_v);
            let i0 = _mm256_add_epi32(_mm256_cvtps_epi32(f0), zv);
            let c0 = _mm256_max_epi32(zero_v, _mm256_min_epi32(max_v, i0));
            let p16 = _mm256_packs_epi32(c0, c0);
            let p16 = _mm256_permute4x64_epi64::<0b11_01_10_00>(p16);
            let p8 = _mm256_packus_epi16(p16, p16);
            _mm_storel_epi64(dp.add(i).cast(), _mm256_castsi256_si128(p8));
            i += 8;
        }
    }
    let zi = i32::from(z);
    for (v, &x) in dst[i..].iter_mut().zip(&row[i..]) {
        let code = (x * inv).round_ties_even() as i32 + zi;
        *v = code.clamp(0, 255) as u8;
    }
}

#[target_feature(enable = "avx2")]
unsafe fn quantize_from_ranges_avx2(
    row: &[f32],
    dst: &mut [u8],
    pos: f32,
    neg: f32,
) -> Result<(u8, f32)> {
    let (z, scale) = finalize_quant_params(pos, neg)?;
    unsafe { quantize_pass2_avx2(row, dst, 1.0 / scale, z) };
    Ok((z, scale))
}

#[target_feature(enable = "avx2,fma")]
unsafe fn residual_layernorm_row_inner(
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
    let mut sum_v = _mm256_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let xp = x.as_ptr();
        while i + 8 <= d {
            let v = _mm256_add_ps(_mm256_loadu_ps(yp.add(i)), _mm256_loadu_ps(xp.add(i)));
            _mm256_storeu_ps(yp.add(i), v);
            sum_v = _mm256_add_ps(sum_v, v);
            i += 8;
        }
    }
    let mut sum = unsafe { hsum256_ps(sum_v) };
    for j in i..d {
        let v = y[j] + x[j];
        y[j] = v;
        sum += v;
    }
    let mean = sum / df;
    let mean_v = _mm256_set1_ps(mean);
    let mut var_v = _mm256_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_ptr();
        while i + 8 <= d {
            let diff = _mm256_sub_ps(_mm256_loadu_ps(yp.add(i)), mean_v);
            var_v = _mm256_fmadd_ps(diff, diff, var_v);
            i += 8;
        }
    }
    let mut var = unsafe { hsum256_ps(var_v) };
    for &v in &y[i..] {
        let diff = v - mean;
        var += diff * diff;
    }
    let inv_std = (var / df + eps).sqrt().recip();
    let inv_v = _mm256_set1_ps(inv_std);
    let mut pos = _mm256_setzero_si256();
    let mut neg = _mm256_setzero_si256();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let wp = weight.as_ptr();
        let bp = bias.as_ptr();
        while i + 8 <= d {
            let diff = _mm256_sub_ps(_mm256_loadu_ps(yp.add(i)), mean_v);
            let scaled = _mm256_mul_ps(diff, inv_v);
            let out = _mm256_fmadd_ps(
                scaled,
                _mm256_loadu_ps(wp.add(i)),
                _mm256_loadu_ps(bp.add(i)),
            );
            _mm256_storeu_ps(yp.add(i), out);
            if q_dst.is_some() {
                update_range_bits_256(out, &mut pos, &mut neg);
            }
            i += 8;
        }
    }
    let (mut pmax, mut nmax) = unsafe { reduce_range_bits_256(pos, neg) };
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
        Ok(Some(unsafe {
            quantize_from_ranges_avx2(y, dst, pmax, nmax)?
        }))
    } else {
        Ok(None)
    }
}

#[target_feature(enable = "avx2,fma")]
unsafe fn embedding_layernorm_row_inner(
    y: &mut [f32],
    pos_emb: &[f32],
    kind_emb: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    let d = y.len();
    let df = d as f32;
    let mut sum_v = _mm256_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let pp = pos_emb.as_ptr();
        let kp = kind_emb.as_ptr();
        while i + 8 <= d {
            // Preserve original order: y[j] = y[j] + kind[j] + pos[j]
            let v = _mm256_add_ps(
                _mm256_add_ps(_mm256_loadu_ps(yp.add(i)), _mm256_loadu_ps(kp.add(i))),
                _mm256_loadu_ps(pp.add(i)),
            );
            _mm256_storeu_ps(yp.add(i), v);
            sum_v = _mm256_add_ps(sum_v, v);
            i += 8;
        }
    }
    let mut sum = unsafe { hsum256_ps(sum_v) };
    for j in i..d {
        y[j] = y[j] + kind_emb[j] + pos_emb[j];
        sum += y[j];
    }
    let mean = sum / df;
    let mean_v = _mm256_set1_ps(mean);
    let mut var_v = _mm256_setzero_ps();
    let mut i = 0;
    unsafe {
        let yp = y.as_ptr();
        while i + 8 <= d {
            let diff = _mm256_sub_ps(_mm256_loadu_ps(yp.add(i)), mean_v);
            var_v = _mm256_fmadd_ps(diff, diff, var_v);
            i += 8;
        }
    }
    let mut var = unsafe { hsum256_ps(var_v) };
    for &v in &y[i..] {
        let diff = v - mean;
        var += diff * diff;
    }
    let inv_std = (var / df + eps).sqrt().recip();
    let inv_v = _mm256_set1_ps(inv_std);
    let mut pos = _mm256_setzero_si256();
    let mut neg = _mm256_setzero_si256();
    let mut i = 0;
    unsafe {
        let yp = y.as_mut_ptr();
        let wp = weight.as_ptr();
        let bp = bias.as_ptr();
        while i + 8 <= d {
            let diff = _mm256_sub_ps(_mm256_loadu_ps(yp.add(i)), mean_v);
            let scaled = _mm256_mul_ps(diff, inv_v);
            let out = _mm256_fmadd_ps(
                scaled,
                _mm256_loadu_ps(wp.add(i)),
                _mm256_loadu_ps(bp.add(i)),
            );
            _mm256_storeu_ps(yp.add(i), out);
            if q_dst.is_some() {
                update_range_bits_256(out, &mut pos, &mut neg);
            }
            i += 8;
        }
    }
    let (mut pmax, mut nmax) = unsafe { reduce_range_bits_256(pos, neg) };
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
        Ok(Some(unsafe {
            quantize_from_ranges_avx2(y, dst, pmax, nmax)?
        }))
    } else {
        Ok(None)
    }
}

#[target_feature(enable = "avx2,fma")]
unsafe fn gelu_slice_inner(data: &mut [f32]) {
    let len = data.len();
    let mut i = 0;
    unsafe {
        let p = data.as_mut_ptr();
        while i + 8 <= len {
            let v = _mm256_loadu_ps(p.add(i));
            _mm256_storeu_ps(p.add(i), gelu256_ps(v));
            i += 8;
        }
    }
    if i < len {
        let mut tail = [0.0f32; 8];
        let rem = len - i;
        tail[..rem].copy_from_slice(&data[i..]);
        unsafe {
            let v = gelu256_ps(_mm256_loadu_ps(tail.as_ptr()));
            _mm256_storeu_ps(tail.as_mut_ptr(), v);
        }
        data[i..].copy_from_slice(&tail[..rem]);
    }
}

/// L1-resident fused GELU + per-row INT8 quantization for AVX2+FMA.
/// Reads `ff` once from L2, writes GELU into stack L1 buffer (never dirties `ff`),
/// tracks `(pos, neg)` in YMM registers, and quantizes straight into `codes`.
#[target_feature(enable = "avx2,fma")]
pub(super) unsafe fn gelu_quantize_rows_avx2(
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
        let mut pos = _mm256_setzero_si256();
        let mut neg = _mm256_setzero_si256();
        let mut i = 0;
        unsafe {
            let sp = row.as_ptr();
            let bp = buf.as_mut_ptr();
            while i + 8 <= width {
                let g = gelu256_ps(_mm256_loadu_ps(sp.add(i)));
                _mm256_storeu_ps(bp.add(i), g);
                update_range_bits_256(g, &mut pos, &mut neg);
                i += 8;
            }
            if i < width {
                let mut tail = [0.0f32; 8];
                let rem = width - i;
                tail[..rem].copy_from_slice(&row[i..]);
                let g = gelu256_ps(_mm256_loadu_ps(tail.as_ptr()));
                _mm256_storeu_ps(tail.as_mut_ptr(), g);
                buf[i..].copy_from_slice(&tail[..rem]);
                for &v in &tail[..rem] {
                    let bits = v.to_bits() as i32;
                    let mut cur_p = f32::from_bits(hmax256_epi32(pos) as u32);
                    let mut cur_n = f32::from_bits(hmax256_epi32(neg) as u32);
                    if bits > cur_p.to_bits() as i32 {
                        cur_p = v;
                        pos = _mm256_max_epi32(pos, _mm256_set1_epi32(bits));
                    }
                    let nb = bits ^ i32::MIN;
                    if nb > cur_n.to_bits() as i32 {
                        cur_n = f32::from_bits(nb as u32);
                        neg = _mm256_max_epi32(neg, _mm256_set1_epi32(nb));
                    }
                    let _ = (cur_p, cur_n);
                }
            }
            let (pmax, nmax) = reduce_range_bits_256(pos, neg);
            let (zero, scale) = quantize_from_ranges_avx2(buf, dst, pmax, nmax)?;
            *z = zero;
            *s = scale;
        }
    }
    Ok(())
}

// --- Safe feature-gated dispatch wrappers ---

pub(super) fn residual_layernorm_row(
    y: &mut [f32],
    x: &[f32],
    weight: &[f32],
    bias: &[f32],
    eps: f32,
    q_dst: Option<&mut [u8]>,
) -> Result<Option<(u8, f32)>> {
    assert!(avx2_fma_supported());
    unsafe { residual_layernorm_row_inner(y, x, weight, bias, eps, q_dst) }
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
    assert!(avx2_fma_supported());
    unsafe { embedding_layernorm_row_inner(y, pos_emb, kind_emb, weight, bias, eps, q_dst) }
}

pub(super) fn try_gelu_slice(data: &mut [f32]) -> bool {
    if !avx2_fma_supported() {
        return false;
    }
    unsafe { gelu_slice_inner(data) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rten_simd::SimdUnaryOp;
    use rten_vecmath::Gelu;

    #[test]
    fn avx2_layernorm_and_gelu_quantize_match_scalar() {
        if !avx2_fma_supported() {
            return;
        }
        for d in [32usize, 67, 384] {
            let mut y_avx: Vec<f32> = (0..d).map(|i| ((i % 29) as f32 - 14.0) * 0.13).collect();
            let x: Vec<f32> = (0..d).map(|i| ((i % 19) as f32 - 9.0) * 0.07).collect();
            let w: Vec<f32> = (0..d).map(|i| 0.5 + (i % 7) as f32 * 0.15).collect();
            let b: Vec<f32> = (0..d).map(|i| ((i % 11) as f32 - 5.0) * 0.05).collect();
            let mut y_ref = y_avx.clone();
            for j in 0..d {
                y_ref[j] += x[j];
            }
            let mu = y_ref.iter().sum::<f32>() / d as f32;
            let var = y_ref.iter().map(|v| (v - mu) * (v - mu)).sum::<f32>() / d as f32;
            let inv = (var + 1e-5).sqrt().recip();
            for j in 0..d {
                y_ref[j] = (y_ref[j] - mu) * inv * w[j] + b[j];
            }
            let mut q_avx = vec![0u8; d];
            let (z_avx, s_avx) =
                residual_layernorm_row(&mut y_avx, &x, &w, &b, 1e-5, Some(&mut q_avx))
                    .unwrap()
                    .unwrap();
            let mut q_ref = super::super::linear::QuantBuf::default();
            q_ref.fill(&y_ref, d, false).unwrap();
            for j in 0..d {
                assert!((y_avx[j] - y_ref[j]).abs() < 1e-5, "ln d={d} j={j}");
                assert!(q_avx[j].abs_diff(q_ref.codes[j]) <= 1, "q d={d} j={j}");
            }
            assert!((s_avx - q_ref.scales[0]).abs() < 1e-6);
            assert!(z_avx.abs_diff(q_ref.zeros[0]) <= 1);
        }

        // Fused GELU + quantize (including non-multiple-of-8 tail)
        let w = 261usize;
        let rows = 3usize;
        let ff: Vec<f32> = (0..rows * w)
            .map(|i| ((i % 53) as f32 - 26.0) * 0.19)
            .collect();
        let mut codes = vec![0u8; rows * w];
        let mut zeros = vec![0u8; rows];
        let mut scales = vec![0.0f32; rows];
        unsafe { gelu_quantize_rows_avx2(&ff, w, &mut codes, &mut zeros, &mut scales).unwrap() };
        let mut ff_ref = ff.clone();
        Gelu {}.map_mut(&mut ff_ref);
        let mut q_ref = super::super::linear::QuantBuf::default();
        q_ref.fill(&ff_ref, w, false).unwrap();
        for i in 0..rows {
            assert!((scales[i] - q_ref.scales[i]).abs() < 1e-5);
            assert!(zeros[i].abs_diff(q_ref.zeros[i]) <= 1);
        }
        for i in 0..rows * w {
            assert!(codes[i].abs_diff(q_ref.codes[i]) <= 1, "gelu q i={i}");
        }
    }
}
