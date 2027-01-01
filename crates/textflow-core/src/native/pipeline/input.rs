mod selection;
use super::plan::Plan;
use crate::materialize::{backing, document_heap};
use crate::model::field;
use anyhow::{Result, ensure};
use rusqlite::Connection;
pub use selection::InputPreview;
pub(super) use selection::Selection;
use serde::ser::{SerializeSeq, Serializer};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
};
use textflow_compute::{Document, Query, Rule, RunControl, Stage};

pub struct Scope {
    pub total: usize,
    pub count: usize,
    pub sample: Vec<Value>,
    pub summary: String,
    pub corpus_sha256: String,
}

/// The corpus snapshot is the full original projection (including unknown
/// metadata), whereas the compute query owns only the columns it needs. Once a
/// row is serialized, move its large strings to the query without cloning.
pub(super) fn document(mut row: Value, expanded: bool, raw: bool) -> Document {
    fn take(v: &mut Value) -> Option<String> {
        match v.take() {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
    let metadata = if expanded {
        let mut extra = json!({});
        for key in [
            "source_profile",
            "language",
            "author",
            "country_or_region",
            "category_or_tag",
            "keyword_field",
            "extra_metadata",
            "raw_hash",
        ] {
            if let Some(v) = row.get_mut(key) {
                extra[key] = v.take()
            }
        }
        extra
    } else {
        Value::Null
    };
    Document {
        doc_id: take(&mut row["doc_id"]).unwrap_or_default(),
        title: Some(take(&mut row["title"]).unwrap_or_default()),
        raw_text: Some(take(&mut row["raw_text"]).unwrap_or_default().into()),
        source: take(&mut row["source"]),
        institution: take(&mut row["institution"]),
        year: row["year"].as_i64(),
        filtered_tokens: (!raw).then(Vec::new),
        metadata,
        ..Default::default()
    }
}

impl Scope {
    pub fn read(
        db: &Connection,
        plan: &Plan,
        dir: &Path,
        rules: Arc<[Rule]>,
        control: &RunControl,
    ) -> Result<(Self, Query)> {
        let mut sample = Vec::with_capacity(5);
        let mut documents = Vec::new();
        let budget = control.memory_budget()?;
        let mut input_bytes = 0u64;
        let raw = plan.has("tokenize");
        let o = &plan.options;
        let expanded = o.document_output.is_some()
            || !o.text_routes.is_empty()
            || o.uses_models()
            || o.keyword_method != textflow_compute::KeywordMethod::Tfidf
            || !o.corpus_stages.is_empty()
            || o.corpus_graph.is_some()
            || o.group_compare.is_some()
            || o.keyness.is_some()
            || o.analysis_passes.iter().any(|p| {
                p.options.semantic.is_some()
                    || p.options.group_compare.is_some()
                    || p.options.keyness.is_some()
                    || p.options.keyword_method != textflow_compute::KeywordMethod::Tfidf
            });
        let file = File::create_new(dir.join("corpus_snapshot.json"))?;
        let mut snapshot = crate::native::store::DigestIo::new(file);
        let mut out = BufWriter::with_capacity(65536, &mut snapshot);
        let mut writer = serde_json::Serializer::new(&mut out);
        let mut seq = writer.serialize_seq(None)?;
        plan.selection.scan(db, |row|{
            if documents.len().is_multiple_of(256) {control.check()?}
            if sample.len()<5 {
                sample.push(json!({"doc_id":row["doc_id"],"title":row["title"],"year":row["year"],
                    "institution":row["institution"],"raw_text":field(&row,"raw_text").chars().take(350).collect::<String>()}));
            }
            seq.serialize_element(&row)?;
            let doc = document(row,expanded,raw);
            input_bytes = input_bytes.saturating_add(document_heap(&doc));
            let bytes = input_bytes.saturating_add(backing::<Document>(documents.len(),documents.capacity(),false));
            crate::resources::check_read(budget,bytes,"载入工作流语料")?;
            documents.push(doc);
            Ok(())
        })?;
        seq.end()?;
        out.flush()?;
        drop(out);
        let corpus_sha256 = crate::native::table_source::hex(snapshot.finish());
        control.check()?;
        let count = documents.len();
        if count == 0
            && plan.has("table_input")
            && let Some(source) = plan.node("corpus_input")
        {
            return Err(super::recovery::failed_node(
                source,
                anyhow::anyhow!("未选中有效语料，请检查输入节点范围"),
            ));
        }
        ensure!(count > 0, "未选中有效语料，请检查输入节点范围");
        let total = if matches!(plan.selection, Selection::All) {
            count
        } else {
            usize::try_from(
                db.query_row("SELECT COUNT(*) FROM corpus_documents", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )?
        };
        let summary = format!(
            "{}，命中 {count} / {total} 篇文档。",
            plan.selection.label()
        );
        Ok((
            Self {
                total,
                count,
                sample,
                summary,
                corpus_sha256,
            },
            Query {
                documents,
                rules,
                options: o.clone(),
                stage: if raw { Stage::Raw } else { Stage::Filtered },
            },
        ))
    }
}

pub fn snapshot(
    dir: &Path,
    query: Query,
    cache: &mut textflow_compute::SnapshotCache,
) -> Result<(textflow_compute::Snapshot, bool)> {
    let mut dest = BufWriter::new(File::create_new(dir.join("request.json.gz"))?);
    let captured = cache.capture(query, &mut dest)?;
    dest.get_ref().sync_all()?;
    Ok(captured)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository;
    use rusqlite::params;

    #[test]
    fn sqlite_selection_matches_the_preview_in_project_order() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE corpus_documents(
            doc_id TEXT PRIMARY KEY,id TEXT,source_profile TEXT,language TEXT,title TEXT,
            raw_text TEXT,year INTEGER,source TEXT,author TEXT,institution TEXT,
            country_or_region TEXT,category_or_tag TEXT,keyword_field TEXT,status TEXT,
            raw_hash TEXT,extra_metadata_json TEXT,row_order INTEGER)",
        )?;
        for (id, year, source, order) in [
            ("a", Some(2022), Some("O'Reilly"), 1),
            ("b", None, None, 2),
            ("d", Some(2022), Some("学院"), 0),
            ("c", Some(2020), Some("学院"), 1),
            ("e", Some(2017), Some("1"), 3),
        ] {
            db.execute("INSERT INTO corpus_documents(doc_id,year,source,row_order,raw_text,institution,category_or_tag,extra_metadata_json)
                VALUES(?1,?2,?3,?4,'原文','甲','实证','{\"extra\":[1]}')",params![id,year,source,order])?;
        }
        let all = repository::corpus(&db)?;
        for cfg in [
            json!({}),
            json!({"mode":"selected_documents","selected_doc_ids":["c","c","d","missing"]}),
            json!({"mode":"filtered_subset","year_from":2022,"year_to":2023}),
            json!({"mode":"filtered_subset","year_from":2017,"source_values":["学院","O'Reilly"],"institution_values":["甲"],"category_values":["实证"]}),
            json!({"mode":"filtered_subset","source_values":[null,"学院",1]}),
            json!({"mode":"filtered_subset","source_values":["1"]}),
            json!({"mode":"filtered_subset","source_values":["无"]}),
        ] {
            let selection = Selection::compile(&cfg)?;
            let mut selected = Vec::new();
            selection.scan(&db, |row| {
                selected.push(row);
                Ok(())
            })?;
            let expected = all
                .iter()
                .filter(|d| selection.matches(d))
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(selected, expected, "{cfg}");
            assert_eq!(selected.len(), selection.preview(&all, false).matched);
        }
        let ordered = Selection::compile(&json!({"mode":"selected_documents",
            "selected_doc_ids":["e","b","a","gone","d","b"],"preserve_selection_order":true}))?;
        let mut scanned = Vec::new();
        ordered.scan(&db, |row| {
            scanned.push(field(&row, "doc_id").to_owned());
            Ok(())
        })?;
        assert_eq!(scanned, ["e", "b", "a", "d"]);
        assert_eq!(
            ordered
                .preview(&all, false)
                .examples
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["e", "b", "a"]
        );
        // A discarded row with unreadable metadata must not even be projected.
        db.execute(
            "UPDATE corpus_documents SET extra_metadata_json=X'FF' WHERE doc_id='b'",
            [],
        )?;
        assert!(repository::corpus(&db).is_err());
        for cfg in [
            json!({"mode":"selected_documents","selected_doc_ids":["c","a"]}),
            json!({"mode":"filtered_subset","year_from":2020}),
            json!({"mode":"filtered_subset","source_values":["学院"]}),
        ] {
            let mut count = 0;
            Selection::compile(&cfg)?.scan(&db, |row| {
                count += 1;
                let doc = document(row, true, true);
                assert_eq!(doc.raw_text.as_deref(), Some("原文"));
                assert_eq!(doc.metadata["extra_metadata"]["extra"][0], 1);
                Ok(())
            })?;
            assert!(count > 0);
        }
        Ok(())
    }
}
