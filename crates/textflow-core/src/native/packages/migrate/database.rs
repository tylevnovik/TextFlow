use super::{dictionary, store};
use crate::{
    model::{field, rows, string},
    native::mapping::raw_hash,
    repository::file,
};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::{Connection, params};
use serde::de::{Deserializer, Error as _, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, BufReader},
    path::Path,
};
use textflow_compute::RunControl;

pub(super) struct Counts {
    pub from: &'static str,
    pub entries: usize,
    pub results: usize,
    pub artifacts: i64,
}

#[derive(PartialEq)]
enum Format {
    Json,
    Hybrid,
    Full,
}

fn format(dir: &Path) -> Result<Format> {
    if !dir.join("project.db").try_exists()? {
        return Ok(Format::Json);
    }
    let db = store::connect(dir, true)?;
    let pending: i64 = db.query_row(
        "SELECT count(*) FROM schema_meta WHERE key='native_pending_v1'",
        [],
        |r| r.get(0),
    )?;
    ensure!(pending == 0, "原项目存在未完成写入，请先在原工作区恢复");
    let n:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('corpus_documents','artifacts')",[],|r| r.get(0))?;
    ensure!(n == 2, "语料数据库结构不完整");
    let n:i64=db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('dictionary_entries','dictionary_tables','dictionary_sets','dictionary_collections','result_tables')",[],|r| r.get(0))?;
    match n {
        0 => Ok(Format::Hybrid),
        5 => Ok(Format::Full),
        _ => anyhow::bail!("词典或结果数据库结构不完整"),
    }
}

fn order_column(db: &Connection, table: &str, col: &str) -> Result<()> {
    let found: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
        [table, col],
        |r| r.get(0),
    )?;
    if !found {
        // Both identifiers are fixed in this module, never from a manifest.
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0; UPDATE {table} SET {col}=rowid;"))?;
    }
    Ok(())
}

fn expand_blank(blank: &Path, target: &Path) -> Result<()> {
    let mut input = GzDecoder::new(
        File::open(blank.join("project.db.gz")).context("缺少空白项目数据库，请检查安装资源")?,
    );
    let mut output = File::create_new(target)?;
    io::copy(&mut input, &mut output)
        .context("无法展开空白项目数据库，请检查安装资源和可用空间")?;
    output.sync_all()?;
    Ok(())
}

// The Python reader creates all tables the first time it opens a JSON
// project, even if it only migrates the corpus. Subsequent saves can update
// dictionaries and results independently. Retain the staged database, and
// seed only a completely empty dictionary so the usual v1/v2 importer can
// apply either full sheets or built-in overrides.
fn seed_empty_dictionary(db: &Connection, blank: &Path, seed: &Path) -> Result<()> {
    let orphaned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM dictionary_collections)
             OR EXISTS(SELECT 1 FROM dictionary_tables)
             OR EXISTS(SELECT 1 FROM dictionary_entries)",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        !orphaned,
        "原数据库缺少词典集信息，但仍有词表数据，已取消迁移"
    );
    expand_blank(blank, seed)?;
    db.execute(
        "ATTACH DATABASE ?1 AS seed",
        [seed.to_str().context("迁移临时路径无效")?],
    )?;
    // Explicit column names also cover early schemas upgraded by order_column.
    for (table, columns) in [
        ("dictionary_sets", "set_id,name,version,bound_to_project"),
        (
            "dictionary_collections",
            "kind,name,description,collection_order",
        ),
        (
            "dictionary_tables",
            "table_id,kind,name,version,description,source_url,built_in,editable,enabled,tags_json,table_order",
        ),
        (
            "dictionary_entries",
            "entry_pk,table_id,kind,entry_id,source,target_json,tags_json,enabled,hits,notes,entry_order",
        ),
    ] {
        db.execute_batch(&format!(
            "INSERT INTO main.{table}({columns}) SELECT {columns} FROM seed.{table};"
        ))?;
    }
    Ok(())
}

