use super::{
    mapping::{Mapping, raw_hash},
    store,
};
use crate::{
    ingest::DedupMode,
    model::{Progress, field},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use selection::{Audit, BASE_QUERY, Decision, Index, Origin, Report};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
};
use textflow_files::{YearValue, year_value};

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
pub(super) mod remap;
mod selection;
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
    let expected_plans = p.get("expected_plans");
    if let Some(plans) = expected_plans {
        ensure!(
            plans.as_array().is_some_and(|v| v.len() == sources.len()
                && v.iter()
                    .all(|plan| plan["kept"].as_u64().is_some_and(|n| n > 0))),
            "仍有文件没有可导入的记录，请调整正文、去重方式或明确移除此文件"
        );
    }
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
        let mode = DedupMode::of(&m["import_template"]);
        let mut index = Index::new(mode);
        let mut skipped = 0usize;
        let mut issues = Vec::new();
        let mut renames = Vec::new();
        let mut renamed = 0usize;
        {
            // SQLite can measure UTF-8 columns without copying the corpus
            // into Rust. Reuse the scan needed for deduplication.
            let mut q = db.prepare(&format!(
                "{BASE_QUERY},
                coalesce(octet_length(title),0) + coalesce(octet_length(raw_text),0)
                + coalesce(octet_length(source),0) + coalesce(octet_length(author),0)
                + coalesce(octet_length(institution),0) + coalesce(octet_length(country_or_region),0)
                + coalesce(octet_length(category_or_tag),0) + coalesce(octet_length(keyword_field),0)
                + coalesce(octet_length(extra_metadata_json),0) + 2 * octet_length(doc_id)
                FROM corpus_documents ORDER BY row_order,doc_id"
            ))?;
            let mut existing = q.query([])?;
            while let Some(saved) = existing.next()? {
                control.check()?;
                let id = saved.get::<_, String>(0)?;
                let payload = u64::try_from(saved.get::<_, i64>(4)?)?;
                planned.row(&id, payload);
                planned.check(budget)?;
                actual.row(&id, payload);
                let hash = saved.get::<_, Option<String>>(1)?;
                index.seed(id.into(), hash.as_deref(), Origin::existing(saved)?);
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
            let start = copies.0.len();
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
            let mut report = Report::default();
            let mut audit = Audit::default();
            let source_id = store::id("source");
            let origin: Arc<str> = stored.into();
            let template = if p["import_templates"].is_array() {
                readers::template(p, i)
            } else {
                &m["import_template"]
            };
            ensure!(
                DedupMode::of(template) == mode,
                "同批文件请使用统一的去重方式"
            );
            let expected = request.count.unwrap_or_default();
            let interval = expected.div_ceil(64).max(512);
            let options = ingest::ingest(request, &target, template, control, |mapped| {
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
                let decision = report.process(&mut index, &mapped, &origin, n, |item| {
                    audit.record(root, &mut copies, &source_id, item)
                })?;
                let mut doc = mapped.doc;
                match decision {
                    Decision::Skip(_, _) => return Ok(()),
                    Decision::Rename(id, _) => {
                        doc["extra_metadata"]["_source_original_doc_id"] = doc["doc_id"].clone();
                        doc["doc_id"] = id.clone().into();
                        doc["id"] = id.into();
                    }
                    Decision::Keep => {}
                }
                doc["extra_metadata"]["_source_relative_path"] = relative.clone().into();
                doc["extra_metadata"]["_source_file_name"] = stored.into();
                doc["extra_metadata"]["_source_row_index"] = n.into();
                actual.document(&doc);
                actual.check(budget)?;
                insert(&mut stmt, &doc, order)?;
                order += 1;
                Ok(())
            })
            .with_context(|| format!("导入 {name} 失败"))?;
            let summary = report.summary();
            if let Some(plans) = expected_plans {
                ensure!(
                    request.count == Some(n)
                        && serde_json::to_value(&report.stats)?
                            .as_object()
                            .is_some_and(|stats| stats.iter().all(|(key, v)| &plans[i][key] == v)),
                    "「{name}」与预览的保留或跳过数量不一致，请重新预览。此次未导入任何文件"
                );
            }
            let audit_path = audit.finish()?;
            let valid = report.stats.kept;
            ensure!(
                valid > 0 || (p["previewed"] != true && p["interactive"] != true),
                "「{name}」没有可导入的行，请检查正文与去重规则，或移出本批。此次没有写入任何文件"
            );
            skipped += report.stats.skipped();
            renamed += report.stats.renamed;
            issues.extend(report.examples.into_iter().take(10 - issues.len()));
            renames.extend(report.renames.into_iter().take(10 - renames.len()));
            if valid == 0 {
                for copy in &copies.0[start..] {
                    fs::remove_file(copy)?;
                }
                copies.0.truncate(start);
                continue;
            }
            imported += valid;
            records.push(json!({"id":source_id,"name":stored,"source_type":path.extension().unwrap_or_default().to_string_lossy().to_lowercase(),
                "relative_path":relative,"imported_at":store::now()?,"row_count":valid,"reader":options,"sha256":digest,
                "import_template":template,"import_summary":summary,"decision_log":audit_path}));
        }
        let document_count = index.len();
        drop(index);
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
                  "skipped_rows":skipped,"validation_issues":issues,"renamed_rows":renamed,"renamed_ids":renames}),
        )
    });
    if result
        .as_ref()
        .err()
        .is_none_or(|e| e.is::<crate::outcome::Committed>())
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
            let normalized = if f == "year" {
                match year_value(v) {
                    YearValue::Empty => Value::Null,
                    YearValue::Year(year) => json!(year),
                    YearValue::Unrecognized => {
                        anyhow::bail!("年份无效：请填写 1 至 9999 的年份或可确认的标准日期")
                    }
                }
            } else {
                v.clone()
            };
            if normalized != d[f] {
                if f == "title" {
                    d["extra_metadata"]["_title_origin"] = json!("edited");
                    if let Some(extra) = d["extra_metadata"].as_object_mut() {
                        extra.remove("_title_field");
                    }
                } else if f == "keyword_field"
                    && let Some(extra) = d["extra_metadata"].as_object_mut()
                {
                    extra.remove("_keyword_field");
                } else if f == "raw_text"
                    && let Some(extra) = d["extra_metadata"].as_object_mut()
                {
                    // The edited body no longer has stable import offsets.
                    extra.remove("_body_fields");
                    extra.remove("_body_breaks");
                    extra.remove("_body_delimiter");
                }
            }
            d[f] = normalized;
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

