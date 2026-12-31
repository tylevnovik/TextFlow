//! Export inventory shared by Studio's live preview and the worker. It contains
//! names/counts only, never rows, samples, or mutable project state.
use crate::model::{field, rows};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
pub use textflow_compute::exchange::QuickScope;
use textflow_compute::{exchange, result_base};

pub(crate) fn parse_formats(p: &Value, allow_json: bool) -> Result<Vec<&str>> {
    let selected = rows(&p["formats"]);
    let formats = selected
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    ensure!(
        !formats.is_empty()
            && selected.len() == formats.len()
            && formats
                .iter()
                .all(|s| matches!(*s, "csv" | "xlsx" | "png" | "svg" | "html")
                    || (allow_json && *s == "json")),
        "请至少选择一种有效格式"
    );
    Ok(formats)
}

pub(crate) fn formats(names: &[&str]) -> textflow_files::Formats {
    textflow_files::Formats {
        csv: names.contains(&"csv"),
        xlsx: names.contains(&"xlsx"),
        html: names.contains(&"html"),
        png: names.contains(&"png"),
        svg: names.contains(&"svg"),
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Table {
    pub key: String,
    pub label: String,
    pub rows: u64,
}

/// Explicit subset of one pinned table. Unknown scopes and stale sizes must
/// never silently broaden a filtered export to an entire project.
pub(crate) struct RowSelection<'a> {
    pub kind: &'a str,
    pub rows: Vec<usize>,
    total: u64,
}
impl<'a> RowSelection<'a> {
    pub(crate) fn read(p: &'a Value, formats: &[&str], tables: &[&Table]) -> Result<Option<Self>> {
        let Some(selection) = p.get("row_selection").filter(|s| !s.is_null()) else {
            return Ok(None);
        };
        let kind = field(selection, "kind");
        ensure!(
            matches!(kind, "visible" | "marked" | "selected")
                && field(p, "scope") == "current"
                && !formats.is_empty()
                && formats.iter().all(|s| matches!(*s, "csv" | "xlsx")),
            "仅可按当前表的显示行、图中选集或选中行导出 CSV 或 Excel。"
        );
        let [t] = tables else {
            anyhow::bail!("选集只能来自一张表")
        };
        ensure!(
            t.key == field(p, "current_table")
                && selection["key"] == t.key
                && selection["total"] == t.rows
                && t.rows > 0,
            "数据源或表格行数已变化，请重新选择"
        );
        let ids = selection["rows"]
            .as_array()
            .context("请提供所选的原始行号")?;
        ensure!(
            !ids.is_empty() && ids.len() as u64 <= t.rows,
            "请先选择有效的结果行"
        );
        ensure!(kind != "selected" || ids.len() == 1, "请选择一行数据");
        let rows = ids
            .iter()
            .map(|x| {
                x.as_u64()
                    .filter(|&i| i < t.rows)
                    .and_then(|i| usize::try_from(i).ok())
                    .context("原始行号超出范围")
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(Self {
            kind,
            rows,
            total: t.rows,
        }))
    }
    pub(crate) fn receipt(&self) -> Value {
        json!({"kind":self.kind,"rows":self.rows.len(),"total":self.total})
    }
}
pub fn is_audit(key: &str) -> bool {
    matches!(
        result_base(key),
        "audit_table" | "metadata_audit_table" | "filtered_documents" | "document_changes"
    )
}

pub fn table_label(run: &Value, key: &str) -> String {
    let base = result_base(key);
    let title = exchange::table_label(base);
    let metadata = &run["execution_plan"]["analysis_outputs"][key];
    if let Some(number) = metadata["ordinal"].as_u64().filter(|n| *n > 1) {
        let label = field(metadata, "label");
        if exchange::is_default_branch_label(base, label, number) {
            format!("{title} · {number}")
        } else {
            format!("{title} · {number} {label}")
        }
    } else {
        // Very old manifests do not record a branch ordinal or title. Keep
        // the unique stored key instead of inventing a branch description.
        exchange::table_label(key).to_owned()
    }
}

pub fn quick_scope<'a>(name: &str, current: &'a str) -> Result<QuickScope<'a>> {
    match name {
        "current" if !current.is_empty() => Ok(QuickScope::Current(current)),
        "summary" => Ok(QuickScope::Summary),
        "full" => Ok(QuickScope::Full),
        _ => anyhow::bail!("请选择有效的统计表和导出范围"),
    }
}

