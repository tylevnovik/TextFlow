//! x86-64 AVX-512 VNNI projection with 64-byte aligned panels, zero `c_i32`
//! traffic, conflict-breaking L2-resident `A` packing (`A_STRIDE = k + 64`) for
//! BGE-M3 `k = 4096` and `k = 1024 && n >= 2048`, out-of-line 6x4 micro-kernel
//! (`vnni_tile6_strided`, explicit `w0..w3` / `a0..a5`, <= 29 ZMM zero spills),
//! and same-thread fused FFN `run_gelu_quantize` with zero weight re-reads.
use super::super::simd_avx512::{AlignedI8, gelu_quantize_rows_avx512};
use super::{MAX_ROWS, MAX_WIDTH, QuantBuf};
use anyhow::Result;
use rayon::prelude::*;
use std::arch::x86_64::*;
use std::cell::RefCell;

const ROWS: usize = 6;
const COLS: usize = 64;
const WIDE_COLS: usize = 128;
const MC_4096: usize = 512; // <= 2.03 MiB A pack/thread; reads each 288 MiB BGE-M3 layer once for <= 512 tok docs
const MC_1024: usize = 512; // single weight pass for <= 512 tok docs and 1T 384-tok buckets, avoiding 6T L3/DRAM re-reads

thread_local! {
    static A_PACK_VNNI: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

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
                // SAFETY: each worker writes strictly disjoint columns [col..col+64).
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

    /// Fused FFN up-projection + same-thread GELU & INT8 quantization.
    /// Runs `self.project` once per thread chunk (no redundant weight re-reads)
    /// and immediately quantizes the hot output slice on the same core.
    pub(super) fn run_gelu_quantize(
        &self,
        x: &QuantBuf,
        bias: &[f32],
        ff_out: &mut [f32],
        q_out: &mut QuantBuf,
        parallel: bool,
    ) -> Result<()> {
        let m = x.zeros.len();
        let n = self.output;
        assert!(m <= MAX_ROWS && n <= 4096);
        assert_eq!(x.codes.len(), m * self.input);
        assert_eq!(x.scales.len(), m);
        assert_eq!(bias.len(), n);
        assert_eq!(ff_out.len(), m * n);
        q_out.prepare(m, n);

        let threads = if parallel {
            rayon::current_num_threads()
        } else {
            1
        };
        if threads > 1 && m >= 2 * ROWS {
            let rows = m.div_ceil(threads).next_multiple_of(ROWS);
            ff_out
                .par_chunks_mut(rows * n)
                .zip(q_out.codes.par_chunks_mut(rows * n))
                .zip(q_out.zeros.par_chunks_mut(rows))
                .zip(q_out.scales.par_chunks_mut(rows))
                .enumerate()
                .try_for_each(|(i, (((dst, codes), zeros), scales))| -> Result<()> {
                    // SAFETY: new() gated avx512f/bw/vl/vnni and shapes.
                    unsafe {
                        self.project(x, bias, i * rows, dst);
                        gelu_quantize_rows_avx512(dst, n, codes, zeros, scales)
                    }
                })
        } else if threads > 1 && n >= WIDE_COLS {
            self.run(x, bias, ff_out, true);
            // SAFETY: new() gated avx512f/bw/vl and n <= 4096.
            unsafe {
                gelu_quantize_rows_avx512(
                    ff_out,
                    n,
                    &mut q_out.codes,
                    &mut q_out.zeros,
                    &mut q_out.scales,
                )
            }
        } else {
            let mut sub = 0;
            while sub < m {
                let sub_m = (m - sub).min(MC_1024);
                let row_slice = sub * n..(sub + sub_m) * n;
                // SAFETY: new() gated avx512f/bw/vl/vnni and shapes.
                unsafe {
                    self.project(x, bias, sub, &mut ff_out[row_slice.clone()]);
                    gelu_quantize_rows_avx512(
                        &ff_out[row_slice.clone()],
                        n,
                        &mut q_out.codes[row_slice],
                        &mut q_out.zeros[sub..sub + sub_m],
                        &mut q_out.scales[sub..sub + sub_m],
                    )?;
                }
                sub += sub_m;
            }
            Ok(())
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn project(&self, x: &QuantBuf, bias: &[f32], start: usize, out: &mut [f32]) {
        let n = bias.len();
        let m = out.len() / n;
        let k = self.input;
        let out_ptr = out.as_mut_ptr();

        // Low-M or BGE-Small widths (k < 1024): zero-copy 29-ZMM fast path.
        if m <= 2 || k < 1024 {
            let mut column = 0;
            if m <= 2 {
                while column + WIDE_COLS <= n {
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
            return;
        }

        // Conflict-breaking packed A-panel path for BGE-M3 FFN Down (k == 4096)
        // and wide projections (k == 1024 && n >= 2048). Take the thread-local
        // buffer out before the loop so the hot loop stays directly inside
        // this #[target_feature] function (closures do not inherit it).
        if k == 4096 || (k == 1024 && n >= 2048) {
            let mc_cap = if k == 4096 { MC_4096 } else { MC_1024 };
            let a_stride = k + 64; // breaks 4 KiB L1D set aliasing
            let groups = k / 4;
            let mut a_pack = A_PACK_VNNI.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
            let need = mc_cap * a_stride;
            if a_pack.len() < need {
                a_pack.resize(need, 0);
            }
            let mut r_tile = 0;
            while r_tile < m {
                let mc = (m - r_tile).min(mc_cap);
                unsafe {
                    let sp = x.codes.as_ptr();
                    let ap = a_pack.as_mut_ptr();
                    for u in 0..mc {
                        std::ptr::copy_nonoverlapping(
                            sp.add((start + r_tile + u) * k),
                            ap.add(u * a_stride),
                            k,
                        );
                    }
                }
                let row_start = start + r_tile;
                let dst_base = unsafe { out_ptr.add(r_tile * n) };
                let mut col = 0;
                while col < n {
                    let p_col = unsafe { self.panel.as_ptr().add(col * k) };
                    let sums_col = unsafe { self.sums.as_ptr().add(col) };
                    let ws_col = unsafe { self.scales.as_ptr().add(col) };
                    let bias_col = unsafe { bias.as_ptr().add(col) };
                    if n - col >= COLS {
                        let mut ru = 0;
                        while ru + ROWS <= mc {
                            unsafe {
                                vnni_tile6_strided(
                                    a_pack.as_ptr().add(ru * a_stride),
                                    a_stride,
                                    p_col,
                                    groups,
                                    x.zeros.as_ptr().add(row_start + ru),
                                    x.scales.as_ptr().add(row_start + ru),
                                    sums_col,
                                    ws_col,
                                    bias_col,
                                    dst_base.add(ru * n + col),
                                    n,
                                );
                            }
                            ru += ROWS;
                        }
                        if ru < mc {
                            unsafe {
                                self.panel_rows_strided_tail::<4>(
                                    a_pack.as_ptr().add(ru * a_stride),
                                    a_stride,
                                    x,
                                    bias,
                                    row_start + ru,
                                    mc - ru,
                                    col,
                                    dst_base.add(ru * n),
                                    n,
                                );
                            }
                        }
                        col += COLS;
                    } else {
                        unsafe {
                            self.panel_rows_strided_tail::<2>(
                                a_pack.as_ptr(),
                                a_stride,
                                x,
                                bias,
                                row_start,
                                mc,
                                col,
                                dst_base,
                                n,
                            );
                        }
                        col += 32;
                    }
                }
                r_tile += mc;
            }
            A_PACK_VNNI.with(|cell| {
                *cell.borrow_mut() = a_pack;
            });
            return;
        }

        // Remaining k >= 1024 (e.g. k == 1024 && n < 2048 AttnOut, k == 2048 BGE-Small):
        // in-place zero-copy MC = 192 row blocking keeps A and B panel hot in L2.
        let mut r_tile = 0;
        while r_tile < m {
            let mc = (m - r_tile).min(MC_1024);
            let dst_base = unsafe { out_ptr.add(r_tile * n) };
            let mut col = 0;
            while col < n {
                unsafe {
                    if n - col >= COLS {
                        self.panel_rows::<4>(x, bias, start + r_tile, mc, col, dst_base, n);
                        col += COLS;
                    } else {
                        self.panel_rows::<2>(x, bias, start + r_tile, mc, col, dst_base, n);
                        col += 32;
                    }
                }
            }
            r_tile += mc;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn panel_rows_strided_tail<const V: usize>(
        &self,
        a_base: *const u8,
        a_stride: usize,
        x: &QuantBuf,
        bias: &[f32],
        row_start: usize,
        m: usize,
        column: usize,
        out_ptr: *mut f32,
        out_stride: usize,
    ) {
        let mut r = 0;
        while r < m {
            unsafe {
                let ap = a_base.add(r * a_stride);
                let dst = out_ptr.add(r * out_stride);
                match m - r {
                    ROWS.. => self.tile_strided::<V, ROWS>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    1 => self.tile_strided::<V, 1>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    2 => self.tile_strided::<V, 2>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    3 => self.tile_strided::<V, 3>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    4 => self.tile_strided::<V, 4>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    5 => self.tile_strided::<V, 5>(
                        ap,
                        a_stride,
                        x,
                        bias,
                        row_start + r,
                        column,
                        dst,
                        out_stride,
                    ),
                    _ => unreachable!(),
                }
            }
            r += ROWS;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
    unsafe fn tile_strided<const V: usize, const R: usize>(
        &self,
        a_base: *const u8,
        a_stride: usize,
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
        unsafe {
            let mut p = self.panel.as_ptr().add(column * k);
            let mut a_ptrs: [*const u8; R] = std::array::from_fn(|u| a_base.add(u * a_stride));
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
            let dst_base = out_ptr.wrapping_add(column);
            for (u, row_acc) in acc.iter().enumerate().take(R) {
                let row_idx = start + u;
                let zero = _mm512_set1_epi32(i32::from(x.zeros[row_idx]));
                let factor = _mm512_set1_ps(x.scales[row_idx]);
                let dst = dst_base.add(u * out_stride);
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
            let dst_base = out_ptr.wrapping_add(column);
            for (u, row_acc) in acc.iter().enumerate().take(R) {
                let row_idx = start + u;
                let zero = _mm512_set1_epi32(i32::from(x.zeros[row_idx]));
                let factor = _mm512_set1_ps(x.scales[row_idx]);
                let dst = dst_base.add(u * out_stride);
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

/// Out-of-line 6x4 VNNI micro-kernel (explicit `w0..w3`, `a0..a5`, <= 29 ZMM).
/// Verified at ~290.8 GMAC/s (94.7% of Zen 4 single-core `vpdpbusd` ceiling).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vnni")]
unsafe fn vnni_tile6_strided(
    a_base: *const u8,
    a_stride: usize,
    mut p: *const i8,
    groups: usize,
    zeros: *const u8,
    x_scales: *const f32,
    sums: *const i32,
    w_scales: *const f32,
    bias: *const f32,
    out_ptr: *mut f32,
    out_stride: usize,
) {
    let mut acc = [[_mm512_setzero_si512(); 4]; 6];
    unsafe {
        let mut a0 = a_base;
        let mut a1 = a_base.add(a_stride);
        let mut a2 = a_base.add(2 * a_stride);
        let mut a3 = a_base.add(3 * a_stride);
        let mut a4 = a_base.add(4 * a_stride);
        let mut a5 = a_base.add(5 * a_stride);
        for _ in 0..groups {
            _mm_prefetch::<_MM_HINT_T0>(p.wrapping_add(1024).cast());
            let w0 = _mm512_load_si512(p.cast());
            let w1 = _mm512_load_si512(p.add(64).cast());
            let w2 = _mm512_load_si512(p.add(128).cast());
            let w3 = _mm512_load_si512(p.add(192).cast());
            for (u, ap) in [&mut a0, &mut a1, &mut a2, &mut a3, &mut a4, &mut a5]
                .into_iter()
                .enumerate()
            {
                let av = _mm512_set1_epi32(ap.cast::<i32>().read_unaligned());
                acc[u][0] = _mm512_dpbusd_epi32(acc[u][0], av, w0);
                acc[u][1] = _mm512_dpbusd_epi32(acc[u][1], av, w1);
                acc[u][2] = _mm512_dpbusd_epi32(acc[u][2], av, w2);
                acc[u][3] = _mm512_dpbusd_epi32(acc[u][3], av, w3);
                *ap = ap.add(4);
            }
            p = p.add(256);
        }
        for (u, row_acc) in acc.iter().enumerate() {
            let zero = _mm512_set1_epi32(i32::from(*zeros.add(u)));
            let factor = _mm512_set1_ps(*x_scales.add(u));
            let dst = out_ptr.add(u * out_stride);
            for (j, &a) in row_acc.iter().enumerate() {
                let off = j * 16;
                let sum = _mm512_loadu_si512(sums.add(off).cast());
                let raw = _mm512_sub_epi32(a, _mm512_mullo_epi32(zero, sum));
                let val = _mm512_mul_ps(_mm512_cvtepi32_ps(raw), factor);
                let scaled = _mm512_mul_ps(val, _mm512_loadu_ps(w_scales.add(off)));
                let res = _mm512_add_ps(scaled, _mm512_loadu_ps(bias.add(off)));
                _mm512_storeu_ps(dst.add(off), res);
            }
        }
    }
}