#[cfg(test)]
mod year_tests {
    use crate::engine::{Action::*, Config, Session};
    use crate::model::Corpus;
    use anyhow::{Context, Result, ensure};
    use serde_json::{Value, json};
    use std::{collections::BTreeMap, fs};
    use textflow_compute::exchange;
    use textflow_files::{Sheet, write_workbook};

    fn mapping_template(base: &Value) -> Value {
        let mut template = base.clone();
        template["field_mappings"] = json!([
            {"source_field":"id","target_field":"doc_id"},
            {"source_field":"title","target_field":"title"},
            {"source_field":"text","target_field":"raw_text","required":true},
            {"source_field":"year","target_field":"year"}
        ]);
        template["text_build"] = json!({
            "mode":"concat_fields",
            "fields":["raw_text"],
            "delimiter":"\n\n",
            "skip_empty":true
        });
        template
    }

    #[test]
    fn year_contract_agrees_across_formats_preview_reopen_edit_and_compute() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session = Session::new(Config::for_workspace(dir.path().join("workspace"))?);
        let mut call = |action, payload: &Value| session.execute(action, payload, |_| {});
        call(LoadWorkspace, &json!({}))?;
        let created = call(CreateProject, &json!({"name":"年份契约","empty":true}))?
            .workspace
            .context("project workspace")?;
        let project = created.current_project.context("current project")?;
        let id = project.id.clone();
        let template = mapping_template(&project.import_template);

