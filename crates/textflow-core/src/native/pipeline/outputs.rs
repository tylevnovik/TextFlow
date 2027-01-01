mod archive;
mod options;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;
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
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::Instant,
};
use textflow_compute::RunControl;
use textflow_files::{Formats, PanelComposition, Report};
use textflow_kernels::runtime;

pub struct Export {
    pub node: String,
    pub files: Vec<String>,
    pub(super) checksums: Vec<FileChecksum>,
    pub table_keys: Vec<String>,
    pub reused: usize,
    pub elapsed: f64,
    pub(super) speech: Option<Value>,
    pub format: &'static str,
    tickets: Vec<textflow_files::ExportTicket>,
}

#[derive(serde::Serialize, PartialEq, Eq)]
pub(super) struct FileChecksum {
    size_bytes: u64,
    sha256: String,
}

// For publication read the closed, final file into a sink. For a copy hash
// exactly what the staging writer accepts, without reopening the source.
fn transfer(
    source: &Path,
    dest: impl Write,
    control: &RunControl,
    expected: Option<&FileChecksum>,
) -> Result<FileChecksum> {
    let mut input = fs::File::open(source)?;
    let mut output = store::DigestIo::new(dest);
    let mut buffer = [0u8; 64 * 1024];
    let mut size_bytes = 0;
    loop {
        control.check()?;
        let n = match input.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        size_bytes += n as u64;
        ensure!(
            expected.is_none_or(|file| size_bytes <= file.size_bytes),
            "原输出文件变长"
        );
        output.write_all(&buffer[..n])?;
    }
    output.flush()?;
    let actual = FileChecksum {
        size_bytes,
        sha256: crate::archive::hex(output.finish()),
    };
    ensure!(
        expected.is_none_or(|file| file == &actual),
        "原输出文件大小或摘要不符"
    );
    Ok(actual)
}

// A separate binding makes a lost checksum distinguishable from a legacy
// run. Use explicit fields so reformatting project.json is harmless.
pub(super) fn output_binding(run: &Value) -> Result<String> {
    let mut digest = store::DigestIo::new(io::sink());
    serde_json::to_writer(&mut digest, &("textflow-outputs-v1", &run["run_id"]))?;
    for a in rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "export")
    {
        serde_json::to_writer(
            &mut digest,
            &(
                &a["run_id"],
                &a["artifact_id"],
                &a["node_id"],
                &a["output_format"],
                &a["output_keys"],
                &a["output_files"],
            ),
        )?;
        if let Some(speech) = a.get("speech") {
            // Project serialization may reorder object keys.
            let fields: std::collections::BTreeMap<_, _> =
                speech.as_object().context("语音记录无效")?.iter().collect();
            serde_json::to_writer(&mut digest, &fields)?;
        }
        for item in rows(&a["output_checksums"]) {
            serde_json::to_writer(&mut digest, &(&item["size_bytes"], &item["sha256"]))?;
        }
    }
    Ok(crate::archive::hex(digest.finish()))
}

