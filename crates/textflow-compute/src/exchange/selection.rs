//! Apply the same table and row selection to every output, including the
//! HTML charts and the machine-readable JSON. Full exports keep the CLI's
//! original lossless report format.
use super::*;
use anyhow::ensure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickScope<'a> {
    Current(&'a str),
    Summary,
    Full,
}

impl QuickScope<'_> {
    pub fn includes(self, key: &str) -> bool {
        match self {
            Self::Current(current) => current == key,
            Self::Summary => matches!(
                key,
                "frequency_table"
                    | "term_year_table"
                    | "cooccurrence_table"
                    | "selected_feature_terms"
                    | "keyword_result"
                    | "keyword_cluster_result"
                    | "topic_summary_table"
            ),
            Self::Full => true,
        }
    }
}

pub struct ExportSelection<'a> {
    pub title: &'a str,
    pub scope: QuickScope<'a>,
    pub formats: Formats,
    pub json: bool,
}

#[derive(serde::Serialize)]
struct ProjectKeyword<'a> {
    scope: &'static str,
    keyword: &'a str,
    score: f64,
    rank: usize,
    source_fields: &'static str,
    document_count: Option<usize>,
}

fn selected_json(
    report: &Report,
    view: &textflow_files::Report<'_>,
    scope: QuickScope<'_>,
    file: File,
) -> Result<()> {
    // Do not serialize Report then redact it. It can contain a second copy
    // of individual documents outside tables, as well as very large tables.
    let mut out = BufWriter::with_capacity(65536, file);
    let meta = json!({
        "scope": if matches!(scope,QuickScope::Summary) {"summary"} else {"current"},
        "engine":report.engine, "version":report.version, "input_sha256":report.input_sha256,
        "document_count":report.document_count, "token_count":report.token_count,
        "enabled_rules":report.enabled_rules, "notes":view.notes
    });
    out.write_all(br#"{"metadata":"#)?;
    serde_json::to_writer(&mut out, &meta)?;
    out.write_all(br#","tables":{"#)?;
    for (i, sheet) in view.sheets.iter().enumerate() {
        if i != 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut out, sheet.key)?;
        out.write_all(b":")?;
        sheet.write_json(&mut out)?;
    }
    out.write_all(b"}}")?;
    out.flush()?;
    Ok(())
}

pub fn export_selected_cancellable(
    report: &Report,
    dir: &Path,
    selection: ExportSelection<'_>,
    control: &crate::RunControl,
) -> Result<Vec<PathBuf>> {
    Ok(export_selected_files(report, dir, selection, control)?
        .into_iter()
        .map(|file| file.path)
        .collect())
}

/// As above, retaining the source key for every PNG or SVG (including word clouds).
pub fn export_selected_files(
    report: &Report,
    dir: &Path,
    selection: ExportSelection<'_>,
    control: &crate::RunControl,
) -> Result<Vec<textflow_files::OutputFile>> {
    export_rows(report, dir, selection, None, control)
}

/// Subsets keep their original scores and denominators. Limit this route
/// to tabular files so a partial chart cannot masquerade as a new analysis.
pub fn export_rows(
    report: &Report,
    dir: &Path,
    selection: ExportSelection<'_>,
    rows: Option<&[usize]>,
    control: &crate::RunControl,
) -> Result<Vec<textflow_files::OutputFile>> {
    let ExportSelection {
        title,
        scope,
        formats,
        json: include_json,
    } = selection;
    guarded_export(control, report.resources.as_ref(), |control| {
        textflow_files::publish(dir, |stage| {
            let check = || control.check();
            let mut keywords = vec![];
            if scope == QuickScope::Summary {
                for (i, row) in report.tables.keyword_result.iter().enumerate() {
                    if i % 4096 == 0 {
                        check()?;
                    }
                    if row.scope == "project" {
                        keywords.push(ProjectKeyword {
                            scope: row.scope,
                            keyword: &row.keyword,
                            score: row.score,
                            rank: row.rank,
                            source_fields: row.source_fields,
                            document_count: row.document_count,
                        });
                    }
                }
                // Document and project ranks are independent. The physical
                // order of rows is not part of the exported table contract.
                keywords.sort_by_key(|row| row.rank);
            }
            let mut selected = sheets(&report.tables)?;
            if scope != QuickScope::Full {
                if scope == QuickScope::Summary
                    && let Some(sheet) = selected.iter_mut().find(|s| s.key == "keyword_result")
                {
                    *sheet = Sheet::typed("keyword_result", "项目关键词", &keywords)?;
                }
                selected.retain(|s| scope.includes(s.key) && s.count != 0);
                ensure!(
                    !selected.is_empty(),
                    "所选范围没有可导出的记录，请选择其他表或范围"
                );
            }
            if let Some(order) = rows {
                anyhow::ensure!(
                    matches!(scope, QuickScope::Current(_))
                        && !formats.images()
                        && !formats.html
                        && !include_json
                        && selected.len() == 1,
                    "当前选集仅支持 CSV 或 Excel 数据表。"
                );
                let sheet = selected.pop().unwrap().select_rows(order)?;
                selected.push(sheet);
            }
            let mut view = scoped_report(report, title, scope, selected);
            if scope == QuickScope::Summary {
                view.notes.push(
                    "仅导出汇总表，不含逐篇记录、机构明细或规则命中。请在分享前核对词项。".into(),
                );
            } else if matches!(scope, QuickScope::Current(_)) {
                view.notes
                    .push("仅导出当前表。文档数和规则数对应整次统计。".into());
            }
            for sheet in &mut view.sheets {
                sheet.set_checkpoint(&check);
            }
            let json = || -> Result<Option<PathBuf>> {
                if !include_json {
                    return Ok(None);
                }
                let path = stage.join("report.json");
                let file = File::create_new(&path)?;
                if scope == QuickScope::Full {
                    write_report_json(report, file, control)?;
                } else {
                    selected_json(report, &view, scope, file)?;
                }
                Ok(Some(path))
            };
            let render = || -> Result<Vec<textflow_files::OutputFile>> {
                if !(formats.csv || formats.xlsx || formats.html || formats.images()) {
                    return Ok(vec![]);
                }
                let (files, _) = view.write_scheduled(stage, formats, 320, None, &|| {
                    Ok(control.memory_budget()?.usable_bytes)
                })?;
                Ok(files)
            };
            use textflow_kernels::runtime;
            let (tables, report_path) = runtime::install(|| {
                if runtime::threads() > 1
                    && report
                        .resources
                        .as_ref()
                        .is_none_or(|g| !g.estimate.sequential_branches)
                {
                    rayon::join(render, json)
                } else {
                    (render(), json())
                }
            });
            let mut files = tables?;
            if let Some(path) = report_path? {
                files.push(textflow_files::OutputFile {
                    path,
                    ticket: None,
                    chart_table: None,
                });
            }
            ensure!(
                !files.is_empty(),
                "所选范围没有可绘制的图表，请选择 CSV、Excel、HTML 或 JSON"
            );
            for file in &mut files {
                file.path = dir.join(file.path.strip_prefix(stage)?);
            }
            control.publish()?;
            Ok(files)
        })
    })
}
