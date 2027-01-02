//! x86-64 AVX2+FMA FP32 projection with 32-byte aligned panels, BLIS
//! `r_tile(MC=36) -> pack_a(fused finite) -> col(32) -> k0(KC=64) -> u6` cache
//! blocking (6x16 micro-kernel: 12 YMM accumulators, zero spills), and optional
//! compile-time `FUSE_GELU`.
use super::{MAX_ROWS, MAX_WIDTH};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::arch::x86_64::*;
use std::cell::RefCell;

const ROWS: usize = 6;
const COLS: usize = 16; // 2 YMM vectors of 8 f32
const PANEL_COLS: usize = 32;
const MC: usize = 36;
const KC: usize = 64;

thread_local! {
    static A_PACK_AVX2: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct Packed {
    input: usize,
    output: usize,
    panel: Vec<f32>,
}

#[inline]
pub(super) fn avx2_fma_supported() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
}

/// Fast Cody-Waite expf on AVX2 (< 1e-6 rel error).
#[inline(always)]
#[target_feature(enable = "avx2,fma")]
pub(in crate::specialized) unsafe fn exp256_ps(x_orig: __m256) -> __m256 {
    let hi = _mm256_set1_ps(88.376_26_f32);
    let lo = _mm256_set1_ps(-87.336_55_f32);
    let x = _mm256_min_ps(_mm256_max_ps(x_orig, lo), hi);
    let log2e = _mm256_set1_ps(std::f32::consts::LOG2_E);
    let ln2_hi = _mm256_set1_ps(0.693_145_75_f32);
    let ln2_lo = _mm256_set1_ps(1.428_606_8e-6_f32);
    let z = _mm256_round_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(_mm256_mul_ps(
        x, log2e,
    ));
    let r = _mm256_fnmadd_ps(z, ln2_lo, _mm256_fnmadd_ps(z, ln2_hi, x));
    let p = _mm256_fmadd_ps(
        _mm256_set1_ps(1.388_888_9e-3_f32),
        r,
        _mm256_set1_ps(8.333_333e-3_f32),
    );
    let p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(4.166_666_8e-2_f32));
    let p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(1.666_666_7e-1_f32));
    let p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(0.5));
    let p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(1.0));
    let p = _mm256_fmadd_ps(p, r, _mm256_set1_ps(1.0));
    let zi = _mm256_cvtps_epi32(z);
    let pow2 = _mm256_castsi256_ps(_mm256_slli_epi32(
        _mm256_add_epi32(zi, _mm256_set1_epi32(127)),
        23,
    ));
    let res = _mm256_mul_ps(p, pow2);
    let active = _mm256_cmp_ps::<_CMP_GE_OQ>(x_orig, lo);
    _mm256_and_ps(res, active)
}

/// Exact-erf GELU on AVX2 (Abramowitz & Stegun 7.1.26, < 5e-7 abs error).
#[inline(always)]
#[target_feature(enable = "avx2,fma")]
pub(in crate::specialized) unsafe fn gelu256_ps(x: __m256) -> __m256 {
    let inv_sqrt2 = _mm256_set1_ps(std::f32::consts::FRAC_1_SQRT_2);
    let sign_mask = _mm256_set1_epi32(0x7fff_ffff_u32 as i32);
    let u = _mm256_mul_ps(x, inv_sqrt2);
    let abs_u = _mm256_castsi256_ps(_mm256_and_si256(_mm256_castps_si256(u), sign_mask));
    let one = _mm256_set1_ps(1.0);
    let denom = _mm256_fmadd_ps(_mm256_set1_ps(0.327_591_1_f32), abs_u, one);
    let t = _mm256_div_ps(one, denom);
    let poly = _mm256_fmadd_ps(
        _mm256_set1_ps(1.061_405_4_f32),
        t,
        _mm256_set1_ps(-1.453_152_f32),
    );
    let poly = _mm256_fmadd_ps(poly, t, _mm256_set1_ps(1.421_413_7_f32));
    let poly = _mm256_fmadd_ps(poly, t, _mm256_set1_ps(-0.284_496_72_f32));
    let poly = _mm256_fmadd_ps(poly, t, _mm256_set1_ps(0.254_829_6_f32));
    let poly = _mm256_mul_ps(poly, t);
    let neg_u2 = _mm256_mul_ps(_mm256_set1_ps(-1.0), _mm256_mul_ps(abs_u, abs_u));
    let e = unsafe { exp256_ps(neg_u2) };
    let erf_abs = _mm256_fnmadd_ps(poly, e, one);
    let sign_bit = _mm256_and_si256(_mm256_castps_si256(x), _mm256_set1_epi32(i32::MIN));
    let erf_x = _mm256_castsi256_ps(_mm256_or_si256(_mm256_castps_si256(erf_abs), sign_bit));
    _mm256_mul_ps(
        _mm256_mul_ps(_mm256_set1_ps(0.5), x),
        _mm256_add_ps(one, erf_x),
    )
}

