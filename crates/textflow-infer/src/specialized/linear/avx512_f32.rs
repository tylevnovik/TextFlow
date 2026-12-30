//! x86-64 AVX-512 FP32 projection with 64-byte aligned panels, explicit
//! pointer stepping, prefetching, V=8 wide tiles for small M, and compile-time
//! `FUSE_GELU` specialization so plain projections have zero K-loop stack spills.
use super::super::simd_avx512::{AlignedF32, avx512_base_supported, gelu512_ps};
use super::{MAX_ROWS, MAX_WIDTH};
use rayon::prelude::*;
use std::arch::x86_64::*;

const ROWS: usize = 6;
const COLS: usize = 64;
const WIDE_COLS: usize = 128;

pub(super) struct Packed {
    input: usize,
    output: usize,
    panel: AlignedF32,
}

impl Packed {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(32)
            && avx512_base_supported()
    }

    pub(super) fn new(input: usize, weights: &[f32], output: usize) -> Self {
        assert!(Self::supported(input, output));
        assert_eq!(weights.len(), input * output);
        let mut panel = AlignedF32::zeroed(weights.len());
        let dst = panel.as_mut_slice();
        let mut col = 0;
        while col < output {
            let block = if output - col >= COLS { COLS } else { 32 };
            let out_base = col * input;
            for d in 0..input {
                let d_off = out_base + d * block;
                for j in 0..block {
                    dst[d_off + j] = weights[(col + j) * input + d];
                }
            }
            col += block;
        }
        Self {
            input,
            output,
            panel,
        }
    }

    pub(super) fn run_into(&self, x: &[f32], bias: &[f32], out: &mut [f32], parallel: bool) {
        self.dispatch::<false>(x, bias, out, parallel);
    }

    pub(super) fn run_into_gelu(&self, x: &[f32], bias: &[f32], out: &mut [f32], parallel: bool) {
        self.dispatch::<true>(x, bias, out, parallel);
    }

    fn dispatch<const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) {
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
                .for_each(|(i, dst)| {
                    // SAFETY: new() gated ISA & shapes.
                    unsafe {
                        self.project::<FUSE_GELU>(x, bias, i * rows, dst);
                    }
                });
        } else if threads > 1 && n >= WIDE_COLS {
            let out_addr = out.as_mut_ptr() as usize;
            let panels = n / COLS;
            (0..panels).into_par_iter().for_each(|p| {
                let col = p * COLS;
                // SAFETY: each worker writes strictly disjoint columns [col..col+64)
                // via raw pointer (no overlapping &mut [f32] aliases).
                unsafe {
                    self.panel_rows::<4, FUSE_GELU>(x, bias, 0, m, col, out_addr as *mut f32, n);
                }
            });
            let rem = n % COLS;
            if rem > 0 {
                // SAFETY: trailing 32-col panel is disjoint.
                unsafe {
                    self.panel_rows::<2, FUSE_GELU>(x, bias, 0, m, n - rem, out.as_mut_ptr(), n);
                }
            }
        } else {
            // SAFETY: new() gated ISA & shapes.
            unsafe {
                self.project::<FUSE_GELU>(x, bias, 0, out);
            }
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn project<const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        start: usize,
        out: &mut [f32],
    ) {
        let n = bias.len();
        let m = out.len() / n;
        let out_ptr = out.as_mut_ptr();
        let mut column = 0;
        if m <= 2 {
            while column + WIDE_COLS <= n {
                // SAFETY: two adjacent 64-col panels exist within self.panel.
                unsafe {
                    match m {
                        1 => self.tile_wide::<1, FUSE_GELU>(x, bias, start, column, out_ptr, n),
                        2 => self.tile_wide::<2, FUSE_GELU>(x, bias, start, column, out_ptr, n),
                        _ => unreachable!(),
                    }
                }
                column += WIDE_COLS;
            }
        }
        while column < n {
            // SAFETY: n is a multiple of 32.
            unsafe {
                if n - column >= COLS {
                    self.panel_rows::<4, FUSE_GELU>(x, bias, start, m, column, out_ptr, n);
                    column += COLS;
                } else {
                    self.panel_rows::<2, FUSE_GELU>(x, bias, start, m, column, out_ptr, n);
                    column += 32;
                }
            }
        }
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn tile_wide<const R: usize, const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        start: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let k = self.input;
        let mut acc0 = [[_mm512_setzero_ps(); 4]; R];
        let mut acc1 = [[_mm512_setzero_ps(); 4]; R];
        // SAFETY: aligned 64-col panels, k floats per row.
        unsafe {
            let mut p0 = self.panel.as_ptr().add(column * k);
            let mut p1 = p0.add(COLS * k);
            let mut a_ptrs: [*const f32; R] =
                std::array::from_fn(|u| x.as_ptr().add((start + u) * k));
            for _ in 0..k {
                _mm_prefetch::<_MM_HINT_T0>(p0.wrapping_add(256).cast());
                _mm_prefetch::<_MM_HINT_T0>(p1.wrapping_add(256).cast());
                let w00 = _mm512_load_ps(p0);
                let w01 = _mm512_load_ps(p0.add(16));
                let w02 = _mm512_load_ps(p0.add(32));
                let w03 = _mm512_load_ps(p0.add(48));
                let w10 = _mm512_load_ps(p1);
                let w11 = _mm512_load_ps(p1.add(16));
                let w12 = _mm512_load_ps(p1.add(32));
                let w13 = _mm512_load_ps(p1.add(48));
                for u in 0..R {
                    let av = _mm512_set1_ps(*a_ptrs[u]);
                    acc0[u][0] = _mm512_fmadd_ps(av, w00, acc0[u][0]);
                    acc0[u][1] = _mm512_fmadd_ps(av, w01, acc0[u][1]);
                    acc0[u][2] = _mm512_fmadd_ps(av, w02, acc0[u][2]);
                    acc0[u][3] = _mm512_fmadd_ps(av, w03, acc0[u][3]);
                    acc1[u][0] = _mm512_fmadd_ps(av, w10, acc1[u][0]);
                    acc1[u][1] = _mm512_fmadd_ps(av, w11, acc1[u][1]);
                    acc1[u][2] = _mm512_fmadd_ps(av, w12, acc1[u][2]);
                    acc1[u][3] = _mm512_fmadd_ps(av, w13, acc1[u][3]);
                    a_ptrs[u] = a_ptrs[u].add(1);
                }
                p0 = p0.add(COLS);
                p1 = p1.add(COLS);
            }
            for u in 0..R {
                let dst = out_ptr.add(u * out_stride + column);
                for (j, &a0) in acc0[u].iter().enumerate() {
                    let col = column + j * 16;
                    let mut v = _mm512_add_ps(a0, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    if FUSE_GELU {
                        v = gelu512_ps(v);
                    }
                    _mm512_storeu_ps(dst.add(j * 16), v);
                }
                for (j, &a1) in acc1[u].iter().enumerate() {
                    let col = column + COLS + j * 16;
                    let mut v = _mm512_add_ps(a1, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    if FUSE_GELU {
                        v = gelu512_ps(v);
                    }
                    _mm512_storeu_ps(dst.add(COLS + j * 16), v);
                }
            }
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn panel_rows<const V: usize, const FUSE_GELU: bool>(
        &self,
        x: &[f32],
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
            // SAFETY: R <= m - r.
            unsafe {
                let dst = out_ptr.add(r * out_stride);
                match m - r {
                    ROWS.. => {
                        self.tile::<V, ROWS, FUSE_GELU>(x, bias, row, column, dst, out_stride)
                    }
                    1 => self.tile::<V, 1, FUSE_GELU>(x, bias, row, column, dst, out_stride),
                    2 => self.tile::<V, 2, FUSE_GELU>(x, bias, row, column, dst, out_stride),
                    3 => self.tile::<V, 3, FUSE_GELU>(x, bias, row, column, dst, out_stride),
                    4 => self.tile::<V, 4, FUSE_GELU>(x, bias, row, column, dst, out_stride),
                    5 => self.tile::<V, 5, FUSE_GELU>(x, bias, row, column, dst, out_stride),
                    _ => unreachable!(),
                }
            }
            r += ROWS;
        }
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn tile<const V: usize, const R: usize, const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        start: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let k = self.input;
        let mut acc = [[_mm512_setzero_ps(); V]; R];
        let step = V * 16;
        // SAFETY: panel is 64-byte aligned and each step is 32 or 64 floats (128 or 256 bytes).
        unsafe {
            let mut p = self.panel.as_ptr().add(column * k);
            let mut a_ptrs: [*const f32; R] =
                std::array::from_fn(|u| x.as_ptr().add((start + u) * k));
            for _ in 0..k {
                _mm_prefetch::<_MM_HINT_T0>(p.wrapping_add(step * 4).cast());
                let w: [__m512; V] = std::array::from_fn(|j| _mm512_load_ps(p.add(j * 16)));
                for u in 0..R {
                    let av = _mm512_set1_ps(*a_ptrs[u]);
                    for j in 0..V {
                        acc[u][j] = _mm512_fmadd_ps(av, w[j], acc[u][j]);
                    }
                    a_ptrs[u] = a_ptrs[u].add(1);
                }
                p = p.add(step);
            }
            for (u, row_acc) in acc.iter().enumerate().take(R) {
                let dst = out_ptr.add(u * out_stride + column);
                for (j, &a) in row_acc.iter().enumerate().take(V) {
                    let col = column + j * 16;
                    let mut v = _mm512_add_ps(a, _mm512_loadu_ps(bias.as_ptr().add(col)));
                    if FUSE_GELU {
                        v = gelu512_ps(v);
                    }
                    _mm512_storeu_ps(dst.add(j * 16), v);
                }
            }
        }
    }
}