        let csv = dir.path().join("years.csv");
        fs::write(
            &csv,
            "id,title,text,year\n\
             c1,标题c1,annual memoc1,2024\n\
             c2,标题c2,annual memoc2,2024.0\n\
             c3,标题c3,annual memoc3,20240601\n\
             c4,标题c4,annual memoc4,2024-06-01\n\
             c5,标题c5,annual memoc5,2024-06\n\
             c6,标题c6,annual memoc6,2024年6月1日\n\
             c7,标题c7,annual memoc7,2024\n",
        )?;
        let json_file = dir.path().join("years.json");
        fs::write(
            &json_file,
            r#"[
 {"id":"j1","title":"标题j1","text":"annual memoj1","year":2024},
 {"id":"j2","title":"标题j2","text":"annual memoj2","year":2024.0},
 {"id":"j3","title":"标题j3","text":"annual memoj3","year":"2024.0"},
 {"id":"j4","title":"标题j4","text":"annual memoj4","year":"20240601"},
 {"id":"j5","title":"标题j5","text":"annual memoj5","year":"2019-12-31"}
]"#,
        )?;
        let jsonl = dir.path().join("years.jsonl");
        fs::write(
            &jsonl,
            "{\"id\":\"l1\",\"title\":\"标题l1\",\"text\":\"annual memol1\",\"year\":\"2024\"}\n\
             {\"id\":\"l2\",\"title\":\"标题l2\",\"text\":\"annual memol2\",\"year\":\"2024.0\"}\n\
             {\"id\":\"l3\",\"title\":\"标题l3\",\"text\":\"annual memol3\",\"year\":\"2024\"}\n",
        )?;
        let xlsx = dir.path().join("years.xlsx");
        let cells = [
            json!({"id":"x1","title":"标题x1","text":"annual memox1","year":2023}),
            json!({"id":"x2","title":"标题x2","text":"annual memox2","year":"2024.0"}),
        ];
        write_workbook(&[Sheet::json("data", "数据", &cells)?], &xlsx)?;

        let request = json!({
            "project_id":id,
            "file_paths":[csv,json_file,jsonl,xlsx],
            "import_template":template,
        });
        let preview = call(InspectSources, &request)?.value;
        let samples = preview["samples"].as_array().context("samples")?;
        let mapped_year = |sample: usize, example: usize| {
            samples[sample]["examples"][example]["mapped"]["year"].clone()
        };
        // The three 2024 writings are all counted as 2024 in the preview.
        assert_eq!(mapped_year(0, 0), 2024, "CSV integer text");
        assert_eq!(mapped_year(0, 1), 2024, "CSV 2024.0");
        assert_eq!(mapped_year(0, 2), 2024, "CSV compact date");
        assert_eq!(mapped_year(1, 0), 2024, "JSON integer");
        assert_eq!(mapped_year(1, 1), 2024, "JSON float 2024.0");
        assert_eq!(mapped_year(1, 2), 2024, "JSON string 2024.0");
        assert_eq!(mapped_year(3, 0), 2023, "XLSX integer");
        assert_eq!(mapped_year(3, 1), 2024, "XLSX string 2024.0");

        let imported = call(ImportProjectFiles, &request)?;
        assert_eq!(imported.value["imported_documents"], 17);
        let workspace = imported.workspace.context("import workspace")?;
        let core_years: BTreeMap<String, Option<i64>> = workspace
            .corpus
            .iter()
            .map(|doc| {
                (
                    doc["doc_id"].as_str().unwrap().to_owned(),
                    doc["year"].as_i64(),
                )
            })
            .collect();
        let mut expected = BTreeMap::new();
        for id in ["c1", "c2", "c3", "c4", "c5", "c6", "c7"] {
            expected.insert(id.to_owned(), Some(2024));
        }
        for id in ["j1", "j2", "j3", "j4", "l1", "l2", "l3", "x2"] {
            expected.insert(id.to_owned(), Some(2024));
        }
        expected.insert("j5".into(), Some(2019));
        expected.insert("x1".into(), Some(2023));
        assert_eq!(core_years, expected);

        // Compute reads the same files with the same years.
        let mut compute_years = BTreeMap::new();
        let mut documents = Vec::new();
        for path in [&csv, &json_file, &jsonl, &xlsx] {
            let loaded = exchange::load(path)?;
            for doc in &loaded.documents {
                compute_years.insert(doc.doc_id.clone(), doc.year);
            }
            documents.extend(loaded.documents);
        }
        assert_eq!(compute_years, core_years);
        let query = textflow_compute::Query {
            documents,
            options: textflow_compute::Options {
                min_token_length: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        let report = textflow_compute::analyze(query)?;
        let annual: BTreeMap<i64, (usize, usize)> = report
            .tables
            .term_year_table
            .iter()
            .filter(|row| &*row.term == "annual")
            .map(|row| (row.year, (row.tf_in_year, row.df_in_year)))
            .collect();
        assert_eq!(annual.get(&2024), Some(&(15, 15)));
        assert_eq!(annual.get(&2019), Some(&(1, 1)));
        assert_eq!(annual.get(&2023), Some(&(1, 1)));
        assert!(!annual.contains_key(&20240601));

        let reopened = call(OpenProject, &json!({"project_id":id}))?
            .workspace
            .context("reopened workspace")?;
        let reopened_years: BTreeMap<String, Option<i64>> = reopened
            .corpus
            .iter()
            .map(|doc| {
                (
                    doc["doc_id"].as_str().unwrap().to_owned(),
                    doc["year"].as_i64(),
                )
            })
            .collect();
        assert_eq!(reopened_years, expected);
        let corpus = Corpus::from(reopened.corpus.as_slice().to_vec());
        let years: BTreeMap<&str, usize> = corpus
            .years()
            .iter()
            .map(|(year, count)| (year.as_str(), *count))
            .collect();
        assert_eq!(years.get("2024"), Some(&15));
        assert_eq!(years.get("2019"), Some(&1));
        assert_eq!(years.get("2023"), Some(&1));
        assert_eq!(corpus.missing()[0], ("year", 0));

        // Manual edits accept the same writings and reject unconfirmed ones
        // without deleting or changing the stored document.
        let edit =
            |doc: &str, year: Value| json!({"project_id":id,"document":{"doc_id":doc,"year":year}});
        let updated = call(UpdateCorpusDocument, &edit("x1", json!("2024.0")))?;
        let doc = updated
            .workspace
            .context("edit workspace")?
            .corpus
            .into_iter()
            .find(|d| d["doc_id"] == "x1")
            .cloned()
            .context("x1 after edit")?;
        assert_eq!(doc["year"], 2024);
        for accepted in [json!("20240601"), json!("2024-06-01")] {
            let updated = call(UpdateCorpusDocument, &edit("x1", accepted))?;
            let doc = updated
                .workspace
                .context("edit workspace")?
                .corpus
                .into_iter()
                .find(|d| d["doc_id"] == "x1")
                .cloned()
                .context("x1 after edit")?;
            assert_eq!(doc["year"], 2024);
        }
        for rejected in [json!("2024.5"), json!(2024.5), json!(0), json!("10000")] {
            let error = call(UpdateCorpusDocument, &edit("x1", rejected));
            ensure!(error.is_err(), "accepted invalid year");
        }
        let unchanged = call(OpenProject, &json!({"project_id":id}))?
            .workspace
            .context("reopened workspace")?
            .corpus
            .into_iter()
            .find(|d| d["doc_id"] == "x1")
            .cloned()
            .context("x1 after rejected edits")?;
        assert_eq!(unchanged["year"], 2024);
        assert_eq!(unchanged["raw_text"], "annual memox1");
        let cleared = call(UpdateCorpusDocument, &edit("x1", Value::Null))?;
        let doc = cleared
            .workspace
            .context("clear workspace")?
            .corpus
            .into_iter()
            .find(|d| d["doc_id"] == "x1")
            .cloned()
            .context("x1 after clear")?;
        assert!(doc["year"].is_null());

        // Unconfirmed non-empty values stay visible as original text plus a
        // missing-year quality hint instead of becoming a wrong year.
        let created = call(CreateProject, &json!({"name":"年份提示","empty":true}))?
            .workspace
            .context("hint workspace")?;
        let hints = created.current_project.context("hint project")?;
        let hint_template = mapping_template(&hints.import_template);
        let bad_csv = dir.path().join("bad_years.csv");
        fs::write(
            &bad_csv,
            "id,title,text,year\n\
             b1,标题b1,annual badone,2024.5\n\
             b2,标题b2,annual badtwo,\n\
             b3,标题b3,annual badthree,2024\n\
             b4,标题b4,annual badfour,10000\n\
             b5,标题b5,annual badfive,20241301\n",
        )?;
        let hint_request = json!({
            "project_id":hints.id,
            "file_paths":[bad_csv],
            "import_template":hint_template,
        });
        let hint_preview = call(InspectSources, &hint_request)?.value;
        let examples = hint_preview["samples"][0]["examples"]
            .as_array()
            .context("hint examples")?;
        assert_eq!(examples[0]["mapped"]["year"], Value::Null);
        assert_eq!(
            examples[0]["mapped"]["extra_metadata"]["_year_raw"],
            "2024.5"
        );
        assert_eq!(examples[1]["mapped"]["year"], Value::Null);
        assert!(
            examples[1]["mapped"]["extra_metadata"]
                .get("_year_raw")
                .is_none()
        );
        assert_eq!(examples[2]["mapped"]["year"], 2024);
        let hint_import = call(ImportProjectFiles, &hint_request)?;
        assert_eq!(hint_import.value["imported_documents"], 5);
        let hint_reopened = call(OpenProject, &json!({"project_id":hints.id}))?
            .workspace
            .context("hint reopened")?;
        let hint_corpus = Corpus::from(hint_reopened.corpus.as_slice().to_vec());
        assert_eq!(hint_corpus.years(), &[("2024".to_string(), 1)]);
        assert_eq!(hint_corpus.missing()[0], ("year", 4));
        let find = |id: &str| {
            hint_reopened
                .corpus
                .iter()
                .find(|doc| doc["doc_id"] == id)
                .cloned()
                .context("hint document")
        };
        for (id, raw) in [("b1", "2024.5"), ("b4", "10000"), ("b5", "20241301")] {
            let doc = find(id)?;
            assert!(doc["year"].is_null(), "{id}");
            assert_eq!(doc["extra_metadata"]["_year_raw"], raw, "{id}");
        }
        assert!(find("b2")?["year"].is_null());
        assert_eq!(find("b3")?["year"], 2024);
        Ok(())
    }
}