#[target_feature(enable = "avx2")]
unsafe fn finite_avx2_inner(x: &[f32]) -> bool {
    let abs_mask = _mm256_set1_epi32(0x7fff_ffff_u32 as i32);
    let inf = _mm256_set1_epi32(f32::INFINITY.to_bits() as i32);
    let mut bad = _mm256_setzero_si256();
    let mut i = 0;
    let len = x.len();
    unsafe {
        let p = x.as_ptr().cast::<i32>();
        while i + 8 <= len {
            let b = _mm256_and_si256(_mm256_loadu_si256(p.add(i).cast()), abs_mask);
            // signed cmpgt works for abs bits because bit 31 is 0.
            let ge_inf = _mm256_cmpgt_epi32(b, _mm256_sub_epi32(inf, _mm256_set1_epi32(1)));
            bad = _mm256_or_si256(bad, ge_inf);
            i += 8;
        }
    }
    if _mm256_movemask_ps(_mm256_castsi256_ps(bad)) != 0 {
        return false;
    }
    x[i..].iter().all(|v| v.is_finite())
}

pub(super) fn finite_avx2(x: &[f32]) -> bool {
    assert!(is_x86_feature_detected!("avx2"));
    // SAFETY: avx2 verified.
    unsafe { finite_avx2_inner(x) }
}

