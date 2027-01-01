//! Structural contract for the reviewed BERT / XLM-R exports. Both encoders
//! consume the same validated tensor shapes, KVQ order and classification head.
//! Packing a projection transfers its storage to exactly one backend.
use super::weights::{Matrix, Weights};
use anyhow::{Result, bail, ensure};
use textflow_models::{Model, Task};
use textflow_neural::Backend;

#[derive(Clone, Copy)]
pub(super) struct Profile {
    pub(super) width: usize,
    pub(super) heads: usize,
    pub(super) depth: usize,
    pub(super) roberta: bool,
    pub(super) scale_qk: bool,
    pub(super) cls: bool,
    pub(super) quantize: bool,
}

impl Profile {
    pub(super) fn for_model(model: &Model, backend: Backend) -> Result<Self> {
        let (width, heads, depth, roberta) = match model.id.as_str() {
            "bge-small-zh-v1.5" | "bge-small-zh-v1.5-int8" => (512, 8, 4, false),
            "multilingual-e5-small" => (384, 12, 12, false),
            "chinese-ner" => (288, 8, 6, false),
            "chinese-sentiment-bert" => (768, 12, 12, false),
            "minilm-xnli" => (384, 12, 6, true),
            "mmarco-reranker" => (384, 12, 12, true),
            "bge-m3" => (1024, 16, 24, true),
            _ => bail!("专用引擎尚未适配该模型，请选择 RTen"),
        };
        let cls = match model.task {
            Task::Embedding => {
                ensure!(
                    model.dimensions == width && matches!(model.pooling.as_str(), "cls" | "mean"),
                    "嵌入维度或池化方法不受支持"
                );
                model.pooling == "cls"
            }
            Task::Ner => false,
            Task::Sentiment | Task::ZeroShot | Task::Rerank => true,
            Task::Speech | Task::Acceleration => bail!("此类型不支持语义推理"),
        };
        Ok(Self {
            width,
            heads,
            depth,
            roberta,
            cls,
            scale_qk: matches!(model.id.as_str(), "minilm-xnli" | "chinese-sentiment-bert"),
            quantize: model.precision == "int8" || backend.requantizes(&model.id),
        })
    }

    pub(super) fn position(self, token: u32, index: usize, non_pad: &mut usize) -> usize {
        if !self.roberta {
            return index;
        }
        if token == 1 {
            1
        } else {
            *non_pad += 1;
            *non_pad + 1
        }
    }
}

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
}

/// Each row of the output-major matrix owns one bias and (for I8) one scale.
pub(super) struct Projection {
    pub(super) input: usize,
    pub(super) matrix: Matrix,
    pub(super) bias: Vec<f32>,
}

impl Projection {
    fn load(w: &Weights, name: &str, input: usize, output: usize) -> Result<Self> {
        Ok(Self {
            input,
            matrix: w.linear(name, input, output)?,
            bias: w.vector(&format!("{name}.bias"), output)?,
        })
    }

