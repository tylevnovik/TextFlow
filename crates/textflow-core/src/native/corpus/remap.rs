//! Re-map an intact, single-source CSV in place before its first use.
//! This runs inside the normal project mutation transaction. No changes are
//! made to the source copy, row order or source identity. An intervening
//! edit, missing record or document-id collision aborts the entire operation.
use super::{Mapping, readers, stem, store};
use crate::model::{field, rows};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs::File, path::Path};
use textflow_compute::RunControl;
use textflow_files::FileReader;

const CHANGED: &str = "资料或映射已更改，未执行修复。请核对现有文档。";

pub(in crate::native) fn apply(
    db: &Connection,
    manifest: &mut Value,
    root: &Path,
    request: &Value,
    control: &RunControl,
) -> Result<Value> {
    let [source] = rows(&manifest["source_files"]) else {
        anyhow::bail!(CHANGED);
    };
    let [flow] = rows(&manifest["workflow_definitions"]) else {
        anyhow::bail!(CHANGED);
    };
    let expected = source["row_count"].as_i64().context(CHANGED)?;
    let path = field(source, "relative_path");
    let name = field(source, "name");
    let previous = &manifest["import_template"];
    let template = &request["template"];
    ensure!(
        source["sha256"] == request["sha256"]
            && source["source_type"] == "csv"
            && path == format!("corpus/imported/{name}")
            && previous.is_object()
            && previous == &request["previous_template"]
            && template.is_object()
            && rows(&flow["nodes"]).is_empty()
            && rows(&flow["edges"]).is_empty()
            && [
                "run_history",
                "review_tasks",
                "corpus_views",
                "experiment_specs",
                "artifact_records"
            ]
            .iter()
            .all(|&k| rows(&manifest[k]).is_empty())
            && expected > 0
            && db.query_row("SELECT count(*) FROM corpus_documents", [], |r| r
                .get::<_, i64>(0))?
                == expected,
        CHANGED
    );
    let folder = store::child(&store::child(root, "corpus")?, "imported")?;
    let copy = store::child(&folder, name)?;
    // Parse the exact bytes whose digest matched, even if the stored file
    // is replaced while reading. Drop the private snapshot on any exit.
    let mut snapshot = tempfile::Builder::new().suffix(".csv").tempfile()?;
    let digest = readers::transfer(File::open(&copy)?, &mut snapshot, control)?;
    ensure!(
        source["sha256"] == digest,
        "导入副本与原文件不一致，未执行修复。"
    );
    let title = stem(&copy)?;
    let mut reader = FileReader::new(serde_json::from_value(source["reader"].clone())?);
    let mut count = 0_i64;
    let mut update = db.prepare(
        "UPDATE corpus_documents SET
        doc_id=?1, id=?1, title=?2, raw_text=?3, year=?4, institution=?5, raw_hash=?6,
        extra_metadata_json=json_patch(extra_metadata_json,?14)
        WHERE doc_id=?7 AND title=?8 AND raw_text=?9 AND year IS ?10 AND institution IS ?11
            AND json_extract(extra_metadata_json,'$._source_relative_path')=?12
            AND json_extract(extra_metadata_json,'$._source_row_index')=?13",
    )?;
    reader.visit(snapshot.path(), |table| {
        let from = Mapping::compile(&table.fields, previous)?;
        let to = Mapping::compile(&table.fields, template)?;
        for row in &table.rows {
            control.check()?;
            count += 1;
            let original = from.map(row, title).doc;
            let mapped = to.map(row, title);
            let repair = mapped.doc;
            ensure!(
                count <= expected
                    && mapped.missing.is_empty()
                    && !field(&repair, "raw_text").trim().is_empty()
                    && !field(&repair, "title").trim().is_empty()
                    && !field(&repair, "doc_id").is_empty(),
                CHANGED
            );
            // Refresh only the provenance of the fields actually repaired.
            // JSON Merge Patch deletes stale optional keys via null. Source
            // identity, keyword mappings and user-added metadata stay intact.
            let extra = &repair["extra_metadata"];
            let provenance = json!({
                "_title_origin":extra["_title_origin"],
                "_title_field":extra["_title_field"],
                "_body_fields":extra["_body_fields"],
                "_body_breaks":extra["_body_breaks"],
                "_body_delimiter":extra["_body_delimiter"]
            });
            let changes = update
                .execute(params![
                    field(&repair, "doc_id"),
                    field(&repair, "title"),
                    field(&repair, "raw_text"),
                    repair["year"].as_i64(),
                    repair["institution"].as_str(),
                    field(&repair, "raw_hash"),
                    field(&original, "doc_id"),
                    field(&original, "title"),
                    field(&original, "raw_text"),
                    original["year"].as_i64(),
                    original["institution"].as_str(),
                    path,
                    count,
                    provenance.to_string()
                ])
                .context("修复后的编号可能重复，未更改现有资料")?;
            ensure!(changes == 1, CHANGED);
        }
        Ok(())
    })?;
    ensure!(count == expected, CHANGED);
    manifest["import_template"] = template.clone();
    manifest["source_files"][0]["import_template"] = template.clone();
    Ok(json!({"remapped_documents":count}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remapping_is_atomic_preserves_row_order_and_does_not_import_twice() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("corpus/imported");
        std::fs::create_dir_all(&dir)?;
        let bytes =
            "编号,标题,摘要,年份,机构\nT1,甲,甲的正文,2022,甲组\nT2,乙,乙的正文,2023,乙组\n";
        let source = dir.join("test.csv");
        std::fs::write(&source, bytes)?;
        let sha = readers::transfer(
            File::open(&source)?,
            std::io::sink(),
            &RunControl::default(),
        )?;
        let old = json!({"text_build":{"fields":["标题","摘要"],"delimiter":"\n\n"}});
        let new = json!({"text_build":{"fields":["标题","摘要"],"delimiter":"\n"},"field_mappings":[
            {"target_field":"doc_id","source_field":"编号"},{"target_field":"title","source_field":"标题"},
            {"target_field":"year","source_field":"年份"},{"target_field":"institution","source_field":"机构"}
        ]});
        let mut manifest = json!({"source_files":[{"sha256":sha,"reader":textflow_files::ReadOptions::default(),
            "source_type":"csv","name":"test.csv","relative_path":"corpus/imported/test.csv","row_count":2}],
            "workflow_definitions":[{"nodes":[],"edges":[]}],"import_template":old});
        let request = json!({"sha256":sha,"previous_template":old,"template":new});
        let mut db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE corpus_documents(doc_id TEXT PRIMARY KEY,id,title,raw_text,year INTEGER,institution,raw_hash,extra_metadata_json,row_order)")?;
        for (i, name) in ["甲", "乙"].iter().enumerate() {
            let text = format!("{name}\n\n{name}的正文");
            let hash = super::super::raw_hash(&text);
            let id = format!("test-{}", &hash[..12]);
            let metadata = json!({
                "_source_relative_path":"corpus/imported/test.csv","_source_row_index":i+1,
                "_title_origin":"filename","_body_fields":["标题","摘要"],
                "_body_breaks":[5],"_body_delimiter":"old-delimiter","note":"用户备注"
            });
            db.execute(
                "INSERT INTO corpus_documents VALUES(?1,?1,'test',?2,NULL,NULL,?3,?4,?5)",
                params![id, text, hash, metadata.to_string(), i as i64],
            )?;
        }
        let control = RunControl::default();
        let run = |db: &mut Connection, m: &mut Value| -> Result<Value> {
            let tx = db.transaction()?;
            let result = apply(&tx, m, root.path(), &request, &control)?;
            tx.commit()?;
            Ok(result)
        };
        db.execute(
            "UPDATE corpus_documents SET title='edited' WHERE row_order=1",
            [],
        )?;
        assert!(run(&mut db, &mut manifest).is_err());
        assert_eq!(
            db.query_row(
                "SELECT title FROM corpus_documents WHERE row_order=0",
                [],
                |row| row.get::<_, String>(0)
            )?,
            "test"
        );
        db.execute(
            "UPDATE corpus_documents SET title='test' WHERE row_order=1",
            [],
        )?;
        std::fs::write(&source, b"changed")?;
        assert!(run(&mut db, &mut manifest).is_err());
        std::fs::write(&source, bytes)?;
        assert_eq!(run(&mut db, &mut manifest)?["remapped_documents"], 2);
        assert!(run(&mut db, &mut manifest).is_err());
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM corpus_documents", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        assert_eq!(db.query_row("SELECT title FROM corpus_documents WHERE doc_id='T2' AND row_order=1 AND year=2023 AND institution='乙组'",[],|r|r.get::<_,String>(0))?,"乙");
        let meta = db.query_row(
            "SELECT extra_metadata_json FROM corpus_documents WHERE doc_id='T2'",
            [],
            |r| r.get::<_, String>(0),
        )?;
        let metadata: Value = serde_json::from_str(&meta)?;
        assert_eq!(
            metadata,
            json!({
                "_source_relative_path":"corpus/imported/test.csv", "_source_row_index":2,
                "_title_origin":"field","_title_field":"标题","_body_fields":["标题","摘要"],
                "_body_breaks":[4],"note":"用户备注"
            })
        );
        Ok(())
    }
}
