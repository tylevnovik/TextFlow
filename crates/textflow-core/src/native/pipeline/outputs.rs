mod archive;
use super::plan::{Plan, SINKS};
use crate::{
    model::{Progress, field, rows},
    native::{Task, store},
    repository::ProjectSource,
    workflow::Node,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    time::Instant,
};
use textflow_compute::RunControl;
use textflow_files::{Formats, Report};
use textflow_kernels::runtime;

pub struct Export {
    pub node: String,
    pub files: Vec<String>,
    pub reused: usize,
    pub elapsed: f64,
    pub format: &'static str,
    tickets: Vec<textflow_files::ExportTicket>,
}

fn sink(node: &Node) -> (&'static str, &'static str, &'static str, Formats) {
    let mut fmt = Formats::default();
    match node.node_type.as_str() {
        "save_csv" => {
            fmt.csv = node.config["export_csv"] != false;
            ("csv", "outputs", "tables", fmt)
        }
        "save_xlsx" => {
            fmt.xlsx = node.config["export_xlsx"] != false;
            ("xlsx", "outputs", "tables", fmt)
        }
        "save_png" => {
            fmt.png = node.config["export_png"] != false;
            ("png", "charts", "charts", fmt)
        }
        _ => {
            fmt.html = node.config["export_html_report"] != false;
            ("html", "report", "report", fmt)
        }
    }
}
pub(super) fn enabled(n: &Node) -> bool {
    let fmt = sink(n).3;
    fmt.csv || fmt.xlsx || fmt.html || fmt.png
}

pub(super) fn validate_sink(node: &Node) -> Result<()> {
    let prefix = field(&node.config, "file_prefix").trim();
    ensure!(
        prefix
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
            && prefix.chars().count() <= 75,
        "「{}」文件名前缀只能包含文字、数字、空格、下划线或连字符",
        node.label
    );
    if !prefix.is_empty() {
        let upper = prefix.to_uppercase();
        ensure!(
            !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !upper
                    .strip_prefix("COM")
                    .or_else(|| upper.strip_prefix("LPT"))
                    .is_some_and(|suffix| suffix.chars().count() == 1
                        && suffix.chars().next().unwrap().is_numeric()),
            "「{}」文件名为系统保留字，请更换前缀",
            node.label
        );
    }
    if node.node_type == "save_png"
        && let Some(dpi) = node.config.get("chart_dpi")
    {
        ensure!(
            dpi.as_u64().is_some_and(|n| (72..=1200).contains(&n)),
            "「{}」图表分辨率应在 72 到 1200 DPI 之间",
            node.label
        )
    }
    Ok(())
}

