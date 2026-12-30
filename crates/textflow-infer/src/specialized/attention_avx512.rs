//! Zero-allocation AVX-512 attention kernels:
//! - Path A (`attn_bf16_head`): 6x32 BF16 FlashAttention via `vdpbf16ps` (INT8/Q8 mode)
//! - Path B (`attn_fp32_head`): 6x16 FP32 AVX-512 multi-query kernel (FP32 mode)
//! - Path C (`attn_cls_avx512`): 4-key unrolled direct kernel for CLS / short sequences
use super::simd_avx512::exp512_ps;
use std::arch::x86_64::*;

/// Persistent per-lane scratch buffers for attention (no per-sentence heap churn).
#[derive(Default)]
pub(super) struct AttnScratch {
    qb: Vec<u16>,
    kb: Vec<u16>,
    vb: Vec<u16>,
    qf: Vec<f32>,
    kf: Vec<f32>,
    vf: Vec<f32>,
    scores: Vec<f32>,
    p_bf16: Vec<u16>,
}

const INTERLEAVE_IDX: [i16; 32] = [
    0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23, 8, 24, 9, 25, 10, 26, 11, 27, 12, 28,
    13, 29, 14, 30, 15, 31,
];

/// Path A: Single-head BF16 FlashAttention for `H` in `{32, 36, 64}` (`HP` in `{32, 48, 64}`).
/// `src` is `[n, stride]` with K at offset `0` and V at offset `width`, Q at `2 * width`.
/// `dst` is `[n, width]`.
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512bf16")]
pub(super) unsafe fn attn_bf16_head<const H: usize, const HP: usize, const V_BLOCKS: usize>(
    n: usize,
    width: usize,
    stride: usize,
    head_offset: usize,
    q_scale: f32,
    k_scale: f32,
    src: &[f32],
    dst_ptr: *mut f32,
    sc: &mut AttnScratch,
) {
    debug_assert_eq!(HP, V_BLOCKS * 16);
    debug_assert!(H <= HP);
    debug_assert!(n >= 4);

    let n_pad16 = n.next_multiple_of(16);
    let n_pad2 = n.next_multiple_of(2);
    let half_n = n_pad2 / 2;
    let half_hp = HP / 2;

    sc.qb.resize(n * HP, 0);
    sc.kb.resize(n_pad16 * HP, 0);
    sc.vb.resize(V_BLOCKS * half_n * 32, 0);
    sc.scores.resize(6 * n_pad16, 0.0);
    sc.p_bf16.resize(6 * n_pad2, 0);

    // SAFETY: caller verified avx512f, bw, vl, bf16 and slice bounds.
    unsafe {
        let qs_v = _mm512_set1_ps(q_scale);
        let ks_v = _mm512_set1_ps(k_scale);
        let neg_inf = _mm512_set1_ps(f32::NEG_INFINITY);
        let zero = _mm512_setzero_ps();
        let idx = _mm512_loadu_si512(INTERLEAVE_IDX.as_ptr().cast());
        let h_mask: u16 = if H == HP {
            0xffff
        } else {
            (1u16 << (H - 32)) - 1
        };

        // 1. Pack Q[n, H] (scaled) -> qb[n, HP] (BF16)
        let q_base = src.as_ptr().add(2 * width + head_offset);
        for i in 0..n {
            let qp = q_base.add(i * stride);
            let dp = sc.qb.as_mut_ptr().add(i * HP);
            for j in (0..V_BLOCKS).step_by(2) {
                let c0 = j * 16;
                let v0 = if c0 + 16 <= H {
                    _mm512_mul_ps(_mm512_loadu_ps(qp.add(c0)), qs_v)
                } else {
                    _mm512_mul_ps(_mm512_maskz_loadu_ps(h_mask, qp.add(c0)), qs_v)
                };
                if j + 1 < V_BLOCKS {
                    let c1 = (j + 1) * 16;
                    let v1 = if c1 + 16 <= H {
                        _mm512_mul_ps(_mm512_loadu_ps(qp.add(c1)), qs_v)
                    } else if c1 < H {
                        _mm512_mul_ps(_mm512_maskz_loadu_ps(h_mask, qp.add(c1)), qs_v)
                    } else {
                        zero
                    };
                    let b01: __m512i = std::mem::transmute(_mm512_cvtne2ps_pbh(v1, v0));
                    _mm512_storeu_si512(dp.add(c0).cast(), b01);
                } else {
                    let b0: __m256i = std::mem::transmute(_mm512_cvtneps_pbh(v0));
                    _mm256_storeu_si256(dp.add(c0).cast(), b0);
                }
            }
        }

        // 2. Pack K[n, H] (scaled) -> kb[n_pad16/16, HP/2, 16 pairs of bf16]
        let k_base = src.as_ptr().add(head_offset);
        let mut k_tmp = [0u16; 16 * 64]; // max HP = 64
        for nb in (0..n).step_by(16) {
            let rows = (n - nb).min(16);
            for r in 0..rows {
                let kp = k_base.add((nb + r) * stride);
                let row_ptr = k_tmp.as_mut_ptr().add(r * HP);
                for j in (0..V_BLOCKS).step_by(2) {
                    let c0 = j * 16;
                    let v0 = if c0 + 16 <= H {
                        _mm512_mul_ps(_mm512_loadu_ps(kp.add(c0)), ks_v)
                    } else {
                        _mm512_mul_ps(_mm512_maskz_loadu_ps(h_mask, kp.add(c0)), ks_v)
                    };
                    if j + 1 < V_BLOCKS {
                        let c1 = (j + 1) * 16;
                        let v1 = if c1 + 16 <= H {
                            _mm512_mul_ps(_mm512_loadu_ps(kp.add(c1)), ks_v)
                        } else if c1 < H {
                            _mm512_mul_ps(_mm512_maskz_loadu_ps(h_mask, kp.add(c1)), ks_v)
                        } else {
                            zero
                        };
                        let b01: __m512i = std::mem::transmute(_mm512_cvtne2ps_pbh(v1, v0));
                        _mm512_storeu_si512(row_ptr.add(c0).cast(), b01);
                    } else {
                        let b0: __m256i = std::mem::transmute(_mm512_cvtneps_pbh(v0));
                        _mm256_storeu_si256(row_ptr.add(c0).cast(), b0);
                    }
                }
            }
            for r in rows..16 {
                std::ptr::write_bytes(k_tmp.as_mut_ptr().add(r * HP), 0, HP);
            }
            let dst_base = sc.kb.as_mut_ptr().add(nb * HP) as *mut u32;
            let src_u32 = k_tmp.as_ptr() as *const u32;
            for c in 0..half_hp {
                let dp = dst_base.add(c * 16);
                for r in 0..16 {
                    *dp.add(r) = *src_u32.add(r * half_hp + c);
                }
            }
        }

        // 3. Pack V[n, H] -> vb[V_BLOCKS, half_n, 16 pairs of bf16]
        let v_base = src.as_ptr().add(width + head_offset);
        for t2 in (0..n).step_by(2) {
            let vp0 = v_base.add(t2 * stride);
            let has1 = t2 + 1 < n;
            let vp1 = if has1 { vp0.add(stride) } else { vp0 };
            for j in 0..V_BLOCKS {
                let c = j * 16;
                let a = if c + 16 <= H {
                    _mm512_loadu_ps(vp0.add(c))
                } else {
                    _mm512_maskz_loadu_ps(h_mask, vp0.add(c))
                };
                let b = if !has1 {
                    zero
                } else if c + 16 <= H {
                    _mm512_loadu_ps(vp1.add(c))
                } else {
                    _mm512_maskz_loadu_ps(h_mask, vp1.add(c))
                };
                let ab: __m512i = std::mem::transmute(_mm512_cvtne2ps_pbh(b, a));
                let interleaved = _mm512_permutexvar_epi16(idx, ab);
                let dp = sc.vb.as_mut_ptr().add((j * half_n + (t2 / 2)) * 32);
                _mm512_storeu_si512(dp.cast(), interleaved);
            }
        }

        // 4. Process 6 query rows at a time: QK^T -> Softmax -> PV
        let mut r = 0;
        while r < n {
            let mr = (n - r).min(6);
            let qp: [*const i32; 6] =
                std::array::from_fn(|u| sc.qb.as_ptr().add((r + u.min(mr - 1)) * HP) as *const i32);

            // QK^T: 6x32 keys per iteration (two adjacent 16-key blocks)
            let mut nb = 0;
            while nb + 32 <= n_pad16 {
                let mut acc0 = [_mm512_setzero_ps(); 6];
                let mut acc1 = [_mm512_setzero_ps(); 6];
                let kp0 = sc.kb.as_ptr().add(nb * HP);
                let kp1 = kp0.add(16 * HP);
                for c in 0..half_hp {
                    let kv0: __m512bh =
                        std::mem::transmute(_mm512_loadu_si512(kp0.add(c * 32).cast()));
                    let kv1: __m512bh =
                        std::mem::transmute(_mm512_loadu_si512(kp1.add(c * 32).cast()));
                    for u in 0..6 {
                        let qv: __m512bh = std::mem::transmute(_mm512_set1_epi32(*qp[u].add(c)));
                        acc0[u] = _mm512_dpbf16_ps(acc0[u], qv, kv0);
                        acc1[u] = _mm512_dpbf16_ps(acc1[u], qv, kv1);
                    }
                }
                for u in 0..mr {
                    let sp = sc.scores.as_mut_ptr().add(u * n_pad16 + nb);
                    _mm512_storeu_ps(sp, acc0[u]);
                    _mm512_storeu_ps(sp.add(16), acc1[u]);
                }
                nb += 32;
            }
            if nb < n_pad16 {
                let mut acc = [_mm512_setzero_ps(); 6];
                let kp = sc.kb.as_ptr().add(nb * HP);
                for c in 0..half_hp {
                    let kv: __m512bh =
                        std::mem::transmute(_mm512_loadu_si512(kp.add(c * 32).cast()));
                    for u in 0..6 {
                        let qv: __m512bh = std::mem::transmute(_mm512_set1_epi32(*qp[u].add(c)));
                        acc[u] = _mm512_dpbf16_ps(acc[u], qv, kv);
                    }
                }
                for (u, &val) in acc.iter().enumerate().take(mr) {
                    _mm512_storeu_ps(sc.scores.as_mut_ptr().add(u * n_pad16 + nb), val);
                }
            }

            // Softmax -> BF16
            for u in 0..mr {
                let srow = &mut sc.scores[u * n_pad16..(u + 1) * n_pad16];
                for s in &mut srow[n..n_pad16] {
                    *s = f32::NEG_INFINITY;
                }
                let mut mx = neg_inf;
                for j in (0..n_pad16).step_by(16) {
                    mx = _mm512_max_ps(mx, _mm512_loadu_ps(srow.as_ptr().add(j)));
                }
                let max_v = _mm512_set1_ps(_mm512_reduce_max_ps(mx));
                let mut sum = _mm512_setzero_ps();
                for j in (0..n_pad16).step_by(16) {
                    let e = exp512_ps(_mm512_sub_ps(_mm512_loadu_ps(srow.as_ptr().add(j)), max_v));
                    _mm512_storeu_ps(srow.as_mut_ptr().add(j), e);
                    sum = _mm512_add_ps(sum, e);
                }
                let inv = _mm512_set1_ps(1.0 / _mm512_reduce_add_ps(sum));
                let pdst = sc.p_bf16.as_mut_ptr().add(u * n_pad2);
                let mut j = 0;
                while j + 32 <= n_pad2 {
                    let e0 = _mm512_mul_ps(_mm512_loadu_ps(srow.as_ptr().add(j)), inv);
                    let e1 = _mm512_mul_ps(_mm512_loadu_ps(srow.as_ptr().add(j + 16)), inv);
                    _mm512_storeu_si512(
                        pdst.add(j).cast(),
                        std::mem::transmute::<__m512bh, __m512i>(_mm512_cvtne2ps_pbh(e1, e0)),
                    );
                    j += 32;
                }
                while j < n_pad2 {
                    let rem = n_pad2 - j;
                    let e0 = _mm512_mul_ps(_mm512_loadu_ps(srow.as_ptr().add(j)), inv);
                    let b: __m256i = std::mem::transmute(_mm512_cvtneps_pbh(e0));
                    let mut tmp = [0u16; 16];
                    _mm256_storeu_si256(tmp.as_mut_ptr().cast(), b);
                    let take = rem.min(16);
                    std::ptr::copy_nonoverlapping(tmp.as_ptr(), pdst.add(j), take);
                    j += take;
                }
            }

            // P * V: [mr, n_pad2] * [n_pad2, HP] -> [mr, HP]
            let mut o = [[_mm512_setzero_ps(); V_BLOCKS]; 6];
            let pp: [*const i32; 6] =
                std::array::from_fn(|u| sc.p_bf16.as_ptr().add(u * n_pad2) as *const i32);
            let vb_ptrs: [*const u16; V_BLOCKS] =
                std::array::from_fn(|j| sc.vb.as_ptr().add(j * half_n * 32));
            for t in 0..half_n {
                let v: [__m512bh; V_BLOCKS] = std::array::from_fn(|j| {
                    std::mem::transmute(_mm512_loadu_si512(vb_ptrs[j].add(t * 32).cast()))
                });
                for u in 0..mr {
                    let a: __m512bh = std::mem::transmute(_mm512_set1_epi32(*pp[u].add(t)));
                    for j in 0..V_BLOCKS {
                        o[u][j] = _mm512_dpbf16_ps(o[u][j], a, v[j]);
                    }
                }
            }
            for (u, row_o) in o.iter().enumerate().take(mr) {
                let op = dst_ptr.add((r + u) * width + head_offset);
                for (j, &val) in row_o.iter().enumerate().take(V_BLOCKS) {
                    let c = j * 16;
                    if c + 16 <= H {
                        _mm512_storeu_ps(op.add(c), val);
                    } else {
                        _mm512_mask_storeu_ps(op.add(c), h_mask, val);
                    }
                }
            }
            r += 6;
        }
    }
}

