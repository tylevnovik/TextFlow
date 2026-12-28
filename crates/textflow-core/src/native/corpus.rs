use super::{
    mapping::{Mapping, raw_hash},
    store,
};
use crate::model::{Progress, field};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

fn paths(p: &Value) -> Result<Vec<PathBuf>> {
    let files: Vec<PathBuf> = serde_json::from_value(p["file_paths"].clone())?;
    crate::ingest::validate_sources(&files)?;
    Ok(files)
}
fn basename(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("文件名无效")
}
fn stem(path: &Path) -> Result<&str> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .context("文件名无效")
}

mod ingest;
mod memory;
mod readers;
pub(super) use readers::inspect;

fn insertion(db: &Connection) -> rusqlite::Result<rusqlite::CachedStatement<'_>> {
    db.prepare_cached("INSERT INTO corpus_documents(doc_id,id,source_profile,language,title,raw_text,year,
        source,author,institution,country_or_region,category_or_tag,keyword_field,extra_metadata_json,status,raw_hash,row_order)
        VALUES(?1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'ready',?14,?15)")
}
fn insert(q: &mut rusqlite::CachedStatement<'_>, d: &Value, order: i64) -> Result<()> {
    q.execute(params![
        field(d, "doc_id"),
        field(d, "source_profile"),
        d["language"].as_str(),
        field(d, "title"),
        field(d, "raw_text"),
        d["year"].as_i64(),
        d["source"].as_str(),
        d["author"].as_str(),
        d["institution"].as_str(),
        d["country_or_region"].as_str(),
        d["category_or_tag"].as_str(),
        d["keyword_field"].as_str(),
        d["extra_metadata"].to_string(),
        field(d, "raw_hash"),
        order
    ])?;
    Ok(())
}
fn next(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(row_order),-1)+1 FROM corpus_documents",
        [],
        |r| r.get(0),
    )?)
}

fn copy_name(dir: &Path, original: &Path) -> Result<PathBuf> {
    let base = stem(original)?;
    let suffix = original
        .extension()
        .and_then(|s| s.to_str())
        .context("请选择带扩展名的文件")?;
    for n in 1..=100000 {
        let name = if n == 1 {
            basename(original)?.to_owned()
        } else {
            format!("{base}-{n}.{suffix}")
        };
        let target = store::child(dir, &name)?;
        if !target.try_exists()? {
            return Ok(target);
        }
    }
    anyhow::bail!("同名来源文件过多")
}

/// Copy first, then parse that same snapshot. On a failed transaction remove
/// only the new files this command created with create_new.
#[derive(Default)]
struct Copies(Vec<PathBuf>);
impl Drop for Copies {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}
#[derive(Default)]
struct Issues {
    count: usize,
    examples: Vec<Value>,
}
impl Issues {
    fn skip(&mut self, path: &Path, n: usize, reason: &str, missing: Vec<String>) {
        self.count += 1;
        if self.examples.len() < 10 {
            self.examples
                .push(json!({"file":path,"row":n,"reason":reason,"missing_fields":missing}));
        }
    }
}

pub fn import(
    root: &Path,
    p: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &textflow_compute::RunControl,
) -> Result<Value> {
    control.start();
    let control = control.clone().guard_memory();
    import_with_budget(root, p, emit, &control, control.memory_budget()?)
}

