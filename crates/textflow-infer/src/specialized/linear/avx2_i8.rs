//! x86-64 non-AVX-512 exact integer projections (zero 7-bit split double-GEMM):
//! - AVX-VNNI (`avxvnni`): single-pass `_mm256_dpbusd_avx_epi32` (u8 * i8 -> i32)
//! - Baseline AVX2 (`avx2i8`): single-pass `vpmovsxbw` + `vpmaddwd` + `vpaddd`
//!   with adjacent `(u8, u8)` zero-extended to `(i16, i16)` pairs. Since
//!   `u8 * i8 in [-32640, 32385]` and pair sums fit comfortably in `i32`,
//!   there is zero 16-bit saturation and bit-exact agreement with scalar/VNNI.
use super::{MAX_ROWS, MAX_WIDTH, QuantBuf};
use rayon::prelude::*;
use std::arch::x86_64::*;
use std::cell::RefCell;

const ROWS: usize = 6;
const COLS: usize = 16; // 2 YMM vectors of 8 i32 lanes
const PANEL_COLS: usize = 32;
const MC: usize = 48;
const KC_GROUPS_VNNI: usize = 64; // 256 bytes K
const KC_PAIRS_AVX2: usize = 128; // 256 bytes K

thread_local! {
    static A_PACK_I32: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

#[inline]
pub(super) fn avxvnni_supported() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("avxvnni")
}

#[inline]
pub(super) fn avx2_supported() -> bool {
    is_x86_feature_detected!("avx2")
}

/// Exact single-pass AVX-VNNI (`u8 x i8 -> i32`) projection.
pub(super) struct PackedVnni {
    input: usize,
    output: usize,
    panel: Vec<i8>,
    sums: Vec<i32>,
    scales: Vec<f32>,
}