/// Path B: Single-head FP32 AVX-512 multi-query kernel (6x16 QK^T, 6xHP PV).
/// Preserves strict FP32 precision with zero `rten_gemm` packing or heap churn.
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn attn_fp32_head<const H: usize, const HP: usize, const V_BLOCKS: usize>(
    n: usize,
    width: usize,
    stride: usize,
    head_offset: usize,
    q_scale: f32,
    k_scale: f32,
    src: &[f32],
    dst_ptr: *mut f32,
    sc: &mut AttnScratch,
) {
    debug_assert_eq!(HP, V_BLOCKS * 16);
    debug_assert!(H <= HP);
    debug_assert!(n >= 4);

    let n_pad16 = n.next_multiple_of(16);
    sc.qf.resize(n * H, 0.0);
    sc.kf.resize(n_pad16 * H, 0.0);
    sc.vf.resize(n * HP, 0.0);
    sc.scores.resize(6 * n_pad16, 0.0);

    // SAFETY: caller verified avx512f, bw, vl and slice bounds.
    unsafe {
        let qs_v = _mm512_set1_ps(q_scale);
        let neg_inf = _mm512_set1_ps(f32::NEG_INFINITY);
        let h_mask: u16 = if H == HP {
            0xffff
        } else {
            (1u16 << (H - 32)) - 1
        };

        // 1. Copy Q[n, H] (scaled)
        let q_base = src.as_ptr().add(2 * width + head_offset);
        for i in 0..n {
            let qp = q_base.add(i * stride);
            let dp = sc.qf.as_mut_ptr().add(i * H);
            let mut c = 0;
            while c + 16 <= H {
                _mm512_storeu_ps(dp.add(c), _mm512_mul_ps(_mm512_loadu_ps(qp.add(c)), qs_v));
                c += 16;
            }
            if c < H {
                let v = _mm512_mul_ps(_mm512_maskz_loadu_ps(h_mask, qp.add(c)), qs_v);
                _mm512_mask_storeu_ps(dp.add(c), h_mask, v);
            }
        }

        // 2. Pack K[n, H] (scaled) -> kf[n_pad16/16, H, 16]
        let k_base = src.as_ptr().add(head_offset);
        for nb in (0..n).step_by(16) {
            let rows = (n - nb).min(16);
            let dp_block = sc.kf.as_mut_ptr().add(nb * H);
            for c in 0..H {
                let dp = dp_block.add(c * 16);
                for r in 0..rows {
                    *dp.add(r) = *k_base.add((nb + r) * stride + c) * k_scale;
                }
                for r in rows..16 {
                    *dp.add(r) = 0.0;
                }
            }
        }

        // 3. Copy V[n, H] -> vf[n, HP]
        let v_base = src.as_ptr().add(width + head_offset);
        for t in 0..n {
            let vp = v_base.add(t * stride);
            let dp = sc.vf.as_mut_ptr().add(t * HP);
            for j in 0..V_BLOCKS {
                let c = j * 16;
                if c + 16 <= H {
                    _mm512_storeu_ps(dp.add(c), _mm512_loadu_ps(vp.add(c)));
                } else {
                    _mm512_storeu_ps(dp.add(c), _mm512_maskz_loadu_ps(h_mask, vp.add(c)));
                }
            }
        }

        // 4. Process 6 queries at a time
        let mut r = 0;
        while r < n {
            let mr = (n - r).min(6);
            let qp: [*const f32; 6] =
                std::array::from_fn(|u| sc.qf.as_ptr().add((r + u.min(mr - 1)) * H));
            for nb in (0..n_pad16).step_by(16) {
                let mut acc = [_mm512_setzero_ps(); 6];
                let kp = sc.kf.as_ptr().add(nb * H);
                for c in 0..H {
                    let kv = _mm512_loadu_ps(kp.add(c * 16));
                    for u in 0..6 {
                        acc[u] = _mm512_fmadd_ps(_mm512_set1_ps(*qp[u].add(c)), kv, acc[u]);
                    }
                }
                for (u, &val) in acc.iter().enumerate().take(mr) {
                    _mm512_storeu_ps(sc.scores.as_mut_ptr().add(u * n_pad16 + nb), val);
                }
            }

            // Softmax
            for u in 0..mr {
                let srow = &mut sc.scores[u * n_pad16..(u + 1) * n_pad16];
                for s in &mut srow[n..n_pad16] {
                    *s = f32::NEG_INFINITY;
                }
                let mut mx = neg_inf;
                for j in (0..n_pad16).step_by(16) {
                    mx = _mm512_max_ps(mx, _mm512_loadu_ps(srow.as_ptr().add(j)));
                }
                let max_v = _mm512_set1_ps(_mm512_reduce_max_ps(mx));
                let mut sum = _mm512_setzero_ps();
                for j in (0..n_pad16).step_by(16) {
                    let e = exp512_ps(_mm512_sub_ps(_mm512_loadu_ps(srow.as_ptr().add(j)), max_v));
                    _mm512_storeu_ps(srow.as_mut_ptr().add(j), e);
                    sum = _mm512_add_ps(sum, e);
                }
                let inv = _mm512_set1_ps(1.0 / _mm512_reduce_add_ps(sum));
                for j in (0..n_pad16).step_by(16) {
                    let sp = srow.as_mut_ptr().add(j);
                    _mm512_storeu_ps(sp, _mm512_mul_ps(_mm512_loadu_ps(sp), inv));
                }
            }

            // P * V: [mr, n] * [n, HP] -> [mr, HP]
            let mut o = [[_mm512_setzero_ps(); V_BLOCKS]; 6];
            let sp_ptrs: [*const f32; 6] =
                std::array::from_fn(|u| sc.scores.as_ptr().add(u * n_pad16));
            for t in 0..n {
                let vp = sc.vf.as_ptr().add(t * HP);
                let v: [__m512; V_BLOCKS] =
                    std::array::from_fn(|j| _mm512_loadu_ps(vp.add(j * 16)));
                for u in 0..mr {
                    let w = _mm512_set1_ps(*sp_ptrs[u].add(t));
                    for j in 0..V_BLOCKS {
                        o[u][j] = _mm512_fmadd_ps(w, v[j], o[u][j]);
                    }
                }
            }
            for (u, row_o) in o.iter().enumerate().take(mr) {
                let op = dst_ptr.add((r + u) * width + head_offset);
                for (j, &val) in row_o.iter().enumerate().take(V_BLOCKS) {
                    let c = j * 16;
                    if c + 16 <= H {
                        _mm512_storeu_ps(op.add(c), val);
                    } else {
                        _mm512_mask_storeu_ps(op.add(c), h_mask, val);
                    }
                }
            }
            r += 6;
        }
    }
}

