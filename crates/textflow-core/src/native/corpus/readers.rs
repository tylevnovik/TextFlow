//! Per-file read choices and an integrity check between preview and import.
//! Paths in this request come from the picker, never from a saved template.
use super::{
    Mapping, Progress, basename, ingest, json, memory, paths,
    selection::{BASE_QUERY, Decision, Index, Origin, Report},
    stem,
};
use crate::{ingest::DedupMode, model::field, repository::ProjectSource};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use textflow_compute::RunControl;
use textflow_files::{FileReader, ReadOptions};
use textflow_kernels::runtime;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub path: PathBuf,
    #[serde(default)]
    pub options: ReadOptions,
    pub sha256: Option<String>,
    pub count: Option<usize>,
}
pub(super) fn requests(p: &Value) -> Result<Vec<Request>> {
    let files = paths(p)?;
    if let Some(templates) = p.get("import_templates") {
        ensure!(
            templates
                .as_array()
                .is_some_and(|v| v.len() == files.len() && v.iter().all(Value::is_object)),
            "各文件的字段映射与选择不一致，请重新预览"
        );
    }
    let items = if let Some(source) = p.get("readers") {
        let readers: Vec<Request> =
            serde_json::from_value(source.clone()).context("文件读取选项格式不正确")?;
        ensure!(
            files.len() == readers.len()
                && readers.iter().zip(&files).all(|(r, path)| r.path == *path),
            "文件选择与预览不一致，请重新预览"
        );
        readers
    } else {
        files
            .into_iter()
            .map(|path| Request {
                path,
                options: Default::default(),
                sha256: None,
                count: None,
            })
            .collect()
    };
    if p["previewed"] == true {
        ensure!(
            items.iter().all(|r| r.sha256.is_some()),
            "请完成所有文件的预览再导入"
        )
    }
    Ok(items)
}

pub(super) fn template(p: &Value, index: usize) -> &Value {
    p["import_templates"]
        .get(index)
        .unwrap_or(&p["import_template"])
}

/// Hash the same bytes being copied, including BOM and workbook metadata.
pub(super) fn transfer(
    mut source: File,
    mut dest: impl Write,
    control: &RunControl,
) -> Result<String> {
    ensure!(source.metadata()?.is_file(), "请选择普通文件");
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 65536];
    loop {
        control.check()?;
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dest.write_all(&buf[..n])?;
    }
    let mut digest = String::from("sha256:");
    use std::fmt::Write as _;
    for byte in hasher.finalize() {
        write!(digest, "{byte:02x}")?;
    }
    Ok(digest)
}

fn sample(
    reader: &mut FileReader,
    path: &Path,
    source: &Result<memory::Source>,
    template: &Value,
    control: &RunControl,
) -> Result<Value> {
    let size = source.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?;
    let input = File::open(path)?;
    let before = input.metadata()?;
    ensure!(before.len() == size.len, "预览时文件发生变化，请重新读取");
    let digest = transfer(input, io::sink(), control)?;
    let t = reader.read(path, 3)?;
    let after = fs::metadata(path)?;
    ensure!(
        before.len() == after.len() && before.modified().ok() == after.modified().ok(),
        "预览时文件发生变化，请重新读取"
    );
    let map = Mapping::compile(&t.fields, template)?;
    let mut examples = vec![];
    for row in &t.rows {
        let r = map.map(row, stem(path)?);
        let mut example = json!({"text_sources":r.sources,"missing":r.missing});
        example["source"] = t.record(row);
        example["mapped"] = r.doc;
        examples.push(example);
    }
    let mut sample = json!({"count":t.count,"fields":t.fields,
        "reader":{"path":path,"options":reader.options,"sha256":digest,"count":t.count}});
    sample["examples"] = Value::Array(examples);
    Ok(sample)
}

