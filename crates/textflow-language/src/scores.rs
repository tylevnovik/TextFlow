//! A classifier's ordered class probabilities before any confidence rule.
//! The review queue, rethresholding and evaluation must agree on ties.
use crate::{input_digest, score_margin};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;

pub struct ClassScores {
    pub scores: Vec<(String, f32)>,
    pub top: usize,
    pub margin: f32,
    pub pending: bool,
}
impl ClassScores {
    pub fn probabilities(scores: Vec<(String, f32)>) -> Result<Self> {
        let mut labels = HashSet::new();
        ensure!(
            (2..=32).contains(&scores.len())
                && scores.iter().all(|(name, score)| !name.trim().is_empty()
                    && name == name.trim()
                    && labels.insert(name)
                    && score.is_finite()
                    && (0.0..=1.0001).contains(score)),
            "需要 2 至 32 个名称不同的类别，概率必须在 0 至 1 之间"
        );
        let values = scores.iter().map(|(_, v)| *v).collect::<Vec<_>>();
        ensure!(
            (values.iter().sum::<f32>() - 1.).abs() <= 0.0002,
            "同一对象的分类概率合计不为 1，请核对类别列"
        );
        let top = crate::classify::best(&values);
        let margin = score_margin(&values);
        Ok(Self {
            scores,
            top,
            margin,
            pending: false,
        })
    }
    /// The historical label can be withheld, even when the highest probability
    /// class itself happens to be called 待确认.
    pub fn original(column: &str, row: &Value) -> Result<Self> {
        let pair = |name: &str, key: &str| -> Result<_> {
            Ok((
                name.to_owned(),
                row[key].as_f64().context("原分类分数缺失")? as f32,
            ))
        };
        let mut result = Self::probabilities(match column {
            "stance" => vec![
                pair("支持", "entailment")?,
                pair("未表明", "neutral")?,
                pair("反对", "contradiction")?,
            ],
            "sentiment" => vec![
                pair("正向", "positive_score")?,
                pair("负向", "negative_score")?,
            ],
            "label" => serde_json::from_str(row["label_scores"].as_str().context("缺少候选分数")?)
                .context("无法读取分类候选分数")?,
            _ => anyhow::bail!("请选择立场、情感或零样本分类表"),
        })?;
        let label = row[column].as_str().unwrap_or_default();
        let candidate = result.scores.iter().any(|(k, _)| k == label);
        result.pending = row
            .get("withheld_reason")
            .map_or(label == "待确认" && !candidate, |v| {
                v.as_str().is_some_and(|s| !s.is_empty())
            });
        ensure!(
            (result.pending && label == "待确认") || (!result.pending && candidate),
            "归档预测标签无效"
        );
        Ok(result)
    }
    pub fn score(&self) -> f32 {
        self.scores[self.top].1
    }
    pub fn best(&self) -> &str {
        &self.scores[self.top].0
    }
    /// Intentionally excludes the threshold, resulting decision, review, and
    /// run ID. A changed input, task, label order or model score breaks reuse.
    pub fn identity(&self, column: &str, row: &Value) -> String {
        input_digest(
            &json!([
                column,
                row["doc_id"],
                row["input_digest"],
                row["input_source"],
                row["classification_unit"],
                row["model_id"],
                row["claim"],
                self.scores
            ])
            .to_string(),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicated_labels_and_wrong_mass_are_rejected_while_ties_use_label_order() {
        let two =
            |name: &str, p| ClassScores::probabilities(vec![("B".into(), 0.5), (name.into(), p)]);
        assert!(two("B", 0.5).is_err());
        assert!(two("A", 0.4).is_err());
        let s = two("A", 0.5).unwrap();
        assert_eq!(s.best(), "B");
        assert_eq!(s.margin, 0.);
        let base = json!({"doc_id":"a","input_digest":"same","min_confidence":0.2});
        let mut other = base.clone();
        other["min_confidence"] = json!(0.8);
        assert_eq!(s.identity("label", &base), s.identity("label", &other));
        other["input_digest"] = json!("changed");
        assert_ne!(s.identity("label", &base), s.identity("label", &other));
    }
}
