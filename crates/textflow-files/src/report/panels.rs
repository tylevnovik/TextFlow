//! A composition stores references to figure tables in the same run. A row
//! can place a chart the exporter already selected, never fetch a table, load
//! HTML or reference a path. Keep the archived chart geometry unchanged.
mod publication;
use super::{Sheet, SourcedChart, charts::Chart, escape};
use crate::figure::scene::{Alignment, Link};
use anyhow::{Context, Result, ensure};
pub use publication::{PanelComposition, PanelFigure};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Write};

#[derive(Debug, Serialize, Deserialize)]
pub struct ReportPanel {
    pub section: String,
    pub section_note: String,
    pub layout_columns: u8,
    #[serde(default = "ReportPanel::default_width")]
    pub page_width_mm: u16,
    pub panel: usize,
    pub panel_title: String,
    pub caption: String,
    pub source_key: String,
    pub source_rows: usize,
    pub source_sha256: String,
    pub method: String,
    pub scope: String,
    #[serde(default)]
    pub panel_axes: Link,
    #[serde(default)]
    pub common_legend: bool,
    #[serde(default)]
    pub comparison_basis: String,
    #[serde(default)]
    pub scale_summary: String,
}
impl ReportPanel {
    pub const MAX: usize = 8;
    pub const fn default_width() -> u16 {
        170
    }
    pub const COLUMNS: &[&str] = &[
        "section",
        "section_note",
        "layout_columns",
        "page_width_mm",
        "panel",
        "panel_title",
        "caption",
        "source_key",
        "source_rows",
        "source_sha256",
        "method",
        "scope",
        "panel_axes",
        "common_legend",
        "comparison_basis",
        "scale_summary",
    ];
    pub fn is_sheet(key: &str) -> bool {
        crate::split_result_key(key, |base| base == "report_panels").0 == "report_panels"
    }
}

fn validate(panels: &[ReportPanel]) -> Result<()> {
    ensure!(
        (1..=ReportPanel::MAX).contains(&panels.len()),
        "请连接 1 至 8 张图"
    );
    let mut seen = HashSet::new();
    let first = &panels[0];
    for (i, p) in panels.iter().enumerate() {
        ensure!(
            p.panel == i + 1
                && seen.insert(&p.source_key)
                && (1..=3).contains(&p.layout_columns)
                && p.layout_columns == first.layout_columns
                && (60..=210).contains(&p.page_width_mm)
                && p.page_width_mm == first.page_width_mm
                && p.section == first.section
                && p.section_note == first.section_note
                && p.panel_axes == first.panel_axes
                && p.common_legend == first.common_legend
                && p.scale_summary == first.scale_summary
                && p.comparison_basis == first.comparison_basis,
            "请核对组合报告的面板顺序、来源和共用设置"
        );
    }
    Ok(())
}

fn source_data<'a>(
    p: &ReportPanel,
    chart: &'a Chart,
) -> Result<&'a crate::figure::scene::PanelData> {
    let data = chart
        .axis_data
        .as_deref()
        .context("未保留共用坐标或图例所需的图元")?;
    data.check(p.source_rows, &p.source_sha256)
        .with_context(|| format!("图表「{}」", p.panel_title))?;
    Ok(data)
}
pub(super) fn write(
    file: &mut impl Write,
    sheets: &[Sheet<'_>],
    charts: &[SourcedChart],
) -> Result<()> {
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
        let panels = (0..table.count)
            .map(|i| -> Result<ReportPanel> {
                serde_json::from_value(table.row(i)?.into_owned()).context("组合报告缺少面板说明")
            })
            .collect::<Result<Vec<_>>>()?;
        validate(&panels)?;
        let first = &panels[0];
        let mut alignment = Alignment::new(first.panel_axes, first.common_legend);
        let sources = panels
            .iter()
            .map(|p| {
                let source = charts
                    .iter()
                    .enumerate()
                    .find(|(_, c)| c.source_key == p.source_key);
                (p, source)
            })
            .collect::<Vec<_>>();
        let present = sources.iter().all(|(_, chart)| chart.is_some());
        if present && alignment.enabled() {
            for (p, source) in &sources {
                let (_, item) = source.context("缺少面板来源")?;
                alignment.add_panel(source_data(p, &item.chart)?)?;
            }
        }
        write!(
            file,
            r#"<h2>{}</h2><p class="section-note">{}</p>"#,
            escape(&first.section),
            escape(&first.section_note)
        )?;
        if alignment.enabled() {
            if present {
                let desc = alignment.summary()?;
                ensure!(
                    desc == first.scale_summary,
                    "面板的共用刻度与当次记录不一致"
                );
                write!(
                    file,
                    r#"<p class="shared-scale">{}</p><p class="section-note">{}</p>{}"#,
                    escape(&desc),
                    escape(&first.comparison_basis),
                    alignment.legend_html()?
                )?;
            } else {
                write!(
                    file,
                    r#"<p class="panel-missing">当前范围未包含本节的全部图表。未绘制共用坐标或图例。</p>"#
                )?;
                continue;
            }
        }
        write!(
            file,
            r#"<div class="plots panels cols-{}">"#,
            first.layout_columns
        )?;
        for (p, source) in sources {
            write!(
                file,
                r#"<figure><figcaption><span class="panel-number">图 {:02}</span><strong>{}</strong></figcaption>"#,
                p.panel,
                escape(&p.method)
            )?;
            if let Some((idx, item)) = source {
                placed.insert(idx);
                if alignment.enabled() {
                    let (chart, _) = alignment.draw(source_data(p, &item.chart)?)?;
                    write!(file, "{}", chart.embedded())?;
                } else {
                    write!(file, "{}", item.chart.embedded())?;
                }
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
        for (i, item) in charts.iter().enumerate() {
            if !placed.contains(&i) {
                write!(file, "<figure>{}</figure>", item.chart.embedded())?;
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
        write(&mut bytes, &[layout], &[])?;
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
            assert!(write(&mut vec![], &[layout], &[]).is_err());
        }
        Ok(())
    }
}
