//! x86-64 AVX-512 FP32 projection with 64-byte aligned panels, zero-scan
//! epilogue finiteness checking, and conflict-breaking row-major padded `A`
//! packing (`A_STRIDE = k + 16`) for `k = 1024 / 4096` without re-reading B
//! panels or introducing `c_buf` traffic. Uses an out-of-line 6x4 micro-kernel
//! (`f32_tile6_strided`, explicit `w0..w3` / `a0..a5`, <= 29 ZMM zero spills).
use super::super::simd_avx512::{AlignedF32, avx512_base_supported, gelu512_ps};
use super::{MAX_ROWS, MAX_WIDTH};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::arch::x86_64::*;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

const ROWS: usize = 6;
const COLS: usize = 64;
const WIDE_COLS: usize = 128;
const MC_1024: usize = 96;
const MC_WIDE: usize = 128;

thread_local! {
    static A_PACK_F32: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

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
                .try_for_each(|(i, dst)| {
                    // SAFETY: new() gated ISA & shapes.
                    unsafe { self.project::<FUSE_GELU>(x, bias, i * rows, dst) }
                })
        } else if threads > 1 && n >= WIDE_COLS {
            let finite_ok = AtomicBool::new(true);
            let out_addr = out.as_mut_ptr() as usize;
            let panels = n / COLS;
            (0..panels).into_par_iter().for_each(|p| {
                let col = p * COLS;
                // SAFETY: each worker writes strictly disjoint columns [col..col+64).
                let ok = unsafe {
                    self.panel_rows::<4, FUSE_GELU>(
                        x,
                        bias,
                        0,
                        m,
                        col,
                        out_addr as *mut f32,
                        n,
                        p == 0,
                    )
                };
                if p == 0 && !ok {
                    finite_ok.store(false, Ordering::Relaxed);
                }
            });
            let rem = n % COLS;
            if rem > 0 {
                // SAFETY: trailing 32-col panel is disjoint.
                unsafe {
                    self.panel_rows::<2, FUSE_GELU>(
                        x,
                        bias,
                        0,
                        m,
                        n - rem,
                        out.as_mut_ptr(),
                        n,
                        false,
                    );
                }
            }
            ensure!(finite_ok.load(Ordering::Relaxed), "投影层输入含非有限数值");
            Ok(())
        } else {
            // SAFETY: new() gated ISA & shapes.
            unsafe { self.project::<FUSE_GELU>(x, bias, 0, out) }
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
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

        // Low-M or BGE-Small widths (k < 1024 or k == 2048): zero-copy 29-ZMM path
        // with epilogue finiteness checking on column == 0.
        if m <= 2 || !k.is_multiple_of(1024) || k == 2048 {
            let mut ok = true;
            let mut column = 0;
            if m <= 2 {
                while column + WIDE_COLS <= n {
                    // SAFETY: two adjacent 64-col panels exist within self.panel.
                    let col_ok = unsafe {
                        match m {
                            1 => self.tile_wide::<1, FUSE_GELU>(
                                x,
                                bias,
                                start,
                                column,
                                out_ptr,
                                n,
                                column == 0,
                            ),
                            2 => self.tile_wide::<2, FUSE_GELU>(
                                x,
                                bias,
                                start,
                                column,
                                out_ptr,
                                n,
                                column == 0,
                            ),
                            _ => unreachable!(),
                        }
                    };
                    if column == 0 {
                        ok = col_ok;
                    }
                    column += WIDE_COLS;
                }
            }
            while column < n {
                // SAFETY: n is a multiple of 32.
                let col_ok = unsafe {
                    if n - column >= COLS {
                        let r = self.panel_rows::<4, FUSE_GELU>(
                            x,
                            bias,
                            start,
                            m,
                            column,
                            out_ptr,
                            n,
                            column == 0,
                        );
                        column += COLS;
                        r
                    } else {
                        let r = self.panel_rows::<2, FUSE_GELU>(
                            x,
                            bias,
                            start,
                            m,
                            column,
                            out_ptr,
                            n,
                            column == 0,
                        );
                        column += 32;
                        r
                    }
                };
                if !col_ok {
                    ok = false;
                }
            }
            ensure!(ok, "投影层输入含非有限数值");
            return Ok(());
        }

        // Conflict-breaking full-K path for k = 1024 / 4096 (multiples of 4 KiB).
        // Take the thread-local buffer out before the loop so the hot loop stays
        // directly inside this #[target_feature] function (closures do not inherit it).
        let mc_cap = if k == 1024 { MC_1024 } else { MC_WIDE };
        let a_stride = k + 16;
        let mut a_pack = A_PACK_F32.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
        let need = mc_cap * a_stride;
        if a_pack.len() < need {
            a_pack.resize(need, 0.0);
        }
        let mut all_ok = true;
        let mut r_tile = 0;
        while r_tile < m {
            let mc = (m - r_tile).min(mc_cap);
            unsafe {
                let xp = x.as_ptr();
                let ap = a_pack.as_mut_ptr();
                for u in 0..mc {
                    std::ptr::copy_nonoverlapping(
                        xp.add((start + r_tile + u) * k),
                        ap.add(u * a_stride),
                        k,
                    );
                }
            }
            let dst_base = unsafe { out_ptr.add(r_tile * n) };
            let mut col = 0;
            while col < n {
                let check_fin = col == 0;
                if n - col >= COLS {
                    let p_col = unsafe { self.panel.as_ptr().add(col * k) };
                    let bias_col = unsafe { bias.as_ptr().add(col) };
                    let mut ru = 0;
                    while ru + ROWS <= mc {
                        let ok = unsafe {
                            f32_tile6_strided::<FUSE_GELU>(
                                a_pack.as_ptr().add(ru * a_stride),
                                a_stride,
                                p_col,
                                k,
                                bias_col,
                                dst_base.add(ru * n + col),
                                n,
                                check_fin,
                            )
                        };
                        if !ok {
                            all_ok = false;
                        }
                        ru += ROWS;
                    }
                    if ru < mc {
                        let ok = unsafe {
                            self.panel_rows_strided::<4, FUSE_GELU>(
                                a_pack.as_ptr().add(ru * a_stride),
                                a_stride,
                                bias,
                                mc - ru,
                                col,
                                dst_base.add(ru * n),
                                n,
                                check_fin,
                            )
                        };
                        if !ok {
                            all_ok = false;
                        }
                    }
                    col += COLS;
                } else {
                    let ok = unsafe {
                        self.panel_rows_strided::<2, FUSE_GELU>(
                            a_pack.as_ptr(),
                            a_stride,
                            bias,
                            mc,
                            col,
                            dst_base,
                            n,
                            check_fin,
                        )
                    };
                    if !ok {
                        all_ok = false;
                    }
                    col += 32;
                }
            }
            r_tile += mc;
        }
        A_PACK_F32.with(|cell| {
            *cell.borrow_mut() = a_pack;
        });
        ensure!(all_ok, "投影层输入含非有限数值");
        Ok(())
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn tile_wide<const R: usize, const FUSE_GELU: bool>(
        &self,
        x: &[f32],
        bias: &[f32],
        start: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
        check_finite: bool,
    ) -> bool {
        let k = self.input;
        let mut acc0 = [[_mm512_setzero_ps(); 4]; R];
        let mut acc1 = [[_mm512_setzero_ps(); 4]; R];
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
            let abs_mask = _mm512_set1_epi32(0x7fff_ffff_u32 as i32);
            let mut mx = _mm512_setzero_si512();
            for u in 0..R {
                if check_finite {
                    let b = _mm512_and_si512(_mm512_castps_si512(acc0[u][0]), abs_mask);
                    mx = _mm512_max_epu32(mx, b);
                }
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
            if check_finite {
                _mm512_reduce_max_epu32(mx) < f32::INFINITY.to_bits()
            } else {
                true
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
        check_finite: bool,
    ) -> bool {
        let k = self.input;
        let a_base = unsafe { x.as_ptr().add(start * k) };
        unsafe {
            self.panel_rows_strided::<V, FUSE_GELU>(
                a_base,
                k,
                bias,
                m,
                column,
                out_ptr,
                out_stride,
                check_finite,
            )
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn panel_rows_strided<const V: usize, const FUSE_GELU: bool>(
        &self,
        a_base: *const f32,
        a_stride: usize,
        bias: &[f32],
        m: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
        check_finite: bool,
    ) -> bool {
        let mut all_ok = true;
        let mut r = 0;
        while r < m {
            let ok = unsafe {
                let a_ptr = a_base.add(r * a_stride);
                let dst = out_ptr.add(r * out_stride);
                match m - r {
                    ROWS.. => self.tile_strided::<V, ROWS, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    1 => self.tile_strided::<V, 1, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    2 => self.tile_strided::<V, 2, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    3 => self.tile_strided::<V, 3, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    4 => self.tile_strided::<V, 4, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    5 => self.tile_strided::<V, 5, FUSE_GELU>(
                        a_ptr,
                        a_stride,
                        bias,
                        column,
                        dst,
                        out_stride,
                        check_finite,
                    ),
                    _ => unreachable!(),
                }
            };
            if !ok {
                all_ok = false;
            }
            r += ROWS;
        }
        all_ok
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    unsafe fn tile_strided<const V: usize, const R: usize, const FUSE_GELU: bool>(
        &self,
        a_base: *const f32,
        a_stride: usize,
        bias: &[f32],
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
        check_finite: bool,
    ) -> bool {
        let k = self.input;
        let mut acc = [[_mm512_setzero_ps(); V]; R];
        let step = V * 16;
        unsafe {
            let mut p = self.panel.as_ptr().add(column * k);
            let mut a_ptrs: [*const f32; R] = std::array::from_fn(|u| a_base.add(u * a_stride));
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
            let abs_mask = _mm512_set1_epi32(0x7fff_ffff_u32 as i32);
            let mut mx = _mm512_setzero_si512();
            for (u, row_acc) in acc.iter().enumerate().take(R) {
                if check_finite {
                    let b = _mm512_and_si512(_mm512_castps_si512(row_acc[0]), abs_mask);
                    mx = _mm512_max_epu32(mx, b);
                }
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
            if check_finite {
                _mm512_reduce_max_epu32(mx) < f32::INFINITY.to_bits()
            } else {
                true
            }
        }
    }
}

/// Out-of-line 6x4 FP32 micro-kernel (explicit `w0..w3`, `a0..a5`, <= 29 ZMM).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512bw,avx512vl")]
unsafe fn f32_tile6_strided<const FUSE_GELU: bool>(
    a_base: *const f32,
    a_stride: usize,
    mut p: *const f32,
    k: usize,
    bias_ptr: *const f32,
    out_ptr: *mut f32,
    out_stride: usize,
    check_finite: bool,
) -> bool {
    let mut acc = [[_mm512_setzero_ps(); 4]; 6];
    unsafe {
        let mut a0 = a_base;
        let mut a1 = a_base.add(a_stride);
        let mut a2 = a_base.add(2 * a_stride);
        let mut a3 = a_base.add(3 * a_stride);
        let mut a4 = a_base.add(4 * a_stride);
        let mut a5 = a_base.add(5 * a_stride);
        for _ in 0..k {
            _mm_prefetch::<_MM_HINT_T0>(p.wrapping_add(256).cast());
            let w0 = _mm512_load_ps(p);
            let w1 = _mm512_load_ps(p.add(16));
            let w2 = _mm512_load_ps(p.add(32));
            let w3 = _mm512_load_ps(p.add(48));
            for (u, ap) in [&mut a0, &mut a1, &mut a2, &mut a3, &mut a4, &mut a5]
                .into_iter()
                .enumerate()
            {
                let av = _mm512_set1_ps(**ap);
                acc[u][0] = _mm512_fmadd_ps(av, w0, acc[u][0]);
                acc[u][1] = _mm512_fmadd_ps(av, w1, acc[u][1]);
                acc[u][2] = _mm512_fmadd_ps(av, w2, acc[u][2]);
                acc[u][3] = _mm512_fmadd_ps(av, w3, acc[u][3]);
                *ap = ap.add(1);
            }
            p = p.add(64);
        }
        let abs_mask = _mm512_set1_epi32(0x7fff_ffff_u32 as i32);
        let mut mx = _mm512_setzero_si512();
        for (u, row_acc) in acc.iter().enumerate() {
            if check_finite {
                let b = _mm512_and_si512(_mm512_castps_si512(row_acc[0]), abs_mask);
                mx = _mm512_max_epu32(mx, b);
            }
            let dst = out_ptr.add(u * out_stride);
            for (j, &a) in row_acc.iter().enumerate() {
                let mut v = _mm512_add_ps(a, _mm512_loadu_ps(bias_ptr.add(j * 16)));
                if FUSE_GELU {
                    v = gelu512_ps(v);
                }
                _mm512_storeu_ps(dst.add(j * 16), v);
            }
        }
        if check_finite {
            _mm512_reduce_max_epu32(mx) < f32::INFINITY.to_bits()
        } else {
            true
        }
    }
}