/// Path C: Direct zero-alloc AVX-512 attention for single CLS queries or n < 4.
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
pub(super) unsafe fn attn_cls_avx512<const H: usize, const V_BLOCKS: usize>(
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
    sc: &mut AttnScratch,
) {
    let n_pad16 = n.next_multiple_of(16);
    sc.scores.resize(n_pad16, f32::NEG_INFINITY);

    // SAFETY: caller verified avx512f, bw, vl and slice bounds.
    unsafe {
        let h_mask: u16 = if H == V_BLOCKS * 16 {
            0xffff
        } else {
            (1u16 << (H - 32)) - 1
        };
        let load_h = |ptr: *const f32| -> [__m512; V_BLOCKS] {
            std::array::from_fn(|j| {
                let c = j * 16;
                if c + 16 <= H {
                    _mm512_loadu_ps(ptr.add(c))
                } else {
                    _mm512_maskz_loadu_ps(h_mask, ptr.add(c))
                }
            })
        };
        let k_base = src.as_ptr().add(head_offset);
        let v_base = src.as_ptr().add(width + head_offset);
        let neg_inf = _mm512_set1_ps(f32::NEG_INFINITY);
        let in_scale = input_scale.unwrap_or(1.0);
        let q_factor = if input_scale.is_some() {
            in_scale * in_scale
        } else {
            score_scale
        };
        let qf_v = _mm512_set1_ps(q_factor);

        for row in 0..queries {
            let qp = match cls {
                Some(q) => q.as_ptr().add(head_offset),
                None => src.as_ptr().add(row * stride + 2 * width + head_offset),
            };
            let mut qv = load_h(qp);
            for v in &mut qv {
                *v = _mm512_mul_ps(*v, qf_v);
            }
            let sptr = sc.scores.as_mut_ptr();
            let mut t = 0;
            while t + 4 <= n {
                let mut d0 = _mm512_setzero_ps();
                let mut d1 = _mm512_setzero_ps();
                let mut d2 = _mm512_setzero_ps();
                let mut d3 = _mm512_setzero_ps();
                let k0 = load_h(k_base.add(t * stride));
                let k1 = load_h(k_base.add((t + 1) * stride));
                let k2 = load_h(k_base.add((t + 2) * stride));
                let k3 = load_h(k_base.add((t + 3) * stride));
                for j in 0..V_BLOCKS {
                    d0 = _mm512_fmadd_ps(qv[j], k0[j], d0);
                    d1 = _mm512_fmadd_ps(qv[j], k1[j], d1);
                    d2 = _mm512_fmadd_ps(qv[j], k2[j], d2);
                    d3 = _mm512_fmadd_ps(qv[j], k3[j], d3);
                }
                *sptr.add(t) = _mm512_reduce_add_ps(d0);
                *sptr.add(t + 1) = _mm512_reduce_add_ps(d1);
                *sptr.add(t + 2) = _mm512_reduce_add_ps(d2);
                *sptr.add(t + 3) = _mm512_reduce_add_ps(d3);
                t += 4;
            }
            while t < n {
                let mut d0 = _mm512_setzero_ps();
                let k0 = load_h(k_base.add(t * stride));
                for j in 0..V_BLOCKS {
                    d0 = _mm512_fmadd_ps(qv[j], k0[j], d0);
                }
                *sptr.add(t) = _mm512_reduce_add_ps(d0);
                t += 1;
            }
            for pad_t in n..n_pad16 {
                *sptr.add(pad_t) = f32::NEG_INFINITY;
            }
            // Softmax over n_pad16
            let mut mx = neg_inf;
            for j in (0..n_pad16).step_by(16) {
                mx = _mm512_max_ps(mx, _mm512_loadu_ps(sptr.add(j)));
            }
            let max_v = _mm512_set1_ps(_mm512_reduce_max_ps(mx));
            let mut sum = _mm512_setzero_ps();
            for j in (0..n_pad16).step_by(16) {
                let e = exp512_ps(_mm512_sub_ps(_mm512_loadu_ps(sptr.add(j)), max_v));
                _mm512_storeu_ps(sptr.add(j), e);
                sum = _mm512_add_ps(sum, e);
            }
            let inv = 1.0 / _mm512_reduce_add_ps(sum);

            let mut acc = [_mm512_setzero_ps(); V_BLOCKS];
            let mut t = 0;
            while t + 4 <= n {
                let w0 = _mm512_set1_ps(*sptr.add(t) * inv);
                let w1 = _mm512_set1_ps(*sptr.add(t + 1) * inv);
                let w2 = _mm512_set1_ps(*sptr.add(t + 2) * inv);
                let w3 = _mm512_set1_ps(*sptr.add(t + 3) * inv);
                let v0 = load_h(v_base.add(t * stride));
                let v1 = load_h(v_base.add((t + 1) * stride));
                let v2 = load_h(v_base.add((t + 2) * stride));
                let v3 = load_h(v_base.add((t + 3) * stride));
                for j in 0..V_BLOCKS {
                    acc[j] = _mm512_fmadd_ps(w0, v0[j], acc[j]);
                    acc[j] = _mm512_fmadd_ps(w1, v1[j], acc[j]);
                    acc[j] = _mm512_fmadd_ps(w2, v2[j], acc[j]);
                    acc[j] = _mm512_fmadd_ps(w3, v3[j], acc[j]);
                }
                t += 4;
            }
            while t < n {
                let w0 = _mm512_set1_ps(*sptr.add(t) * inv);
                let v0 = load_h(v_base.add(t * stride));
                for j in 0..V_BLOCKS {
                    acc[j] = _mm512_fmadd_ps(w0, v0[j], acc[j]);
                }
                t += 1;
            }
            let op = dst_ptr.add(row * width + head_offset);
            for (j, &val) in acc.iter().enumerate().take(V_BLOCKS) {
                let c = j * 16;
                if c + 16 <= H {
                    _mm512_storeu_ps(op.add(c), val);
                } else {
                    _mm512_mask_storeu_ps(op.add(c), h_mask, val);
                }
            }
        }
    }
}