pub(super) fn convert(
    dir: &Path,
    blank: &Path,
    old: &mut Value,
    m: &mut Value,
    warnings: &mut Vec<String>,
    control: &RunControl,
) -> Result<Counts> {
    let format = format(dir)?;
    let staging = tempfile::tempdir_in(dir)?;
    let source = staging.path().join("project.db");
    if format != Format::Full {
        ensure!(
            old["dictionary_set"]["storage"] != "project.db"
                && old["results"]["storage"] != "project.db",
            "原项目引用的词典或结果数据库缺失"
        );
        if format == Format::Hybrid {
            order_column(&store::connect(dir, true)?, "corpus_documents", "row_order")?;
            fs::rename(dir.join("project.db"), &source)?;
        }
        expand_blank(blank, &dir.join("project.db"))?;
    }
    let mut db = store::connect(dir, true)?;
    let watch = control.clone();
    db.progress_handler(16_384, Some(move || watch.is_stopping()))?;
    if format == Format::Hybrid {
        db.execute(
            "ATTACH DATABASE ?1 AS legacy",
            [source.to_str().context("迁移临时路径无效")?],
        )?;
    }
    let tx = db.transaction()?;
    match format {
        Format::Json => import_corpus(dir, &tx, old, warnings, control)?,
        Format::Hybrid => {
            tx.execute_batch("INSERT INTO main.corpus_documents
                (doc_id,id,source_profile,language,title,raw_text,year,source,author,institution,country_or_region,category_or_tag,keyword_field,extra_metadata_json,status,raw_hash,row_order)
                SELECT doc_id,id,source_profile,language,title,raw_text,year,source,author,institution,country_or_region,category_or_tag,keyword_field,extra_metadata_json,status,raw_hash,row_order FROM legacy.corpus_documents;
                INSERT INTO main.artifacts(artifact_id,run_id,node_id,kind,row_count,preview_json,payload_json_gz,created_at)
                SELECT artifact_id,run_id,node_id,kind,row_count,preview_json,payload_json_gz,created_at FROM legacy.artifacts;")?;
        }
        Format::Full => {
            for (table, col) in [
                ("corpus_documents", "row_order"),
                ("dictionary_collections", "collection_order"),
                ("dictionary_tables", "table_order"),
                ("dictionary_entries", "entry_order"),
            ] {
                order_column(&tx, table, col)?;
            }
        }
    }
    let documents: i64 = tx.query_row("SELECT count(*) FROM main.corpus_documents", [], |r| {
        r.get(0)
    })?;
    ensure!(
        old["document_count"]
            .as_u64()
            .is_none_or(|n| n == documents as u64),
        "原项目语料数与清单不符，已取消迁移"
    );
    m["document_count"] = documents.into();
    let missing_dictionary = format == Format::Full
        && tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM main.dictionary_sets)",
            [],
            |r| r.get::<_, bool>(0),
        )?;
    if missing_dictionary {
        seed_empty_dictionary(&tx, blank, &source)?;
        warnings.push("旧版已建词典表但未写入词典集，迁移时改用词表文件和项目清单。".into());
    }
    if (format != Format::Full || missing_dictionary)
        && dictionary::import(dir, &tx, old, warnings, control)?
    {
        // A V1 flat sheet is a full set, including intentionally absent
        // rules. Preserve that distinction in compatible readers/templates.
        m["settings"]["dictionary_baseline"] = "project".into();
    }
    let missing_results = format == Format::Full
        && tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM main.result_tables)",
            [],
            |r| r.get::<_, bool>(0),
        )?;
    if missing_results && old["results"]["storage"] == "project.db" {
        // A storage reference contains counts only. Never turn those into
        // fabricated result tables or silently lose a promised payload.
        if old["results"]["keys"].as_object().is_some_and(|keys| {
            keys.values()
                .any(|v| v["row_count"].as_u64().is_some_and(|n| n > 0))
        }) {
            warnings.push("原项目清单记录了分析结果，但数据库结果表为空。清单中的行数无法还原结果内容，请核对原始备份。".into());
        }
    } else if format != Format::Full || missing_results {
        import_results(&tx, old, control)?;
        if missing_results && old["results"].as_object().is_some_and(|r| !r.is_empty()) {
            warnings.push("旧版已建结果表但未写入数据，已从项目清单恢复分析结果。".into());
        }
    }
    import_artifacts(dir, &tx, old, warnings, control)?;
    let entries = dictionary::index(&tx, m)?;
    let results = result_index(&tx, m)?;
    let artifacts: i64 = tx.query_row("SELECT count(*) FROM main.artifacts", [], |r| r.get(0))?;
    let last = rows(&m["run_history"])
        .last()
        .map(|r| field(r, "run_id"))
        .unwrap_or_default();
    let current: i64 = tx.query_row(
        "SELECT count(*) FROM main.artifacts WHERE run_id=?1",
        [last],
        |r| r.get(0),
    )?;
    m["artifact_records"] = json!({"storage":"project.db","table":"artifacts","artifact_count":artifacts,"current_run_artifact_count":current});
    tx.commit()?;
    Ok(Counts {
        from: match format {
            Format::Json if old["schema_version"] == "2.0.0" => "json-v2",
            Format::Json => "json-v1",
            Format::Hybrid => "sqlite-hybrid",
            Format::Full => "sqlite-v2",
        },
        entries,
        results,
        artifacts,
    })
}

