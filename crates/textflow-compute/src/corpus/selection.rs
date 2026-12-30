//! A partition is anchored to the wire at which it was computed. Always
//! resolve members by immutable document ID, even if the rows were sorted.
use super::{Document, Tables, branches::Wire};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub assignment: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    labels_text: String,
    #[serde(default)]
    partition_field: String,
}
pub(super) struct Assignment<'a> {
    pub source: &'a Wire,
    pub base: &'static str,
    pub key: String,
    pub column: &'static str,
}

impl Selection {
    fn names(&self) -> BTreeSet<&str> {
        self.labels_text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.assignment.is_empty(), "请接入分配表");
        match self.mode.as_str() {
            "" | "select" => {
                let names = self.names();
                ensure!(
                    !names.is_empty(),
                    "请填写要保留的组名，如 train 或 2021-2025。多个组名分行填写。"
                );
                ensure!(names.len() <= 10_000, "组名不能超过 10000 个");
            }
            "annotate" => {
                let key = self.partition_field.trim();
                ensure!(
                    !key.is_empty()
                        && key.len() <= 256
                        && !key.contains(['.', '\n', '\r', '\t'])
                        && !matches!(
                            key,
                            "year"
                                | "id"
                                | "doc_id"
                                | "raw_text"
                                | "title"
                                | "source"
                                | "institution"
                                | "metadata"
                                | "extra_metadata"
                        ),
                    "请为分组指定新的普通字段名，不能覆盖已有字段或使用字段路径"
                );
            }
            _ => anyhow::bail!("请指定组名回选或写入分组字段"),
        }
        Ok(())
    }
    pub(super) fn apply(
        &self,
        wire: &Wire,
        assignment: &Assignment<'_>,
        t: &Tables,
        mut docs: Vec<Document>,
        audit: &mut super::Log,
    ) -> Result<(Vec<Document>, Value)> {
        self.validate()?;
        ensure!(
            wire == assignment.source,
            "分组与原语料的来源不同，请检查语料分支"
        );
        let rows = if assignment.key == assignment.base {
            t.extra.get(assignment.base)
        } else {
            t.instances
                .get(&assignment.key)
                .and_then(|s| s.rows.extra.get(assignment.base))
        }
        .context("找不到分配表")?;
        let mut by_id = HashMap::with_capacity(rows.len());
        for row in rows {
            let id = row["doc_id"].as_str().context("分配表缺少文档编号")?;
            let name = row[assignment.column].as_str().context("分配表缺少组名")?;
            ensure!(
                !id.is_empty() && by_id.insert(id, name).is_none(),
                "分配表含空白或重复的文档编号，无法回选"
            );
        }
        let key = self.partition_field.trim();
        let names = self.names();
        let annotate = self.mode == "annotate";
        let mut missing = 0usize;
        let mut excluded = 0usize;
        let mut matched = BTreeSet::new();
        let mut examples = vec![];
        let mut failure = None;
        docs.retain_mut(|doc| {
            let name = by_id.remove(doc.doc_id.as_str());
            if name.is_none() {
                missing += 1;
                if examples.len() < 5 {
                    examples.push(doc.doc_id.clone());
                }
            }
            if annotate {
                if !(doc.metadata.is_null() || doc.metadata.is_object())
                    || doc.metadata.get(key).is_some()
                    || doc.metadata["extra_metadata"].get(key).is_some()
                {
                    failure = Some(doc.doc_id.clone());
                } else {
                    doc.metadata[key] = json!(name);
                }
                true
            } else if let Some(name) = name {
                if names.contains(name) {
                    matched.insert(name);
                    true
                } else {
                    excluded += 1;
                    audit.push(doc, "所属分组未选中");
                    false
                }
            } else {
                audit.push(doc, "没有可用的分配记录");
                false
            }
        });
        if let Some(id) = failure {
            anyhow::bail!("文档 {id} 无法新增字段「{key}」。请换用没有占用的字段名。")
        }
        ensure!(by_id.is_empty(), "分配表有未匹配的文档编号");
        let mut details = json!({"assignment_node":self.assignment,"table_key":assignment.key,"field":assignment.column,
            "assigned":rows.len(),"unassigned":missing,"unassigned_examples":examples,"excluded_other_groups":excluded,
            "missing_policy":if annotate{"保留文档并写入空值"}else{"排除未分组文档"}});
        if annotate {
            details["metadata_field"] = json!(key);
        } else {
            details["selected"] = json!(names);
            details["unobserved"] = json!(names.difference(&matched).collect::<Vec<_>>());
        }
        Ok((docs, details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CorpusProgram;
    use std::collections::BTreeMap;
    #[test]
    fn align_by_id_not_sorted_table_position_and_keep_unassigned_counts() -> Result<()> {
        let original = vec![
            Document {
                doc_id: "z".into(),
                year: Some(2019),
                ..Default::default()
            },
            Document {
                doc_id: "a".into(),
                year: Some(2022),
                ..Default::default()
            },
            Document {
                doc_id: "n".into(),
                ..Default::default()
            },
        ];
        let mut program = json!({"root":"r","stages":[
            {"id":"s","inputs":[{"node":"r"}],"action":{"step":"split_corpus","config":{"split_strategy":"ordered","splits_text":"first:1\nlast:2"}}},
            {"id":"p","inputs":[{"node":"r"}],"action":{"step":"select_partition","config":{"assignment":"s","labels_text":"first\nempty"}}},
            {"id":"time","inputs":[{"node":"r"}],"action":{"step":"bucket_by_time","config":{"granularity":"5_year"}}},
            {"id":"field","inputs":[{"node":"r"}],"action":{"step":"select_partition","config":{"assignment":"time","mode":"annotate","partition_field":"period"}}},
        ],"output":{"node":"p"}});
        let run = |program: &Value, mut docs: Vec<Document>| -> Result<_> {
            let p: CorpusProgram = serde_json::from_value(program.clone())?;
            let mut steps = BTreeMap::new();
            p.run(
                &mut docs,
                &mut Tables::default(),
                &mut steps,
                true,
                &Default::default(),
            )?;
            Ok((docs, steps))
        };
        let (d, steps) = run(&program, original.clone())?;
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].doc_id, "z");
        assert_eq!(steps["@p"].details["excluded_other_groups"], 2);
        assert_eq!(steps["@p"].details["unobserved"], json!(["empty"]));
        assert_eq!(steps["@field"].details["unassigned"], 1);
        assert_eq!(steps["@time"].details["unassigned"], 1);
        assert_eq!(steps["@field"].details["unassigned_examples"], json!(["n"]));
        program["output"]["node"] = "field".into();
        let (d, _) = run(&program, original.clone())?;
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].metadata["period"], "2016-2020");
        assert_eq!(d[1].metadata["period"], "2021-2025");
        assert!(d[2].metadata.get("period").unwrap().is_null());
        assert!(run(&program, d).is_err());
        program["stages"][3]["inputs"][0]["node"] = "p".into();
        assert!(run(&program, original).is_err());
        Ok(())
    }
}