    fn append(&mut self, other: Self) -> Result<()> {
        ensure!(self.input == other.input, "注意力投影输入维度不一致");
        match (&mut self.matrix, other.matrix) {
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
        self.bias.extend(other.bias);
        Ok(())
    }
}

pub(super) struct Layer<L> {
    pub(super) query: Option<L>,
    pub(super) projection: L,
    pub(super) attention_out: L,
    pub(super) norm1: Norm,
    pub(super) up: L,
    pub(super) down: L,
    pub(super) norm2: Norm,
}

impl<L> Layer<L> {
    /// Pack each projection immediately. No second raw model is materialized.
    pub(super) fn load(
        w: &Weights,
        p: Profile,
        i: usize,
        mut pack: impl FnMut(Projection) -> Result<L>,
    ) -> Result<Self> {
        let d = p.width;
        let base = format!("encoder.layer.{i}");
        let load = |name: &str, input, output| {
            Projection::load(w, &format!("{base}.{name}"), input, output)
        };
        let mut proj = load("attention.self.key", d, d)?;
        proj.append(load("attention.self.value", d, d)?)?;
        let q = load("attention.self.query", d, d)?;
        // The last CLS layer needs one query per sequence, but all keys and values.
        let query = if p.cls && i + 1 == p.depth {
            Some(pack(q)?)
        } else {
            proj.append(q)?;
            None
        };
        Ok(Self {
            query,
            projection: pack(proj)?,
            attention_out: pack(load("attention.output.dense", d, d)?)?,
            norm1: Norm::new(w, &format!("{base}.attention.output"), p)?,
            up: pack(load("intermediate.dense", d, 4 * d)?)?,
            down: pack(load("output.dense", 4 * d, d)?)?,
            norm2: Norm::new(w, &format!("{base}.output"), p)?,
        })
    }
}

pub(super) struct Head<L> {
    pub(super) dense: Option<L>,
    pub(super) output: L,
}

impl<L> Head<L> {
    /// The task head keeps FP32 activations even with INT8 or FP16 encoder layers.
    pub(super) fn load(
        w: &Weights,
        model: &Model,
        d: usize,
        mut pack: impl FnMut(Projection) -> Result<L>,
    ) -> Result<Option<Self>> {
        let (dense, output) = match model.task {
            Task::Embedding => return Ok(None),
            Task::Ner => (None, "classifier"),
            Task::Sentiment => (Some("pooler.dense"), "classifier"),
            Task::Rerank | Task::ZeroShot => (Some("classifier.dense"), "classifier.out_proj"),
            Task::Speech | Task::Acceleration => bail!("无法加载分类头"),
        };
        let mut load = |name: &str, n| pack(Projection::load(w, name, d, n)?);
        Ok(Some(Self {
            dense: dense.map(|name| load(name, d)).transpose()?,
            output: load(output, model.dimensions)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use textflow_models::model;

    #[test]
    fn only_cls_models_can_skip_the_last_token_outputs() {
        for (id, width, cls) in [
            ("bge-small-zh-v1.5", 64, true),
            ("bge-small-zh-v1.5-int8", 64, true),
            ("multilingual-e5-small", 32, false),
            ("chinese-ner", 36, false),
            ("minilm-xnli", 32, true),
            ("chinese-sentiment-bert", 64, true),
            ("mmarco-reranker", 32, true),
            ("bge-m3", 64, true),
        ] {
            let m = model(id).unwrap();
            let p = Profile::for_model(m, Backend::Specialized).unwrap();
            assert_eq!((p.width / p.heads, p.cls), (width, cls));
            assert_eq!(p.quantize, m.precision == "int8");
            assert_eq!(
                Profile::for_model(m, Backend::SpecializedQ8)
                    .unwrap()
                    .quantize,
                p.quantize || matches!(id, "bge-small-zh-v1.5" | "minilm-xnli")
            );
        }
    }

    #[test]
    fn roberta_counts_non_pad_ids_with_the_offset() {
        for (id, expected) in [("minilm-xnli", [2, 3, 1, 4]), ("chinese-ner", [0, 1, 2, 3])] {
            let p = Profile::for_model(model(id).unwrap(), Backend::Specialized).unwrap();
            let mut non_pad = 0;
            let positions: Vec<_> = [0, 13, 1, 2]
                .into_iter()
                .enumerate()
                .map(|(i, t)| p.position(t, i, &mut non_pad))
                .collect();
            assert_eq!(positions, expected);
        }
    }

    #[test]
    fn projection_rows_keep_biases_scales_and_kvq_order() {
        let projection = |v: i8| Projection {
            input: 2,
            matrix: Matrix::I8 {
                codes: vec![v, v],
                scales: vec![v as f32 * 0.5],
            },
            bias: vec![v as f32],
        };
        let mut p = projection(3);
        p.append(projection(5)).unwrap();
        p.append(projection(7)).unwrap();
        let mut wrong = projection(9);
        wrong.input = 1;
        assert!(p.append(wrong).is_err());
        let mut wrong = projection(9);
        wrong.matrix = Matrix::F32(vec![4., 4.]);
        assert!(p.append(wrong).is_err());
        let Matrix::I8 { codes, scales } = p.matrix else {
            unreachable!()
        };
        assert_eq!(codes, [3, 3, 5, 5, 7, 7]);
        assert_eq!(scales, [1.5, 2.5, 3.5]);
        assert_eq!(p.bias, [3., 5., 7.]);
    }
}