/// Keep the usual order, then include additional analyses in this run.
pub fn quick_result_keys(counts: &Value) -> impl Iterator<Item = &str> {
    let extra = counts
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys())
        .map(String::as_str)
        .filter(|key| !crate::QUICK_TABLES.contains(key));
    crate::QUICK_TABLES
        .into_iter()
        .chain(extra)
        .filter(|key| counts[*key].as_u64().is_some_and(|n| n > 0))
}

pub fn quick_tables(counts: &Value, project_keywords: u64, scope: QuickScope<'_>) -> Vec<Table> {
    quick_result_keys(counts)
        .filter(|key| scope.includes(key))
        .filter_map(|key| {
            let (label, rows) = if scope == QuickScope::Summary && key == "keyword_result" {
                ("项目关键词", project_keywords)
            } else {
                (exchange::table_label(key), counts[key].as_u64()?)
            };
            (rows > 0).then(|| Table {
                key: key.into(),
                label: label.into(),
                rows,
            })
        })
        .collect()
}

/// The image sink renders built-in reports and can also write explicit
/// figures in the same batch. Its ranking and cloud controls only govern
/// built-in reports. Resolve both editor outlets and archived keys here.
#[derive(Clone, Copy, Default)]
pub struct ImageInputs {
    connected: bool,
    ranking: bool,
    keywords: bool,
    explicit: bool,
}
impl ImageInputs {
    pub fn read<'a>(keys: impl IntoIterator<Item = &'a str>) -> Self {
        let mut settings = Self::default();
        for k in keys {
            let base = crate::workflow::key(result_base(k));
            settings.connected = true;
            if matches!(base, "term_cloud" | "term_ranking" | "report_panels")
                || textflow_files::figure::scene::family(base).is_some()
            {
                settings.explicit = true;
            } else if base == "keyword_result" {
                settings.ranking = true;
                settings.keywords = true;
            } else if chart_limit(base) > 0
                && !matches!(
                    base,
                    "institution_topic_cooccurrence"
                        | "clustering_result"
                        | "semantic_projection"
                        | "semantic_neighbors"
                        | "semantic_duplicates"
                )
            {
                settings.ranking = true;
            }
        }
        settings
    }
    pub fn inactive_reason(self, key: &str) -> Option<&'static str> {
        match key {
            "chart_top_n" if self.connected && !self.ranking => {
                Some("只限制自动生成的排行榜。独立图表请在制图节点调整范围。")
            }
            "wordcloud_limit" if self.connected && !self.keywords => {
                Some("只限制从全部关键词结果自动生成的项目词云。独立词云请在词云图节点选词。")
            }
            _ => None,
        }
    }
    pub fn note(self) -> Option<&'static str> {
        if self.explicit && self.keywords {
            Some("排行和词云上限只控制自动配图。独立图表和组合图沿用各自的设置。")
        } else if self.explicit && self.ranking {
            Some("排行上限只控制自动配图。独立图表和组合图沿用各自的设置。")
        } else if self.explicit {
            Some("图表内容由上游决定。要改词数、排行范围或版式，请双击对应图表节点。")
        } else {
            None
        }
    }
}

/// Maximum number of report images. The renderer can skip tables with
/// missing values, zero scores, or otherwise insufficient chart data.
pub fn chart_limit(key: &str) -> usize {
    match result_base(key) {
        "keyword_result" => 2,
        "term_cloud" | "term_ranking" | "report_panels" => 1,
        base if textflow_files::figure::scene::family(base).is_some() => 1,
        "institution_topic_cooccurrence"
        | "keyword_cluster_result"
        | "technology_classification_table"
        | "frequency_table"
        | "cooccurrence_table"
        | "topic_summary_table"
        | "document_group_summary"
        | "institution_group_summary"
        | "clustering_result" => 1,
        base if base.starts_with("semantic_") || base.starts_with("research_") => 1,
        _ => 0,
    }
}

pub fn images_only(formats: &[&str]) -> bool {
    !formats.is_empty() && formats.iter().all(|&ext| matches!(ext, "png" | "svg"))
}

/// Check before dispatching and again on the worker. A supported table may
/// still have no usable data, so staging checks the rendered images too.
pub fn check_current_chart(formats: &[&str], current: &str) -> Result<()> {
    ensure!(
        !images_only(formats) || current.is_empty() || chart_limit(current) > 0,
        "当前表没有对应的 PNG 或 SVG 报告图。请勾选 CSV、Excel 或 HTML 保存当前表。"
    );
    Ok(())
}

