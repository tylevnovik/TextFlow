//! Prepack K, V and (except for the reduced last layer) Q together. The
//! projection includes the original bias, followed by L1-resident fused
//! post-residual LayerNorm (+ optional INT8 quantization for the next layer).
use super::{Attention, Linear, Profile, Scratch, Weights, linear::QuantBuf, weights::Matrix};
use anyhow::{Result, bail};
use rayon::prelude::*;
use rten_simd::SimdOp;
use rten_vecmath::{Normalize, NormalizeOptions, Sum, SumSquareSub};

pub(super) struct Norm {
    pub(super) weight: Vec<f32>,
    pub(super) bias: Vec<f32>,
    pub(super) eps: f32,
}

impl Norm {
    pub(super) fn new(w: &Weights, path: &str, profile: Profile) -> Result<Self> {
        Ok(Self {
            weight: w.vector(&format!("{path}.LayerNorm.weight"), profile.width)?,
            bias: w.vector(&format!("{path}.LayerNorm.bias"), profile.width)?,
            eps: if profile.roberta { 1e-5 } else { 1e-12 },
        })
    }

    pub(super) fn step(&self, row: &mut [f32]) {
        let d = row.len() as f32;
        let mean = Sum::new(row).dispatch() / d;
        let variance = SumSquareSub::new(row, mean).dispatch() / d;
        Normalize::new_mut(
            row,
            NormalizeOptions {
                pre_scale_bias: mean,
                scale: (variance + self.eps).sqrt().recip(),
                element_scale: Some(&self.weight),
                element_bias: Some(&self.bias),
                bias: 0.,
            },
        )
        .dispatch();
    }

    pub(super) fn embedding_step(
        &self,
        y: &mut [f32],
        pos: &[f32],
        kind: &[f32],
        q_row: Option<(&mut [u8], &mut u8, &mut f32)>,
    ) -> Result<()> {
        #[cfg(target_arch = "x86_64")]
        if super::simd_avx512::avx512_base_supported() {
            let mut q_dst = q_row;
            let res = super::simd_avx512::embedding_layernorm_row(
                y,
                pos,
                kind,
                &self.weight,
                &self.bias,
                self.eps,
                q_dst.as_mut().map(|(dst, ..)| &mut **dst),
            )?;
            if let (Some((zero, scale)), Some((_, z_slot, s_slot))) = (res, q_dst) {
                *z_slot = zero;
                *s_slot = scale;
            }
            return Ok(());
        }
        let d = self.weight.len();
        for j in 0..d {
            y[j] = y[j] + kind[j] + pos[j];
        }
        self.step(y);
        if let Some((dst, z_slot, s_slot)) = q_row {
            let mut q = QuantBuf::default();
            q.fill(y, d, false)?;
            dst.copy_from_slice(&q.codes);
            *z_slot = q.zeros[0];
            *s_slot = q.scales[0];
        }
        Ok(())
    }

    fn residual(&self, y: &mut [f32], x: &[f32], parallel: bool) -> Result<()> {
        debug_assert_eq!(y.len(), x.len());
        let d = self.weight.len();
        let apply = |(dst, src): (&mut [f32], &[f32])| -> Result<()> {
            #[cfg(target_arch = "x86_64")]
            let use_avx512 = super::simd_avx512::avx512_base_supported();
            for (row, other) in dst.chunks_exact_mut(d).zip(src.chunks_exact(d)) {
                #[cfg(target_arch = "x86_64")]
                if use_avx512 {
                    super::simd_avx512::residual_layernorm_row(
                        row,
                        other,
                        &self.weight,
                        &self.bias,
                        self.eps,
                        None,
                    )?;
                    continue;
                }
                for (v, b) in row.iter_mut().zip(other) {
                    *v += *b;
                }
                self.step(row);
            }
            Ok(())
        };
        if parallel && y.len() >= 128 * d && rayon::current_num_threads() > 1 {
            y.par_chunks_mut(32 * d)
                .zip(x.par_chunks(32 * d))
                .try_for_each(apply)
        } else {
            apply((y, x))
        }
    }

