//! Masked pooling and BIO decoding shared by all inference providers.
use crate::encode::Encoded;
use anyhow::{Result, bail, ensure};
use textflow_models::{Model, Task};
use textflow_neural::{Entity, Prediction};

pub fn metadata(row: &Encoded) -> Prediction {
    Prediction {
        tokens: row.len(),
        truncated: row.truncated,
        ..Default::default()
    }
}

pub fn prediction(model: &Model, raw: &[f32], row: &Encoded, text: &str) -> Result<Prediction> {
    let mut prediction = metadata(row);
    if row.truncated {
        return Ok(prediction);
    }
    let tokens = row.len();
    let d = model.dimensions;
    ensure!(
        raw.iter().all(|x| x.is_finite()),
        "模型输出包含非有限数值，请核对输入或更换后端"
    );
    let num_rows = match model.task {
        Task::Embedding if model.pooling == "mean" => tokens,
        Task::Ner => tokens,
        _ => 1,
    };
    let raw = raw
        .get(..num_rows * d)
        .ok_or_else(|| anyhow::anyhow!("模型输出长度不足"))?;
    match model.task {
        Task::Embedding => {
            prediction.values = pool(raw, d, &model.pooling)?;
        }
        Task::Ner => {
            ensure!(model.labels.len() == d, "标注标签数量有误");
            prediction.entities = entities(text, row, raw, &model.labels)?;
        }
        Task::Sentiment | Task::ZeroShot | Task::Rerank => prediction.values = raw.to_vec(),
        Task::Speech | Task::Acceleration => bail!("此类型不能生成语义预测"),
    }
    Ok(prediction)
}

fn pool(raw: &[f32], d: usize, pooling: &str) -> Result<Vec<f32>> {
    let mut vector = match pooling {
        "cls" => raw[..d].to_vec(),
        "mean" => {
            let mut v = vec![0.; d];
            for token in raw.chunks_exact(d) {
                for (x, &y) in v.iter_mut().zip(token) {
                    *x += y;
                }
            }
            let n = (raw.len() / d) as f32;
            for x in &mut v {
                *x /= n;
            }
            v
        }
        _ => bail!("未实现该向量池化方式"),
    };
    let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0., "推理结果无法归一化");
    for x in &mut vector {
        *x /= norm;
    }
    Ok(vector)
}

/// Highest predicted class and its numerically stable softmax probability.
fn top(scores: &[f32]) -> (usize, f32) {
    let (mut best, mut max) = (0, scores[0]);
    for (idx, &x) in scores.iter().enumerate().skip(1) {
        if x > max {
            (best, max) = (idx, x);
        }
    }
    let confidence = scores.iter().map(|&x| (x - max).exp()).sum::<f32>().recip();
    (best, confidence)
}

fn entities(text: &str, row: &Encoded, raw: &[f32], labels: &[String]) -> Result<Vec<Entity>> {
    let offsets = row.offsets();
    let special = row.special();
    let mut result: Vec<Entity> = Vec::new();
    let mut length = 0u32;
    for (i, scores) in raw.chunks_exact(labels.len()).enumerate() {
        let (start, end) = offsets[i];
        let (index, confidence) = top(scores);
        let tag = &labels[index];
        if special[i] != 0 || start == end || tag == "O" {
            length = 0;
            continue;
        }
        ensure!(text.get(start..end).is_some(), "实体位置无法与原文对齐");
        let Some((prefix, label)) = tag.split_once('-') else {
            bail!("实体标签不是 BIO 格式")
        };
        ensure!(
            matches!(prefix, "B" | "I") && !label.is_empty(),
            "实体标签不是 BIO 格式"
        );
        // An I without a matching B starts a new span. Do not cross an O,
        // a special token or another label. Keep spaces lost by WordPiece.
        if prefix == "I"
            && length != 0
            && let Some(last) = result.last_mut()
            && last.label == label
            && start >= last.end
        {
            length += 1;
            last.end = end;
            last.score += (confidence - last.score) / length as f32;
        } else {
            result.push(Entity {
                start,
                end,
                label: label.to_owned(),
                score: confidence,
            });
            length = 1;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenizers::{Encoding, Token};
    #[test]
    fn pooling_ignores_padding_and_normalizes() {
        let model = textflow_models::model("multilingual-e5-small").unwrap();
        let mut data = vec![0.; 3 * model.dimensions];
        data[0] = 3.;
        data[model.dimensions + 1] = 4.;
        data[2 * model.dimensions] = 9999.;
        let row = Encoded::from_encoding(
            Encoding::from_tokens(
                vec![
                    Token {
                        id: 1,
                        value: "a".into(),
                        offsets: (0, 1),
                    },
                    Token {
                        id: 2,
                        value: "b".into(),
                        offsets: (1, 2),
                    },
                ],
                0,
            ),
            false,
            true,
        );
        let p = prediction(model, &data, &row, "ab").unwrap();
        assert_eq!(&p.values[..2], &[0.6, 0.8]);
        assert!(!p.truncated);
        assert_eq!(p.tokens, 2);
        assert_eq!(pool(&[3., 4., 2., 0.], 2, "cls").unwrap(), [0.6, 0.8]);
        assert!(pool(&[0., 0.], 2, "cls").is_err());
        let mut partial = row;
        partial.truncated = true;
        let p = prediction(model, &data, &partial, "ab").unwrap();
        assert!(p.truncated && p.values.is_empty() && p.entities.is_empty());
        assert_eq!(p.tokens, 2);
    }
    #[test]
    fn bio_retains_utf8_offsets_and_separates_adjacent_spans() {
        let text = "北京在上海";
        let tokens = text
            .char_indices()
            .map(|(i, c)| Token {
                id: 9,
                value: c.to_string(),
                offsets: (i, i + c.len_utf8()),
            })
            .collect();
        let row = Encoded::from_encoding(Encoding::from_tokens(tokens, 0), false, true);
        let labels = vec!["O".into(), "B-LOC".into(), "I-LOC".into()];
        let mut scores = vec![0.; 15];
        for (i, label) in [1, 2, 0, 2, 1].into_iter().enumerate() {
            scores[i * 3 + label] = 1000.;
        }
        let out = entities(text, &row, &scores, &labels).unwrap();
        assert_eq!(
            out.iter()
                .map(|v| &text[v.start..v.end])
                .collect::<Vec<_>>(),
            ["北京", "上", "海"]
        );
        assert!(out.iter().all(|v| v.label == "LOC" && v.score == 1.));
    }
}
