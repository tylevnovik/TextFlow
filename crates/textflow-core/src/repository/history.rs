//! Read the selected member of a historical run. A preview and a full
//! table have separate bindings. A failed columnar projection falls back
//! to the same bytes, without reopening SQLite or consulting current results.
use super::{ProjectSource, artifact_header, payload};
use crate::{
    archive::TableRef,
    model::{field, rows},
    table::{MIN_ROWS, Packed},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::{Arc, OnceLock},
};

/// At most one metadata projection per open source. Reuse requires the
/// identical manifest, including when a file is replaced at the same mtime.
/// Never retain payload bytes, database locks or failures to open a file.
#[derive(Debug)]
pub(super) struct Index {
    digest: [u8; 32],
    by_id: HashMap<String, Result<TableRef, String>>,
    sealed_runs: HashSet<String>,
}

pub(super) type Cache = OnceLock<Arc<Index>>;

impl Index {
    fn read(source: &ProjectSource) -> Result<Arc<Self>> {
        let bytes = fs::read(source.root.join("project.json"))?;
        let digest = Sha256::digest(&bytes).into();
        if let Some(index) = source.archive.get()
            && index.digest == digest
        {
            return Ok(index.clone());
        }
        let manifest: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            manifest["id"] == source.id,
            "归档所属项目已更改，请重新打开项目"
        );
        let mut by_id = HashMap::new();
        let mut sealed_runs = HashSet::new();
        for run in rows(&manifest["run_history"]) {
            for item in rows(&run["artifacts"]) {
                let sealed = item.get("table_binding_sha256").is_some()
                    || item.get("preview_binding_sha256").is_some()
                    || item.get("origins_binding_sha256").is_some();
                if sealed {
                    sealed_runs.insert(field(run, "run_id").to_owned());
                } else if item["kind"] != "table" || item.get("result_key").is_none() {
                    // Some migrated artifacts predate result keys. Only the
                    // read-only browser can show these unbound legacy objects.
                    continue;
                }
                let id = field(item, "artifact_id");
                let value = TableRef::from_record(run, item).map_err(|e| format!("{e:#}"));
                by_id
                    .entry(id.to_owned())
                    .and_modify(|v| *v = Err(format!("归档表编号重复「{id}」")))
                    .or_insert(value);
            }
        }
        let index = Arc::new(Self {
            digest,
            by_id,
            sealed_runs,
        });
        // A normal project refresh replaces ProjectSource. Concurrent external
        // edits must not displace a previously checked snapshot for this handle.
        let _ = source.archive.set(index.clone());
        Ok(index)
    }

    fn member(&self, header: &Value) -> Result<Option<&TableRef>> {
        if let Some(item) = self.by_id.get(field(header, "artifact_id")) {
            let table = item.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
            table.check_header(header)?;
            return Ok(Some(table));
        }
        ensure!(
            header["kind"] != "table" || !self.sealed_runs.contains(field(header, "run_id")),
            "原运行未登记这张表，请核对项目或备份"
        );
        Ok(None)
    }
}

pub(crate) struct Body {
    bytes: Vec<u8>,
    count: usize,
    bound: bool,
    table: bool,
}

impl Body {
    pub(crate) fn packed(&self) -> Result<Option<Packed>> {
        if !self.table || self.count < MIN_ROWS {
            return Ok(None);
        }
        Ok(Packed::from_gzip(&self.bytes, self.count)?)
    }

    pub(crate) fn json(self) -> Result<Value> {
        let value = payload(&self.bytes)?;
        if self.bound {
            ensure!(
                value.as_array().is_some_and(|v| v.len() == self.count),
                "历史表与记录行数不符"
            );
        }
        Ok(value)
    }
}

impl ProjectSource {
    pub fn artifact(&self, id: &str, preview: Option<usize>) -> Result<Value> {
        if let Some(limit) = preview {
            let index = Index::read(self)?;
            let db = self.db()?;
            let (mut header, text) = db.query_row(
                "SELECT artifact_id,run_id,node_id,kind,row_count,preview_json FROM artifacts WHERE artifact_id=?1",
                [id], |r| Ok((artifact_header(r)?, r.get::<_, String>(5)?)),
            )?;
            if let Some(table) = index.member(&header)? {
                table.check_preview(text.as_bytes())?;
            }
            let mut body: Value = serde_json::from_str(&text).context("归档表预览内容损坏")?;
            if let Some(values) = body.as_array_mut() {
                values.truncate(limit);
            }
            header["preview_rows"] = rows(&body).len().into();
            header["rows"] = body;
            return Ok(header);
        }
        self.archive_body(id)?.json()
    }

    pub(crate) fn archive_body(&self, id: &str) -> Result<Body> {
        let index = Index::read(self)?;
        let db = self.db()?;
        let (header, bytes) = db.query_row(
            "SELECT artifact_id,run_id,node_id,kind,row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1",
            [id], |r| Ok((artifact_header(r)?, r.get::<_, Vec<u8>>(5)?)),
        )?;
        let table = index.member(&header)?;
        if let Some(table) = table {
            table.check_payload(&bytes)?;
        }
        let count = usize::try_from(header["row_count"].as_u64().context("历史记录行数无效")?)?;
        Ok(Body {
            bytes,
            count,
            bound: table.is_some(),
            table: header["kind"] == "table",
        })
    }
}
