//! All protocol 2 request shapes are explicit. Transport grouping never
//! concatenates logical batches or changes their ordering.
use crate::{Batch, BatchGroup, MAX_BATCH, Prediction, Reply, VectorRequest};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Request {
    Single(Batch),
    Group(BatchGroup),
    Vectors(VectorRequest),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyFormat {
    Predictions,
    Vectors { dimensions: usize },
}

impl Request {
    /// A plain singleton remains compatible with non-grouped workers.
    pub fn for_group(mut group: BatchGroup, format: ReplyFormat) -> Self {
        match format {
            ReplyFormat::Vectors { .. } => Self::Vectors(VectorRequest { vectors: group }),
            ReplyFormat::Predictions if group.batches.len() == 1 => {
                Self::Single(group.batches.remove(0))
            }
            ReplyFormat::Predictions => Self::Group(group),
        }
    }

    pub fn into_group(self) -> BatchGroup {
        match self {
            Self::Single(batch) => BatchGroup {
                batches: vec![batch],
            },
            Self::Group(group) | Self::Vectors(VectorRequest { vectors: group }) => group,
        }
    }

    pub fn validate(&self, grouped: bool, embedding: bool) -> Result<(), &'static str> {
        if matches!(self, Self::Vectors(_)) && !embedding {
            return Err("仅向量模型支持紧凑返回");
        }
        match self {
            Self::Single(batch) => {
                if !(1..=MAX_BATCH).contains(&batch.items.len()) {
                    return Err("批次必须包含 1 到 64 条文本");
                }
            }
            Self::Group(group) | Self::Vectors(VectorRequest { vectors: group }) => {
                if !grouped {
                    return Err("当前后端不支持并行批次");
                }
                if !group.valid() {
                    return Err("推理批次组为空或超出限制");
                }
            }
        }
        Ok(())
    }
}

impl ReplyFormat {
    /// Check the requested format before decoding. Dimensions must match
    /// even for a frame in which all rows were skipped as overlong.
    pub fn decode(self, reply: Reply) -> Result<Vec<Prediction>, &'static str> {
        match (self, &reply) {
            (Self::Predictions, Reply::Predictions { .. }) => {}
            (
                Self::Vectors { dimensions },
                Reply::Vectors {
                    dimensions: actual, ..
                },
            ) if dimensions == *actual => {}
            _ => return Err("推理程序回复格式或向量维数不符"),
        }
        reply.into_predictions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, VectorMetadata};

    #[test]
    fn compact_predictions_require_an_opt_in_and_the_selected_width_even_for_skipped_rows() {
        let compact = ReplyFormat::Vectors { dimensions: 512 };
        let rows = || Reply::Predictions {
            rows: vec![Prediction {
                tokens: 10,
                truncated: true,
                ..Default::default()
            }],
        };
        let vectors = |dimensions| Reply::Vectors {
            dimensions,
            rows: vec![VectorMetadata {
                tokens: 10,
                truncated: true,
            }],
            values: String::new(),
        };
        assert!(compact.decode(rows()).is_err());
        assert!(compact.decode(vectors(384)).is_err());
        assert!(compact.decode(vectors(512)).unwrap()[0].truncated);
        assert!(ReplyFormat::Predictions.decode(vectors(512)).is_err());
        assert!(ReplyFormat::Predictions.decode(rows()).unwrap()[0].truncated);
    }

    #[test]
    fn compact_and_grouped_requests_retain_the_same_logical_boundaries() {
        let group = || BatchGroup {
            batches: [1, 3]
                .map(|n| Batch {
                    items: vec![Input::default(); n],
                })
                .into(),
        };
        for format in [
            ReplyFormat::Predictions,
            ReplyFormat::Vectors { dimensions: 512 },
        ] {
            let request = Request::for_group(group(), format);
            assert!(request.validate(false, true).is_err());
            assert!(request.validate(true, true).is_ok());
            assert_eq!(
                request.validate(true, false).is_ok(),
                format == ReplyFormat::Predictions
            );
            let sizes: Vec<_> = request
                .into_group()
                .batches
                .iter()
                .map(|b| b.items.len())
                .collect();
            assert_eq!(sizes, [1, 3]);
        }
    }
}
