//! A composition stores references to figure tables in the same run. A row
//! can place a chart the exporter already selected, never fetch a table, load
//! HTML or reference a path. Keep the archived chart geometry unchanged.
use super::{Sheet, charts::Chart, escape};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Write};

#[derive(Debug, Serialize, Deserialize)]
pub struct ReportPanel {
    pub section: String,
    pub section_note: String,
    pub layout_columns: u8,
    pub panel: usize,
    pub panel_title: String,
    pub caption: String,
    pub source_key: String,
    pub source_rows: usize,
    pub source_sha256: String,
    pub method: String,
    pub scope: String,
}
impl ReportPanel {
    pub const MAX: usize = 8;
    pub const COLUMNS: &[&str] = &[
        "section",
        "section_note",
        "layout_columns",
        "panel",
        "panel_title",
        "caption",
        "source_key",
        "source_rows",
        "source_sha256",
        "method",
        "scope",
    ];
    pub fn is_sheet(key: &str) -> bool {
        key.split_once("__").map_or(key, |(base, _)| base) == "report_panels"
    }
}

pub(super) fn write(
    file: &mut impl Write,
    sheets: &[Sheet<'_>],
    charts: &[Chart],
    sources: &[String],
) -> Result<()> {
    ensure!(
        charts.len() == sources.len(),
        "图表来源清单和图像数量不一致"
    );
    let mut placed = HashSet::new();
    if !charts.is_empty() {
        write!(
            file,
            "<p>图表按所选表的完整范围统计。超出预览的逐篇标签以行号或通用名称代替。词项、机构和类别等汇总标签可能含个人信息。</p>"
        )?;
    }
    for table in sheets
        .iter()
        .filter(|s| ReportPanel::is_sheet(s.key) && s.count > 0)
    {
        ensure!(table.count <= ReportPanel::MAX, "组合报告超过面板上限");
        let mut seen = HashSet::new();
        for i in 0..table.count {
            let p: ReportPanel = serde_json::from_value(table.row(i)?.into_owned())
                .context("组合报告缺少面板说明")?;
            ensure!(
                p.panel == i + 1
                    && seen.insert(p.source_key.clone())
                    && (1..=3).contains(&p.layout_columns),
                "请核对组合报告的面板顺序、来源和列数"
            );
            if i == 0 {
                write!(
                    file,
                    r#"<h2>{}</h2><p class="section-note">{}</p><div class="plots panels cols-{}">"#,
                    escape(&p.section),
                    escape(&p.section_note),
                    p.layout_columns
                )?;
            }
            write!(
                file,
                r#"<figure><figcaption><span class="panel-number">图 {:02}</span><strong>{}</strong></figcaption>"#,
                p.panel,
                escape(&p.method)
            )?;
            if let Some(idx) = sources.iter().position(|s| s == &p.source_key) {
                placed.insert(idx);
                write!(file, "{}", charts[idx].embedded())?;
            } else {
                let reason = if p.source_rows == 0 {
                    "来源图表没有可展示的行。"
                } else {
                    "当前导出范围没有这张图。请同时选择对应的图表结果。"
                };
                write!(file, r#"<p class="panel-missing">{reason}</p>"#)?;
            }
            write!(file, r#"<div class="panel-detail">"#)?;
            if !p.caption.is_empty() {
                write!(file, r#"<p class="caption">{}</p>"#, escape(&p.caption))?;
            }
            if let Some(index) = sheets
                .iter()
                .filter(|s| s.count > 0)
                .position(|s| s.key == p.source_key)
            {
                write!(
                    file,
                    r##"<a href="#data-{index}">查看图表数据 · {} 行</a>"##,
                    p.source_rows
                )?;
            }
            write!(
                file,
                r#"<p>{}</p><details><summary>核对来源</summary><p>{} · {}</p><code>SHA-256 {}</code></details></div></figure>"#,
                escape(&p.scope),
                escape(&p.panel_title),
                escape(&p.source_key),
                escape(&p.source_sha256)
            )?;
        }
        write!(file, "</div>")?;
    }
    if placed.len() < charts.len() {
        write!(file, r#"<div class="plots">"#)?;
        for (i, chart) in charts.iter().enumerate() {
            if !placed.contains(&i) {
                write!(file, "<figure>{}</figure>", chart.embedded())?;
            }
        }
        write!(file, "</div>")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn panel(i: usize, count: usize, source: &str) -> serde_json::Value {
        serde_json::json!({"section":"一组 <图>","section_note":"核对差异","layout_columns":3,"panel":i,
            "panel_title":"<无数据>","caption":"<script>alert(1)</script>","source_key":source,
            "source_rows":count,"source_sha256":"abc","method":"按篇","scope":"历史运行"})
    }
    #[test]
    fn distinguish_empty_panels_from_omitted_figures_without_resolving_external_keys() -> Result<()>
    {
        let rows = [panel(1, 0, "term_cloud"), panel(2, 3, "term_cloud__2")];
        let layout = Sheet::json("report_panels__2", "并排", &rows)?;
        let mut bytes = vec![];
        write(&mut bytes, &[layout], &[], &[])?;
        let text = String::from_utf8(bytes)?;
        assert_eq!(text.matches("<figure>").count(), 2);
        assert!(!text.contains("<script>"));
        assert!(text.contains("来源图表没有可展示的行") && text.contains("当前导出范围没有这张图"));
        assert!(!text.contains("href="));
        Ok(())
    }
    #[test]
    fn reject_duplicate_sources_and_out_of_order_layouts() -> Result<()> {
        for entries in [
            vec![panel(1, 1, "term_cloud"), panel(2, 1, "term_cloud")],
            vec![panel(2, 1, "term_ranking")],
        ] {
            let layout = Sheet::json("report_panels", "并排", &entries)?;
            assert!(write(&mut vec![], &[layout], &[], &[]).is_err());
        }
        Ok(())
    }
}