// The legacy file can contain millions of documents including token caches.
// Materialize at most one input row while feeding the SQLite transaction.
struct CorpusRows<F>(F);
impl<'de, F: FnMut(usize, &Value) -> Result<()>> Visitor<'de> for CorpusRows<F> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("旧项目语料数组")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut list: A) -> Result<(), A::Error> {
        let mut index = 0;
        while let Some(doc) = list.next_element::<Value>()? {
            (self.0)(index, &doc).map_err(A::Error::custom)?;
            index += 1;
        }
        Ok(())
    }
}

fn import_corpus(
    dir: &Path,
    db: &Connection,
    old: &mut Value,
    warnings: &mut Vec<String>,
    control: &RunControl,
) -> Result<()> {
    let path = dir.join("metadata/corpus.json");
    let mut insert=db.prepare("INSERT INTO main.corpus_documents
        (doc_id,id,source_profile,language,title,raw_text,year,source,author,institution,country_or_region,category_or_tag,keyword_field,extra_metadata_json,status,raw_hash,row_order)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)")?;
    let mut assigned = 0;
    let mut add = |order: usize, row: &Value| -> Result<()> {
        control.check()?;
        let number = order + 1;
        ensure!(
            row.is_object() && row["raw_text"].is_string(),
            "语料第 {number} 条缺少文本 raw_text"
        );
        let text = field(row, "raw_text");
        let mut key = string(&row["doc_id"]);
        let id = string(&row["id"]);
        if key.trim().is_empty() {
            key = id.clone();
        }
        if key.trim().is_empty() {
            key = format!("legacy-{number}");
            assigned += 1;
        }
        let year = match string(&row["year"]).trim() {
            "" => None,
            y => Some(
                y.parse::<i64>()
                    .with_context(|| format!("语料第 {number} 条的年份无效"))?,
            ),
        };
        let hash = if field(row, "raw_hash").is_empty() {
            raw_hash(text)
        } else {
            field(row, "raw_hash").to_owned()
        };
        let extra = if row["extra_metadata"].is_null() {
            "{}".to_owned()
        } else {
            row["extra_metadata"].to_string()
        };
        let optional = |k: &str| (!row[k].is_null()).then(|| string(&row[k]));
        insert
            .execute(params![
                key,
                if id.trim().is_empty() { &key } else { &id },
                row["source_profile"].as_str().unwrap_or("generic"),
                optional("language"),
                string(&row["title"]),
                text,
                year,
                optional("source"),
                optional("author"),
                optional("institution"),
                optional("country_or_region"),
                optional("category_or_tag"),
                optional("keyword_field"),
                extra,
                row["status"].as_str().unwrap_or("ready"),
                hash,
                order as i64
            ])
            .with_context(|| format!("语料第 {number} 条写入失败，请检查重复文档编号 {key}"))?;
        Ok(())
    };
    if path.try_exists()? {
        let mut input = serde_json::Deserializer::from_reader(BufReader::new(File::open(&path)?));
        input
            .deserialize_seq(CorpusRows(add))
            .context("无法迁移 metadata/corpus.json")?;
        input.end().context("metadata/corpus.json 包含意外内容")?;
    } else {
        let corpus = old["corpus"].take();
        let docs = corpus
            .as_array()
            .context("旧项目缺少有效的 metadata/corpus.json 语料数组")?;
        for (i, row) in docs.iter().enumerate() {
            add(i, row)?;
        }
    }
    if assigned > 0 {
        warnings.push(format!(
            "为 {assigned} 条缺少编号的文档按顺序生成了 legacy- 编号。"
        ));
    }
    Ok(())
}