pub fn write(
    plan: &Plan,
    run_dir: &Path,
    run_id: &str,
    report: &Report<'_>,
    cache: &textflow_files::ExportCache,
) -> Result<Vec<Export>> {
    let mut counts = std::collections::HashMap::new();
    let sinks = plan
        .ordered()
        .filter(|n| SINKS.contains(&n.node_type.as_str()))
        .map(|node| {
            let ordinal = counts.entry(node.node_type.as_str()).or_insert(0usize);
            *ordinal += 1;
            (node, *ordinal)
        })
        .collect::<Vec<_>>();
    for dir in ["outputs", "charts", "report"] {
        store::directory(run_dir, dir)?;
    }
    let mut notes = report.notes.clone();
    notes.push(run_note(plan, run_id));
    let write = |&(node, ordinal): &(&Node, usize)| -> Result<Export> {
        let start = Instant::now();
        let (format, folder, default, formats) = sink(node);
        let mut keys = plan.output_keys(node);
        if formats.html && node.config["include_audit"] == false {
            keys.retain(|key| {
                !matches!(
                    textflow_compute::result_base(key),
                    "audit_table" | "metadata_audit_table"
                )
            });
        }
        if keys.contains("clustering_result") && !plan.has("topic_modeling") {
            keys.insert("topic_summary_table".to_string());
        }
        let selected = report
            .sheets
            .iter()
            .filter(|t| keys.contains(t.key))
            .cloned()
            .collect::<Vec<_>>();
        let view = textflow_files::Report {
            title: report.title,
            summary: report.summary.clone(),
            notes: notes.clone(),
            sheets: selected,
        };
        // Each additional sink writes in its own namespace, even when
        // two nodes have identical file prefixes and input tables.
        let folder = if ordinal == 1 {
            folder.to_string()
        } else {
            let sub = format!("{format}-{ordinal:02}");
            store::directory(&run_dir.join(folder), &sub)?;
            format!("{folder}/{sub}")
        };
        let target = run_dir.join(&folder);
        let dpi = node.config["chart_dpi"]
            .as_u64()
            .unwrap_or(320)
            .try_into()?;
        let prefix = field(&node.config, "file_prefix").trim();
        let rename = !prefix.is_empty() && prefix != default;
        let mut files = vec![];
        let mut tickets = vec![];
        let (paths, reused) = view.write_prepared(&target, formats, dpi, Some(cache))?;
        for textflow_files::OutputFile { path, ticket } in paths {
            if let Some(ticket) = ticket {
                tickets.push(ticket);
            }
            let mut file = path
                .file_name()
                .context("输出文件名无效")?
                .to_string_lossy()
                .to_string();
            if rename {
                file = if matches!(format, "csv" | "png") {
                    format!("{prefix}-{file}")
                } else {
                    format!("{prefix}.{format}")
                };
                let dest = store::child(&target, &file)?;
                ensure!(!dest.try_exists()?, "输出文件名冲突");
                fs::rename(path, dest)?;
            }
            files.push(format!("runs/{run_id}/{folder}/{file}"));
        }
        Ok(Export {
            node: node.node_id.clone(),
            files,
            tickets,
            reused,
            elapsed: start.elapsed().as_secs_f64() * 1000.,
            format,
        })
    };
    // A separate file per sink, with deterministic collection order. The shared
    // pool bounds the number of open workbooks and concurrent memory users.
    if sinks.len() > 1 && runtime::threads() > 1 {
        runtime::install(|| sinks.par_iter().map(write).collect())
    } else {
        sinks.iter().map(write).collect()
    }
}

fn run_note(plan: &Plan, run_id: &str) -> String {
    format!(
        "工作流「{}」，运行编号 {}。可在运行记录中核对输入范围、词表、节点参数和规则命中。",
        plan.graph.name, run_id
    )
}

mod reissue;
pub(super) use reissue::{Delivery, reissue};

fn safe_member(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    ensure!(
        path.starts_with("runs")
            && !relative.contains(':')
            && path.components().all(|p| matches!(p, Component::Normal(_))),
        "运行文件路径无效"
    );
    let mut dest = root.to_path_buf();
    for part in path.components() {
        dest = store::child(&dest, part.as_os_str().to_str().context("文件名无效")?)?;
    }
    Ok(dest)
}