impl PackedVnni {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && input.is_multiple_of(4)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(PANEL_COLS)
            && avxvnni_supported()
    }

    pub(super) fn new(input: usize, weights: &[i8], scales: Vec<f32>) -> Self {
        let output = scales.len();
        assert!(Self::supported(input, output));
        assert_eq!(weights.len(), input * output);
        let sums = weights
            .chunks_exact(input)
            .map(|row| row.iter().copied().map(i32::from).sum())
            .collect();
        let groups = input / 4;
        // Pack as [col_block(16)][k/4][16 * 4 i8]
        let mut panel = vec![0i8; weights.len()];
        let mut col = 0;
        while col < output {
            let base = col * input;
            for g in 0..groups {
                for j in 0..COLS {
                    let src = (col + j) * input + g * 4;
                    let dst = base + g * COLS * 4 + j * 4;
                    panel[dst..dst + 4].copy_from_slice(&weights[src..src + 4]);
                }
            }
            col += COLS;
        }
        Self {
            input,
            output,
            panel,
            sums,
            scales,
        }
    }

    pub(super) fn run(&self, x: &QuantBuf, bias: &[f32], out: &mut [f32], parallel: bool) {
        let m = x.zeros.len();
        let n = self.output;
        assert!(m <= MAX_ROWS);
        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            out.par_chunks_mut(rows * n)
                .enumerate()
                .for_each(|(i, dst)| unsafe { self.project(x, bias, i * rows, dst) });
        } else {
            unsafe { self.project(x, bias, 0, out) };
        }
    }

    /// Fused FFN up-projection + same-thread GELU & INT8 quantization on AVX-VNNI.
    pub(super) fn run_gelu_quantize(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        ff_out: &mut [f32],
        q_out: &mut QuantBuf,
        parallel: bool,
    ) -> anyhow::Result<()> {
        let m = x.zeros.len();
        let n = self.output;
        assert!(m <= MAX_ROWS && n <= 4096);
        q_out.prepare(m, n);
        let use_avx2 = super::super::simd_avx2::avx2_fma_supported();
        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        let quant_slice = |dst: &[f32], codes: &mut [u8], zeros: &mut [u8], scales: &mut [f32]| {
            if use_avx2 {
                unsafe {
                    super::super::simd_avx2::gelu_quantize_rows_avx2(dst, n, codes, zeros, scales)
                }
            } else {
                let mut tmp = dst.to_vec();
                super::apply_gelu(&mut tmp, false);
                let mut q = QuantBuf::default();
                q.fill(&tmp, n, false)?;
                codes.copy_from_slice(&q.codes);
                zeros.copy_from_slice(&q.zeros);
                scales.copy_from_slice(&q.scales);
                Ok(())
            }
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            ff_out
                .par_chunks_mut(rows * n)
                .zip(q_out.codes.par_chunks_mut(rows * n))
                .zip(q_out.zeros.par_chunks_mut(rows))
                .zip(q_out.scales.par_chunks_mut(rows))
                .enumerate()
                .try_for_each(|(i, (((dst, codes), zeros), scales))| {
                    unsafe { self.project(x, bias, i * rows, dst) };
                    quant_slice(dst, codes, zeros, scales)
                })
        } else {
            let mut sub = 0;
            while sub < m {
                let sub_m = (m - sub).min(MC);
                let slice = sub * n..(sub + sub_m) * n;
                unsafe { self.project(x, bias, sub, &mut ff_out[slice.clone()]) };
                quant_slice(
                    &ff_out[slice.clone()],
                    &mut q_out.codes[slice],
                    &mut q_out.zeros[sub..sub + sub_m],
                    &mut q_out.scales[sub..sub + sub_m],
                )?;
                sub += sub_m;
            }
            Ok(())
        }
    }

    #[target_feature(enable = "avx2,avxvnni")]
    unsafe fn project(&self, x: &QuantBuf, bias: &[f32], start: usize, out: &mut [f32]) {
        let n = bias.len();
        let m = out.len() / n;
        let groups = self.input / 4;
        let out_ptr = out.as_mut_ptr();
        A_PACK_I32.with(|cell| {
            let mut a_pack = cell.borrow_mut();
            let mut r = 0;
            while r < m {
                let mc = (m - r).min(MC);
                let need = mc * groups;
                if a_pack.len() < need {
                    a_pack.resize(need, 0);
                }
                let mut rr = 0;
                let mut dst_off = 0;
                let stride_bytes = groups * 4;
                while rr < mc {
                    let rm = (mc - rr).min(ROWS);
                    for g in 0..groups {
                        for u in 0..rm {
                            let v = unsafe {
                                x.codes
                                    .as_ptr()
                                    .add((start + r + rr + u) * stride_bytes + g * 4)
                                    .cast::<i32>()
                                    .read_unaligned()
                            };
                            a_pack[dst_off + u] = v;
                        }
                        dst_off += rm;
                    }
                    rr += rm;
                }
                let dst_base = unsafe { out_ptr.add(r * n) };
                let mut col = 0;
                while col < n {
                    unsafe {
                        self.blis_panel(&a_pack, x, start + r, mc, groups, col, bias, dst_base, n);
                    }
                    col += COLS;
                }
                r += mc;
            }
        });
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2,avxvnni")]
    unsafe fn blis_panel(
        &self,
        a_pack: &[i32],
        x: &QuantBuf,
        row_start: usize,
        mc: usize,
        groups: usize,
        column: usize,
        bias: &[f32],
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let mut c_tile = [0i32; MC * COLS];
        let mut g0 = 0;
        while g0 < groups {
            let gc = (groups - g0).min(KC_GROUPS_VNNI);
            let is_first = g0 == 0;
            let is_last = g0 + gc == groups;
            let p_slice = unsafe { self.panel.as_ptr().add(column * self.input + g0 * COLS * 4) };
            let mut r = 0;
            while r < mc {
                let rm = (mc - r).min(ROWS);
                let a_slice = unsafe { a_pack.as_ptr().add(r * groups + g0 * rm) };
                let c_ptr = unsafe { c_tile.as_mut_ptr().add(r * COLS) };
                let dst = unsafe { out_ptr.add(r * out_stride + column) };
                unsafe {
                    match rm {
                        6 => self.micro::<6>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        1 => self.micro::<1>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        2 => self.micro::<2>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        3 => self.micro::<3>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        4 => self.micro::<4>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        5 => self.micro::<5>(
                            a_slice,
                            p_slice,
                            gc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        _ => unreachable!(),
                    }
                }
                r += rm;
            }
            g0 += gc;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2,avxvnni")]
    unsafe fn micro<const R: usize>(
        &self,
        mut a_ptr: *const i32,
        mut p_ptr: *const i8,
        gc: usize,
        c_ptr: *mut i32,
        is_first: bool,
        is_last: bool,
        x: &QuantBuf,
        row_start: usize,
        column: usize,
        bias: &[f32],
        dst_base: *mut f32,
        out_stride: usize,
    ) {
        let mut acc: [[__m256i; 2]; R] = if is_first {
            [[_mm256_setzero_si256(); 2]; R]
        } else {
            unsafe {
                std::array::from_fn(|u| {
                    [
                        _mm256_loadu_si256(c_ptr.add(u * COLS).cast()),
                        _mm256_loadu_si256(c_ptr.add(u * COLS + 8).cast()),
                    ]
                })
            }
        };
        unsafe {
            for _ in 0..gc {
                let w0 = _mm256_loadu_si256(p_ptr.cast());
                let w1 = _mm256_loadu_si256(p_ptr.add(32).cast());
                for (u, row_acc) in acc.iter_mut().enumerate().take(R) {
                    let av = _mm256_set1_epi32(*a_ptr.add(u));
                    row_acc[0] = _mm256_dpbusd_avx_epi32(row_acc[0], av, w0);
                    row_acc[1] = _mm256_dpbusd_avx_epi32(row_acc[1], av, w1);
                }
                a_ptr = a_ptr.add(R);
                p_ptr = p_ptr.add(COLS * 4);
            }
            if is_last {
                let s0 = _mm256_loadu_si256(self.sums.as_ptr().add(column).cast());
                let s1 = _mm256_loadu_si256(self.sums.as_ptr().add(column + 8).cast());
                let sc0 = _mm256_loadu_ps(self.scales.as_ptr().add(column));
                let sc1 = _mm256_loadu_ps(self.scales.as_ptr().add(column + 8));
                let b0 = _mm256_loadu_ps(bias.as_ptr().add(column));
                let b1 = _mm256_loadu_ps(bias.as_ptr().add(column + 8));
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    let row_idx = row_start + u;
                    let zero = _mm256_set1_epi32(i32::from(x.zeros[row_idx]));
                    let factor = _mm256_set1_ps(x.scales[row_idx]);
                    let raw0 = _mm256_sub_epi32(row_acc[0], _mm256_mullo_epi32(zero, s0));
                    let raw1 = _mm256_sub_epi32(row_acc[1], _mm256_mullo_epi32(zero, s1));
                    let r0 = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_mul_ps(_mm256_cvtepi32_ps(raw0), factor), sc0),
                        b0,
                    );
                    let r1 = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_mul_ps(_mm256_cvtepi32_ps(raw1), factor), sc1),
                        b1,
                    );
                    let dst = dst_base.add(u * out_stride);
                    _mm256_storeu_ps(dst, r0);
                    _mm256_storeu_ps(dst.add(8), r1);
                }
            } else {
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    _mm256_storeu_si256(c_ptr.add(u * COLS).cast(), row_acc[0]);
                    _mm256_storeu_si256(c_ptr.add(u * COLS + 8).cast(), row_acc[1]);
                }
            }
        }
    }
}

