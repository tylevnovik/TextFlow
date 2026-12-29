//! The preview and the transactional importer share this ordered decision
//! engine. Only IDs, body hashes and row pointers survive each reader batch.
use super::{Copies, store};
use crate::{ingest::DedupMode, model::field, native::mapping::Mapped};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
};

#[derive(Clone)]
pub(super) struct Origin {
    pub file: Option<Arc<str>>,
    pub row: Option<usize>,
}
impl Origin {
    pub fn new(file: &Arc<str>, row: usize) -> Self {
        Self {
            file: Some(file.clone()),
            row: Some(row),
        }
    }
    pub fn existing(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            file: row.get::<_, Option<String>>(2)?.map(Into::into),
            row: row
                .get::<_, Option<i64>>(3)?
                .and_then(|n| usize::try_from(n).ok()),
        })
    }
}

// Do not parse untrusted or malformed legacy metadata as JSON in SQLite.
pub(super) const BASE_QUERY: &str = "SELECT doc_id, raw_hash,
    CASE WHEN json_valid(extra_metadata_json) THEN
        CAST(json_extract(extra_metadata_json,'$._source_file_name') AS TEXT) END,
    CASE WHEN json_valid(extra_metadata_json) THEN
        NULLIF(MAX(CAST(json_extract(extra_metadata_json,'$._source_row_index') AS INTEGER),0),0) END";

#[derive(Default, Serialize)]
pub(super) struct Stats {
    pub kept: usize,
    pub empty: usize,
    pub missing: usize,
    pub duplicate_text: usize,
    pub duplicate_id: usize,
    pub renamed: usize,
    pub generated: usize,
}

impl Stats {
    pub fn skipped(&self) -> usize {
        self.empty + self.missing + self.duplicate_text + self.duplicate_id
    }
}

type Winner = (Arc<str>, Origin);
pub(super) enum Decision {
    Keep,
    Rename(String, Winner),
    Skip(&'static str, Option<Winner>),
}
impl Decision {
    fn issue(&self, mapped: &Mapped, file: &str, row: usize) -> Value {
        let mut item = json!({"file":file, "row":row, "doc_id":mapped.doc["doc_id"],
            "missing_fields":mapped.missing});
        let winner = match self {
            Decision::Keep => return Value::Null,
            Decision::Skip(reason, kept) => {
                item["reason"] = (*reason).into();
                kept.as_ref()
            }
            Decision::Rename(id, original) => {
                item["reason"] = "renamed_doc_id".into();
                item["new_doc_id"] = id.clone().into();
                Some(original)
            }
        };
        if let Some((id, origin)) = winner {
            item["retained_doc_id"] = id.as_ref().into();
            item["retained_file"] = json!(origin.file.as_deref());
            item["retained_row"] = json!(origin.row);
        }
        item
    }
}

#[derive(Default)]
pub(super) struct Index {
    pub mode: DedupMode,
    ids: HashMap<Arc<str>, Origin>,
    hashes: HashMap<String, Winner>,
    suffix: HashMap<String, usize>,
}

impl Index {
    pub fn new(mode: DedupMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn seed(&mut self, id: Arc<str>, hash: Option<&str>, origin: Origin) {
        if self.mode == DedupMode::Text
            && let Some(hash) = hash
        {
            self.hashes
                .entry(hash.to_owned())
                .or_insert_with(|| (id.clone(), origin.clone()));
        }
        self.ids.insert(id, origin);
    }

    fn decide(&mut self, row: &Mapped, origin: Origin, stats: &mut Stats) -> Decision {
        let doc = &row.doc;
        if !row.missing.is_empty() {
            stats.missing += 1;
            return Decision::Skip("missing_required_fields", None);
        }
        if field(doc, "raw_text").is_empty() {
            stats.empty += 1;
            return Decision::Skip("empty_raw_text", None);
        }
        let hash = field(doc, "raw_hash");
        let id = field(doc, "doc_id");
        if let Some(winner) = self.hashes.get(hash) {
            stats.duplicate_text += 1;
            return Decision::Skip("duplicate_raw_text", Some(winner.clone()));
        }
        let decision = if let Some((existing, previous)) = self.ids.get_key_value(id) {
            let winner = (existing.clone(), previous.clone());
            if self.mode == DedupMode::Text || (self.mode == DedupMode::Id && !row.auto_id) {
                stats.duplicate_id += 1;
                return Decision::Skip("duplicate_doc_id", Some(winner));
            }
            // Missing identifiers do not mean the same respondent. Generate a
            // deterministic, unoccupied project ID without touching the text.
            let suffix = self.suffix.entry(id.to_owned()).or_insert(1);
            let new_id = loop {
                *suffix += 1;
                let candidate = format!("{id}~{suffix}");
                if !self.ids.contains_key(candidate.as_str()) {
                    break candidate;
                }
            };
            self.ids.insert(Arc::from(new_id.as_str()), origin);
            stats.renamed += 1;
            Decision::Rename(new_id, winner)
        } else {
            self.seed(id.into(), Some(hash), origin);
            Decision::Keep
        };
        stats.generated += usize::from(row.auto_id);
        stats.kept += 1;
        decision
    }
}

#[derive(Default)]
pub(super) struct Report {
    pub stats: Stats,
    pub examples: Vec<Value>,
    pub renames: Vec<Value>,
}
impl Report {
    pub fn process(
        &mut self,
        index: &mut Index,
        mapped: &Mapped,
        file: &Arc<str>,
        row: usize,
        mut audit: impl FnMut(&Value) -> Result<()>,
    ) -> Result<Decision> {
        let decision = index.decide(mapped, Origin::new(file, row), &mut self.stats);
        let bucket = match decision {
            Decision::Keep => return Ok(decision),
            Decision::Skip(_, _) => &mut self.examples,
            Decision::Rename(_, _) => &mut self.renames,
        };
        let item = decision.issue(mapped, file, row);
        audit(&item)?;
        if bucket.len() < 10 {
            bucket.push(item);
        }
        Ok(decision)
    }
    pub fn summary(&self) -> Value {
        let mut v = json!(self.stats);
        v["skipped"] = self.stats.skipped().into();
        v["validation_issues"] = json!(self.examples);
        v["renamed_ids"] = json!(self.renames);
        v
    }
}

/// A streamed audit keeps the full row-to-winner mapping, including rows
/// beyond the bounded UI examples. It rolls back with the source file.
#[derive(Default)]
pub(super) struct Audit(Option<(BufWriter<File>, String)>);
impl Audit {
    pub fn record(
        &mut self,
        root: &Path,
        copies: &mut Copies,
        id: &str,
        row: &Value,
    ) -> Result<()> {
        if self.0.is_none() {
            let name = format!("{id}-decisions.jsonl");
            let path = store::child(&store::directory(root, "metadata")?, &name)?;
            let file = File::create_new(&path)?;
            copies.0.push(path);
            self.0 = Some((BufWriter::new(file), format!("metadata/{name}")));
        }
        let writer = &mut self.0.as_mut().unwrap().0;
        serde_json::to_writer(&mut *writer, row)?;
        writer.write_all(b"\n")?;
        Ok(())
    }
    pub fn finish(self) -> Result<Option<String>> {
        if let Some((mut writer, path)) = self.0 {
            writer.flush()?;
            writer.get_ref().sync_all()?;
            Ok(Some(path))
        } else {
            Ok(None)
        }
    }
}