struct Input<'a> {
    request: &'a Request,
    template: &'a Value,
    source: Result<memory::Source>,
}
impl Input<'_> {
    fn estimate(&self) -> memory::Source {
        self.source.as_ref().copied().unwrap_or_default()
    }
}

fn preview(input: &Input<'_>, p: &Value, control: &RunControl) -> Result<Value> {
    let item = input.request;
    let path = &item.path;
    let mut reader = FileReader::new(item.options.clone());
    let token = control.clone();
    reader.set_checkpoint(move || token.check());
    let mut data = match sample(&mut reader, path, &input.source, input.template, control) {
        Ok(data) => data,
        Err(e) if p["interactive"] == true => {
            // A cancellation or the shared memory watch stops the entire
            // selection. Only file errors are correctable in the picker.
            control.check()?;
            let error = format!("{e:#}").replace(path.to_string_lossy().as_ref(), basename(path)?);
            json!({"error":error,"fields":[],"examples":[],"count":0,
                "reader":{"path":path,"options":reader.options}})
        }
        Err(e) => return Err(e).with_context(|| format!("预览 {} 失败", path.display())),
    };
    // Header scoring belongs on the reader worker, not on every UI frame.
    if p["interactive"] == true
        && !data["error"].is_string()
        && let Some(next) = crate::ingest::suggested_mapping(input.template, &data)
    {
        data["suggested_template"] = next;
    }
    data["path"] = json!(path);
    data["requested"] = json!(item.options);
    data["sheets"] = json!(reader.sheets);
    if !reader.record_paths.is_empty() {
        data["record_paths"] = json!(reader.record_paths);
    }
    if !reader.format_examples.is_empty() {
        data["format_examples"] = json!(reader.format_examples);
    }
    Ok(data)
}

pub(crate) fn inspect(
    project: Option<&ProjectSource>,
    p: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &RunControl,
) -> Result<Value> {
    control.start();
    let control = control.clone().guard_memory();
    inspect_with_budget(project, p, emit, &control, control.memory_budget()?)
}