pub(in crate::native) fn export(
    src: &ProjectSource,
    p: &Value,
    control: &RunControl,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let mut task = Task::start(control, emit);
    task.step(0.01, "核对运行记录")?;
    let root = src.root();
    let manifest = crate::repository::file(&root.join("project.json"))?;
    ensure!(
        manifest["id"] == p["project_id"],
        "当前项目已切换，请重新载入"
    );
    let history = rows(&manifest["run_history"]);
    let from_snapshot = p["from_snapshot"] == true;
    let run_id = field(p, "run_id");
    let run = if from_snapshot {
        history
            .iter()
            .find(|r| !run_id.is_empty() && r["run_id"] == run_id)
            .context("当前项目中已找不到所选运行，请重新载入")?
    } else {
        let latest = history.last().context("请先运行工作流")?;
        ensure!(
            run_id.is_empty() || latest["run_id"] == run_id,
            "最近一次运行已经变化，请刷新后重新选择"
        );
        latest
    };
    let formats = rows(&p["formats"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    ensure!(
        !formats.is_empty()
            && formats
                .iter()
                .all(|s| matches!(*s, "csv" | "xlsx" | "png" | "html")),
        "请至少选择一种有效格式"
    );
    let dest = store::directory(root, "exports")?.join(store::id("分析结果"));
    let mut found = HashSet::new();
    let pending = textflow_files::publish(&dest, |stage| {
        let mut files = vec![];
        if from_snapshot {
            let fmt = Formats {
                csv: formats.contains(&"csv"),
                xlsx: formats.contains(&"xlsx"),
                html: formats.contains(&"html"),
                png: formats.contains(&"png"),
            };
            for path in archive::write(src, run, stage, fmt, p["include_audit"] == true, &mut task)?
            {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .context("输出文件类型无效")?;
                let fmt = formats
                    .iter()
                    .copied()
                    .find(|s| *s == ext)
                    .context("未选择该格式")?;
                found.insert(fmt.to_owned());
                let name = path.file_name().context("输出文件名无效")?;
                files.push(json!({"path":dest.join(name),"format":fmt}));
            }
            ensure!(
                !files.is_empty(),
                "所选运行没有能绘制为图表的数据，请选择其他格式"
            );
            task.commit("核对输出文件", "保存导出目录")?;
            return Ok(files);
        }
        let db = src.db()?;
        let mut published = db.prepare(
            "SELECT row_count,payload_json_gz FROM result_tables WHERE result_key='report_files'",
        )?;
        let mut list = published.query([])?;
        let paths = if let Some(row) = list.next()? {
            let blob: Vec<u8> = row.get(1)?;
            let files: Vec<String> =
                serde_json::from_reader(flate2::read::GzDecoder::new(blob.as_slice()))?;
            ensure!(
                files.len() as i64 == row.get::<_, i64>(0)?,
                "发布文件数量不符"
            );
            files
        } else {
            vec![]
        };
        for (i, rel) in paths.iter().map(String::as_str).enumerate() {
            let fmt = Path::new(rel)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !formats.contains(&fmt) {
                continue;
            }
            let source = safe_member(root, rel)?;
            ensure!(
                Path::new(rel).starts_with(Path::new("runs").join(field(run, "run_id"))),
                "结果文件不属于当前运行"
            );
            if !source.is_file() {
                continue;
            }
            let name = source.file_name().context("找不到输出文件名")?;
            let mut filename = std::ffi::OsString::new();
            if let Some(parent) = source
                .parent()
                .and_then(Path::file_name)
                .and_then(|v| v.to_str())
                && let Some(suffix) = parent.strip_prefix(fmt).and_then(|s| s.strip_prefix('-'))
                && suffix.parse::<usize>().is_ok()
            {
                filename.push(parent);
                filename.push("-");
            }
            filename.push(name);
            let path = stage.join(&filename);
            ensure!(!path.try_exists()?, "本次运行含有同名文件，导出已取消");
            let until = if formats.contains(&"xlsx") {
                0.55
            } else {
                0.90
            };
            task.step(
                0.04 + until * (i as f32 / paths.len() as f32),
                format!("复制文件  {} / {}", i + 1, paths.len()),
            )?;
            fs::copy(&source, &path)?;
            found.insert(fmt.to_owned());
            files.push(json!({"path":dest.join(&filename),"format":fmt}));
        }
        if formats.contains(&"xlsx") && !found.contains("xlsx") {
            archive::current_workbook(src, stage, &mut task)?;
            files.push(json!({"path":dest.join("tables.xlsx"),"format":"xlsx"}));
            found.insert("xlsx".to_owned());
        }
        task.commit("核对输出文件", "保存导出目录")?;
        Ok(files)
    });
    // A serializer may wrap a stop as a generic I/O error. The staging
    // directory is already gone and the typed stop takes precedence.
    control.check()?;
    let files = pending?;
    let missing = formats
        .into_iter()
        .filter(|fmt| !found.contains(*fmt))
        .collect::<Vec<_>>();
    Ok(
        json!({"export_dir":dest,"files":files,"missing_formats":missing,"run_id":run["run_id"],"from_snapshot":from_snapshot}),
    )
}