fn sink(node: &Node) -> (&'static str, &'static str, &'static str, Formats) {
    let mut fmt = Formats::default();
    match node.node_type.as_str() {
        "save_wav" => ("wav", "outputs", "speech", fmt),
        "save_csv" => {
            fmt.csv = node.config["export_csv"] != false;
            ("csv", "outputs", "tables", fmt)
        }
        "save_xlsx" => {
            fmt.xlsx = node.config["export_xlsx"] != false;
            ("xlsx", "outputs", "tables", fmt)
        }
        "save_svg" => {
            fmt.svg = node.config["export_svg"] != false;
            ("svg", "charts", "charts", fmt)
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
/// Table membership is shared by preflight, run history and actual delivery.
pub(super) fn delivery_keys(plan: &Plan, node: &Node) -> std::collections::HashSet<String> {
    let mut keys = plan.output_keys(node);
    if node.node_type == "save_html_report" && node.config["include_charts"] != false {
        // A layout has no data other than its panel descriptions. Resolve
        // only its real, incoming figure edges, never user-supplied keys.
        for (layout, _, _) in plan
            .inputs(node)
            .filter(|(n, _, _)| n.node_type == "compose_report" && !n.bypassed())
        {
            keys.extend(plan.output_keys(layout));
        }
    }
    if node.node_type == "save_html_report" && node.config["include_audit"] == false {
        keys.retain(|key| {
            !matches!(
                textflow_compute::result_base(key),
                "audit_table" | "metadata_audit_table"
            )
        });
    }
    keys
}
pub(super) fn enabled(n: &Node) -> bool {
    let fmt = sink(n).3;
    n.node_type == "save_wav" || fmt.csv || fmt.xlsx || fmt.html || fmt.images()
}

pub(super) fn validate_sink(node: &Node, inputs: crate::export::ImageInputs) -> Result<()> {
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
    if node.node_type == "save_wav" {
        textflow_compute::speech::options(&node.config)?;
    }
    options::parse(node, inputs)?;
    Ok(())
}

/// The resident report is already reflected in available memory. Budget
/// only the extra archive, previews and concurrently rendered output.
pub(super) fn can_overlap(
    plan: &Plan,
    report: &Report<'_>,
    token_count: usize,
    workers: usize,
    available: Option<u64>,
) -> bool {
    // A page can have up to eight rows. Schedule it after archiving,
    // then check its exact raster dimensions against the live budget.
    if plan.ordered().any(|n| {
        n.node_type == "save_png"
            && enabled(n)
            && plan
                .inputs(n)
                .any(|(s, _, _)| s.node_type == "compose_report")
    }) {
        return false;
    }
    let Some(free) = available else {
        return token_count < 2_000_000;
    };
    let dpi = plan
        .ordered()
        .filter(|n| n.node_type == "save_png" && enabled(n))
        .map(|n| n.config["chart_dpi"].as_u64().unwrap_or(320).min(1200) as u32)
        .max();
    package_scratch(report, token_count, workers, dpi) <= free
}

fn package_scratch(
    report: &Report<'_>,
    token_count: usize,
    workers: usize,
    dpi: Option<u32>,
) -> u64 {
    let mut bytes = 0u64;
    for table in &report.sheets {
        let columns = table.fields.len().max(1) as u64;
        // Gzip output grows in memory. Only the first 50 records are
        // decoded to dynamic values for previews. CSV and XLSX stream.
        let rows = table.count as u64;
        let per_column = rows.saturating_mul(16).saturating_add(rows.min(50) * 96);
        bytes = bytes.saturating_add(columns.saturating_mul(per_column));
        if textflow_compute::result_base(table.key) == "filtered_documents" {
            bytes = bytes.saturating_add((token_count as u64).saturating_mul(8));
        }
    }
    let raster = dpi.map_or(0, |dpi| {
        report
            .sheets
            .iter()
            .filter(|t| t.count > 0 && t.fields.iter().any(|f| f == "view_spec"))
            .filter_map(|t| t.row(0).ok())
            .map(|r| textflow_files::png_workspace_for(dpi, crate::figure::page_width(&r)))
            .fold(textflow_files::png_workspace(dpi), u64::max)
    });
    let per_worker = raster.saturating_add(1 << 20);
    bytes.saturating_add(per_worker.saturating_mul(workers as u64))
}

#[test]
fn packing_uses_retained_tables_and_pixels_instead_of_the_input_length() -> Result<()> {
    let terms = [json!({"term":"研究","tf":50})];
    let mut report = Report {
        title: "归档",
        summary: vec![],
        notes: vec![],
        sheets: vec![textflow_files::Sheet::json(
            "frequency_table",
            "统计",
            &terms,
        )?],
    };
    let small = package_scratch(&report, 10, 8, None);
    assert_eq!(package_scratch(&report, 4_000_000, 8, None), small);
    assert!(
        package_scratch(&report, 10, 8, Some(1200)) > package_scratch(&report, 10, 8, Some(320))
    );
    report.sheets.push(textflow_files::Sheet::json(
        "filtered_documents",
        "词项",
        &terms,
    )?);
    assert!(package_scratch(&report, 4_000_000, 8, None) > small + 30 * (1 << 20));
    Ok(())
}

/// Discover the shared font catalog once, while the worker reads project
/// dictionaries. Avoid speculative work on memory-constrained machines.
/// Actual rendering and the subsequent run keep their own admission checks.
pub(super) fn prefetch_fonts(plan: &Plan, control: &RunControl) -> Result<()> {
    static QUEUED: std::sync::Once = std::sync::Once::new();
    if !QUEUED.is_completed()
        && plan.ordered().any(|n| {
            matches!(
                n.node_type.as_str(),
                "save_png" | "save_svg" | "save_html_report"
            ) && enabled(n)
                && (n.node_type != "save_html_report" || n.config["include_charts"] != false)
        })
        && control
            .memory_budget()?
            .usable_bytes
            .is_some_and(|b| b >= 64 << 20)
        && runtime::threads() > 1
    {
        QUEUED.call_once(|| {
            runtime::install(|| {
                rayon::spawn(|| {
                    let _ = std::panic::catch_unwind(textflow_files::warm_fonts);
                })
            })
        });
    }
    Ok(())
}

// Keep parallel raster batches from each taking the entire pool while
// other exports and the archive are still being written. HTML starts in
// a later phase and does not count against these slots.
fn raster_share(workers: usize, images: usize, others: usize) -> Option<usize> {
    if images == 0 || (images == 1 && others == 0) {
        return None;
    }
    Some((workers.saturating_sub(others) / images).max(1))
}

#[test]
fn print_jobs_share_the_pool_without_starving_or_throttling_lone_exports() {
    assert_eq!(raster_share(16, 1, 0), None);
    assert_eq!(raster_share(4, 0, 2), None);
    assert_eq!(raster_share(4, 1, 2), Some(2));
    assert_eq!(raster_share(16, 3, 1), Some(5));
    assert_eq!(raster_share(2, 4, 3), Some(1));
}

pub(super) fn write<'a>(
    delivery: &Delivery<'a>,
    report: &Report<'a>,
    parallel: bool,
    problems: &super::views::Problems,
) -> Result<Vec<Export>> {
    let (plan, run_dir, run_id, cache) =
        (delivery.plan, delivery.dir, delivery.run, delivery.cache);
    let mut counts = std::collections::HashMap::new();
    let sinks = plan
        .ordered()
        .filter(|n| SINKS.contains(&n.node_type.as_str()))
        .map(|node| {
            let ordinal = counts.entry(node.node_type.as_str()).or_insert(0usize);
            *ordinal += 1;
            (node, *ordinal)
        })
        .filter(|(n, _)| !problems.contains(&n.node_id))
        .collect::<Vec<_>>();
    for dir in ["outputs", "charts", "report"] {
        store::directory(run_dir, dir)?;
    }
    let raster_workers = if parallel {
        let jobs = sinks
            .iter()
            .filter(|(n, _)| enabled(n) && n.node_type != "save_html_report");
        let images = jobs
            .clone()
            .filter(|(n, _)| n.node_type == "save_png")
            .count();
        raster_share(runtime::threads(), images, jobs.count() - images)
    } else {
        None
    };
    let mut notes = report.notes.clone();
    notes.push(run_note(delivery));
    let write = |&(node, ordinal): &(&'a Node, usize)| -> Result<Export> {
        let start = Instant::now();
        let (format, folder, default, formats) = sink(node);
        let keys = delivery_keys(plan, node);
        let mut settings = options::parse(
            node,
            crate::export::ImageInputs::read(keys.iter().map(String::as_str)),
        )?;
        settings.raster_workers = raster_workers;
        let selected = report
            .sheets
            .iter()
            .filter(|t| keys.contains(t.key))
            .cloned()
            .collect::<Vec<_>>();
        let mut view = textflow_files::Report {
            title: options::report_title(node).unwrap_or(report.title),
            summary: report.summary.clone(),
            notes: notes.clone(),
            sheets: selected,
        };
        panel_header(&mut view, delivery, node, None);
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
        let mut checksums = vec![];
        let mut tickets = vec![];
        let available = || Ok(delivery.control.memory_budget()?.usable_bytes);
        let check = || delivery.control.check();
        let mut speech = None;
        let (mut paths, mut reused) = if format == "wav" {
            let [sheet] = view.sheets.as_slice() else {
                anyhow::bail!("语音合成需要一张上游表")
            };
            let path = target.join("speech.wav");
            speech = Some(textflow_compute::speech::export(
                sheet,
                &node.config,
                &path,
                delivery.control,
            )?);
            (
                vec![textflow_files::OutputFile {
                    path,
                    ticket: None,
                    chart_table: None,
                }],
                0,
            )
        } else {
            view.write_configured(&target, formats, dpi, settings, Some(cache), &available)?
        };
        if formats.images() {
            // Resolve a page's inputs from its actual edges. Only a separate
            // direct edge to the sink should also emit the standalone file.
            for (layout, port, _) in plan
                .inputs(node)
                .filter(|(n, _, _)| n.node_type == "compose_report" && !n.bypassed())
            {
                let key = plan.result_key(layout, port);
                let allowed = plan.output_keys(layout);
                let table = view
                    .sheets
                    .iter()
                    .find(|t| t.key == key)
                    .context("未取得组合报告的面板清单")?;
                let mut page = PanelComposition::new(table)?;
                ensure!(
                    allowed.len() == table.count,
                    "组合图与实际连线的图表数量不同"
                );
                while let Some(k) = page.next_source() {
                    check()?;
                    ensure!(allowed.contains(k), "组合报告包含未接入的图表");
                    let source = report
                        .sheets
                        .iter()
                        .find(|t| t.key == k)
                        .context("未取得组合图需要的完整来源表")?;
                    page.add(source)?;
                }
                let (group, hits) =
                    page.finish()?
                        .save(&target, formats, dpi, Some(cache), &available, &check)?;
                paths.extend(group);
                reused += hits;
            }
        }
        let table_keys = view
            .sheets
            .iter()
            .filter(|s| {
                s.count > 0
                    && (!formats.images()
                        || paths
                            .iter()
                            .any(|file| file.chart_table.as_deref() == Some(s.key)))
            })
            .map(|s| s.key.to_owned())
            .collect();
        for textflow_files::OutputFile { path, ticket, .. } in paths {
            if let Some(ticket) = ticket {
                tickets.push(ticket);
            }
            let mut file = path
                .file_name()
                .context("输出文件名无效")?
                .to_string_lossy()
                .to_string();
            if rename {
                file = if matches!(format, "csv" | "png" | "svg") {
                    format!("{prefix}-{file}")
                } else {
                    format!("{prefix}.{format}")
                };
                let dest = store::child(&target, &file)?;
                ensure!(!dest.try_exists()?, "输出文件名冲突");
                fs::rename(path, dest)?;
            }
            checksums.push(transfer(
                &target.join(&file),
                io::sink(),
                delivery.control,
                None,
            )?);
            files.push(format!("runs/{run_id}/{folder}/{file}"));
        }
        Ok(Export {
            speech,
            node: node.node_id.clone(),
            table_keys,
            files,
            checksums,
            tickets,
            reused,
            elapsed: start.elapsed().as_secs_f64() * 1000.,
            format,
        })
    };
    // Stage independent file formats first. Never even start composing the
    // full report if a file failed. The outer transaction drops every scratch
    // file before retrying without the failed sinks. Preserve canvas order.
    let prepare = |item: &(&'a Node, usize)| -> Result<Export> {
        write(item).map_err(|error| super::recovery::failed_node(item.0, error))
    };
    let mut results = Vec::new();
    for report in [false, true] {
        let work = sinks
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| (n.node_type == "save_html_report") == report)
            .collect::<Vec<_>>();
        if work.is_empty() {
            continue;
        }
        let produce = |(i, job)| prepare(job).map(|v| (i, v));
        let batch: Vec<Result<_>> = if parallel && work.len() > 1 && runtime::threads() > 1 {
            runtime::install(|| work.into_par_iter().map(produce).collect())
        } else {
            runtime::install(|| work.into_iter().map(produce).collect())
        };
        delivery.control.check_memory_now()?;
        let mut errors = super::recovery::Failures::new();
        for entry in batch {
            match entry {
                Ok(export) => results.push(export),
                Err(e) => {
                    if let Some(problem) = e.downcast_ref::<super::recovery::Isolated>() {
                        errors.extend(problem.0.clone());
                    } else {
                        return Err(e);
                    }
                }
            }
        }
        if !errors.is_empty() {
            return Err(
                anyhow::anyhow!("输出文件未完成").context(super::recovery::Isolated(errors))
            );
        }
    }
    results.sort_by_key(|(i, _)| *i);
    Ok(results.into_iter().map(|(_, v)| v).collect())
}

/// A report of explicitly selected figures must not describe a separate
/// analysis branch or put full-corpus headline counts above a filtered plot.
/// Hot reissue and first publication use exactly the same selection logic.
fn panel_header(view: &mut Report<'_>, target: &Delivery<'_>, node: &Node, previous: Option<&str>) {
    if node.node_type != "save_html_report" {
        return;
    }
    let mut panels = 0;
    let mut sections = 0;
    for (s, _, _) in target.plan.inputs(node).filter(|(n, _, _)| !n.bypassed()) {
        if s.node_type != "compose_report" {
            return;
        }
        sections += 1;
        panels += target.plan.inputs(s).count();
    }
    if sections == 0 {
        return;
    }
    view.summary = vec![("小节", sections.to_string()), ("面板", panels.to_string())];
    view.notes = vec![
        run_note(target),
        format!(
            "TextFlow Studio {}。各图分别注明统计口径和来源，面板位置按本次保存的图表顺序排列。",
            env!("CARGO_PKG_VERSION")
        ),
    ];
    if let Some(id) = previous {
        view.notes
            .push(format!("输入及分析参数相同，复用运行 {id} 的计算结果。"));
    }
}
fn run_note(target: &Delivery<'_>) -> String {
    format!(
        "项目「{}」，工作流「{}」，运行编号 {}。原始运行范围 · {} 可在运行记录中核对词表、节点参数和规则命中。",
        target.title, target.plan.graph.name, target.run, target.scope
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

fn archive_paths(run: &Value) -> Result<Vec<String>> {
    rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "export")
        .flat_map(|a| rows(&a["output_files"]))
        .map(|name| Ok(name.as_str().context("运行文件名无效")?.to_owned()))
        .collect()
}

/// Read a selected published WAV, checking exactly the bytes sent to the player.
pub fn preview_voice(
    root: &Path,
    run: &Value,
    relative: &str,
    control: &RunControl,
) -> Result<Vec<u8>> {
    let paths = archive_paths(run)?;
    let checks = original_checksums(run, &paths)?.context("缺少原始音频校验信息")?;
    let id = field(run, "run_id");
    ensure!(
        !id.is_empty()
            && relative.starts_with(&format!("runs/{id}/outputs/"))
            && relative.ends_with(".wav"),
        "音频与所选运行不匹配"
    );
    let index = paths
        .iter()
        .position(|p| p == relative)
        .context("运行中没有此音频")?;
    let check = &checks[index];
    ensure!(
        check.size_bytes <= 256 * 1024 * 1024 + 44,
        "音频超过播放上限"
    );
    let mut bytes = Vec::new();
    transfer(
        &safe_member(root, relative)?,
        &mut bytes,
        control,
        Some(check),
    )?;
    Ok(bytes)
}

fn published_paths(src: &ProjectSource) -> Result<Vec<String>> {
    let db = src.db()?;
    let mut published = db.prepare(
        "SELECT row_count,payload_json_gz FROM result_tables WHERE result_key='report_files'",
    )?;
    let mut list = published.query([])?;
    let Some(row) = list.next()? else {
        return Ok(vec![]);
    };
    let blob: Vec<u8> = row.get(1)?;
    let files: Vec<String> =
        serde_json::from_reader(flate2::read::GzDecoder::new(blob.as_slice()))?;
    ensure!(
        files.len() as i64 == row.get::<_, i64>(0)? && list.next()?.is_none(),
        "发布文件数量不符"
    );
    Ok(files)
}

/// The latest SQLite index is only a projection. Never pair its paths with
/// the checksums of other files, even when all counts and extensions match.
fn original_checksums(run: &Value, paths: &[String]) -> Result<Option<Vec<FileChecksum>>> {
    let binding = crate::archive::checksum(run, "output_binding_sha256")?;
    let mut files = Vec::new();
    let mut checksums = Vec::new();
    for a in rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "export")
    {
        ensure!(
            a.get("run_id").is_none_or(|id| *id == run["run_id"]),
            "导出记录属于其他运行"
        );
        let names = rows(&a["output_files"]);
        for name in names {
            files.push(name.as_str().context("原文件路径无效")?);
        }
        if binding.is_none() {
            ensure!(a.get("output_checksums").is_none(), "缺少文件清单摘要");
            continue;
        }
        let items = a["output_checksums"].as_array().context("缺少原文件摘要")?;
        ensure!(items.len() == names.len(), "原文件摘要数量不符");
        for item in items {
            checksums.push(FileChecksum {
                size_bytes: item["size_bytes"].as_u64().context("原文件大小无效")?,
                sha256: crate::archive::checksum(item, "sha256")?.context("缺少原文件摘要")?,
            });
        }
    }
    if let Some(binding) = binding {
        ensure!(
            files == paths && binding == output_binding(run)?,
            "原文件清单与运行记录不符"
        );
        Ok(Some(checksums))
    } else {
        // Some old projects only have report_files. Check the paths that
        // were recorded without deriving any historical digest from disk.
        let known: HashSet<_> = paths.iter().map(String::as_str).collect();
        ensure!(
            files.iter().all(|name| known.contains(name)),
            "旧文件清单与运行记录不符"
        );
        Ok(None)
    }
}

pub(in crate::native) fn export(
    src: &ProjectSource,
    p: &Value,
    control: &RunControl,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let control = &control.clone().guard_memory();
    let mut task = Task::start(control, emit);
    task.step(0.01, "核对运行记录")?;
    let root = src.root();
    let manifest = store::manifest(src)?;
    ensure!(
        manifest["id"] == p["project_id"],
        "当前项目已切换，请重新载入"
    );
    if p["human_review"] == true {
        return crate::native::reviews::classification::export(src, &manifest, p, &mut task);
    }
    if let Some(view) = p.get("current_chart") {
        return crate::native::current_chart::run(root, &manifest, p, view, &mut task);
    }
    let history = rows(&manifest["run_history"]);
    let scope = field(p, "scope");
    let legacy = p.get("scope").is_none();
    let speech = scope == "speech";
    ensure!(
        !speech || (p["formats"] == json!(["wav"]) && !field(p, "run_id").is_empty()),
        "请选择需要复制语音的运行"
    );
    ensure!(
        legacy || speech || matches!(scope, "include" | "current" | "original" | "rebuild"),
        "请选择有效的导出范围"
    );
    let current = field(p, "current_table");
    ensure!(
        scope != "current" || !current.is_empty(),
        "请选择要导出的结果表"
    );
    let from_snapshot = scope == "rebuild"
        || scope == "current"
        || (scope != "original" && p["from_snapshot"] == true);
    let run_id = field(p, "run_id");
    let run = if from_snapshot || speech {
        crate::archive::lookup_run(&manifest, run_id)?
            .context("当前项目中已找不到所选运行，请重新载入")?
    } else {
        let latest = history.last().context("请先运行工作流")?;
        ensure!(
            run_id.is_empty() || latest["run_id"] == run_id,
            "最近一次运行已经变化，请刷新后重新选择"
        );
        crate::archive::lookup_run(&manifest, field(latest, "run_id"))?
            .context("最近一次运行没有有效编号")?
    };
    ensure!(!speech || !from_snapshot, "语音只能复制所选运行的原件");
    let formats = if speech {
        vec!["wav"]
    } else {
        crate::export::parse_formats(p, false)?
    };
    let preview = p.get("panel_preview");
    if let Some(receipt) = preview {
        ensure!(
            scope == "current"
                && textflow_compute::result_base(current) == "report_panels"
                && receipt["result_key"] == current
                && receipt["run_id"] == run_id
                && crate::export::images_only(&formats),
            "预览与要保存的组合图不匹配，请重新打开"
        );
    }
    if run["status"] == "partial" && formats.contains(&"html") && scope != "original" {
        ensure!(
            !run_id.is_empty() && field(p, "confirm_partial_run") == run_id,
            "这次运行仅部分完成。请核对失败分支，确认仅使用这次运行中可用的结果生成报告。"
        );
    }
    if !legacy && scope != "original" {
        crate::export::check_current_chart(&formats, current)?;
    }
    let inventory = crate::export::Inventory::read(run);
    let from_snapshot =
        from_snapshot || (scope == "include" && inventory.needs_rebuild(&formats, current));
    let selection = if from_snapshot {
        inventory.select(current, scope == "current", p["include_audit"] == true)?
    } else {
        vec![]
    };
    let subset = crate::export::RowSelection::read(p, &formats, &selection)?;
    let dest = store::directory(root, "exports")?.join(store::id(if subset.is_some() {
        "选集"
    } else {
        "分析结果"
    }));
    let mut found = HashSet::new();
    let pending = textflow_files::publish(&dest, |stage| {
        let mut files = vec![];
        if from_snapshot {
            let fmt = crate::export::formats(&formats);
            for textflow_files::OutputFile {
                path, chart_table, ..
            } in archive::write(
                src,
                run,
                stage,
                fmt,
                archive::Selection {
                    tables: &selection,
                    indices: subset.as_ref().map(|s| s.rows.as_slice()),
                    preview,
                },
                field(&manifest, "name"),
                &mut task,
            )? {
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
                files.push(json!({"path":dest.join(name),"format":fmt,"chart_table":chart_table}));
            }
            ensure!(
                !crate::export::images_only(&formats)
                    || current.is_empty()
                    || files.iter().any(|file| file["chart_table"] == current),
                "当前表没有可绘制的数据，未保存其他表的图。请勾选 CSV、Excel 或 HTML。"
            );
            ensure!(
                !files.is_empty(),
                "所选运行没有能绘制为图表的数据，请选择其他格式"
            );
            task.commit("核对输出文件", "保存导出目录")?;
            return Ok(files);
        }
        const REBUILD: &str = "原文件清单无法核验，请从已保存的数据表重新生成。";
        let paths = if speech {
            archive_paths(run)?
        } else {
            published_paths(src).context(REBUILD)?
        };
        let checksums = original_checksums(run, &paths).context(REBUILD)?;
        ensure!(
            !speech || (checksums.is_some() && inventory.published_files("wav") > 0),
            "缺少可核验的语音原件"
        );
        for (i, rel) in paths.iter().map(String::as_str).enumerate() {
            let fmt = Path::new(rel)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !formats.contains(&fmt) {
                continue;
            }
            let source = safe_member(root, rel).context(REBUILD)?;
            ensure!(
                Path::new(rel).starts_with(Path::new("runs").join(field(run, "run_id"))),
                "结果文件不属于当前运行，请从已保存的数据表重新生成。"
            );
            if !source.is_file() {
                ensure!(
                    legacy && checksums.is_none(),
                    "原输出文件已移动或删除。请从已保存的数据表重新生成。"
                );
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
            let expected = checksums.as_ref().map(|all| &all[i]);
            transfer(&source, fs::File::create_new(&path)?, control, expected).with_context(
                || {
                    format!(
                        "无法完整复制或核验「{}」，请从已保存的数据表重新生成。",
                        name.to_string_lossy()
                    )
                },
            )?;
            found.insert(fmt.to_owned());
            files.push(
                json!({"path":dest.join(&filename),"format":fmt,"verified":expected.is_some()}),
            );
        }
        if legacy && formats.contains(&"xlsx") && !found.contains("xlsx") {
            archive::current_workbook(src, run, stage, &mut task)?;
            files.push(json!({"path":dest.join("tables.xlsx"),"format":"xlsx"}));
            found.insert("xlsx".to_owned());
        }
        if !legacy {
            ensure!(
                !files.is_empty(),
                "原流程没有所选格式的文件。请改为从数据表重新生成。"
            );
            for fmt in &formats {
                let count = inventory.published_files(fmt);
                ensure!(
                    count == 0 || count == files.iter().filter(|f| f["format"] == *fmt).count(),
                    "原文件列表已变化，请从已保存的数据表重新生成"
                );
            }
        }
        task.commit("核对输出文件", "保存导出目录")?;
        Ok(files)
    });
    // A serializer may wrap a stop as a generic I/O error. Restore its
    // type only on failure. A successful directory rename is final.
    if pending.is_err() && control.is_stopping() {
        return Err(textflow_compute::Stopped.into());
    }
    let files = pending?;
    let mut selection = crate::export::delivered(selection, &files)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    if let (Some(s), [t]) = (&subset, selection.as_mut_slice()) {
        t.rows = s.rows.len() as u64;
    }
    let mut published = json!({});
    if !from_snapshot {
        for fmt in &formats {
            if found.contains(*fmt) {
                published[*fmt] = inventory.published_keys(fmt).map_or(Value::Null, |keys| {
                    json!(
                        inventory
                            .tables
                            .iter()
                            .filter(|t| keys.contains(&t.key))
                            .collect::<Vec<_>>()
                    )
                });
            }
        }
    }
    let missing = formats
        .into_iter()
        .filter(|fmt| !found.contains(*fmt))
        .collect::<Vec<_>>();
    Ok(
        json!({"export_dir":dest,"files":files,"missing_formats":missing,"run_id":run["run_id"],"from_snapshot":from_snapshot,
            "tables":selection,"published":published,"current_table":current,"scope":scope,"row_selection":subset.as_ref().map(|s|s.receipt())}),
    )
}