    fn residual_quant(
        &self,
        y: &mut [f32],
        x: &[f32],
        q_out: &mut QuantBuf,
        parallel: bool,
    ) -> Result<()> {
        debug_assert_eq!(y.len(), x.len());
        let d = self.weight.len();
        let rows = y.len() / d;
        q_out.prepare(rows, d);
        #[cfg(target_arch = "x86_64")]
        if super::simd_avx512::avx512_base_supported() {
            #[allow(clippy::type_complexity)]
            let apply = |(((dst, src), q_dst), (z_slot, s_slot)): (
                ((&mut [f32], &[f32]), &mut [u8]),
                (&mut u8, &mut f32),
            )|
             -> Result<()> {
                let res = super::simd_avx512::residual_layernorm_row(
                    dst,
                    src,
                    &self.weight,
                    &self.bias,
                    self.eps,
                    Some(q_dst),
                )?;
                if let Some((z, s)) = res {
                    *z_slot = z;
                    *s_slot = s;
                }
                Ok(())
            };
            if parallel && rows >= 128 && rayon::current_num_threads() > 1 {
                y.par_chunks_mut(d)
                    .zip(x.par_chunks(d))
                    .zip(q_out.codes.par_chunks_mut(d))
                    .zip(q_out.zeros.par_iter_mut().zip(q_out.scales.par_iter_mut()))
                    .try_for_each(apply)?;
            } else {
                for (((dst, src), q_dst), (z_slot, s_slot)) in y
                    .chunks_exact_mut(d)
                    .zip(x.chunks_exact(d))
                    .zip(q_out.codes.chunks_exact_mut(d))
                    .zip(q_out.zeros.iter_mut().zip(q_out.scales.iter_mut()))
                {
                    apply((((dst, src), q_dst), (z_slot, s_slot)))?;
                }
            }
            return Ok(());
        }
        self.residual(y, x, parallel)?;
        q_out.fill(y, d, false)
    }
}

fn combine(a: &mut Matrix, b: Matrix) -> Result<()> {
    match (a, b) {
        (Matrix::F32(a), Matrix::F32(b)) => a.extend(b),
        (
            Matrix::I8 {
                codes: a,
                scales: x,
            },
            Matrix::I8 {
                codes: b,
                scales: y,
            },
        ) => {
            a.extend(b);
            x.extend(y);
        }
        _ => bail!("注意力投影权重类型不一致"),
    }
    Ok(())
}

pub(super) struct Block {
    query: Option<Linear>,
    projection: Linear,
    attention_out: Linear,
    norm1: Norm,
    up: Linear,
    down: Linear,
    norm2: Norm,
}

impl Block {
    pub(super) fn new(w: &Weights, p: Profile, i: usize) -> Result<Self> {
        let d = p.width;
        let base = format!("encoder.layer.{i}");
        let load = |name: &str, input, output| {
            let path = format!("{base}.{name}");
            let matrix = w.linear(&path, input, output)?;
            let bias = w.vector(&format!("{path}.bias"), output)?;
            Ok::<_, anyhow::Error>((matrix, bias))
        };
        let linear = |name, input, output| {
            let (matrix, bias) = load(name, input, output)?;
            Linear::new(input, matrix, bias, p.quantize)
        };
        let (mut proj, mut biases) = load("attention.self.key", d, d)?;
        let (v, b) = load("attention.self.value", d, d)?;
        combine(&mut proj, v)?;
        biases.extend(b);
        let (q, b) = load("attention.self.query", d, d)?;
        let query = if p.cls && i + 1 == p.depth {
            Some(Linear::new(d, q, b, p.quantize)?)
        } else {
            combine(&mut proj, q)?;
            biases.extend(b);
            None
        };
        Ok(Self {
            query,
            projection: Linear::new(d, proj, biases, p.quantize)?,
            attention_out: linear("attention.output.dense", d, d)?,
            norm1: Norm::new(w, &format!("{base}.attention.output"), p)?,
            up: linear("intermediate.dense", d, 4 * d)?,
            down: linear("output.dense", 4 * d, d)?,
            norm2: Norm::new(w, &format!("{base}.output"), p)?,
        })
    }