impl Packed {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(PANEL_COLS)
            && avx2_fma_supported()
    }

    pub(super) fn new(input: usize, weights: &[f32], output: usize) -> Self {
        assert!(Self::supported(input, output));
        assert_eq!(weights.len(), input * output);
        let mut panel = vec![0.0f32; weights.len()];
        // Pack as [col_block(16)][k][16]
        let mut col = 0;
        while col < output {
            let base = col * input;
            for d in 0..input {
                for j in 0..COLS {
                    panel[base + d * COLS + j] = weights[(col + j) * input + d];
                }
            }
            col += COLS;
        }
        Self {
            input,
            output,
            panel,
        }
    }

    pub(super) fn run_into(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        self.dispatch::<false>(x, bias, out, parallel)
    }

    pub(super) fn run_into_gelu(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        self.dispatch::<true>(x, bias, out, parallel)
    }

    fn dispatch<const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        let m = x.len() / self.input;
        let n = self.output;
        assert!((1..=MAX_ROWS).contains(&m));
        assert_eq!(x.len(), m * self.input);
        assert_eq!(bias.len(), n);
        assert_eq!(out.len(), m * n);
        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            out.par_chunks_mut(rows * n)
                .enumerate()
                .try_for_each(|(i, dst)| unsafe {
                    self.project::<FUSE_GELU>(x, bias, i * rows, dst)
                })
        } else {
            unsafe { self.project::<FUSE_GELU>(x, bias, 0, out) }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    unsafe fn pack_a_check_finite(
        x: &[f32],
        start: usize,
        mc: usize,
        k: usize,
        packed: &mut [f32],
    ) -> bool {
        let mut r = 0;
        let mut dst_off = 0;
        unsafe {
            let dp = packed.as_mut_ptr();
            while r < mc {
                let rm = (mc - r).min(ROWS);
                for d in 0..k {
                    for u in 0..rm {
                        *dp.add(dst_off + u) = *x.as_ptr().add((start + r + u) * k + d);
                    }
                    dst_off += rm;
                }
                r += rm;
            }
            finite_avx2_inner(&packed[..mc * k])
        }
    }

    #[target_feature(enable = "avx2,fma")]
    unsafe fn project<const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        start: usize,
        out: &mut [f32],
    ) -> Result<()> {
        let n = bias.len();
        let m = out.len() / n;
        let k = self.input;
        let out_ptr = out.as_mut_ptr();
        let ok = A_PACK_AVX2.with(|cell| {
            let mut a_pack = cell.borrow_mut();
            let mut r = 0;
            while r < m {
                let mc = (m - r).min(MC);
                let need = mc * k;
                if a_pack.len() < need {
                    a_pack.resize(need, 0.0);
                }
                let ok = unsafe { Self::pack_a_check_finite(x, start + r, mc, k, &mut a_pack) };
                if !ok {
                    return false;
                }
                let dst_base = unsafe { out_ptr.add(r * n) };
                let mut col = 0;
                while col < n {
                    unsafe {
                        self.blis_panel::<FUSE_GELU>(&a_pack, mc, k, col, bias, dst_base, n);
                    }
                    col += COLS;
                }
                r += mc;
            }
            true
        });
        ensure!(ok, "投影层输入含非有限数值");
        Ok(())
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn blis_panel<const FUSE_GELU: bool>(
        &self,
        a_pack: &[f32],
        mc: usize,
        k: usize,
        column: usize,
        bias: &[f32],
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let mut c_tile = [0.0f32; MC * COLS];
        let mut k0 = 0;
        while k0 < k {
            let kc = (k - k0).min(KC);
            let is_first = k0 == 0;
            let is_last = k0 + kc == k;
            let p_slice = unsafe { self.panel.as_ptr().add(column * k + k0 * COLS) };
            let mut r = 0;
            while r < mc {
                let rm = (mc - r).min(ROWS);
                let a_slice = unsafe { a_pack.as_ptr().add(r * k + k0 * rm) };
                let c_ptr = unsafe { c_tile.as_mut_ptr().add(r * COLS) };
                let dst = unsafe { out_ptr.add(r * out_stride + column) };
                unsafe {
                    match rm {
                        6 => self.micro::<6, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        1 => self.micro::<1, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        2 => self.micro::<2, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        3 => self.micro::<3, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        4 => self.micro::<4, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        5 => self.micro::<5, FUSE_GELU>(
                            a_slice, p_slice, kc, c_ptr, is_first, is_last, bias, column, dst,
                            out_stride,
                        ),
                        _ => unreachable!(),
                    }
                }
                r += rm;
            }
            k0 += kc;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn micro<const R: usize, const FUSE_GELU: bool>(
        &self,
        mut a_ptr: *const f32,
        mut p_ptr: *const f32,
        kc: usize,
        c_ptr: *mut f32,
        is_first: bool,
        is_last: bool,
        bias: &[f32],
        column: usize,
        dst_base: *mut f32,
        out_stride: usize,
    ) {
        let mut acc: [[__m256; 2]; R] = if is_first {
            [[_mm256_setzero_ps(); 2]; R]
        } else {
            unsafe {
                std::array::from_fn(|u| {
                    [
                        _mm256_loadu_ps(c_ptr.add(u * COLS)),
                        _mm256_loadu_ps(c_ptr.add(u * COLS + 8)),
                    ]
                })
            }
        };
        unsafe {
            for _ in 0..kc {
                let w0 = _mm256_loadu_ps(p_ptr);
                let w1 = _mm256_loadu_ps(p_ptr.add(8));
                for (u, row_acc) in acc.iter_mut().enumerate().take(R) {
                    let av = _mm256_set1_ps(*a_ptr.add(u));
                    row_acc[0] = _mm256_fmadd_ps(av, w0, row_acc[0]);
                    row_acc[1] = _mm256_fmadd_ps(av, w1, row_acc[1]);
                }
                a_ptr = a_ptr.add(R);
                p_ptr = p_ptr.add(COLS);
            }
            if is_last {
                let b0 = _mm256_loadu_ps(bias.as_ptr().add(column));
                let b1 = _mm256_loadu_ps(bias.as_ptr().add(column + 8));
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    let dst = dst_base.add(u * out_stride);
                    let mut v0 = _mm256_add_ps(row_acc[0], b0);
                    let mut v1 = _mm256_add_ps(row_acc[1], b1);
                    if FUSE_GELU {
                        v0 = gelu256_ps(v0);
                        v1 = gelu256_ps(v1);
                    }
                    _mm256_storeu_ps(dst, v0);
                    _mm256_storeu_ps(dst.add(8), v1);
                }
            } else {
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    _mm256_storeu_ps(c_ptr.add(u * COLS), row_acc[0]);
                    _mm256_storeu_ps(c_ptr.add(u * COLS + 8), row_acc[1]);
                }
            }
        }
    }
}