/// A picture does not imply that the other selected tables were delivered.
pub(crate) fn delivered<'a>(
    tables: impl IntoIterator<Item = &'a Table>,
    files: &[Value],
) -> Vec<&'a Table> {
    let mut tables = tables.into_iter().collect::<Vec<_>>();
    if files
        .iter()
        .all(|file| matches!(file["format"].as_str(), Some("png" | "svg")))
    {
        tables.retain(|t| files.iter().any(|file| file["chart_table"] == t.key));
    }
    tables
}

#[derive(Default)]
struct Published {
    files: usize,
    incomplete: bool,
    keys: BTreeSet<String>,
}

pub struct Inventory {
    pub tables: Vec<Table>,
    /// Presence only. The worker validates the binding and the copied bytes.
    pub has_output_checksums: bool,
    published: BTreeMap<String, Published>,
}

impl Inventory {
    pub fn read(run: &Value) -> Self {
        let mut published = BTreeMap::<String, Published>::new();
        let mut tables = Vec::new();
        for a in rows(&run["artifacts"]) {
            match field(a, "kind") {
                "table" => {
                    let key = field(a, "result_key");
                    let count = a["row_count"].as_u64().unwrap_or_default();
                    if count > 0 {
                        tables.push(Table {
                            key: key.into(),
                            label: table_label(run, key),
                            rows: count,
                        });
                    }
                }
                "export" => {
                    let files = rows(&a["output_files"]);
                    if files.is_empty() {
                        continue;
                    }
                    let format = a["output_format"]
                        .as_str()
                        .or_else(|| files.first()?.as_str()?.rsplit_once('.').map(|v| v.1));
                    if let Some(ext) = format {
                        let p = published.entry(ext.to_owned()).or_default();
                        p.files += files.len();
                        p.incomplete |= !a["output_keys"].is_array();
                        p.keys.extend(
                            rows(&a["output_keys"])
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned),
                        );
                    }
                }
                _ => {}
            }
        }
        Self {
            tables,
            published,
            has_output_checksums: run.get("output_binding_sha256").is_some(),
        }
    }

    pub fn published_files(&self, ext: &str) -> usize {
        self.published.get(ext).map_or(0, |p| p.files)
    }

    /// Missing per-sink metadata in an old snapshot is unknown coverage.
    /// Never infer the contents of an Excel workbook from a CSV filename.
    pub fn published_keys(&self, ext: &str) -> Option<&BTreeSet<String>> {
        self.published
            .get(ext)
            .filter(|p| !p.incomplete)
            .map(|p| &p.keys)
    }

    pub fn needs_rebuild(&self, formats: &[&str], current: &str) -> bool {
        formats.iter().any(|&ext| {
            self.published_files(ext) == 0
                || (!current.is_empty()
                    && (!matches!(ext, "png" | "svg") || chart_limit(current) > 0)
                    && !self
                        .published_keys(ext)
                        .is_some_and(|keys| keys.contains(current)))
        })
    }

    pub fn select(&self, current: &str, only: bool, audit: bool) -> Result<Vec<&Table>> {
        ensure!(!only || !current.is_empty(), "请先选择要导出的结果表");
        let selected: Vec<_> = self
            .tables
            .iter()
            .filter(|t| t.key == current || (!only && (audit || !is_audit(&t.key))))
            .collect();
        ensure!(
            current.is_empty() || selected.iter().filter(|t| t.key == current).count() == 1,
            "本次运行无法唯一确定当前表，请刷新后重新选择"
        );
        ensure!(
            !selected.is_empty(),
            "所选范围内没有非空数据表，请检查运行记录或选择其他范围"
        );
        Ok(selected)
    }
}

#[cfg(test)]
mod image_input_tests {
    use super::*;
    #[test]
    fn graphic_limits_apply_only_to_the_matching_automatic_outputs() {
        let active = |keys: &[&str]| {
            let settings = ImageInputs::read(keys.iter().copied());
            ["chart_top_n", "wordcloud_limit"].map(|k| settings.inactive_reason(k).is_none())
        };
        for key in [
            "report_panels__2",
            "term_cloud",
            "term_ranking",
            "network_plot",
            "semantic_projection",
            "document_cluster_table",
        ] {
            assert_eq!(active(&[key]), [false, false], "{key}");
            assert_eq!(chart_limit(crate::workflow::key(key)), 1);
        }
        assert_eq!(active(&["frequency_table", "term_cloud"]), [true, false]);
        assert_eq!(active(&["keyword_cluster_table"]), [true, false]);
        assert_eq!(active(&["keyword_table", "report_panels"]), [true, true]);
        assert_eq!(active(&["keyword_result__3"]), [true, true]);
    }
}
