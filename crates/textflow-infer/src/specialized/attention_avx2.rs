//! Zero-allocation AVX2+FMA FlashAttention kernels for non-AVX-512 x86-64 CPUs.
//! Uses online softmax over `BC=32` key/value tiles so attention never materializes
//! an `N × N` score matrix for `head_dim in [32, 36, 64]`.
use super::linear::avx2_f32::exp256_ps;
use rayon::prelude::*;
use std::arch::x86_64::*;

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
unsafe fn load_head<const H: usize, const V: usize>(ptr: *const f32) -> [__m256; V] {
    std::array::from_fn(|j| {
        let c = j * 8;
        if c + 8 <= H {
            unsafe { _mm256_loadu_ps(ptr.add(c)) }
        } else {
            let mut tmp = [0.0f32; 8];
            let rem = H - c;
            for (k, slot) in tmp.iter_mut().enumerate().take(rem) {
                *slot = unsafe { *ptr.add(c + k) };
            }
            unsafe { _mm256_loadu_ps(tmp.as_ptr()) }
        }
    })
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn store_head<const H: usize, const V: usize>(ptr: *mut f32, vals: [__m256; V]) {
    for (j, &v) in vals.iter().enumerate() {
        let c = j * 8;
        if c + 8 <= H {
            unsafe { _mm256_storeu_ps(ptr.add(c), v) };
        } else {
            let mut tmp = [0.0f32; 8];
            unsafe { _mm256_storeu_ps(tmp.as_mut_ptr(), v) };
            let rem = H - c;
            for (k, &x) in tmp.iter().enumerate().take(rem) {
                unsafe { *ptr.add(c + k) = x };
            }
        }
    }
}

/// Online-softmax FlashAttention for a single head (handles both CLS single-query
/// and full self-attention in one zero-allocation pass over `K/V`).
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx2,fma")]
unsafe fn attn_head_online<const H: usize, const V: usize>(
    n: usize,
    queries: usize,
    width: usize,
    stride: usize,
    head_offset: usize,
    input_scale: Option<f32>,
    score_scale: f32,
    src: &[f32],
    cls: Option<&[f32]>,
    dst_ptr: *mut f32,
) {
    let k_base = unsafe { src.as_ptr().add(head_offset) };
    let v_base = unsafe { src.as_ptr().add(width + head_offset) };
    let in_scale = input_scale.unwrap_or(1.0);
    let q_factor = if input_scale.is_some() {
        in_scale * in_scale
    } else {
        score_scale
    };
    let qf_v = _mm256_set1_ps(q_factor);

    for row in 0..queries {
        let qp = match cls {
            Some(q) => unsafe { q.as_ptr().add(head_offset) },
            None => unsafe { src.as_ptr().add(row * stride + 2 * width + head_offset) },
        };
        let mut qv = unsafe { load_head::<H, V>(qp) };
        for vec in &mut qv {
            *vec = _mm256_mul_ps(*vec, qf_v);
        }

        let mut m = f32::NEG_INFINITY;
        let mut l = 0.0f32;
        let mut acc = [_mm256_setzero_ps(); V];
        let mut t = 0usize;
        while t + 8 <= n {
            let mut s_arr = [0.0f32; 8];
            let mut max_tile = m;
            for (u, slot) in s_arr.iter_mut().enumerate() {
                let kv = unsafe { load_head::<H, V>(k_base.add((t + u) * stride)) };
                let mut dot = _mm256_setzero_ps();
                for j in 0..V {
                    dot = _mm256_fmadd_ps(qv[j], kv[j], dot);
                }
                let score = unsafe { hsum256_ps(dot) };
                *slot = score;
                if score > max_tile {
                    max_tile = score;
                }
            }
            let alpha = if m.is_finite() {
                (m - max_tile).exp()
            } else {
                0.0
            };
            let s_vec = unsafe { _mm256_loadu_ps(s_arr.as_ptr()) };
            let e_vec = unsafe { exp256_ps(_mm256_sub_ps(s_vec, _mm256_set1_ps(max_tile))) };
            let mut p_arr = [0.0f32; 8];
            unsafe { _mm256_storeu_ps(p_arr.as_mut_ptr(), e_vec) };
            let p_sum = unsafe { hsum256_ps(e_vec) };
            let alpha_v = _mm256_set1_ps(alpha);
            for a in &mut acc {
                *a = _mm256_mul_ps(*a, alpha_v);
            }
            for (u, &p) in p_arr.iter().enumerate() {
                let pv = _mm256_set1_ps(p);
                let vv = unsafe { load_head::<H, V>(v_base.add((t + u) * stride)) };
                for j in 0..V {
                    acc[j] = _mm256_fmadd_ps(pv, vv[j], acc[j]);
                }
            }
            l = l * alpha + p_sum;
            m = max_tile;
            t += 8;
        }
        while t < n {
            let kv = unsafe { load_head::<H, V>(k_base.add(t * stride)) };
            let mut dot = _mm256_setzero_ps();
            for j in 0..V {
                dot = _mm256_fmadd_ps(qv[j], kv[j], dot);
            }
            let score = unsafe { hsum256_ps(dot) };
            let m_new = m.max(score);
            let alpha = if m.is_finite() {
                (m - m_new).exp()
            } else {
                0.0
            };
            let p = (score - m_new).exp();
            let alpha_v = _mm256_set1_ps(alpha);
            let pv = _mm256_set1_ps(p);
            let vv = unsafe { load_head::<H, V>(v_base.add(t * stride)) };
            for j in 0..V {
                acc[j] = _mm256_fmadd_ps(pv, vv[j], _mm256_mul_ps(acc[j], alpha_v));
            }
            l = l * alpha + p;
            m = m_new;
            t += 1;
        }
        let inv_l = _mm256_set1_ps(l.recip());
        for a in &mut acc {
            *a = _mm256_mul_ps(*a, inv_l);
        }
        unsafe { store_head::<H, V>(dst_ptr.add(row * width + head_offset), acc) };
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_head(
    head: usize,
    n: usize,
    width: usize,
    stride: usize,
    head_offset: usize,
    input_scale: Option<f32>,
    score_scale: f32,
    src: &[f32],
    cls: Option<&[f32]>,
    dst: &mut [f32],
) {
    assert!(super::simd_avx2::avx2_fma_supported());
    let queries = dst.len() / width;
    let dst_ptr = dst.as_mut_ptr();
    unsafe {
        match head {
            32 => attn_head_online::<32, 4>(
                n,
                queries,
                width,
                stride,
                head_offset,
                input_scale,
                score_scale,
                src,
                cls,
                dst_ptr,
            ),
            36 => attn_head_online::<36, 5>(
                n,
                queries,
                width,
                stride,
                head_offset,
                input_scale,
                score_scale,
                src,
                cls,
                dst_ptr,
            ),
            64 => attn_head_online::<64, 8>(
                n,
                queries,
                width,
                stride,
                head_offset,
                input_scale,
                score_scale,
                src,
                cls,
                dst_ptr,
            ),
            _ => unreachable!("unsupported head dim {head}"),
        }
    }
}

type HeadJob<'a> = (&'a [f32], Option<&'a [f32]>, &'a mut [f32], usize);

#[allow(clippy::too_many_arguments)]
pub(super) fn run_heads_parallel(
    jobs: Vec<HeadJob<'_>>,
    width: usize,
    heads: usize,
    head: usize,
    input_scale: Option<f32>,
    score_scale: f32,
) {
    assert!(super::simd_avx2::avx2_fma_supported());
    let mut tasks = Vec::with_capacity(jobs.len() * heads);
    for (src, cls, dst, n) in jobs {
        let queries = dst.len() / width;
        let stride = src.len() / n;
        let dst_addr = dst.as_mut_ptr() as usize;
        for hi in 0..heads {
            tasks.push((src, cls, dst_addr, n, queries, stride, hi * head));
        }
    }
    tasks.into_par_iter().for_each(
        |(src, cls, dst_addr, n, queries, stride, head_offset)| unsafe {
            let dst_ptr = dst_addr as *mut f32;
            match head {
                32 => attn_head_online::<32, 4>(
                    n,
                    queries,
                    width,
                    stride,
                    head_offset,
                    input_scale,
                    score_scale,
                    src,
                    cls,
                    dst_ptr,
                ),
                36 => attn_head_online::<36, 5>(
                    n,
                    queries,
                    width,
                    stride,
                    head_offset,
                    input_scale,
                    score_scale,
                    src,
                    cls,
                    dst_ptr,
                ),
                64 => attn_head_online::<64, 8>(
                    n,
                    queries,
                    width,
                    stride,
                    head_offset,
                    input_scale,
                    score_scale,
                    src,
                    cls,
                    dst_ptr,
                ),
                _ => unreachable!("unsupported head dim {head}"),
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avx2_online_attention_matches_reference() {
        if !super::super::simd_avx2::avx2_fma_supported() {
            return;
        }
        for (head, heads, n) in [(32usize, 4usize, 29usize), (36, 2, 17), (64, 2, 19)] {
            let d = head * heads;
            let stride = 3 * d;
            let src: Vec<f32> = (0..n * stride)
                .map(|i| ((i % 41) as f32 - 20.0) * 0.05)
                .collect();
            let scale = (head as f32).sqrt().recip();
            let mut got = vec![0.0f32; n * d];
            for hi in 0..heads {
                run_head(
                    head,
                    n,
                    d,
                    stride,
                    hi * head,
                    None,
                    scale,
                    &src,
                    None,
                    &mut got,
                );
            }
            for hi in 0..heads {
                let off = hi * head;
                for q in 0..n {
                    let qr = &src[q * stride + 2 * d + off..][..head];
                    let mut sc = vec![0.0f32; n];
                    let mut mx = f32::NEG_INFINITY;
                    for (k, slot) in sc.iter_mut().enumerate() {
                        let kr = &src[k * stride + off..][..head];
                        let s = qr.iter().zip(kr).map(|(a, b)| a * b).sum::<f32>() * scale;
                        *slot = s;
                        mx = mx.max(s);
                    }
                    let mut sum = 0.0f32;
                    for s in &mut sc {
                        *s = (*s - mx).exp();
                        sum += *s;
                    }
                    for j in 0..head {
                        let want = sc
                            .iter()
                            .enumerate()
                            .map(|(k, &p)| (p / sum) * src[k * stride + d + off + j])
                            .sum::<f32>();
                        let err = (got[q * d + off + j] - want).abs();
                        assert!(err < 1e-5, "head={head} n={n} q={q} j={j} err={err}");
                    }
                }
            }
        }
    }
}
