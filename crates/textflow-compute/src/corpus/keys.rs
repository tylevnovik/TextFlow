//! A table can select records only by an explicitly mapped column. It can
//! never create documents or reorder the original stream.
use super::{Document, Log};
use crate::{
    RunControl,
    frame::{self, Frame},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByDocumentId {
    pub id_field: String,
    pub selection_mode: String,
    pub unmatched_id: String,
    #[serde(default)]
    pub ids: Option<Arc<[String]>>,
}
impl ByDocumentId {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.id_field.trim().is_empty(), "请指定表格中的文档编号列");
        ensure!(
            matches!(self.selection_mode.as_str(), "include" | "exclude"),
            "请指定保留还是排除列出的文档"
        );
        ensure!(
            matches!(self.unmatched_id.as_str(), "reject" | "ignore"),
            "请指定怎样处理当前语料没有的编号"
        );
        Ok(())
    }
    pub fn bind(&self, t: &Frame, control: &RunControl) -> Result<Arc<[String]>> {
        self.validate()?;
        let key = self.id_field.trim();
        t.require(key)?;
        let mut keys = Vec::with_capacity(t.rows.len());
        for (i, row) in t.rows.iter().enumerate() {
            if i.is_multiple_of(256) {
                control.check()?;
            }
            let name = match &row[key] {
                Value::String(s) => s.trim().to_owned(),
                Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => anyhow::bail!(
                    "第 {} 行的文档编号需要是文本或整数。请先移除缺失值。",
                    i + 1
                ),
            };
            ensure!(
                !name.is_empty() && name.len() <= 1024,
                "第 {} 行的文档编号为空或超过 1024 字节",
                i + 1
            );
            keys.push(name);
        }
        Ok(keys.into())
    }
    pub(super) fn apply(
        &self,
        mut docs: Vec<Document>,
        log: &mut Log,
        control: &RunControl,
    ) -> Result<(Vec<Document>, Value)> {
        self.validate()?;
        let ids = self.ids.as_deref().context("请先连接并读取文档编号表")?;
        frame::capacity(ids.len(), 1)?;
        let mut pending = HashSet::with_capacity(ids.len());
        for key in ids {
            ensure!(
                !key.is_empty() && key.len() <= 1024 && key.trim() == key,
                "文档编号为空、含首尾空格或过长"
            );
            pending.insert(key.as_str());
        }
        let n = pending.len();
        let keep_list = self.selection_mode == "include";
        docs.retain(|d| {
            let listed = pending.remove(d.doc_id.as_str());
            if listed == keep_list {
                return true;
            }
            log.push(
                d,
                if keep_list {
                    "文档编号未列入保留表"
                } else {
                    "文档编号列在排除表中"
                },
            );
            false
        });
        control.check()?;
        let missing = pending.len();
        let sample = ids
            .iter()
            .filter(|key| pending.contains(key.as_str()))
            .take(5)
            .collect::<Vec<_>>();
        if missing > 0 && self.unmatched_id == "reject" {
            anyhow::bail!(
                "编号表中有 {missing} 个编号不在这一路语料内（如「{}」）。请核对分支和前导零，或明确忽略未匹配编号。",
                sample[0]
            );
        }
        Ok((
            docs,
            json!({"id_field":self.id_field,"selection_mode":self.selection_mode,"unmatched_id":self.unmatched_id,
            "rows":ids.len(),"unique_ids":n,"duplicates":ids.len()-n,"matched":n-missing,"missing":missing,"missing_examples":sample}),
        ))
    }
}

#[test]
fn external_ids_never_reorder_recreate_or_coerce_documents() -> Result<()> {
    let docs = || {
        ["1", "01", "3"]
            .into_iter()
            .map(|s| Document {
                doc_id: s.into(),
                ..Default::default()
            })
            .collect()
    };
    let t = Frame::from_rows(vec![
        json!({"k":3}),
        json!({"k":"01"}),
        json!({"k":"01"}),
        json!({"k":"x"}),
    ])?;
    let mut cfg = ByDocumentId {
        id_field: "k".into(),
        selection_mode: "include".into(),
        unmatched_id: "reject".into(),
        ids: None,
    };
    let ctl = RunControl::default();
    cfg.ids = Some(cfg.bind(&t, &ctl)?);
    let mut log = Log::default();
    assert!(cfg.apply(docs(), &mut log, &ctl).is_err());
    cfg.unmatched_id = "ignore".into();
    let (kept, stats) = cfg.apply(docs(), &mut log, &ctl)?;
    assert_eq!(
        kept.iter().map(|d| d.doc_id.as_str()).collect::<Vec<_>>(),
        ["01", "3"]
    );
    assert_eq!(stats["duplicates"], 1);
    assert_eq!(stats["missing"], 1);
    cfg.selection_mode = "exclude".into();
    let (kept, _) = cfg.apply(docs(), &mut log, &ctl)?;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].doc_id, "1");
    for bad in [json!(null), json!(" "), json!(1.5), json!(true)] {
        assert!(
            cfg.bind(&Frame::from_rows(vec![json!({"k":bad})])?, &ctl)
                .is_err()
        );
    }
    Ok(())
}