fn import_with_budget(
    root: &Path,
    p: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &textflow_compute::RunControl,
    budget: crate::resources::Budget,
) -> Result<Value> {
    memory::start(budget)?;
    emit(Progress {
        progress: 0.,
        message: "正在核对已有文档…".into(),
        detail: None,
    });
    let sources = readers::requests(p)?;
    let mut planned = memory::Import::default();
    let mut lengths = Vec::with_capacity(sources.len());
    for request in &sources {
        control.check()?;
        let source = memory::Source::probe(&request.path)
            .with_context(|| format!("无法读取 {}", request.path.display()))?;
        planned.source(source, request.count.unwrap_or_default() as u64);
        planned.check(budget)?;
        lengths.push(source.len);
    }
    let mut actual = planned.without_rows();
    let key = field(p, "project_id");
    let mut copies = Copies::default();
    let result = store::mutate(root, key, |db, m| {
        if p["import_template"].is_object() {
            m["import_template"] = p["import_template"].clone();
        }
        let mut issues = Issues::default();
        let mut ids = HashSet::new();
        let mut hashes = HashSet::new();
        {
            // SQLite can measure UTF-8 columns without copying the corpus
            // into Rust. Reuse the scan needed for deduplication.
            let mut q = db.prepare(
                "SELECT doc_id, raw_hash,
                coalesce(octet_length(title),0) + coalesce(octet_length(raw_text),0)
                + coalesce(octet_length(source),0) + coalesce(octet_length(author),0)
                + coalesce(octet_length(institution),0) + coalesce(octet_length(country_or_region),0)
                + coalesce(octet_length(category_or_tag),0) + coalesce(octet_length(keyword_field),0)
                + coalesce(octet_length(extra_metadata_json),0) + 2 * octet_length(doc_id)
                FROM corpus_documents"
            )?;
            let mut existing = q.query([])?;
            while let Some(saved) = existing.next()? {
                control.check()?;
                let id = saved.get::<_, String>(0)?;
                let payload = u64::try_from(saved.get::<_, i64>(2)?)?;
                planned.row(&id, payload);
                planned.check(budget)?;
                actual.row(&id, payload);
                ids.insert(id);
                if let Some(h) = saved.get::<_, Option<String>>(1)? {
                    hashes.insert(h);
                }
            }
        }
        let dir = store::directory(&store::directory(root, "corpus")?, "imported")?;
        let mut order = next(db)?;
        let mut stmt = insertion(db)?;
        let mut records = vec![];
        let mut imported = 0usize;
        for (i, request) in sources.iter().enumerate() {
            let path = &request.path;
            let name = basename(path)?;
            emit(Progress {
                progress: 0.98 * i as f32 / sources.len() as f32,
                message: format!("正在导入 {name}"),
                detail: None,
            });
            control.check()?;
            let target = copy_name(&dir, path)?;
            let input = File::open(path).with_context(|| format!("无法打开 {}", path.display()))?;
            let mut output = File::create_new(&target)?;
            copies.0.push(target.clone());
            let digest = readers::transfer(input, &mut output, control)?;
            ensure!(
                output.metadata()?.len() == lengths[i]
                    && request.sha256.as_ref().is_none_or(|sha| *sha == digest),
                "「{name}」在预览后已改变，请重新预览后再导入"
            );
            output.sync_all()?;
            drop(output);
            let stored = basename(&target)?;
            let relative = format!("corpus/imported/{stored}");
            let mut n = 0;
            let mut valid = 0;
            let expected = request.count.unwrap_or_default();
            let interval = expected.div_ceil(64).max(512);
            let options =
                ingest::ingest(request, &target, &m["import_template"], control, |mapped| {
                    control.check()?;
                    n += 1;
                    if n % interval == 0 {
                        let file_progress = if expected > 0 {
                            n as f32 / expected as f32
                        } else {
                            0.
                        };
                        emit(Progress {
                            progress: 0.98 * (i as f32 + file_progress.min(0.98))
                                / sources.len() as f32,
                            message: format!("{name} · 已读取 {n} 行"),
                            detail: None,
                        });
                    }
                    if !mapped.missing.is_empty() {
                        issues.skip(path, n, "missing_required_fields", mapped.missing);
                        return Ok(());
                    }
                    let mut doc = mapped.doc;
                    if field(&doc, "raw_text").is_empty() {
                        issues.skip(path, n, "empty_raw_text", vec!["raw_text".into()]);
                        return Ok(());
                    }
                    let hash = field(&doc, "raw_hash");
                    let doc_id = field(&doc, "doc_id");
                    if hashes.contains(hash) {
                        issues.skip(path, n, "duplicate_raw_text", vec![]);
                        return Ok(());
                    }
                    if !ids.insert(doc_id.to_owned()) {
                        issues.skip(path, n, "duplicate_doc_id", vec![doc_id.to_owned()]);
                        return Ok(());
                    }
                    hashes.insert(hash.to_owned());
                    doc["extra_metadata"]["_source_relative_path"] = relative.clone().into();
                    doc["extra_metadata"]["_source_file_name"] = stored.into();
                    doc["extra_metadata"]["_source_row_index"] = n.into();
                    actual.document(&doc);
                    actual.check(budget)?;
                    insert(&mut stmt, &doc, order)?;
                    order += 1;
                    valid += 1;
                    Ok(())
                })
                .with_context(|| format!("导入 {name} 失败"))?;
            if valid == 0 {
                fs::remove_file(&target)?;
                copies.0.pop();
                continue;
            }
            imported += valid;
            records.push(json!({"id":store::id("source"),"name":stored,"source_type":path.extension().unwrap_or_default().to_string_lossy().to_lowercase(),
                "relative_path":relative,"imported_at":store::now()?,"row_count":valid,"reader":options,"sha256":digest}));
        }
        let document_count = ids.len();
        drop((ids, hashes));
        actual.reload(control.memory_budget()?)?;
        control.publish()?;
        emit(Progress {
            progress: 0.995,
            message: format!("正在保存 {imported} 篇文档"),
            detail: None,
        });
        m["source_files"]
            .as_array_mut()
            .context("项目缺少来源文件列表")?
            .extend(records.iter().cloned());
        Ok(
            json!({"project_id":key,"imported_documents":imported,"source_files":records,"document_count":document_count,
                  "skipped_rows":issues.count,"validation_issues":issues.examples}),
        )
    });
    if result
        .as_ref()
        .err()
        .is_none_or(|e| e.to_string().starts_with("操作已提交"))
    {
        copies.0.clear();
    }
    result
}

