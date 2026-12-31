//! Native, read-only projection of the v2 project schema. All migrations and
//! writes are owned by the engine. Connections are closed between commands.
use crate::model::{field, rows};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use rusqlite::{Connection, OpenFlags, Row, params, types::ValueRef};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct ProjectSource {
    root: PathBuf,
    id: String,
}

/// One command owns this value until it refreshes the workspace. Always
/// compare the bytes on disk. File names, timestamps and lengths can repeat.
pub(crate) struct PublishedManifest {
    pub sha256: [u8; 32],
    pub manifest: Value,
}

impl PublishedManifest {
    fn read(self, path: &Path) -> Result<Value> {
        use sha2::{Digest, Sha256};
        let bytes = fs::read(path)?;
        if <[u8; 32]>::from(Sha256::digest(&bytes)) == self.sha256 {
            return Ok(self.manifest);
        }
        serde_json::from_slice(&bytes).with_context(|| format!("无法读取 {}", path.display()))
    }
}

pub(crate) fn file(location: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(location)?)
        .with_context(|| format!("无法读取 {}", location.display()))
}
fn json_cell(s: Option<String>, default: Value) -> Value {
    s.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(default)
}
fn payload(blob: &[u8]) -> Result<Value> {
    let mut decoded = Vec::new();
    GzDecoder::new(blob).read_to_end(&mut decoded)?;
    serde_json::from_slice(&decoded).context("结果内容损坏")
}
fn text_value(row: &Row<'_>, i: usize) -> rusqlite::Result<String> {
    row.get(i)
}
fn cell(row: &Row<'_>, i: usize) -> rusqlite::Result<Value> {
    Ok(match row.get_ref(i)? {
        ValueRef::Integer(v) => v.into(),
        ValueRef::Real(v) => v.into(),
        ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned().into(),
        _ => Value::Null,
    })
}

impl ProjectSource {
    pub(crate) fn verify_staged(root: &Path, id: &str) -> Result<()> {
        let source = Self {
            root: root.to_owned(),
            id: id.into(),
        };
        let (project, _) = source.project()?;
        let _: crate::model::Project =
            serde_json::from_value(project).context("项目内容与当前版本不兼容")?;
        Ok(())
    }