    pub(super) fn kernel_name(&self) -> &'static str {
        self.projection.kernel_name()
    }

    pub(super) fn uses_prequant(&self) -> bool {
        self.projection.is_vnni()
    }

    pub(super) fn run(
        &self,
        attention: &Attention,
        scratch: &mut Scratch,
        spans: &[(usize, usize)],
        has_prequant: bool,
        want_next_prequant: bool,
        parallel: bool,
    ) -> Result<bool> {
        let Scratch {
            hidden: x,
            wide,
            heads,
            residual,
            q_act,
            q_ff,
            q_tmp,
            attn,
        } = scratch;
        let d = self.norm1.weight.len();
        let stride = if self.query.is_some() { 2 } else { 3 };
        let proj = &mut wide[..x.len() * stride];
        if has_prequant {
            self.projection.run_prequantized(q_act, proj, parallel)?;
        } else {
            self.projection
                .run_into_with_scratch(x, q_tmp, proj, parallel)?;
        }
        let cls = if let Some(q) = &self.query {
            for (i, &(s, _)) in spans.iter().enumerate() {
                x.copy_within(s * d..(s + 1) * d, i * d);
            }
            x.truncate(spans.len() * d);
            q.run_into_with_scratch(x, q_tmp, &mut residual[..x.len()], parallel)?;
            Some(&residual[..x.len()])
        } else {
            None
        };
        let heads = &mut heads[..x.len()];
        attention.run_into(spans, proj, cls, heads, attn, parallel)?;
        let y = &mut residual[..x.len()];
        self.attention_out
            .run_into_with_scratch(heads, q_tmp, y, parallel)?;
        let up_prequant = if self.up.is_vnni() {
            self.norm1.residual_quant(y, x, q_act, parallel)?;
            Some(&*q_act)
        } else {
            self.norm1.residual(y, x, parallel)?;
            None
        };
        let ff = &mut wide[..x.len() * 4];
        let ff_prequant = self
            .up
            .run_ffn_up_gelu(y, up_prequant, q_tmp, ff, q_ff, parallel)?;
        if ff_prequant {
            self.down.run_prequantized(q_ff, x, parallel)?;
        } else {
            self.down.run_into_with_scratch(ff, q_tmp, x, parallel)?;
        }
        if want_next_prequant {
            self.norm2.residual_quant(x, y, q_act, parallel)?;
            Ok(true)
        } else {
            self.norm2.residual(x, y, parallel)?;
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_columns_keep_the_correct_scales() {
        let q = |v: i8| Matrix::I8 {
            codes: vec![v, v],
            scales: vec![v as f32 * 0.5],
        };
        let mut m = q(3);
        combine(&mut m, q(5)).unwrap();
        assert!(combine(&mut m, Matrix::F32(vec![4.])).is_err());
        let Matrix::I8 { codes, scales } = m else {
            unreachable!()
        };
        assert_eq!(codes, [3, 3, 5, 5]);
        assert_eq!(scales, [1.5, 2.5]);
    }

    #[test]
    fn normalize_after_the_residual() {
        let norm = Norm {
            weight: vec![1., 2.],
            bias: vec![0.1, 1.],
            eps: 1e-12,
        };
        let mut dst = [3., 1., 1., 0.];
        norm.residual(&mut dst, &[-3., 1., 1., 2.], false).unwrap();
        assert_eq!(dst, [-0.9, 3., 0.1, 1.]);
    }
}