/// Internal raw-pointer head runner so parallel callers never construct
/// overlapping `&mut [f32]` slices over the same output buffer.
#[allow(clippy::too_many_arguments)]
unsafe fn run_head_raw(
    head: usize,
    use_bf16: bool,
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
    scratch: &mut AttnScratch,
) {
    assert!(super::simd_avx512::avx512_base_supported());
    let q_scale = input_scale.unwrap_or(score_scale);
    let k_scale = input_scale.unwrap_or(1.0);
    // SAFETY: avx512 base (and bf16 when use_bf16) checked; caller validates shapes & disjointness.
    unsafe {
        if cls.is_some() || n < 16 {
            match head {
                32 => attn_cls_avx512::<32, 2>(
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
                    scratch,
                ),
                36 => attn_cls_avx512::<36, 3>(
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
                    scratch,
                ),
                64 => attn_cls_avx512::<64, 4>(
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
                    scratch,
                ),
                _ => unreachable!(),
            }
        } else if use_bf16 {
            assert!(super::simd_avx512::avx512_bf16_supported());
            match head {
                32 => attn_bf16_head::<32, 32, 2>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                36 => attn_bf16_head::<36, 48, 3>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                64 => attn_bf16_head::<64, 64, 4>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                _ => unreachable!(),
            }
        } else {
            match head {
                32 => attn_fp32_head::<32, 32, 2>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                36 => attn_fp32_head::<36, 48, 3>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                64 => attn_fp32_head::<64, 64, 4>(
                    n,
                    width,
                    stride,
                    head_offset,
                    q_scale,
                    k_scale,
                    src,
                    dst_ptr,
                    scratch,
                ),
                _ => unreachable!(),
            }
        }
    }
}

