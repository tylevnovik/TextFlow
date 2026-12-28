use super::{Document, lookup, sampling};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimeBucket {
    field: String,
    granularity: String,
}
impl TimeBucket {
    pub(super) fn assign(&self, docs: &[Document]) -> Result<Vec<Value>> {
        let name = if self.field.trim().is_empty() {
            "year"
        } else {
            self.field.trim()
        };
        let mode = self.granularity.as_str();
        ensure!(
            matches!(mode, "" | "year" | "5_year" | "decade"),
            "请选择年度、五年或十年"
        );
        let mut out = Vec::with_capacity(docs.len());
        for d in docs {
            let v = lookup(d, name);
            let Some(year) = v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()) else {
                continue;
            };
            let y = i128::from(year);
            let label = match mode {
                "5_year" => {
                    let start = y - (y - 1).rem_euclid(5);
                    format!("{start}-{}", start + 4)
                }
                "decade" => format!("{}s", y - y.rem_euclid(10)),
                _ => year.to_string(),
            };
            out.push(json!({"doc_id":d.doc_id,"title":d.title,"year":year,"time_bucket":label}));
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    name: String,
    ratio: f64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Split {
    split_strategy: String,
    splits_text: String,
    splits: Vec<Part>,
    seed: Option<i64>,
}
impl Split {
    pub(super) fn method(&self) -> &'static str {
        match self.split_strategy.as_str() {
            "ordered" => "按语料顺序分组",
            "chronological" => "按年份从早到晚分组",
            _ => "按比例划分语料",
        }
    }

    pub(super) fn assign(&self, docs: &[Document]) -> Result<Vec<Value>> {
        ensure!(
            matches!(
                self.split_strategy.as_str(),
                "" | "ratio" | "ordered" | "chronological"
            ),
            "切分策略应为随机、按原序或按年份"
        );
        let mut parts = self.splits.clone();
        if parts.is_empty() {
            let s = match self.splits_text.trim() {
                "" => "train:0.7\ntest:0.3",
                v => v,
            };
            for line in s.lines().map(str::trim).filter(|s| !s.is_empty()) {
                let (name, value) = line
                    .split_once([':', '：'])
                    .context("请按 名称:比例 填写每一行")?;
                parts.push(Part {
                    name: name.trim().into(),
                    ratio: value.trim().parse().context("请填写有效比例")?,
                });
            }
        }
        let mut seen = HashSet::new();
        let mut total = 0.;
        for p in &parts {
            ensure!(
                !p.name.trim().is_empty()
                    && seen.insert(p.name.trim())
                    && p.ratio >= 0.
                    && p.ratio.is_finite(),
                "请填写非负比例，分组名不能为空或重复"
            );
            total += p.ratio;
        }
        ensure!(total > 0. && total.is_finite(), "切分比例合计须为正数");
        let order = match self.split_strategy.as_str() {
            "ordered" => (0..docs.len()).collect(),
            "chronological" => {
                let mut order = (0..docs.len()).collect::<Vec<_>>();
                order.sort_by_key(|&i| (docs[i].year.is_none(), docs[i].year));
                order
            }
            _ => sampling::shuffle(docs.len(), self.seed.filter(|s| *s != 0).unwrap_or(42)),
        };
        let mut offset = 0;
        let mut assignments = Vec::with_capacity(docs.len());
        for (i, p) in parts.iter().enumerate() {
            let end = if i + 1 == parts.len() {
                docs.len()
            } else {
                (offset + (docs.len() as f64 * (p.ratio / total)).round_ties_even() as usize)
                    .min(docs.len())
            };
            for &idx in &order[offset..end] {
                let d = &docs[idx];
                assignments.push((
                    &d.doc_id,
                    json!({"doc_id":d.doc_id,"title":d.title,"split_name":p.name.trim()}),
                ));
            }
            offset = end;
        }
        assignments.sort_unstable_by_key(|r| r.0);
        Ok(assignments.into_iter().map(|(_, row)| row).collect())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_shuffle_and_year_boundaries() -> Result<()> {
        let docs = (0..10)
            .map(|i| Document {
                doc_id: i.to_string(),
                year: Some(2020 + i),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let a = Split::default().assign(&docs)?;
        let test = a
            .iter()
            .filter(|v| v["split_name"] == "test")
            .map(|v| v["doc_id"].as_str().unwrap())
            .collect::<Vec<_>>();
        // random.Random(42).shuffle(list(range(10))) ends with 4, 0, 1.
        assert_eq!(test, vec!["0", "1", "4"]);
        let b = TimeBucket {
            granularity: "5_year".into(),
            ..Default::default()
        }
        .assign(&docs)?;
        assert_eq!(b[0]["time_bucket"], "2016-2020");
        assert_eq!(b[1]["time_bucket"], "2021-2025");
        Ok(())
    }
}