    pub fn resolve(workspace: &Path, index: &Value) -> Result<Option<Self>> {
        let id = field(index, "current_project_id");
        if id.is_empty() {
            return Ok(None);
        }
        let summary = rows(&index["recent_projects"])
            .iter()
            .find(|p| p["id"] == id)
            .context("未找到当前项目")?;
        let root = PathBuf::from(field(summary, "path"));
        let projects = workspace.join("projects").canonicalize()?;
        ensure!(
            root.canonicalize()?.parent() == Some(&projects)
                && root.extension().is_some_and(|s| s == "tfproj"),
            "非标准项目目录"
        );
        ensure!(
            root.join("project.db").canonicalize()?.parent()
                == Some(root.canonicalize()?.as_path()),
            "项目数据库目录异常"
        );
        Ok(Some(Self {
            root,
            id: id.to_string(),
        }))
    }
    pub fn matches(&self, project_id: &str) -> bool {
        self.id == project_id
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    pub(crate) fn db(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            self.root.join("project.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        Ok(db)
    }

    pub fn project(&self) -> Result<(Value, Vec<Value>)> {
        self.project_with(None)
    }

    pub(crate) fn project_with(
        &self,
        published: Option<PublishedManifest>,
    ) -> Result<(Value, Vec<Value>)> {
        let path = self.root.join("project.json");
        let stamp = path.metadata()?.modified()?;
        let mut manifest = match published {
            Some(recent) => recent.read(&path)?,
            None => file(&path)?,
        };
        ensure!(
            field(&manifest, "schema_version") == "2.0.0"
                && manifest["id"] == self.id
                && manifest["dictionary_set"]["storage"] == "project.db"
                && manifest["results"]["storage"] == "project.db",
            "旧项目需要分析引擎加载"
        );
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let corpus = corpus(&tx)?;
        ensure!(
            manifest["document_count"].as_u64() == Some(corpus.len() as u64),
            "语料索引已变更"
        );
        let tables = dictionaries(&tx)?;
        for (key, ref_value) in manifest["dictionary_set"]["collections"]
            .as_object()
            .context("缺少词表索引")?
        {
            let sheets = rows(&tables["collections"][key]["tables"]);
            let count = sheets
                .iter()
                .map(|s| s["entry_count"].as_u64().unwrap_or(0))
                .sum::<u64>();
            ensure!(
                ref_value["entry_count"] == count && ref_value["table_count"] == sheets.len(),
                "词典数据与索引不符"
            );
        }
        manifest["dictionary_set"] = tables;
        let (mut results, mut counts) = results(&tx)?;
        // v2's public project shape always exposes the base table names,
        // even when a workflow has no producing node. Do not synthesize
        // artifacts or a non-zero count for any of these tables.
        for &key in crate::model::RESULT_ORDER {
            if !matches!(
                key,
                "topic_summary_table"
                    | "topic_term_table"
                    | "document_topic_table"
                    | "document_group_summary"
                    | "institution_group_summary"
            ) && counts.get(key).is_none()
            {
                results[key] = json!([]);
                counts[key] = 0.into();
            }
        }
        manifest["results"] = results;
        manifest["result_counts"] = counts;
        manifest["artifact_records"] = artifacts(&tx)?;
        for key in ["corpus_views", "ingestion_specs"] {
            let target = self.root.join("metadata").join(format!("{key}.json"));
            if target.exists() {
                manifest[key] = file(&target)?;
            }
        }
        if let Some(map) = manifest.as_object_mut() {
            map.remove("incremental_state");
        }
        ensure!(path.metadata()?.modified()? == stamp, "读取时项目已更新");
        Ok((manifest, corpus))
    }

    pub fn sheet(&self, kind: &str, id: &str) -> Result<Value> {
        self.sheet_for_view(kind, id, false)
    }
    pub(crate) fn sheet_for_view(&self, kind: &str, id: &str, with_phrases: bool) -> Result<Value> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let mut sheet=tx.query_row(
            "SELECT table_id, kind, name, version, description, source_url, built_in, editable, enabled, tags_json
             FROM dictionary_tables WHERE kind=?1 AND table_id=?2",params![kind,id],sheet_meta)?;
        let mut q = tx.prepare(
            "SELECT entry_id,source,target_json,tags_json,enabled,hits,notes
             FROM dictionary_entries WHERE table_id=?1 AND kind=?2 ORDER BY entry_order,entry_pk",
        )?;
        let entries=q.query_map(params![id,kind],|r|Ok(json!({
            "id":cell(r,0)?,"source":text_value(r,1)?,"target":json_cell(r.get(2)?,Value::Null),
            "tags":json_cell(r.get(3)?,json!([])),"enabled":r.get::<_,bool>(4)?,"hits":r.get::<_,i64>(5)?,"notes":cell(r,6)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        sheet["entries"] = Value::Array(entries);
        if with_phrases {
            sheet["phrase_preview"] = phrase_preview(&tx)?;
        }
        Ok(sheet)
    }
    /// A chart may opportunistically fetch a small analytical table. Both
    /// compressed and uncompressed sizes are bounded. Large tables keep the
    /// explicit load control, including highly compressible text columns.
    pub(crate) fn small_result(&self, key: &str) -> Result<Value> {
        let db = self.db()?;
        let blob:Vec<u8>=db.query_row("SELECT payload_json_gz FROM result_tables WHERE result_key=?1 AND row_count<=12000 AND length(payload_json_gz)<=4194304",[key],|r|r.get(0))?;
        let mut decoded = Vec::new();
        let limit = 8 * 1024 * 1024;
        GzDecoder::new(blob.as_slice())
            .take(limit + 1)
            .read_to_end(&mut decoded)?;
        ensure!(decoded.len() as u64 <= limit, "请手动加载此结果表");
        let data: Value = serde_json::from_slice(&decoded)?;
        ensure!(data.is_array(), "结果不是数据表");
        let mut result = json!({"key":key});
        result["rows"] = data;
        Ok(result)
    }
    pub(crate) fn packed(&self, key: &str, artifact: bool) -> Result<Option<crate::table::Packed>> {
        use rusqlite::OptionalExtension;
        let db = self.db()?;
        let sql = if artifact {
            "SELECT row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1 AND row_count>=?2"
        } else {
            ensure!(key != "report_files", "文件清单不是数据表");
            "SELECT row_count,payload_json_gz FROM result_tables WHERE result_key=?1 AND row_count>=?2"
        };
        let record = db
            .query_row(
                sql,
                rusqlite::params![key, crate::table::MIN_ROWS as i64],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?;
        let Some((count, bytes)) = record else {
            return Ok(None);
        };
        Ok(crate::table::Packed::from_gzip(&bytes, count.try_into()?)?)
    }
    pub fn result(&self, key: &str) -> Result<Value> {
        ensure!(key != "report_files", "文件清单不是数据表");
        let db = self.db()?;
        let blob = db.query_row(
            "SELECT payload_json_gz FROM result_tables WHERE result_key=?1",
            [key],
            |r| r.get::<_, Vec<u8>>(0),
        )?;
        let rows = payload(&blob)?;
        ensure!(rows.is_array(), "结果不是数据表");
        let mut result = json!({"key":key});
        result["rows"] = rows;
        Ok(result)
    }
    pub fn artifact(&self, id: &str, preview: Option<usize>) -> Result<Value> {
        let db = self.db()?;
        Self::artifact_from_db(&db, id, preview)
    }
    pub(crate) fn artifact_from_db(
        db: &Connection,
        id: &str,
        preview: Option<usize>,
    ) -> Result<Value> {
        if let Some(limit) = preview {
            let mut value=db.query_row(
                "SELECT artifact_id,run_id,node_id,kind,row_count,preview_json FROM artifacts WHERE artifact_id=?1",
                [id], |r|{
                    let mut value=artifact_header(r)?;
                    let mut rows=json_cell(r.get(5)?,json!([]));
                    if let Some(lines)=rows.as_array_mut(){lines.truncate(limit);}
                    value["rows"]=rows;Ok(value)
                })?;
            value["preview_rows"] = rows(&value["rows"]).len().into();
            return Ok(value);
        }
        let blob = db.query_row(
            "SELECT payload_json_gz FROM artifacts WHERE artifact_id=?1",
            [id],
            |r| r.get::<_, Vec<u8>>(0),
        )?;
        payload(&blob)
    }
}

pub(crate) fn corpus(db: &Connection) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    scan_corpus(db, "", false, [], |row| {
        result.push(row);
        Ok(())
    })?;
    Ok(result)
}

/// Shared v2 projection for both the read-only workbench and input capture.
/// The predicate is built from fixed column names in Selection. Bind all
/// user-supplied values separately, including the selected document IDs.
pub(crate) fn scan_corpus(
    db: &Connection,
    predicate: &str,
    selection_order: bool,
    values: impl rusqlite::Params,
    mut visit: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    // Project order is part of existing workflows. Only an explicitly
    // ordered selection (e.g. a converted quick preview) overrides it.
    let order = if selection_order {
        "scope_order"
    } else {
        "row_order,doc_id"
    };
    let mut q = db.prepare(&format!(
        "SELECT doc_id,id,source_profile,language,title,raw_text,year,source,author,institution,
            country_or_region,category_or_tag,keyword_field,status,raw_hash,extra_metadata_json
            FROM corpus_documents {predicate} ORDER BY {order}",
    ))?;
    let keys = q.column_names().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut items = q.query(values)?;
    while let Some(r) = items.next()? {
        let mut map = serde_json::Map::with_capacity(21);
        for (i, key) in keys.iter().take(15).enumerate() {
            map.insert(key.clone(), cell(r, i)?);
        }
        map.insert("extra_metadata".into(), json_cell(r.get(15)?, json!({})));
        for key in ["clean_text", "normalized_text"] {
            map.insert(key.into(), "".into());
        }
        for key in ["tokens", "phrase_hits", "filtered_tokens"] {
            map.insert(key.into(), Value::Array(Vec::new()));
        }
        visit(Value::Object(map))?;
    }
    Ok(())
}

/// The editor can show a potential merge before saving without loading any
/// additional dictionaries on the UI thread. This index never enters exports.
fn phrase_preview(db: &Connection) -> Result<Value> {
    let mut context = json!({"keys":{},"truncated":false});
    let mut tables = db.prepare(
        "SELECT table_id, kind FROM dictionary_tables WHERE enabled=1
        AND kind IN ('phrase_lexicon','synonym_map','near_synonym_map','standard_terms')
        ORDER BY kind != 'phrase_lexicon', table_order, table_id",
    )?;
    let mut entries = db.prepare(
        "SELECT source, coalesce(target_json,'null') FROM dictionary_entries
        WHERE enabled=1 AND table_id=?1 AND kind=?2 AND
        ((?2='phrase_lexicon' AND (instr(source,' ')>0 OR instr(source,'_')>0))
          OR instr(target_json,' ')>0 OR instr(target_json,'_')>0)
        ORDER BY entry_order",
    )?;
    let mut cursor = tables.query([])?;
    let mut bytes = 0;
    while let Some(table) = cursor.next()? {
        let (id, kind) = (table.get_ref(0)?.as_str()?, table.get_ref(1)?.as_str()?);
        let mut query = entries.query(params![id, kind])?;
        while let Some(row) = query.next()? {
            let source = row.get_ref(0)?.as_str()?;
            let raw = row.get_ref(1)?.as_str()?;
            bytes += source.len() + raw.len() + 128;
            if bytes > 4 * 1024 * 1024 {
                context["truncated"] = true.into();
                return Ok(context);
            }
            let target = serde_json::from_str::<String>(raw).unwrap_or_default();
            let phrase = kind == "phrase_lexicon";
            let key = textflow_compute::phrase_key(if phrase { source } else { &target }, None)
                .to_lowercase();
            if !key.contains('_') {
                continue;
            }
            let entry = &mut context["keys"][&key];
            if phrase {
                if entry["token"].is_null() {
                    entry["token"] = textflow_compute::phrase_key(source, Some(&target)).into();
                    entry["phrase"] = source.into();
                }
            } else {
                entry["mappings"] = (entry["mappings"].as_u64().unwrap_or(0) + 1).into();
                if entry["example"].is_null() {
                    entry["example"] = source.into();
                }
            }
        }
    }
    Ok(context)
}

fn sheet_meta(r: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":text_value(r,0)?,"kind":text_value(r,1)?,"name":text_value(r,2)?,
        "version":cell(r,3)?,"description":cell(r,4)?,"source_url":cell(r,5)?,
        "built_in":r.get::<_,bool>(6)?,"editable":r.get::<_,bool>(7)?,"enabled":r.get::<_,bool>(8)?,
        "tags":json_cell(r.get(9)?,json!([]))}),
    )
}
pub(crate) fn dictionaries(db: &Connection) -> Result<Value> {
    let mut dict = json!({"collections":{}});
    let mut q = db.prepare(
        "SELECT kind,name,description FROM dictionary_collections ORDER BY collection_order,kind",
    )?;
    let mut classes = q.query([])?;
    while let Some(r) = classes.next()? {
        let key = text_value(r, 0)?;
        dict["collections"][&key] =
            json!({"kind":key,"name":text_value(r,1)?,"description":text_value(r,2)?,"tables":[]});
    }
    let mut q=db.prepare(
        "SELECT table_id,kind,name,version,description,source_url,built_in,editable,enabled,tags_json,
         (SELECT COUNT(*) FROM dictionary_entries e WHERE e.table_id=t.table_id)
         FROM dictionary_tables t ORDER BY kind,table_order,table_id")?;
    let mut tables = q.query([])?;
    while let Some(r) = tables.next()? {
        let kind = text_value(r, 1)?;
        let mut sheet = sheet_meta(r)?;
        sheet["entry_count"] = r.get::<_, i64>(10)?.into();
        dict["collections"][&kind]["tables"]
            .as_array_mut()
            .context("缺少词表分类")?
            .push(sheet);
    }
    Ok(dict)
}
fn results(db: &Connection) -> Result<(Value, Value)> {
    let mut map = json!({});
    let mut counts = json!({});
    let mut q =
        db.prepare("SELECT result_key,row_count,preview_json FROM result_tables ORDER BY rowid")?;
    let mut tables = q.query([])?;
    while let Some(r) = tables.next()? {
        let key = text_value(r, 0)?;
        let total = usize::try_from(r.get::<_, i64>(1)?)?;
        let mut preview: Value = serde_json::from_str(&text_value(r, 2)?)?;
        if key == "cluster_label_map" {
            map[&key] = preview[0].take();
            continue;
        }
        if key == "report_files" && total > rows(&preview).len() {
            let bytes = db.query_row(
                "SELECT payload_json_gz FROM result_tables WHERE result_key=?1",
                [&key],
                |r| r.get::<_, Vec<u8>>(0),
            )?;
            preview = payload(&bytes)?;
        }
        if !preview.is_array() || rows(&preview).len() != total.min(50) && key != "report_files" {
            bail!("结果索引不完整")
        }
        counts[&key] = total.into();
        map[&key] = preview;
    }
    Ok((map, counts))
}

fn artifact_header(r: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"artifact_id":text_value(r,0)?,"run_id":text_value(r,1)?,"node_id":text_value(r,2)?,
        "kind":text_value(r,3)?,"row_count":r.get::<_,i64>(4)?}),
    )
}
pub(crate) const ARTIFACT_HEADERS: &str =
    "SELECT artifact_id,run_id,node_id,kind,row_count,json_array_length(preview_json)
     FROM artifacts ORDER BY created_at,artifact_id";

pub(crate) fn artifacts(db: &Connection) -> Result<Value> {
    let mut q = db.prepare(ARTIFACT_HEADERS)?;
    let list = q
        .query_map([], |r| {
            let mut v = artifact_header(r)?;
            let location = format!("project.db:artifacts/{}", field(&v, "artifact_id"));
            v["path"] = format!("{location}/payload").into();
            v["preview_path"] = format!("{location}/preview").into();
            v["preview_rows"] = r.get::<_, i64>(5)?.into();
            Ok(v)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Value::Array(list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    #[test]
    fn merge_preview_only_counts_enabled_phrases_and_aliases() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(r#"
            CREATE TABLE dictionary_tables(table_id TEXT, kind TEXT, enabled INT, table_order INT);
            CREATE TABLE dictionary_entries(table_id TEXT, kind TEXT, source TEXT, target_json TEXT, enabled INT, entry_order INT);
            INSERT INTO dictionary_tables VALUES('p','phrase_lexicon',1,1),('s','synonym_map',1,2),('d','synonym_map',0,3);
            INSERT INTO dictionary_entries VALUES
                ('p','phrase_lexicon','large language model',NULL,1,1),
                ('s','synonym_map','llm','"large language model"',1,1),
                ('s','synonym_map','l.l.m.','"large_language_model"',1,2),
                ('s','synonym_map','lm','"large_language_model"',0,3),
                ('d','synonym_map','disabled','"large language model"',1,1);
        "#)?;
        let ctx = phrase_preview(&db)?;
        assert_eq!(
            ctx["keys"]["large_language_model"],
            json!({
                "phrase":"large language model","token":"large_language_model","mappings":2,"example":"llm"
            })
        );
        Ok(())
    }

    #[test]
    fn inflate_result_and_report_invalid_data() {
        let mut z = GzEncoder::new(Vec::new(), Compression::fast());
        z.write_all(r#"[{"term":"甲","tf":1}]"#.as_bytes()).unwrap();
        assert_eq!(payload(&z.finish().unwrap()).unwrap()[0]["term"], "甲");
        assert!(payload(&[0, 1]).is_err());
    }
    #[test]
    fn published_manifest_is_used_only_while_its_exact_bytes_are_current() -> Result<()> {
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("project.json");
        let original = r#"{"note":"first"}"#;
        fs::write(&path, original)?;
        let committed = || PublishedManifest {
            sha256: Sha256::digest(original.as_bytes()).into(),
            manifest: serde_json::from_str(original).unwrap(),
        };
        let held = committed();
        let note_address = held.manifest["note"].as_str().unwrap().as_ptr();
        let read = held.read(&path)?;
        assert_eq!(read["note"].as_str().unwrap().as_ptr(), note_address);
        fs::write(&path, r#"{"note":"other"}"#)?;
        assert_eq!(committed().read(&path)?["note"], "other");
        fs::write(&path, b"broken JSON")?;
        assert!(committed().read(&path).is_err());
        fs::remove_file(&path)?;
        assert!(committed().read(&path).is_err());
        Ok(())
    }

    #[test]
    fn only_count_previewable_tables() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE result_tables(result_key TEXT,row_count INT,preview_json TEXT);
            INSERT INTO result_tables VALUES ('frequency_table',1,'[{}]'),('cluster_label_map',1,'[{\"2\":\"文化\"}]');").unwrap();
        let (map, counts) = results(&conn).unwrap();
        assert_eq!(map["cluster_label_map"]["2"], "文化");
        assert_eq!(counts, json!({"frequency_table":1}));
    }
    #[test]
    fn require_index_for_active_project() {
        assert!(
            ProjectSource::resolve(
                Path::new("."),
                &json!({"current_project_id":"other","recent_projects":[]})
            )
            .is_err()
        );
    }
}