/// Safe dispatcher for a single head of a sentence using AVX-512 kernels.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_head(
    head: usize,
    use_bf16: bool,
    n: usize,
    width: usize,
    stride: usize,
    head_offset: usize,
    input_scale: Option<f32>,
    score_scale: f32,
    src: &[f32],
    cls: Option<&[f32]>,
    dst: &mut [f32],
    scratch: &mut AttnScratch,
) {
    let queries = dst.len() / width;
    // SAFETY: exclusive `&mut [f32]` ownership covers `queries * width` elements.
    unsafe {
        run_head_raw(
            head,
            use_bf16,
            n,
            queries,
            width,
            stride,
            head_offset,
            input_scale,
            score_scale,
            src,
            cls,
            dst.as_mut_ptr(),
            scratch,
        );
    }
}

/// Safe parallel dispatcher splitting all `(span, head)` pairs across Rayon
/// workers using disjoint head column slices.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn run_heads_parallel(
    jobs: Vec<(&[f32], Option<&[f32]>, &mut [f32], usize)>,
    width: usize,
    heads: usize,
    head: usize,
    use_bf16: bool,
    input_scale: Option<f32>,
    score_scale: f32,
    head_scratch: &'static std::thread::LocalKey<std::cell::RefCell<AttnScratch>>,
) {
    use rayon::prelude::*;
    let tasks: Vec<(usize, usize)> = (0..jobs.len())
        .flat_map(|si| (0..heads).map(move |hi| (si, hi)))
        .collect();
    let job_addrs: Vec<(usize, usize, Option<usize>, usize, usize)> = jobs
        .iter()
        .map(|(src, q, dst, n)| {
            (
                src.as_ptr() as usize,
                src.len(),
                q.map(|s| s.as_ptr() as usize),
                dst.as_ptr() as usize,
                *n,
            )
        })
        .collect();
    tasks.into_par_iter().for_each(|(si, hi)| {
        let (saddr, slen, qaddr, daddr, n) = job_addrs[si];
        let queries = if qaddr.is_some() { 1 } else { n };
        let stride = slen / n;
        // SAFETY: each (si, hi) task writes a strictly disjoint column range
        // `[hi*head .. hi*head+head)` via raw pointer (no overlapping `&mut [f32]`).
        unsafe {
            let src = std::slice::from_raw_parts(saddr as *const f32, slen);
            let q = qaddr.map(|p| std::slice::from_raw_parts(p as *const f32, width));
            head_scratch.with(|cell| {
                let mut sc = cell.borrow_mut();
                run_head_raw(
                    head,
                    use_bf16,
                    n,
                    queries,
                    width,
                    stride,
                    hi * head,
                    input_scale,
                    score_scale,
                    src,
                    q,
                    daddr as *mut f32,
                    &mut sc,
                );
            });
        }
    });
    drop(jobs);
}