pub(super) fn edit(db: &Connection, patch: &Value) -> Result<Value> {
    let key = field(patch, "doc_id");
    let mut order = next(db)?;
    let mut d = if key.is_empty() {
        json!({"doc_id":store::id("doc"),"extra_metadata":{},"source_profile":"generic"})
    } else {
        let (pos,old)=db.query_row("SELECT row_order,json_object('doc_id',doc_id,'source_profile',source_profile,'language',language,
            'title',title,'raw_text',raw_text,'year',year,'source',source,'author',author,'institution',institution,
            'country_or_region',country_or_region,'category_or_tag',category_or_tag,'keyword_field',keyword_field,
            'extra_metadata',json(extra_metadata_json)) FROM corpus_documents WHERE doc_id=?1",
            [key],|r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?.context("文档已移除，请刷新语料")?;
        order = pos;
        db.execute("DELETE FROM corpus_documents WHERE doc_id=?1", [key])?;
        serde_json::from_str::<Value>(&old)?
    };
    if let Some(extra) = patch["extra_metadata"].as_object() {
        for (k, v) in extra {
            ensure!(!k.starts_with('_'), "来源元数据只读");
            d["extra_metadata"][k] = v.clone();
        }
    }
    for f in [
        "title",
        "language",
        "raw_text",
        "year",
        "source",
        "author",
        "institution",
        "country_or_region",
        "category_or_tag",
        "keyword_field",
    ] {
        if let Some(v) = patch.get(f) {
            d[f] = v.clone();
        }
    }
    ensure!(
        !field(&d, "raw_text").trim().is_empty() && !field(&d, "title").trim().is_empty(),
        "标题和正文不能为空"
    );
    ensure!(
        d["year"].is_null() || d["year"].as_i64().is_some_and(|y| (1..=9999).contains(&y)),
        "年份无效"
    );
    d["raw_hash"] = raw_hash(field(&d, "raw_text")).into();
    insert(&mut insertion(db)?, &d, order)?;
    Ok(json!({"doc_id":d["doc_id"],"document":d}))
}
pub fn remove(db: &Connection, m: &mut Value, key: &str) -> Result<Value> {
    let source:Option<String>=db.query_row("SELECT json_extract(extra_metadata_json,'$._source_relative_path') FROM corpus_documents WHERE doc_id=?1",
        [key],|r|r.get(0)).optional()?.context("未找到文档")?;
    db.execute("DELETE FROM corpus_documents WHERE doc_id=?1", [key])?;
    if let Some(relative) = source
        && !relative.is_empty()
    {
        let n:i64=db.query_row("SELECT COUNT(*) FROM corpus_documents WHERE json_extract(extra_metadata_json,'$._source_relative_path')=?1",
            [&relative],|row|row.get(0))?;
        for item in m["source_files"]
            .as_array_mut()
            .context("缺少项目来源清单")?
            .iter_mut()
            .filter(|x| x["relative_path"] == relative)
        {
            item["row_count"] = n.into();
        }
    }
    Ok(json!({"doc_id":key}))
}
