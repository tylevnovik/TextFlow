//! x86-64 AVX-512 VNNI projection with 64-byte aligned panels, explicit
//! pointer stepping, prefetching, and V=8 wide tiles for small M.
//! Kept strictly free of GELU or runtime epilogue branches so LLVM keeps all
//! 24 ZMM accumulators in registers with zero K-loop stack spills.
use super::super::simd_avx512::AlignedI8;
use super::{MAX_ROWS, MAX_WIDTH, QuantBuf};
use rayon::prelude::*;
use std::arch::x86_64::*;

const ROWS: usize = 6;
const COLS: usize = 64;
const WIDE_COLS: usize = 128;

pub(super) struct Packed {
    input: usize,
    output: usize,
    panel: AlignedI8,
    sums: Vec<i32>,
    scales: Vec<f32>,
}

impl Packed {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && input.is_multiple_of(4)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(32)
            && is_x86_feature_detected!("avx512f")
            && is_x86_feature_detected!("avx512bw")
            && is_x86_feature_detected!("avx512vl")
            && is_x86_feature_detected!("avx512vnni")
    }

    pub(super) fn new(input: usize, weights: &[i8], scales: Vec<f32>) -> Self {
        let output = scales.len();
        assert!(Self::supported(input, output));
        assert_eq!(weights.len(), input * output);
        let sums = weights
            .chunks_exact(input)
            .map(|row| row.iter().copied().map(i32::from).sum())
            .collect();
        const PACK_COLS: usize = 16;
        let groups = input / 4;
        let mut panel = AlignedI8::zeroed(weights.len());
        for (src, dst) in weights
            .chunks(input * COLS)
            .zip(panel.as_mut_slice().chunks_mut(input * COLS))
        {
            let columns = src.len() / input;
            let (src, _) = src.as_chunks::<4>();
            let (dst, _) = dst.as_chunks_mut::<4>();
            for (tile, chunk) in src.chunks_exact(PACK_COLS * groups).enumerate() {
                let offset = tile * PACK_COLS;
                for (d, line) in dst.chunks_exact_mut(columns).enumerate() {
                    let source = chunk[d..].iter().step_by(groups);
                    for (packed, value) in line[offset..offset + PACK_COLS].iter_mut().zip(source) {
                        *packed = *value;
                    }
                }
            }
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
        assert_eq!(x.codes.len(), m * self.input);
        assert_eq!(x.scales.len(), m);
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
                .for_each(|(i, dst)| {
                    // SAFETY: new() gated ISA & shapes; each chunk covers complete rows.
                    unsafe {
                        self.project(x, bias, i * rows, dst);
                    }
                });
        } else if threads > 1 && n >= WIDE_COLS {
            let out_addr = out.as_mut_ptr() as usize;
            let panels = n / COLS;
            (0..panels).into_par_iter().for_each(|p| {
                let col = p * COLS;
                // SAFETY: each worker writes strictly disjoint columns [col..col+64)
                // through raw pointer (no overlapping &mut [f32] aliases).
                unsafe {
                    self.panel_rows::<4>(x, bias, 0, m, col, out_addr as *mut f32, n);
                }
            });
            let rem = n % COLS;
            if rem > 0 {
                // SAFETY: trailing 32-col panel is disjoint.
                unsafe {
                    self.panel_rows::<2>(x, bias, 0, m, n - rem, out.as_mut_ptr(), n);
                }
            }
        } else {
            // SAFETY: new() gated ISA & shapes.
            unsafe {
                self.project(x, bias, 0, out);
            }
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn project(&self, x: &QuantBuf, bias: &[f32], start: usize, out: &mut [f32]) {
        let n = bias.len();
        let m = out.len() / n;
        let out_ptr = out.as_mut_ptr();
        let mut column = 0;
        if m <= 2 {
            while column + WIDE_COLS <= n {
                // SAFETY: two adjacent 64-col panels exist within self.panel.
                unsafe {
                    match m {
                        1 => self.tile_wide::<1>(x, bias, start, column, out_ptr, n),
                        2 => self.tile_wide::<2>(x, bias, start, column, out_ptr, n),
                        _ => unreachable!(),
                    }
                }
                column += WIDE_COLS;
            }
        }
        while column < n {
            // SAFETY: n is a multiple of 32. Remaining is >= 64 or == 32.
            unsafe {
                if n - column >= COLS {
                    self.panel_rows::<4>(x, bias, start, m, column, out_ptr, n);
                    column += COLS;
                } else {
                    self.panel_rows::<2>(x, bias, start, m, column, out_ptr, n);
                    column += 32;
                }
            }
        }
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn tile_wide<const R: usize>(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        start: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let k = self.input;
        let mut acc0 = [[_mm512_setzero_si512(); 4]; R];
        let mut acc1 = [[_mm512_setzero_si512(); 4]; R];
        // SAFETY: panel holds two adjacent 64-col panels, k is multiple of 4.
        unsafe {
            let mut p0 = self.panel.as_ptr().add(column * k);
            let mut p1 = p0.add(COLS * k);
            let mut a_ptrs: [*const u8; R] =
                std::array::from_fn(|u| x.codes.as_ptr().add((start + u) * k));
            let end = p0.add(k * COLS);
            while p0 < end {
                _mm_prefetch::<_MM_HINT_T0>(p0.wrapping_add(1024).cast());
                _mm_prefetch::<_MM_HINT_T0>(p1.wrapping_add(1024).cast());
                let w00 = _mm512_load_si512(p0.cast());
                let w01 = _mm512_load_si512(p0.add(64).cast());
                let w02 = _mm512_load_si512(p0.add(128).cast());
                let w03 = _mm512_load_si512(p0.add(192).cast());
                let w10 = _mm512_load_si512(p1.cast());
                let w11 = _mm512_load_si512(p1.add(64).cast());
                let w12 = _mm512_load_si512(p1.add(128).cast());
                let w13 = _mm512_load_si512(p1.add(192).cast());
                for u in 0..R {
                    let av = _mm512_set1_epi32(a_ptrs[u].cast::<i32>().read_unaligned());
                    acc0[u][0] = _mm512_dpbusd_epi32(acc0[u][0], av, w00);
                    acc0[u][1] = _mm512_dpbusd_epi32(acc0[u][1], av, w01);
                    acc0[u][2] = _mm512_dpbusd_epi32(acc0[u][2], av, w02);
                    acc0[u][3] = _mm512_dpbusd_epi32(acc0[u][3], av, w03);
                    acc1[u][0] = _mm512_dpbusd_epi32(acc1[u][0], av, w10);
                    acc1[u][1] = _mm512_dpbusd_epi32(acc1[u][1], av, w11);
                    acc1[u][2] = _mm512_dpbusd_epi32(acc1[u][2], av, w12);
                    acc1[u][3] = _mm512_dpbusd_epi32(acc1[u][3], av, w13);
                    a_ptrs[u] = a_ptrs[u].add(4);
                }
                p0 = p0.add(256);
                p1 = p1.add(256);
            }
            for u in 0..R {
                let row_idx = start + u;
                let zero = _mm512_set1_epi32(i32::from(x.zeros[row_idx]));
                let factor = _mm512_set1_ps(x.scales[row_idx]);
                let dst = out_ptr.add(u * out_stride + column);
                for (j, &a0) in acc0[u].iter().enumerate() {
                    let col = column + j * 16;
                    let sum = _mm512_loadu_si512(self.sums.as_ptr().add(col).cast());
                    let raw = _mm512_sub_epi32(a0, _mm512_mullo_epi32(zero, sum));
                    let val = _mm512_mul_ps(_mm512_cvtepi32_ps(raw), factor);
                    let scaled = _mm512_mul_ps(val, _mm512_loadu_ps(self.scales.as_ptr().add(col)));
                    let result = _mm512_add_ps(scaled, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    _mm512_storeu_ps(dst.add(j * 16), result);
                }
                for (j, &a1) in acc1[u].iter().enumerate() {
                    let col = column + COLS + j * 16;
                    let sum = _mm512_loadu_si512(self.sums.as_ptr().add(col).cast());
                    let raw = _mm512_sub_epi32(a1, _mm512_mullo_epi32(zero, sum));
                    let val = _mm512_mul_ps(_mm512_cvtepi32_ps(raw), factor);
                    let scaled = _mm512_mul_ps(val, _mm512_loadu_ps(self.scales.as_ptr().add(col)));
                    let result = _mm512_add_ps(scaled, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    _mm512_storeu_ps(dst.add(COLS + j * 16), result);
                }
            }
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn panel_rows<const V: usize>(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        start: usize,
        m: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let mut r = 0;
        while r < m {
            let row = start + r;
            // SAFETY: R never exceeds remaining rows of x or out_ptr.
            unsafe {
                let dst = out_ptr.add(r * out_stride);
                match m - r {
                    ROWS.. => self.tile::<V, ROWS>(x, bias, row, column, dst, out_stride),
                    1 => self.tile::<V, 1>(x, bias, row, column, dst, out_stride),
                    2 => self.tile::<V, 2>(x, bias, row, column, dst, out_stride),
                    3 => self.tile::<V, 3>(x, bias, row, column, dst, out_stride),
                    4 => self.tile::<V, 4>(x, bias, row, column, dst, out_stride),
                    5 => self.tile::<V, 5>(x, bias, row, column, dst, out_stride),
                    _ => unreachable!(),
                }
            }
            r += ROWS;
        }
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn tile<const V: usize, const R: usize>(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        start: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let k = self.input;
        let mut acc = [[_mm512_setzero_si512(); V]; R];
        let step = V * 64;
        // SAFETY: panel is 64-byte aligned and each panel starts on a 64-byte boundary.
        // Clean 1x explicit pointer-stepping K loop keeps all V*R <= 24 accumulators in ZMM.
        unsafe {
            let mut p = self.panel.as_ptr().add(column * k);
            let mut a_ptrs: [*const u8; R] =
                std::array::from_fn(|u| x.codes.as_ptr().add((start + u) * k));
            let groups = k / 4;
            for _ in 0..groups {
                _mm_prefetch::<_MM_HINT_T0>(p.wrapping_add(step * 4).cast());
                let w: [__m512i; V] =
                    std::array::from_fn(|j| _mm512_load_si512(p.add(j * 64).cast()));
                for u in 0..R {
                    let av = _mm512_set1_epi32(a_ptrs[u].cast::<i32>().read_unaligned());
                    for j in 0..V {
                        acc[u][j] = _mm512_dpbusd_epi32(acc[u][j], av, w[j]);
                    }
                    a_ptrs[u] = a_ptrs[u].add(4);
                }
                p = p.add(step);
            }
            for (u, row_acc) in acc.iter().enumerate().take(R) {
                let row_idx = start + u;
                let zero = _mm512_set1_epi32(i32::from(x.zeros[row_idx]));
                let factor = _mm512_set1_ps(x.scales[row_idx]);
                let dst = out_ptr.add(u * out_stride + column);
                for (j, &a) in row_acc.iter().enumerate().take(V) {
                    let col = column + j * 16;
                    let sum = _mm512_loadu_si512(self.sums.as_ptr().add(col).cast());
                    let raw = _mm512_sub_epi32(a, _mm512_mullo_epi32(zero, sum));
                    let val = _mm512_mul_ps(_mm512_cvtepi32_ps(raw), factor);
                    let scaled = _mm512_mul_ps(val, _mm512_loadu_ps(self.scales.as_ptr().add(col)));
                    let result = _mm512_add_ps(scaled, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    _mm512_storeu_ps(dst.add(j * 16), result);
                }
            }
        }
    }
}