fn preview(v: &Value) -> (usize, &[Value]) {
    if let Some(a) = v.as_array() {
        (a.len(), &a[..a.len().min(50)])
    } else if v.is_null() || v == "" {
        (0, &[])
    } else {
        (1, std::slice::from_ref(v))
    }
}

fn import_results(db: &Connection, old: &Value, control: &RunControl) -> Result<()> {
    if old["results"].is_null() {
        return Ok(());
    }
    let results = old["results"].as_object().context("旧项目结果格式无效")?;
    let mut insert=db.prepare("INSERT OR REPLACE INTO main.result_tables(result_key,row_count,preview_json,payload_json_gz,updated_at) VALUES (?1,?2,?3,?4,?5)")?;
    let stamp = store::now()?;
    for (key, v) in results {
        control.check()?;
        let (total, rows) = preview(v);
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        serde_json::to_writer(&mut gz, v)?;
        insert.execute(params![
            key,
            total as i64,
            serde_json::to_string(rows)?,
            gz.finish()?,
            stamp
        ])?;
    }
    Ok(())
}

// Before SQLite, a run stored paired .json.gz and .preview.json files.
// Scan only the staged, fixed layout. Never follow paths in historical JSON.
fn import_artifacts(
    dir: &Path,
    db: &Connection,
    old: &Value,
    warnings: &mut Vec<String>,
    control: &RunControl,
) -> Result<()> {
    let mut insert=db.prepare("INSERT INTO main.artifacts(artifact_id,run_id,node_id,kind,row_count,preview_json,payload_json_gz,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)")?;
    let mut exists =
        db.prepare("SELECT EXISTS(SELECT 1 FROM main.artifacts WHERE artifact_id=?1)")?;
    for run in fs::read_dir(dir.join("runs"))? {
        control.check()?;
        let run = run?;
        let folder = run.path().join("artifacts");
        if !folder.is_dir() {
            continue;
        }
        for f in fs::read_dir(&folder)? {
            control.check()?;
            let path = f?.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".preview.json"))
            else {
                continue;
            };
            if exists.query_row([id], |r| r.get::<_, bool>(0))? {
                continue;
            }
            let meta = file(&path)?;
            let payload = folder.join(format!("{id}.json.gz"));
            ensure!(
                meta["artifact_id"] == id
                    && meta["run_id"] == run.file_name().to_string_lossy().as_ref(),
                "运行产物 {id} 编号不一致"
            );
            if !payload.is_file() {
                warnings.push(format!("运行产物 {id} 只剩预览，已保留原文件。"));
                continue;
            }
            let compressed = fs::read(payload)?;
            let value: Value = serde_json::from_reader(GzDecoder::new(&compressed[..]))
                .with_context(|| format!("运行产物 {id} 无法解压"))?;
            let (total, rows) = preview(&value);
            insert.execute(params![
                id,
                field(&meta, "run_id"),
                field(&meta, "node_id"),
                field(&meta, "kind"),
                total as i64,
                serde_json::to_string(rows)?,
                compressed,
                field(old, "updated_at")
            ])?;
        }
    }
    for record in rows(&old["artifact_records"]) {
        let id = field(record, "artifact_id");
        if !exists.query_row([id], |r| r.get::<_, bool>(0))? {
            warnings.push(format!("未找到历史产物 {id}，原记录保留在旧清单中。"))
        }
    }
    Ok(())
}

fn result_index(db: &Connection, m: &mut Value) -> Result<usize> {
    let mut keys = json!({});
    let mut count = 0;
    let mut stmt = db.prepare(
        "SELECT result_key,row_count,json_array_length(preview_json) FROM main.result_tables",
    )?;
    let mut list = stmt.query([])?;
    while let Some(row) = list.next()? {
        let k: String = row.get(0)?;
        let n: i64 = row.get(1)?;
        if n > 0 && !matches!(k.as_str(), "cluster_label_map" | "report_files") {
            count += 1;
        }
        keys[k] = json!({"row_count":n,"preview_rows":row.get::<_,i64>(2)?});
    }
    m["results"] = json!({"storage":"project.db","table":"result_tables","keys":keys});
    Ok(count)
}