/// Exact single-pass AVX2 (`u8 x i8 -> i32`) projection without 16-bit saturation
/// or 7-bit split double-GEMM. Uses `vpmovsxbw` (pre-expanded i16 weight pairs) +
/// `vpmaddwd` with `(u8 as i16, u8 as i16)` pairs.
pub(super) struct PackedAvx2 {
    input: usize,
    output: usize,
    /// Pre-widened `i16` weights laid out as `[col_block(16)][k/2][16 * 2 i16]`.
    panel: Vec<i16>,
    sums: Vec<i32>,
    scales: Vec<f32>,
}

impl PackedAvx2 {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && input.is_multiple_of(4)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(PANEL_COLS)
            && avx2_supported()
    }

    pub(super) fn new(input: usize, weights: &[i8], scales: Vec<f32>) -> Self {
        let output = scales.len();
        assert!(Self::supported(input, output));
        assert_eq!(weights.len(), input * output);
        let sums = weights
            .chunks_exact(input)
            .map(|row| row.iter().copied().map(i32::from).sum())
            .collect();
        let pairs = input / 2;
        let mut panel = vec![0i16; weights.len()];
        let mut col = 0;
        while col < output {
            let base = col * input;
            for p in 0..pairs {
                for j in 0..COLS {
                    let src = (col + j) * input + p * 2;
                    let dst = base + p * COLS * 2 + j * 2;
                    panel[dst] = i16::from(weights[src]);
                    panel[dst + 1] = i16::from(weights[src + 1]);
                }
            }
            col += COLS;
        }
        Self {
            input,
            output,
            panel,
            sums,
            scales,
        }
    }

    pub(super) fn run(&self, x: &QuantBuf, bias: &[f32], out: &mut [f32], parallel: bool) {
        let m = x.zeros.len();
        let n = self.output;
        assert!(m <= MAX_ROWS);
        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            out.par_chunks_mut(rows * n)
                .enumerate()
                .for_each(|(i, dst)| unsafe { self.project(x, bias, i * rows, dst) });
        } else {
            unsafe { self.project(x, bias, 0, out) };
        }
    }

    /// Fused FFN up-projection + same-thread GELU & INT8 quantization on baseline AVX2.
    pub(super) fn run_gelu_quantize(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        ff_out: &mut [f32],
        q_out: &mut QuantBuf,
        parallel: bool,
    ) -> anyhow::Result<()> {
        let m = x.zeros.len();
        let n = self.output;
        assert!(m <= MAX_ROWS && n <= 4096);
        q_out.prepare(m, n);
        let use_avx2 = super::super::simd_avx2::avx2_fma_supported();
        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        let quant_slice = |dst: &[f32], codes: &mut [u8], zeros: &mut [u8], scales: &mut [f32]| {
            if use_avx2 {
                unsafe {
                    super::super::simd_avx2::gelu_quantize_rows_avx2(dst, n, codes, zeros, scales)
                }
            } else {
                let mut tmp = dst.to_vec();
                super::apply_gelu(&mut tmp, false);
                let mut q = QuantBuf::default();
                q.fill(&tmp, n, false)?;
                codes.copy_from_slice(&q.codes);
                zeros.copy_from_slice(&q.zeros);
                scales.copy_from_slice(&q.scales);
                Ok(())
            }
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            ff_out
                .par_chunks_mut(rows * n)
                .zip(q_out.codes.par_chunks_mut(rows * n))
                .zip(q_out.zeros.par_chunks_mut(rows))
                .zip(q_out.scales.par_chunks_mut(rows))
                .enumerate()
                .try_for_each(|(i, (((dst, codes), zeros), scales))| {
                    unsafe { self.project(x, bias, i * rows, dst) };
                    quant_slice(dst, codes, zeros, scales)
                })
        } else {
            let mut sub = 0;
            while sub < m {
                let sub_m = (m - sub).min(MC);
                let slice = sub * n..(sub + sub_m) * n;
                unsafe { self.project(x, bias, sub, &mut ff_out[slice.clone()]) };
                quant_slice(
                    &ff_out[slice.clone()],
                    &mut q_out.codes[slice],
                    &mut q_out.zeros[sub..sub + sub_m],
                    &mut q_out.scales[sub..sub + sub_m],
                )?;
                sub += sub_m;
            }
            Ok(())
        }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn project(&self, x: &QuantBuf, bias: &[f32], start: usize, out: &mut [f32]) {
        let n = bias.len();
        let m = out.len() / n;
        let pairs = self.input / 2;
        let out_ptr = out.as_mut_ptr();
        A_PACK_I32.with(|cell| {
            let mut a_pack = cell.borrow_mut();
            let mut r = 0;
            while r < m {
                let mc = (m - r).min(MC);
                let need = mc * pairs;
                if a_pack.len() < need {
                    a_pack.resize(need, 0);
                }
                let mut rr = 0;
                let mut dst_off = 0;
                let k = self.input;
                while rr < mc {
                    let rm = (mc - rr).min(ROWS);
                    for p in 0..pairs {
                        for u in 0..rm {
                            let row = (start + r + rr + u) * k + p * 2;
                            let a0 = i32::from(x.codes[row]);
                            let a1 = i32::from(x.codes[row + 1]);
                            a_pack[dst_off + u] = a0 | (a1 << 16);
                        }
                        dst_off += rm;
                    }
                    rr += rm;
                }
                let dst_base = unsafe { out_ptr.add(r * n) };
                let mut col = 0;
                while col < n {
                    unsafe {
                        self.blis_panel(&a_pack, x, start + r, mc, pairs, col, bias, dst_base, n);
                    }
                    col += COLS;
                }
                r += mc;
            }
        });
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2")]
    unsafe fn blis_panel(
        &self,
        a_pack: &[i32],
        x: &QuantBuf,
        row_start: usize,
        mc: usize,
        pairs: usize,
        column: usize,
        bias: &[f32],
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let mut c_tile = [0i32; MC * COLS];
        let mut p0 = 0;
        while p0 < pairs {
            let pc = (pairs - p0).min(KC_PAIRS_AVX2);
            let is_first = p0 == 0;
            let is_last = p0 + pc == pairs;
            let p_slice = unsafe { self.panel.as_ptr().add(column * self.input + p0 * COLS * 2) };
            let mut r = 0;
            while r < mc {
                let rm = (mc - r).min(ROWS);
                let a_slice = unsafe { a_pack.as_ptr().add(r * pairs + p0 * rm) };
                let c_ptr = unsafe { c_tile.as_mut_ptr().add(r * COLS) };
                let dst = unsafe { out_ptr.add(r * out_stride + column) };
                unsafe {
                    match rm {
                        6 => self.micro::<6>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        1 => self.micro::<1>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        2 => self.micro::<2>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        3 => self.micro::<3>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        4 => self.micro::<4>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        5 => self.micro::<5>(
                            a_slice,
                            p_slice,
                            pc,
                            c_ptr,
                            is_first,
                            is_last,
                            x,
                            row_start + r,
                            column,
                            bias,
                            dst,
                            out_stride,
                        ),
                        _ => unreachable!(),
                    }
                }
                r += rm;
            }
            p0 += pc;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx2")]
    unsafe fn micro<const R: usize>(
        &self,
        mut a_ptr: *const i32,
        mut p_ptr: *const i16,
        pc: usize,
        c_ptr: *mut i32,
        is_first: bool,
        is_last: bool,
        x: &QuantBuf,
        row_start: usize,
        column: usize,
        bias: &[f32],
        dst_base: *mut f32,
        out_stride: usize,
    ) {
        let mut acc: [[__m256i; 2]; R] = if is_first {
            [[_mm256_setzero_si256(); 2]; R]
        } else {
            unsafe {
                std::array::from_fn(|u| {
                    [
                        _mm256_loadu_si256(c_ptr.add(u * COLS).cast()),
                        _mm256_loadu_si256(c_ptr.add(u * COLS + 8).cast()),
                    ]
                })
            }
        };
        unsafe {
            for _ in 0..pc {
                let w0 = _mm256_loadu_si256(p_ptr.cast());
                let w1 = _mm256_loadu_si256(p_ptr.add(16).cast());
                for (u, row_acc) in acc.iter_mut().enumerate().take(R) {
                    let av = _mm256_set1_epi32(*a_ptr.add(u));
                    row_acc[0] = _mm256_add_epi32(row_acc[0], _mm256_madd_epi16(av, w0));
                    row_acc[1] = _mm256_add_epi32(row_acc[1], _mm256_madd_epi16(av, w1));
                }
                a_ptr = a_ptr.add(R);
                p_ptr = p_ptr.add(COLS * 2);
            }
            if is_last {
                let s0 = _mm256_loadu_si256(self.sums.as_ptr().add(column).cast());
                let s1 = _mm256_loadu_si256(self.sums.as_ptr().add(column + 8).cast());
                let sc0 = _mm256_loadu_ps(self.scales.as_ptr().add(column));
                let sc1 = _mm256_loadu_ps(self.scales.as_ptr().add(column + 8));
                let b0 = _mm256_loadu_ps(bias.as_ptr().add(column));
                let b1 = _mm256_loadu_ps(bias.as_ptr().add(column + 8));
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    let row_idx = row_start + u;
                    let zero = _mm256_set1_epi32(i32::from(x.zeros[row_idx]));
                    let factor = _mm256_set1_ps(x.scales[row_idx]);
                    let raw0 = _mm256_sub_epi32(row_acc[0], _mm256_mullo_epi32(zero, s0));
                    let raw1 = _mm256_sub_epi32(row_acc[1], _mm256_mullo_epi32(zero, s1));
                    let r0 = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_mul_ps(_mm256_cvtepi32_ps(raw0), factor), sc0),
                        b0,
                    );
                    let r1 = _mm256_add_ps(
                        _mm256_mul_ps(_mm256_mul_ps(_mm256_cvtepi32_ps(raw1), factor), sc1),
                        b1,
                    );
                    let dst = dst_base.add(u * out_stride);
                    _mm256_storeu_ps(dst, r0);
                    _mm256_storeu_ps(dst.add(8), r1);
                }
            } else {
                for (u, row_acc) in acc.iter().enumerate().take(R) {
                    _mm256_storeu_si256(c_ptr.add(u * COLS).cast(), row_acc[0]);
                    _mm256_storeu_si256(c_ptr.add(u * COLS + 8).cast(), row_acc[1]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rten_simd::SimdUnaryOp;
    use rten_vecmath::Gelu;

    #[test]
    fn avx2_i8_fused_gelu_quantize_matches_separate() {
        if !avx2_supported() {
            return;
        }
        let k = 64usize;
        let n = 64usize;
        let m = 13usize;
        let w: Vec<i8> = (0..n * k).map(|i| ((i % 27) as i8) - 13).collect();
        let scales: Vec<f32> = (0..n).map(|i| 0.01 + (i % 5) as f32 * 0.005).collect();
        let bias: Vec<f32> = (0..n).map(|i| ((i % 9) as f32 - 4.0) * 0.05).collect();
        let x = QuantBuf {
            codes: (0..m * k).map(|i| ((i * 7 + 3) % 256) as u8).collect(),
            zeros: (0..m).map(|i| 100 + (i % 20) as u8).collect(),
            scales: (0..m).map(|i| 0.02 + (i % 4) as f32 * 0.005).collect(),
            ..QuantBuf::default()
        };
        let p = PackedAvx2::new(k, &w, scales.clone());
        let mut ff_sep = vec![0.0f32; m * n];
        p.run(&x, &bias, &mut ff_sep, false);
        Gelu {}.map_mut(&mut ff_sep);
        let mut q_sep = QuantBuf::default();
        q_sep.fill(&ff_sep, n, false).unwrap();

        let mut ff_fused = vec![0.0f32; m * n];
        let mut q_fused = QuantBuf::default();
        p.run_gelu_quantize(&x, &bias, &mut ff_fused, &mut q_fused, false)
            .unwrap();
        for i in 0..m {
            assert!((q_fused.scales[i] - q_sep.scales[i]).abs() < 1e-5);
            assert!(q_fused.zeros[i].abs_diff(q_sep.zeros[i]) <= 1);
        }
        for i in 0..m * n {
            assert!(q_fused.codes[i].abs_diff(q_sep.codes[i]) <= 1, "i={i}");
        }
        if avxvnni_supported() {
            let pv = PackedVnni::new(k, &w, scales);
            let mut ff_v = vec![0.0f32; m * n];
            let mut q_v = QuantBuf::default();
            pv.run_gelu_quantize(&x, &bias, &mut ff_v, &mut q_v, true)
                .unwrap();
            for i in 0..m * n {
                assert!(q_v.codes[i].abs_diff(q_sep.codes[i]) <= 1, "vnni i={i}");
            }
        }
    }
}
