//! An archived result key identifies one output of one node of one run.
//! The v2 SQLite table has no result_key column. Newly published entries
//! bind that key and the owner to the exact compressed bytes. No remapping
//! by row count, preview or current result is permitted.

use crate::model::rows;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Resolve the original owner before filtering on status. Two records
/// with one ID are ambiguous even when only one of them completed.
pub(crate) fn lookup_run<'a>(manifest: &'a Value, id: &str) -> Result<Option<&'a Value>> {
    if id.is_empty() {
        return Ok(None);
    }
    let mut records = rows(&manifest["run_history"])
        .iter()
        .filter(|r| r["run_id"] == id);
    let run = records.next();
    ensure!(records.next().is_none(), "运行编号重复，无法确定原运行");
    Ok(run)
}

pub(crate) fn result_run<'a>(manifest: &'a Value, id: &str) -> Result<Option<&'a Value>> {
    Ok(lookup_run(manifest, id)?
        .filter(|r| matches!(r["status"].as_str(), Some("completed" | "partial"))))
}

pub(crate) fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut hash = String::with_capacity(64);
    for byte in bytes {
        write!(hash, "{byte:02x}").unwrap();
    }
    hash
}

pub(crate) fn checksum(record: &Value, key: &str) -> Result<Option<String>> {
    let Some(value) = record.get(key) else {
        return Ok(None);
    };
    let digest = value
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("归档摘要格式无效")?;
    Ok(Some(digest.to_owned()))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TableRef {
    run: String,
    id: String,
    key: String,
    node: Option<String>,
    count: Option<i64>,
    payload: Option<String>,
    preview: Option<String>,
    origins: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fetch {
    Metadata,
    Check,
    Read,
}

fn required(record: &Value, key: &str) -> Result<String> {
    Ok(record[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .with_context(|| format!("归档表缺少有效的 {key}"))?
        .to_owned())
}

impl TableRef {
    /// Metadata only. Store this small descriptor alongside the compiled
    /// bindings, then read under the transaction that actually uses the table.
    pub(crate) fn from_record(run: &Value, record: &Value) -> Result<Self> {
        Self::bind(
            required(run, "run_id")?,
            &run["execution_plan"]["analysis_outputs"],
            record,
        )
    }

    fn bind(run_id: String, outputs: &Value, record: &Value) -> Result<Self> {
        ensure!(
            record["kind"] == "table" && record.get("run_id").is_none_or(|v| *v == run_id),
            "归档表类型或所属运行不符"
        );
        let key = required(record, "result_key")?;
        let node = record
            .get("node_id")
            .map(|_| required(record, "node_id"))
            .transpose()?;
        let owner = &outputs[&key]["node_id"];
        if let Some(node) = &node {
            ensure!(
                owner.is_null() || owner == node,
                "归档表「{key}」与原运行的生产节点不符"
            );
        }
        let count = record
            .get("row_count")
            .map(|v| v.as_i64().filter(|i| *i >= 0).context("归档表行数无效"))
            .transpose()?;
        let payload = checksum(record, "table_binding_sha256")?;
        let origins = checksum(record, "origins_binding_sha256")?;
        let preview = checksum(record, "preview_binding_sha256")?;
        if payload.is_some() || origins.is_some() || preview.is_some() {
            ensure!(
                node.is_some()
                    && count.is_some()
                    && record["run_id"] == run_id
                    && payload.is_some()
                    && record["has_origins"] == origins.is_some(),
                "归档表「{key}」的身份或摘要不完整"
            );
        }
        Ok(Self {
            run: run_id,
            id: required(record, "artifact_id")?,
            key,
            node,
            count,
            payload,
            preview,
            origins,
        })
    }

    pub(crate) fn find(run: &Value, key: &str) -> Result<Self> {
        let mut found = rows(&run["artifacts"])
            .iter()
            .filter(|a| a["kind"] == "table" && a["result_key"] == key);
        let record = found
            .next()
            .with_context(|| format!("原运行缺少表「{key}」"))?;
        ensure!(found.next().is_none(), "原运行有重复的归档表「{key}」");
        Self::from_record(run, record)
    }

    // Domain separation and length-prefixed identifiers bind the compressed
    // member to its port, including when two outputs have the same row count.
    // Hash the already resident BLOB. Never inflate or serialize rows again.
    fn digest(&self, source: &[u8], bytes: &[u8]) -> String {
        let mut hash = Sha256::new()
            .chain_update(b"textflow-archive-v1")
            .chain_update(source);
        for part in [
            &self.run,
            &self.id,
            self.node.as_deref().unwrap_or_default(),
            &self.key,
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        hash.update(self.count.unwrap_or_default().to_le_bytes());
        hash.update(bytes);
        hex(hash.finalize().into())
    }

    pub(crate) fn run_id(&self) -> &str {
        &self.run
    }

    /// Resume has already resolved a unique node output port on the frozen
    /// graph. It must still name the same record after binding the project.
    pub(crate) fn matches_output(
        &self,
        run_id: &str,
        node_id: &str,
        result_key: &str,
        rows: usize,
    ) -> bool {
        self.run == run_id
            && self.node.as_deref() == Some(node_id)
            && self.key == result_key
            && self.count.and_then(|n| usize::try_from(n).ok()) == Some(rows)
    }

    pub(crate) fn verify(&self, db: &Connection) -> Result<()> {
        self.query(db, Fetch::Metadata, None, None).map(|_| ())
    }

    /// Revalidate a cached projection without retaining a database handle,
    /// allocating a second BLOB or decoding document rows a second time.
    pub(crate) fn current(&self, db: &Connection) -> Result<bool> {
        if self.payload.is_none() {
            return Ok(false);
        }
        self.query(db, Fetch::Check, None, None)?;
        Ok(true)
    }

    /// Bounds apply in SQLite before materializing the BLOB. Callers retain
    /// their own decompressed byte, row-shape and cancellation policies.
    pub(crate) fn read(
        &self,
        db: &Connection,
        max_rows: Option<usize>,
        max_compressed: Option<usize>,
    ) -> Result<(usize, Vec<u8>)> {
        self.query(db, Fetch::Read, max_rows, max_compressed)
    }

    /// A bounded, fully decoded selection for row transforms and short
    /// comparisons. Large result readers keep their streaming or packed path.
    pub(crate) fn bounded_rows(
        &self,
        db: &Connection,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<Vec<Value>> {
        use std::io::Read;
        let (size, bytes) = self.read(db, Some(max_rows), Some(max_bytes))?;
        let mut data = vec![];
        flate2::read::GzDecoder::new(bytes.as_slice())
            .take(u64::try_from(max_bytes)?.saturating_add(1))
            .read_to_end(&mut data)?;
        ensure!(
            data.len() <= max_bytes,
            "历史表解压后超过读取上限，请缩小范围"
        );
        let rows: Vec<Value> = serde_json::from_slice(&data)?;
        ensure!(
            rows.len() == size && rows.iter().all(Value::is_object),
            "历史表行数或结构不符"
        );
        Ok(rows)
    }

    fn query(
        &self,
        db: &Connection,
        fetch: Fetch,
        max_rows: Option<usize>,
        max_compressed: Option<usize>,
    ) -> Result<(usize, Vec<u8>)> {
        // Older records may omit the producer or count. Verify every supplied
        // field. Do not require a node_id column in such legacy databases.
        let owner = if self.node.is_some() {
            "node_id=?7"
        } else {
            "?7 IS NULL"
        };
        let mut query = db.prepare_cached(&format!(
            "SELECT row_count,CASE WHEN ?6 THEN payload_json_gz END FROM artifacts
             WHERE artifact_id=?1 AND run_id=?2 AND kind='table' AND {owner}
             AND (?3 IS NULL OR row_count=?3) AND row_count BETWEEN 0 AND ?4
             AND length(payload_json_gz)<=?5"
        ))?;
        let limit = |n: Option<usize>| n.and_then(|v| i64::try_from(v).ok()).unwrap_or(i64::MAX);
        let mut result = query.query(params![
            self.id,
            self.run,
            self.count,
            limit(max_rows),
            limit(max_compressed),
            fetch != Fetch::Metadata,
            self.node
        ])?;
        let row = result.next()?.with_context(|| {
            format!(
                "无法读取原运行中「{}」的快照，请核对产物、节点、行数及读取上限",
                self.key
            )
        })?;
        let count = usize::try_from(row.get::<_, i64>(0)?)?;
        let mut data = Vec::new();
        if fetch != Fetch::Metadata {
            let blob = row.get_ref(1)?.as_blob()?;
            self.check_payload(blob)?;
            if fetch == Fetch::Read {
                data = blob.to_vec();
            }
        }
        ensure!(result.next()?.is_none(), "归档表编号重复");
        Ok((count, data))
    }

    pub(crate) fn check_payload(&self, blob: &[u8]) -> Result<()> {
        if let Some(expected) = &self.payload {
            ensure!(
                self.digest(b"table", blob) == *expected,
                "归档表内容校验失败，请检查「{}」的原运行或项目备份",
                self.key
            );
        }
        Ok(())
    }

    pub(crate) fn check_preview(&self, bytes: &[u8]) -> Result<()> {
        if let Some(expected) = &self.preview {
            ensure!(
                self.digest(b"preview", bytes) == *expected,
                "归档表「{}」预览内容校验失败",
                self.key
            );
        }
        Ok(())
    }

    pub(crate) fn check_header(&self, header: &Value) -> Result<()> {
        ensure!(
            header["artifact_id"] == self.id
                && header["run_id"] == self.run
                && header["kind"] == "table"
                && self
                    .node
                    .as_ref()
                    .is_none_or(|node| header["node_id"] == *node)
                && self.count.is_none_or(|count| header["row_count"] == count),
            "归档表「{}」的编号、节点或行数与历史记录不符",
            self.key
        );
        Ok(())
    }

    pub(crate) fn read_origins(&self, db: &Connection, max_compressed: usize) -> Result<Vec<u8>> {
        self.verify(db)?;
        let bytes: Vec<u8> = db.prepare_cached(
            "SELECT payload_gz FROM workflow_origins WHERE artifact_id=?1 AND run_id=?2 AND length(payload_gz)<=?3"
        )?.query_row(params![self.id, self.run, i64::try_from(max_compressed)?], |r| r.get(0))
          .context("该产物的来源索引不可用")?;
        if let Some(expected) = &self.origins {
            ensure!(
                self.digest(b"origins", &bytes) == *expected,
                "归档来源索引内容校验失败"
            );
        }
        Ok(bytes)
    }
}

/// Seal only newly appended tables. A missing legacy digest must never be
/// backfilled from the bytes that a reader is trying to validate.
pub(crate) fn seal(
    record: &mut Value,
    payload: &[u8],
    preview: &str,
    origins: Option<&[u8]>,
) -> Result<()> {
    let table = TableRef::bind(required(record, "run_id")?, &Value::Null, record)?;
    record["table_binding_sha256"] = table.digest(b"table", payload).into();
    record["preview_binding_sha256"] = table.digest(b"preview", preview.as_bytes()).into();
    if let Some(data) = origins {
        record["origins_binding_sha256"] = table.digest(b"origins", data).into();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
