//! Explicit column projection from a named corpus wire. This is a read-only
//! sibling of the text path. It never fabricates a document for an external ID.
use super::{Document, lookup};
use crate::{RunControl, frame};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataTable {
    pub fields_text: String,
}

impl MetadataTable {
    pub fn columns(&self) -> Result<Vec<String>> {
        let mut fields = vec!["doc_id".to_owned()];
        for key in self
            .fields_text
            .split([',', '，', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ensure!(
                !matches!(key, "doc_id" | "id"),
                "文档编号 doc_id 会自动保留，无需重复填写"
            );
            ensure!(
                key != "raw_text",
                "请在语料库或逐篇正文结果中查看原文。文档字段表只读取元数据。"
            );
            ensure!(
                key.len() <= 1024
                    && !key.contains(char::is_control)
                    && !fields.iter().any(|s| s == key),
                "字段名「{key}」过长、重复或包含控制字符"
            );
            fields.push(key.into());
            frame::capacity(0, fields.len())?;
        }
        Ok(fields)
    }
    pub(super) fn read(&self, docs: &[Document], ctl: &RunControl) -> Result<Projection> {
        let columns = self.columns()?;
        frame::capacity(docs.len(), columns.len())?;
        let mut out = Vec::with_capacity(docs.len());
        let mut missing = vec![0; columns.len()];
        let mut bytes = 0;
        for (i, d) in docs.iter().enumerate() {
            if i.is_multiple_of(256) {
                ctl.check()?;
            }
            let mut row = serde_json::Map::with_capacity(columns.len());
            for (j, key) in columns.iter().enumerate() {
                let value = lookup(d, key);
                ensure!(
                    !matches!(value, Value::Object(_) | Value::Array(_)),
                    "文档「{}」的字段「{key}」含多项内容，请指定到具体子字段",
                    d.doc_id
                );
                if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
                    missing[j] += 1;
                }
                row.insert(key.clone(), value);
            }
            let row = Value::Object(row);
            bytes += serde_json::to_vec(&row)?.len();
            ensure!(
                bytes <= frame::MAX_BYTES,
                "文档字段表超过 96 MiB，请先筛选语料或减少字段"
            );
            out.push(row);
        }
        let missing = columns
            .iter()
            .cloned()
            .zip(missing)
            .collect::<std::collections::BTreeMap<_, _>>();
        let details = json!({"columns":columns,"missing":missing,"unit":"document","document_count":docs.len()});
        Ok(Projection {
            columns,
            rows: out,
            details,
        })
    }
}
pub(super) struct Projection {
    pub columns: Vec<String>,
    pub rows: Vec<Value>,
    pub details: Value,
}

#[test]
fn metadata_projection_preserves_types_order_and_zero_row_header() -> Result<()> {
    let cfg = MetadataTable {
        fields_text: "year,extra_metadata.score\ninstitution".into(),
    };
    let input: Vec<Document> = serde_json::from_value(json!([
        {"doc_id":"001","year":2020,"metadata":{"extra_metadata":{"score":3.5}}},
        {"doc_id":"002","institution":"NASA"}
    ]))?;
    let out = cfg.read(&input, &RunControl::default())?;
    assert_eq!(
        out.columns,
        ["doc_id", "year", "extra_metadata.score", "institution"]
    );
    assert_eq!(out.rows[0]["doc_id"], "001");
    assert_eq!(out.rows[0]["extra_metadata.score"], 3.5);
    assert_eq!(out.details["missing"]["extra_metadata.score"], 1);
    assert_eq!(out.details["missing"]["year"], 1);
    let other = cfg.read(&[], &Default::default())?;
    assert!(other.rows.is_empty());
    assert_eq!(other.columns, out.columns);
    for bad in ["year,year", "id", "raw_text", "extra_metadata"] {
        assert!(
            MetadataTable {
                fields_text: bad.into()
            }
            .read(&input, &Default::default())
            .is_err()
        );
    }
    Ok(())
}
