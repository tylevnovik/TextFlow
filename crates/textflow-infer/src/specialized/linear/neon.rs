//! ARM64 NEON projections eliminating 7-bit split double-GEMM:
//! - `neonf32`: 6x16 FP32 micro-kernel with fused finite check & optional GELU.
//! - `neondot`: single-pass `vdotq_s32` using `u8 ^ 0x80` bias identity
//!   `acc + (128 - z) * sum` (requires `dotprod`).
//! - `neoni8`: baseline NEON single-pass exact `vmovl_u8` / `vmovl_s8` + `vmlal_s16`.
#![cfg(target_arch = "aarch64")]
#![allow(unsafe_code)]

use super::{MAX_ROWS, MAX_WIDTH, QuantBuf};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use rten_simd::SimdUnaryOp;
use rten_vecmath::Gelu;
use std::arch::aarch64::*;

const ROWS: usize = 6;
const COLS: usize = 16;

pub(super) struct PackedF32 {
    input: usize,
    output: usize,
    panel: Vec<f32>,
}

impl PackedF32 {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(32)
    }

    pub(super) fn new(input: usize, weights: &[f32], output: usize) -> Self {
        assert!(Self::supported(input, output));
        let mut panel = vec![0.0f32; weights.len()];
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
        self.dispatch(x, bias, out, parallel, false)
    }

    pub(super) fn run_into_gelu(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
    ) -> Result<()> {
        self.dispatch(x, bias, out, parallel, true)
    }

    fn dispatch(
        &self,
        x: &[f32],
        bias: &[f32],
        out: &mut [f32],
        parallel: bool,
        fuse_gelu: bool,
    ) -> Result<()> {
        ensure!(
            x.iter()
                .map(|v| v.to_bits() & 0x7fff_ffff)
                .max()
                .is_none_or(|m| m < f32::INFINITY.to_bits()),
            "投影层输入含非有限数值"
        );
        let m = x.len() / self.input;
        let n = self.output;
        assert!((1..=MAX_ROWS).contains(&m));
        let work = |(start, dst): (usize, &mut [f32])| {
            let rows = dst.len() / n;
            let mut r = 0;
            while r < rows {
                let rm = (rows - r).min(ROWS);
                let mut col = 0;
                while col < n {
                    unsafe {
                        let p = self.panel.as_ptr().add(col * self.input);
                        let mut acc = [[vdupq_n_f32(0.0); 4]; ROWS];
                        for d in 0..self.input {
                            let w0 = vld1q_f32(p.add(d * COLS));
                            let w1 = vld1q_f32(p.add(d * COLS + 4));
                            let w2 = vld1q_f32(p.add(d * COLS + 8));
                            let w3 = vld1q_f32(p.add(d * COLS + 12));
                            for u in 0..rm {
                                let av =
                                    vdupq_n_f32(*x.as_ptr().add((start + r + u) * self.input + d));
                                acc[u][0] = vfmaq_f32(acc[u][0], av, w0);
                                acc[u][1] = vfmaq_f32(acc[u][1], av, w1);
                                acc[u][2] = vfmaq_f32(acc[u][2], av, w2);
                                acc[u][3] = vfmaq_f32(acc[u][3], av, w3);
                            }
                        }
                        let b0 = vld1q_f32(bias.as_ptr().add(col));
                        let b1 = vld1q_f32(bias.as_ptr().add(col + 4));
                        let b2 = vld1q_f32(bias.as_ptr().add(col + 8));
                        let b3 = vld1q_f32(bias.as_ptr().add(col + 12));
                        for u in 0..rm {
                            let dst_row = &mut dst[(r + u) * n + col..(r + u) * n + col + COLS];
                            vst1q_f32(dst_row.as_mut_ptr(), vaddq_f32(acc[u][0], b0));
                            vst1q_f32(dst_row.as_mut_ptr().add(4), vaddq_f32(acc[u][1], b1));
                            vst1q_f32(dst_row.as_mut_ptr().add(8), vaddq_f32(acc[u][2], b2));
                            vst1q_f32(dst_row.as_mut_ptr().add(12), vaddq_f32(acc[u][3], b3));
                            if fuse_gelu {
                                Gelu {}.map_mut(dst_row);
                            }
                        }
                    }
                    col += COLS;
                }
                r += rm;
            }
        };
        if parallel && m >= 2 * ROWS && rayon::current_num_threads() > 1 {
            let rows = m
                .div_ceil(rayon::current_num_threads())
                .next_multiple_of(ROWS);
            out.par_chunks_mut(rows * n)
                .enumerate()
                .for_each(|(i, dst)| work((i * rows, dst)));
        } else {
            work((0, out));
        }
        Ok(())
    }
}