fn inspect_with_budget(
    project: Option<&ProjectSource>,
    p: &Value,
    emit: &mut dyn FnMut(Progress),
    control: &RunControl,
    budget: crate::resources::Budget,
) -> Result<Value> {
    memory::start(budget)?;
    let readers = requests(p)?;
    let mut files = Vec::with_capacity(readers.len());
    for (i, request) in readers.iter().enumerate() {
        control.check()?;
        let source = memory::Source::probe(&request.path);
        if let Ok(file) = &source {
            file.check_preview(budget)?;
        }
        files.push(Input {
            request,
            template: template(p, i),
            source,
        });
    }
    let mut forecast = memory::Preview::default();
    let mut samples = Vec::with_capacity(readers.len());
    let width = if readers.len() > 1 {
        runtime::threads()
    } else {
        1
    };
    while samples.len() < readers.len() {
        control.check()?;
        let offset = samples.len();
        let rest = &files[offset..];
        let len = forecast.batch(budget, rest.iter().take(width).map(Input::estimate))?;
        let batch = &rest[..len];
        let name = basename(&batch[0].request.path)?;
        emit(Progress {
            progress: 0.45 * offset as f32 / readers.len() as f32,
            message: if len == 1 {
                format!("预览 {name}")
            } else {
                format!(
                    "预览文件 {}–{} / {}",
                    offset + 1,
                    offset + len,
                    readers.len()
                )
            },
            detail: None,
        });
        control.check()?;
        let ordered = if len == 1 {
            vec![preview(&batch[0], p, control)]
        } else {
            runtime::install(|| {
                batch
                    .par_iter()
                    .map(|r| preview(r, p, control))
                    .collect::<Vec<_>>()
            })
        };
        for (input, sample) in batch.iter().zip(ordered) {
            let sample = sample?;
            forecast.keep(budget, input.estimate(), &sample)?;
            samples.push(sample);
        }
    }
    let mut indexes = DedupMode::ALL.map(Index::new);
    let mut keys = 0u64;
    if let Some(project) = project {
        let db = project.db()?;
        let mut query = db.prepare(&format!(
            "{BASE_QUERY} FROM corpus_documents ORDER BY row_order,doc_id"
        ))?;
        let mut saved = query.query([])?;
        while let Some(row) = saved.next()? {
            control.check()?;
            let id: Arc<str> = row.get::<_, String>(0)?.into();
            let hash: Option<String> = row.get(1)?;
            let origin = Origin::existing(row)?;
            keys = keys
                .saturating_add(560)
                .saturating_add(id.len() as u64)
                .saturating_add(origin.file.as_deref().map_or(0, str::len) as u64);
            forecast.plan(budget, keys)?;
            for index in &mut indexes {
                index.seed(id.clone(), hash.as_deref(), origin.clone());
            }
        }
    }
    for (i, sample) in samples.iter_mut().enumerate() {
        if sample["error"].is_string() {
            continue;
        }
        let request: Request = serde_json::from_value(sample["reader"].clone())?;
        let name: Arc<str> = basename(&request.path)?.into();
        let count = request.count.unwrap_or(0);
        let interval = count.div_ceil(40).max(512);
        let mut reports = DedupMode::ALL.map(|_| Report::default());
        // If all three sample records are skipped, show the first record
        // actually kept by each policy without retaining the whole body.
        let mut later = DedupMode::ALL.map(|_| Value::Null);
        let mut n = 0usize;
        let mut progress = |row: usize| {
            emit(Progress {
                progress: 0.5
                    + 0.48 * (i as f32 + row as f32 / count.max(1) as f32) / readers.len() as f32,
                message: format!("核对 {name} · {row}/{count} 行"),
                detail: None,
            })
        };
        progress(0);
        let before = fs::metadata(&request.path)?;
        ingest::ingest(
            &request,
            &request.path,
            files[i].template,
            control,
            |mapped| {
                control.check()?;
                n += 1;
                if n.is_multiple_of(interval) && n < count {
                    progress(n);
                }
                let id = field(&mapped.doc, "doc_id");
                keys = keys
                    .saturating_add(640)
                    .saturating_add((id.len() as u64).saturating_mul(5));
                forecast.plan(budget, keys)?;
                for ((index, report),first) in indexes.iter_mut().zip(&mut reports).zip(&mut later) {
                    let decision=report.process(index, &mapped, &name, n, |_| Ok(()))?;
                    if n>3 && report.stats.kept==1 && !matches!(decision,Decision::Skip(_, _)) {
                        *first=json!({"row":n,"text_sources":mapped.sources,
                            "excerpt":field(&mapped.doc,"raw_text").chars().take(100).collect::<String>()});
                    }
                }
                Ok(())
            },
        )
        .with_context(|| format!("无法核对「{name}」，请重新预览"))?;
        let after = fs::metadata(&request.path)?;
        ensure!(
            n == count
                && before.len() == after.len()
                && before.modified().ok() == after.modified().ok()
                && request.sha256.as_deref()
                    == Some(&transfer(File::open(&request.path)?, io::sink(), control)?),
            "「{name}」在预览时发生变化，请重新读取"
        );
        for ((mode, report), first) in DedupMode::ALL.into_iter().zip(reports).zip(later) {
            let mut plan = report.summary();
            if !first.is_null() {
                plan["first_kept"] = first;
            }
            sample["plans"][mode.key()] = plan;
        }
        forecast.keep_plans(&sample["plans"]);
        forecast.plan(budget, keys)?;
    }
    // Move the previews into the reply. The first lines can contain long text.
    let mut result = json!({"memory":forecast.report(budget)});
    control.publish()?;
    result["samples"] = Value::Array(samples);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_rejection_precedes_parsing_and_is_not_an_interactive_file_error() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let small = dir.path().join("first.txt");
        fs::write(&small, "will not be read")?;
        let path = dir.path().join("invalid.json");
        File::create(&path)?.set_len(1024 * 1024)?;
        let request = json!({"file_paths":[small,path],"interactive":true});
        let budget = crate::resources::Budget {
            usable_bytes: Some(1024 * 1024),
            ..Default::default()
        };
        let error = inspect_with_budget(
            None,
            &request,
            &mut |_| panic!("preview should not have started"),
            &RunControl::default(),
            budget,
        )
        .unwrap_err();
        assert!(error.to_string().contains("内存预算不足"), "{error:#}");
        Ok(())
    }

    #[test]
    fn mixed_files_retain_selection_order_and_non_decreasing_progress() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut paths = vec![];
        for name in [
            "甲.txt",
            "乙.txt",
            "丙.csv",
            "旧.json",
            "其他.txt",
            "末.txt",
        ] {
            let path = dir.path().join(name);
            fs::write(
                &path,
                match name {
                    "旧.json" => r#"[{"title":"json"}]"#,
                    "丙.csv" => "title,text\n丙,例子",
                    _ => name,
                },
            )?;
            paths.push(path);
        }
        let mut progress = vec![];
        let samples = inspect(
            None,
            &json!({"file_paths":paths,"import_template":{}}),
            &mut |p| progress.push(p.progress),
            &RunControl::default(),
        )?;
        assert_eq!(progress.first(), Some(&0.));
        assert!(progress.windows(2).all(|ab| ab[0] < ab[1]));
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(samples["samples"][i]["path"], json!(path));
            assert_eq!(samples["samples"][i]["count"], 1);
        }
        Ok(())
    }

    #[test]
    fn source_confirmation_never_reorders_or_omits_files() {
        for request in [
            json!({"file_paths":["a.csv","b.txt"],"readers":[{"path":"b.txt"},{"path":"a.csv"}]}),
            json!({"file_paths":["a.csv"],"readers":[]}),
            json!({"file_paths":["a.csv"],"previewed":true,"readers":[{"path":"a.csv"}]}),
            json!({"file_paths":["a.csv"],"readers":[{"path":"a.csv","options":{"dialect":"unknown"}}]}),
        ] {
            assert!(requests(&request).is_err());
        }
    }

    #[test]
    fn a_failed_preview_keeps_other_sources_and_can_be_corrected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = dir.path().join("a.csv");
        let b = dir.path().join("b.txt");
        fs::write(
            &a,
            "来源说明,说明\nid;title;text\n01;标题;正文\n02;标题;正文",
        )?;
        fs::write(&b, "txt 数据")?;
        let mut p = json!({"file_paths":[a,b],"import_template":{}});
        assert!(inspect(None, &p, &mut |_| {}, &RunControl::default()).is_err());
        p["interactive"] = true.into();
        let bad = inspect(None, &p, &mut |_| {}, &RunControl::default())?;
        assert!(bad["samples"][0]["error"].is_string());
        assert!(bad["samples"][1]["reader"]["sha256"].is_string());
        p["readers"] = json!([{"path":a,"options":{"header_row":2}},{"path":b}]);
        let ok = inspect(None, &p, &mut |_| {}, &RunControl::default())?;
        assert!(ok["memory"]["import_bytes"].as_u64().unwrap() > 0);
        assert!(ok["memory"]["summary"].is_string());
        p["readers"] = json!([ok["samples"][0]["reader"], ok["samples"][1]["reader"]]);
        p["previewed"] = true.into();
        requests(&p)?;
        assert_eq!(ok["samples"][0]["count"], 2);
        assert_eq!(
            ok["samples"][0]["reader"]["options"]["delimiter"],
            "semicolon"
        );
        assert_eq!(ok["samples"][0]["examples"][0]["source"]["text"], "正文");
        assert_eq!(bad["samples"][1]["reader"], ok["samples"][1]["reader"]);
        Ok(())
    }
}
