//! Fixed BERT and XLM-R encoders for the reviewed ONNX files in the catalog.
//! Flatten real tokens across sentences for the dense layers. Attention still
//! operates on each sentence independently, so no padding or masks are needed.
mod attention;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod attention_avx2;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod attention_avx512;
mod batches;
mod block;
pub(crate) mod gpu;
mod layout;
mod linear;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod simd_avx2;
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod simd_avx512;
mod weights;

use crate::{decode, encode::Encoded};
use anyhow::{Result, ensure};
use attention::{Attention, AttnScratch};
use block::Block;
use layout::{Head, Norm, Profile};
use linear::{Linear, QuantBuf};
use textflow_models::Model;
use textflow_neural::{Backend, Input, Prediction};
use weights::{Embedding, Weights};

/// Truncated rows retain their metadata and never enter a physical batch.
fn valid_indices(rows: &[Encoded]) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter_map(|(i, row)| (!row.truncated).then_some(i))
        .collect()
}

impl Head<Linear> {
    fn run(&self, x: &[f32], q_tmp: &mut QuantBuf, parallel: bool) -> Result<Vec<f32>> {
        if let Some(dense) = &self.dense {
            let mut hidden = vec![0.0f32; x.len()];
            dense.run_into_with_scratch(x, q_tmp, &mut hidden, parallel)?;
            for y in &mut hidden {
                *y = y.tanh();
            }
            let rows = hidden.len() / self.output.input_width();
            let mut out = vec![0.0f32; rows * self.output.output_width()];
            self.output
                .run_into_with_scratch(&hidden, q_tmp, &mut out, parallel)?;
            return Ok(out);
        }
        let rows = x.len() / self.output.input_width();
        let mut out = vec![0.0f32; rows * self.output.output_width()];
        self.output
            .run_into_with_scratch(x, q_tmp, &mut out, parallel)?;
        Ok(out)
    }
}

/// Persistent per-thread working set reused across waves and requests.
/// Buffers grow monotonically and are truncated without re-zeroing.
#[derive(Default)]
pub(super) struct Scratch {
    hidden: Vec<f32>,
    wide: Vec<f32>,
    heads: Vec<f32>,
    residual: Vec<f32>,
    q_act: QuantBuf,
    q_ff: QuantBuf,
    q_tmp: QuantBuf,
    attn: AttnScratch,
}

impl Scratch {
    fn prepare(&mut self, len: usize) {
        if self.hidden.len() < len {
            self.hidden.resize(len, 0.);
        }
        self.hidden.truncate(len);
        if self.wide.len() < len * 4 {
            self.wide.resize(len * 4, 0.);
        }
        self.wide.truncate(len * 4);
        if self.heads.len() < len {
            self.heads.resize(len, 0.);
        }
        self.heads.truncate(len);
        if self.residual.len() < len {
            self.residual.resize(len, 0.);
        }
        self.residual.truncate(len);
    }
}

pub(super) struct Encoder {
    model: &'static Model,
    profile: Profile,
    name: String,
    word: Embedding,
    position: Embedding,
    kind: Embedding,
    norm: Norm,
    layers: Vec<Block>,
    attention: Attention,
    head: Option<Head<Linear>>,
}