pub(super) struct PackedI8 {
    input: usize,
    output: usize,
    panel: Vec<i8>,
    sums: Vec<i32>,
    scales: Vec<f32>,
    dotprod: bool,
}

impl PackedI8 {
    pub(super) fn supported(input: usize, output: usize) -> bool {
        (4..=MAX_WIDTH).contains(&input)
            && input.is_multiple_of(4)
            && (32..=MAX_WIDTH).contains(&output)
            && output.is_multiple_of(32)
    }

    pub(super) fn is_dotprod(&self) -> bool {
        self.dotprod
    }

    pub(super) fn new(input: usize, weights: &[i8], scales: Vec<f32>) -> Self {
        let output = scales.len();
        assert!(Self::supported(input, output));
        let dotprod = std::arch::is_aarch64_feature_detected!("dotprod");
        let sums = weights
            .chunks_exact(input)
            .map(|row| row.iter().copied().map(i32::from).sum())
            .collect();
        let groups = input / 4;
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
            dotprod,
        }
    }

    #[target_feature(enable = "dotprod")]
    unsafe fn dot_row_block(
        &self,
        codes: &[u8],
        zeros: &[u8],
        a_scales: &[f32],
        bias: &[f32],
        start: usize,
        dst: &mut [f32],
    ) {
        let n = self.output;
        let k = self.input;
        let rows = dst.len() / n;
        let groups = k / 4;
        for r in 0..rows {
            let row = &codes[(start + r) * k..(start + r + 1) * k];
            let z_bias = 128i32 - i32::from(zeros[start + r]);
            let factor = a_scales[start + r];
            let mut col = 0;
            while col < n {
                let p = unsafe { self.panel.as_ptr().add(col * k) };
                let mut acc = [0i32; COLS];
                for g in 0..groups {
                    let a_bytes = [
                        (row[g * 4] ^ 0x80) as i8,
                        (row[g * 4 + 1] ^ 0x80) as i8,
                        (row[g * 4 + 2] ^ 0x80) as i8,
                        (row[g * 4 + 3] ^ 0x80) as i8,
                    ];
                    let a_word = i32::from_ne_bytes(a_bytes.map(|b| b as u8));
                    let av = vreinterpretq_s8_s32(vdupq_n_s32(a_word));
                    let wp = unsafe { p.add(g * COLS * 4) };
                    for chunk in 0..4 {
                        let wv = unsafe { vld1q_s8(wp.add(chunk * 16)) };
                        let mut res = [0i32; 4];
                        unsafe {
                            vst1q_s32(res.as_mut_ptr(), vdotq_s32(vdupq_n_s32(0), av, wv));
                        }
                        for lane in 0..4 {
                            acc[chunk * 4 + lane] += res[lane];
                        }
                    }
                }
                for j in 0..COLS {
                    let c = col + j;
                    let raw = acc[j] + z_bias * self.sums[c];
                    dst[r * n + c] = (raw as f32 * factor) * self.scales[c] + bias[c];
                }
                col += COLS;
            }
        }
    }

    pub(super) fn run(&self, x: &QuantBuf, bias: &[f32], out: &mut [f32], parallel: bool) {
        let m = x.zeros.len();
        let n = self.output;
        let k = self.input;
        let work = |(start, dst): (usize, &mut [f32])| {
            if self.dotprod {
                unsafe {
                    self.dot_row_block(&x.codes, &x.zeros, &x.scales, bias, start, dst);
                }
                return;
            }
            let rows = dst.len() / n;
            let groups = k / 4;
            for r in 0..rows {
                let row = &x.codes[(start + r) * k..(start + r + 1) * k];
                let z = i32::from(x.zeros[start + r]);
                let factor = x.scales[start + r];
                let mut col = 0;
                while col < n {
                    let p = unsafe { self.panel.as_ptr().add(col * k) };
                    let mut acc = [0i32; COLS];
                    for g in 0..groups {
                        let wp = unsafe { p.add(g * COLS * 4) };
                        let mut a_arr = [0u8; 8];
                        a_arr[0..4].copy_from_slice(&row[g * 4..g * 4 + 4]);
                        let au =
                            unsafe { vreinterpretq_s16_u16(vmovl_u8(vld1_u8(a_arr.as_ptr()))) };
                        for j in 0..COLS {
                            let w0 = unsafe { *wp.add(j * 4) };
                            let w1 = unsafe { *wp.add(j * 4 + 1) };
                            let w2 = unsafe { *wp.add(j * 4 + 2) };
                            let w3 = unsafe { *wp.add(j * 4 + 3) };
                            let w_arr = [w0, w1, w2, w3, 0, 0, 0, 0];
                            let ws = unsafe { vmovl_s8(vld1_s8(w_arr.as_ptr())) };
                            let prod =
                                vmlal_s16(vdupq_n_s32(0), vget_low_s16(au), vget_low_s16(ws));
                            acc[j] += vaddvq_s32(prod);
                        }
                    }
                    for j in 0..COLS {
                        let c = col + j;
                        let raw = acc[j] - z * self.sums[c];
                        dst[r * n + c] = (raw as f32 * factor) * self.scales[c] + bias[c];
                    }
                    col += COLS;
                }
            }
        };
        if parallel && m >= 2 * ROWS && rayon::current_num_threads() > 1 {
            let rows = m
                .div_ceil(rayon::current_num_threads())
                .next_multiple_of(ROWS);
            out.par_chunks_mut(rows * n)
                .enumerate()
                .for_each(|(i, dst)| work((i * rows, dst)));
        } else {
            work((0, out));
        }
    }

    /// Fused FFN up-projection + same-thread GELU & INT8 quantization on NEON.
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
        q_out.prepare(m, n);
        let run_chunk = |(i, (((dst, codes), zeros), scales)): (
            usize,
            (((&mut [f32], &mut [u8]), &mut [u8]), &mut [f32]),
        )|
         -> Result<()> {
            let start = i * rows_per_chunk(m, parallel);
            let rows = dst.len() / n;
            let k = self.input;
            if self.dotprod {
                unsafe {
                    self.dot_row_block(&x.codes, &x.zeros, &x.scales, bias, start, dst);
                }
            } else {
                let groups = k / 4;
                for r in 0..rows {
                    let row = &x.codes[(start + r) * k..(start + r + 1) * k];
                    let z = i32::from(x.zeros[start + r]);
                    let factor = x.scales[start + r];
                    let mut col = 0;
                    while col < n {
                        let p = unsafe { self.panel.as_ptr().add(col * k) };
                        let mut acc = [0i32; COLS];
                        for g in 0..groups {
                            let wp = unsafe { p.add(g * COLS * 4) };
                            let mut a_arr = [0u8; 8];
                            a_arr[0..4].copy_from_slice(&row[g * 4..g * 4 + 4]);
                            let au =
                                unsafe { vreinterpretq_s16_u16(vmovl_u8(vld1_u8(a_arr.as_ptr()))) };
                            for j in 0..COLS {
                                let w0 = unsafe { *wp.add(j * 4) };
                                let w1 = unsafe { *wp.add(j * 4 + 1) };
                                let w2 = unsafe { *wp.add(j * 4 + 2) };
                                let w3 = unsafe { *wp.add(j * 4 + 3) };
                                let w_arr = [w0, w1, w2, w3, 0, 0, 0, 0];
                                let ws = unsafe { vmovl_s8(vld1_s8(w_arr.as_ptr())) };
                                let prod =
                                    vmlal_s16(vdupq_n_s32(0), vget_low_s16(au), vget_low_s16(ws));
                                acc[j] += vaddvq_s32(prod);
                            }
                        }
                        for j in 0..COLS {
                            let c = col + j;
                            let raw = acc[j] - z * self.sums[c];
                            dst[r * n + c] = (raw as f32 * factor) * self.scales[c] + bias[c];
                        }
                        col += COLS;
                    }
                }
            }
            Gelu {}.map_mut(dst);
            let mut q = QuantBuf::default();
            q.fill(dst, n, false)?;
            codes.copy_from_slice(&q.codes);
            zeros.copy_from_slice(&q.zeros);
            scales.copy_from_slice(&q.scales);
            Ok(())
        };
        let rows_per = rows_per_chunk(m, parallel);
        if parallel && m >= 2 * ROWS && rayon::current_num_threads() > 1 {
            ff_out
                .par_chunks_mut(rows_per * n)
                .zip(q_out.codes.par_chunks_mut(rows_per * n))
                .zip(q_out.zeros.par_chunks_mut(rows_per))
                .zip(q_out.scales.par_chunks_mut(rows_per))
                .enumerate()
                .try_for_each(run_chunk)
        } else {
            run_chunk((
                0,
                (
                    ((ff_out, &mut q_out.codes), &mut q_out.zeros),
                    &mut q_out.scales,
                ),
            ))
        }
    }
}

fn rows_per_chunk(m: usize, parallel: bool) -> usize {
    if parallel && m >= 2 * ROWS && rayon::current_num_threads() > 1 {
        m.div_ceil(rayon::current_num_threads())
            .next_multiple_of(ROWS)
    } else {
        m.max(1)
    }
}