impl Encoder {
    pub(super) fn new(
        model: &'static Model,
        bytes: Vec<u8>,
        backend: Backend,
        dispatch: Option<&rayon::ThreadPool>,
    ) -> Result<Self> {
        let profile = Profile::for_model(model, backend)?;
        let w = Weights::parse(bytes, model)?;
        let d = profile.width;
        let word = w.embedding("word", d)?;
        use rayon::prelude::*;
        let pack = |i| Block::new(&w, profile, i);
        let layers = if let Some(pool) = dispatch {
            // Allow up to 8 concurrent layer packs for smaller widths, cap at 4 for BGE-M3.
            let max_pack = if profile.width >= 1024 { 4 } else { 8 };
            let limit = pool
                .current_num_threads()
                .saturating_sub(1)
                .clamp(1, max_pack);
            pool.install(|| -> Result<Vec<Block>> {
                let mut layers = Vec::with_capacity(profile.depth);
                for start in (0..profile.depth).step_by(limit) {
                    let end = (start + limit).min(profile.depth);
                    let part = (start..end)
                        .into_par_iter()
                        .map(pack)
                        .collect::<Result<Vec<_>>>()?;
                    layers.extend(part);
                }
                Ok(layers)
            })?
        } else {
            (0..profile.depth).map(pack).collect::<Result<Vec<_>>>()?
        };
        let precision = if profile.quantize {
            "int8-token"
        } else {
            "fp32"
        };
        let name = format!(
            "{}+{precision}+{}",
            backend.cache_namespace(),
            layers[0].kernel_name()
        );
        Ok(Self {
            model,
            profile,
            name,
            word,
            position: w.embedding("position", d)?,
            kind: w.embedding("token_type", d)?,
            norm: Norm::new(&w, "embeddings", profile)?,
            layers,
            attention: Attention::new(profile),
            head: Head::load(&w, model, d, |p| {
                Linear::new(p.input, p.matrix, p.bias, false)
            })?,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    #[allow(dead_code)]
    pub(super) fn run(
        &self,
        inputs: &[Input],
        rows: &[Encoded],
        scratch: &mut Scratch,
    ) -> Result<Vec<Prediction>> {
        let indices: Vec<usize> = (0..rows.len()).collect();
        self.run_indices(inputs, rows, &indices, scratch, true)
    }

    pub(super) fn run_indices(
        &self,
        inputs: &[Input],
        rows: &[Encoded],
        indices: &[usize],
        scratch: &mut Scratch,
        parallel: bool,
    ) -> Result<Vec<Prediction>> {
        let d = self.profile.width;
        let n: usize = indices.iter().map(|&idx| rows[idx].len()).sum();
        scratch.prepare(n * d);
        let prequant_embed = self.layers[0].uses_prequant();
        if prequant_embed {
            scratch.q_act.prepare(n, d);
        }
        let mut spans = Vec::with_capacity(indices.len());
        let mut start = 0;
        {
            let x = &mut scratch.hidden;
            let position = &mut scratch.heads[..d];
            let kind = &mut scratch.residual[..d];
            for &idx in indices {
                let row = &rows[idx];
                spans.push((start, row.len()));
                let mut non_pad = 0;
                let ids = row.ids();
                let type_ids = row.type_ids();
                for (i, &id) in ids.iter().enumerate() {
                    let pos_row = start + i;
                    let y = &mut x[pos_row * d..][..d];
                    let segment = if self.profile.roberta {
                        0
                    } else {
                        type_ids[i] as usize
                    };
                    self.word.row(id as usize, y)?;
                    self.position
                        .row(self.profile.position(id, i, &mut non_pad), position)?;
                    self.kind.row(segment, kind)?;
                    let q_slot = if prequant_embed {
                        Some((
                            &mut scratch.q_act.codes[pos_row * d..][..d],
                            &mut scratch.q_act.zeros[pos_row],
                            &mut scratch.q_act.scales[pos_row],
                        ))
                    } else {
                        None
                    };
                    self.norm.embedding_step(y, position, kind, q_slot)?;
                }
                start += row.len();
            }
        }
        let mut has_prequant = prequant_embed;
        for (i, layer) in self.layers.iter().enumerate() {
            let want_next_prequant =
                i + 1 < self.layers.len() && self.layers[i + 1].uses_prequant();
            has_prequant = layer.run(
                &self.attention,
                scratch,
                &spans,
                has_prequant,
                want_next_prequant,
                parallel,
            )?;
        }
        let logits = self
            .head
            .as_ref()
            .map(|head| head.run(&scratch.hidden, &mut scratch.q_tmp, parallel))
            .transpose()?;
        let x = logits.as_deref().unwrap_or(&scratch.hidden);
        let stride = self.model.dimensions;
        let count = if self.profile.cls { indices.len() } else { n };
        ensure!(x.len() == stride * count, "专用模型输出尺寸错误");
        indices
            .iter()
            .enumerate()
            .map(|(i, &idx)| {
                let (s, len) = if self.profile.cls { (i, 1) } else { spans[i] };
                let raw = &x[s * stride..][..len * stride];
                decode::prediction(self.model, raw, &rows[idx], &inputs[idx].text)
            })
            .collect()
    }
}
