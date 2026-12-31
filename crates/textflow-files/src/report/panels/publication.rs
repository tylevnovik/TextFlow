//! Build an image from the same archived layout as the HTML section. The
//! caller supplies each source separately so an archive reader never needs
//! to materialize all the input tables or allow arbitrary source paths.
use super::{Alignment, Chart, ReportPanel, Sheet, SourcedChart, escape, source_data, validate};
use crate::{
    ExportCache, ExportOptions, Formats, OutputFile, Report,
    charts::{
        self,
        figure::{Screen, scene::is_mapped},
    },
    report::Available,
};
use anyhow::{Context, Result, ensure};
use std::{fmt::Write, path::Path, slice};

pub struct PanelComposition {
    key: String,
    panels: Vec<ReportPanel>,
    charts: Vec<Option<SourcedChart>>,
    alignment: Alignment,
}
pub struct PanelFigure(SourcedChart);

impl PanelComposition {
    pub fn new(layout: &Sheet<'_>) -> Result<Self> {
        ensure!(
            ReportPanel::is_sheet(layout.key) && (1..=ReportPanel::MAX).contains(&layout.count),
            "请选择一份含 1 至 8 张图的组合报告"
        );
        let panels = (0..layout.count)
            .map(|i| -> Result<ReportPanel> {
                serde_json::from_value(layout.row(i)?.into_owned()).context("组合报告缺少面板说明")
            })
            .collect::<Result<Vec<_>>>()?;
        validate(&panels)?;
        let first = &panels[0];
        let alignment = Alignment::new(first.panel_axes, first.common_legend);
        for p in &panels {
            let (kind, _) = crate::split_result_key(&p.source_key, is_mapped);
            ensure!(is_mapped(kind), "组合报告仅接受独立图表");
            ensure!(
                p.source_rows <= 4096
                    && p.section.chars().count() <= 160
                    && p.section_note.chars().count() <= 800
                    && p.caption.chars().count() <= 320
                    && p.method.chars().count() <= 2048
                    && p.comparison_basis.chars().count() <= 400,
                "第 {} 张图超出组合报告的行数或文字上限",
                p.panel
            );
        }
        Ok(Self {
            key: layout.key.into(),
            panels,
            charts: vec![],
            alignment,
        })
    }

    pub(crate) fn into_children(self) -> impl Iterator<Item = SourcedChart> {
        self.charts.into_iter().flatten()
    }
    pub fn next_source(&self) -> Option<&str> {
        self.panels
            .get(self.charts.len())
            .map(|p| p.source_key.as_str())
    }

    pub fn add(&mut self, sheet: &Sheet<'_>) -> Result<()> {
        let p = self
            .panels
            .get(self.charts.len())
            .context("组合图已收齐所有来源")?;
        ensure!(
            sheet.key == p.source_key && sheet.count == p.source_rows,
            "第 {} 张图的来源或行数与归档记录不符",
            p.panel
        );
        let digest = sheet
            .digest()?
            .iter()
            .fold(String::with_capacity(64), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            });
        ensure!(
            p.source_sha256 == digest,
            "第 {} 张图的来源内容校验失败，请检查运行记录",
            p.panel
        );
        if sheet.count == 0 {
            ensure!(!self.alignment.enabled(), "共用刻度或图例的图表不能为空");
            self.charts.push(None);
            return Ok(());
        }
        let mut charts = charts::render_charts(
            slice::from_ref(sheet),
            None,
            ExportOptions::default(),
            Formats {
                html: true,
                ..Default::default()
            },
        )?;
        ensure!(charts.len() == 1, "第 {} 张图未生成唯一图像", p.panel);
        let chart = charts.remove(0);
        if self.alignment.enabled() {
            self.alignment.add_panel(source_data(p, &chart.chart)?)?;
        }
        self.charts.push(Some(chart));
        Ok(())
    }

    pub fn finish(self) -> Result<PanelFigure> {
        self.render()
    }

    // The archive can render a page, then move its individual SVGs into
    // the HTML report without retaining a second copy of every child.
    pub(crate) fn render(&self) -> Result<PanelFigure> {
        ensure!(self.next_source().is_none(), "未取得组合报告所需的全部图表");
        let first = &self.panels[0];
        let scale = self.alignment.summary()?;
        ensure!(
            first.scale_summary == scale
                || (!self.alignment.enabled() && first.scale_summary.is_empty()),
            "共用标尺与归档记录不符，请核对来源"
        );
        let columns = usize::from(first.layout_columns).min(self.panels.len());
        let width = PAD * 2 + (W + GAP) * columns as u32 - GAP;
        let mut page = String::new();
        let mut y = PAD;
        let inner = width - PAD * 2;
        let headline = if first.section.is_empty() {
            "组合图"
        } else {
            &first.section
        };
        y = paragraph(&mut page, headline, PAD, y, inner, 44, INK, true);
        y = paragraph(
            &mut page,
            &first.section_note,
            PAD,
            y + 8,
            inner,
            26,
            QUIET,
            false,
        );
        if self.alignment.enabled() {
            y = paragraph(&mut page, &scale, PAD, y + 8, inner, 26, ACCENT, true);
            y = paragraph(
                &mut page,
                &first.comparison_basis,
                PAD,
                y,
                inner,
                25,
                QUIET,
                false,
            );
            let mut x = PAD;
            for (icon, label) in self.alignment.symbols()? {
                let size = text_width(label, 25).min(inner - 76) + 76;
                if x + size > width - PAD {
                    x = PAD;
                    y += 46;
                }
                write!(
                    page,
                    r#"<g transform="translate({x} {})">{icon}</g>"#,
                    y + 7
                )?;
                let next = paragraph(&mut page, label, x + 58, y, size - 58, 25, INK, false);
                if next > y + 46 {
                    x = PAD;
                    y = next;
                } else {
                    x += size + 25;
                }
            }
            if x != PAD {
                y += 46;
            }
        }
        y += 22;
        for group in self.panels.chunks(columns) {
            let mut top = y;
            for (col, p) in group.iter().enumerate() {
                let x = PAD + (W + GAP) * col as u32;
                write!(
                    page,
                    r##"<path d="M{x} {y}h{W}" stroke="#bdcde0" stroke-width="2"/><text x="{x}" y="{}" font-weight="700" font-size="26" fill="{ACCENT}">图 {:02}</text>"##,
                    y + 42,
                    p.panel
                )?;
                top = top.max(
                    paragraph(
                        &mut page,
                        &p.method,
                        x + 110,
                        y + 15,
                        W - 110,
                        26,
                        INK,
                        true,
                    ) + 12,
                );
            }
            let mut bottom = top + H + 8;
            for (col, p) in group.iter().enumerate() {
                let x = PAD + (W + GAP) * col as u32;
                if let Some(SourcedChart { chart, .. }) = self.charts[p.panel - 1].as_ref() {
                    let aligned;
                    let child = if self.alignment.enabled() {
                        aligned = self.alignment.draw(source_data(p, chart)?)?.0;
                        &aligned
                    } else {
                        chart
                    };
                    child_svg(&mut page, child, x, top, p.panel)?;
                } else {
                    paragraph(
                        &mut page,
                        "来源图表没有可展示的行。",
                        x + 45,
                        top + 330,
                        W - 90,
                        28,
                        QUIET,
                        false,
                    );
                }
                bottom = bottom.max(paragraph(
                    &mut page,
                    &p.caption,
                    x + 15,
                    top + H + 8,
                    W - 30,
                    25,
                    INK,
                    false,
                ));
            }
            y = bottom + GAP;
        }
        let height = y + PAD - GAP;
        let mm = first.page_width_mm;
        let mm_h = f64::from(mm) * f64::from(height) / f64::from(width);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{mm}mm" height="{mm_h:.6}mm" viewBox="0 0 {width} {height}" role="img" aria-label="{}"><rect width="{width}" height="{height}" fill="#fff"/><g font-family="Microsoft YaHei UI,Microsoft YaHei,PingFang SC,Noto Sans CJK SC,SimHei,Arial,sans-serif">{page}</g></svg>"##,
            escape(headline)
        );
        Ok(PanelFigure(SourcedChart {
            source_key: self.key.clone(),
            chart: Chart {
                key: self.key.clone(),
                svg,
                width_mm: mm,
                html_svg: None,
                axis_data: None,
                page: Some((width, height)),
            },
        }))
    }
}

const W: u32 = 1200;
const H: u32 = 740;
const GAP: u32 = 44;
const PAD: u32 = 52;
const INK: &str = "#142D4E";
const QUIET: &str = "#48617B";
const ACCENT: &str = "#185FAD";

fn child_svg(page: &mut String, chart: &Chart, x: u32, y: u32, i: usize) -> Result<()> {
    // Only internally generated SVG is embedded. Drop its stand-alone print
    // width, keep its view box and scope the heatmap hatch to this panel.
    let (attrs, body) = chart.svg.split_once('>').context("缺少图表画布")?;
    ensure!(
        attrs.starts_with("<svg ") && attrs.contains(r#"viewBox="0 0 1200 740""#),
        "子图画布尺寸不符"
    );
    let body = body
        .replace(
            r#"<pattern id="absent""#,
            &format!(r#"<pattern id="absent-{i}""#),
        )
        .replace(
            r#"fill="url(#absent)""#,
            &format!(r#"fill="url(#absent-{i})""#),
        );
    write!(
        page,
        r#"<svg x="{x}" y="{y}" width="{W}" height="{H}" viewBox="0 0 1200 740">{body}"#
    )?;
    Ok(())
}
fn advance(c: char, size: u32) -> u32 {
    if c.is_ascii() && !matches!(c, 'M' | 'W' | '@' | '%' | '&' | '#' | 'm') {
        (size * 3).div_ceil(4)
    } else {
        size + 1
    }
}
fn text_width(s: &str, size: u32) -> u32 {
    s.chars().map(|c| advance(c, size)).sum()
}
#[allow(clippy::too_many_arguments)]
fn paragraph(
    page: &mut String,
    s: &str,
    x: u32,
    mut y: u32,
    width: u32,
    size: u32,
    color: &str,
    bold: bool,
) -> u32 {
    if s.trim().is_empty() {
        return y;
    }
    let weight = if bold { 700 } else { 400 };
    // A pasted list can have hundreds of manual line breaks. Reflow the
    // text to the actual column width without reserving a line per break.
    let segment = s.split_whitespace().collect::<Vec<_>>().join(" ");
    {
        let mut line = String::new();
        let mut used = 0;
        let mut flush = |line: &str| {
            let _ = write!(
                page,
                r#"<text x="{x}" y="{}" fill="{color}" font-size="{size}" font-weight="{weight}">{}</text>"#,
                y + size,
                escape(line)
            );
            y += size * 3 / 2;
        };
        for c in segment.chars() {
            let n = advance(c, size);
            if used + n > width && !line.is_empty() {
                flush(&line);
                line.clear();
                used = 0;
            }
            line.push(c);
            used += n;
        }
        flush(&line);
    }
    y
}

impl PanelFigure {
    pub(crate) fn into_chart(self) -> SourcedChart {
        self.0
    }
    pub fn svg(&self) -> &str {
        &self.0.chart.svg
    }
    pub fn screen(&self) -> Result<Screen> {
        // Keep very tall pages within a 12 MP worker allocation.
        let mut density = 256;
        while density > 72 && self.0.chart.workspace_preview(density) > 97 << 20 {
            density = (density * 3 / 4).max(72);
        }
        let pixmap = charts::rasterize(&self.0.chart, density, 0)?;
        Ok(Screen {
            width: pixmap.width(),
            height: pixmap.height(),
            rgba: pixmap.take(),
            marks: vec![],
        })
    }
    pub fn save(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        cache: Option<&ExportCache>,
        available: &Available<'_>,
        check: &(dyn Fn() -> Result<()> + Sync),
    ) -> Result<(Vec<OutputFile>, usize)> {
        ensure!(
            formats.images() && !formats.csv && !formats.xlsx && !formats.html,
            "组合图可保存为 PNG 或 SVG"
        );
        let charts = slice::from_ref(&self.0);
        let (mut paths, mut hits) = if formats.svg {
            Report::svg_files(dir, charts, cache, check)?
        } else {
            (vec![], 0)
        };
        if formats.png {
            let (png, n) = Report::png_files(dir, charts, dpi, cache, None, available, check)?;
            paths.extend(png);
            hits += n;
        }
        Ok((paths, hits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn sample() -> Vec<Value> {
        vec![
            json!({"term":"A < B", "weight":29, "view_title":"一幅图","view_spec":"{}","palette":"ocean"}),
        ]
    }
    fn setup(cols: u8, n: usize) -> Result<Vec<Value>> {
        let data = sample();
        let digest = Sheet::json("term_ranking", "排行", &data)?.digest()?;
        let hex = digest
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>();
        Ok((1..=n)
            .map(|i| {
                json!({
                    "section":"标题 <&>","section_note":"核对\n图例","panel":i,"panel_title":"图一",
                    "layout_columns":cols,"page_width_mm":210,"caption":"<script>alert(1)</script>",
                    "source_key":if i==1{"term_ranking".into()}else{format!("term_ranking__{i}")},
                    "source_rows":1,"source_sha256":hex,"scope":"历史快照",
                    "method":if i==2{"多行方法说明".repeat(16)}else{"次数".into()}
                })
            })
            .collect())
    }
    fn build(rows: &[Value]) -> Result<PanelFigure> {
        let sheet = Sheet::json("report_panels__4", "图组", rows)?;
        let mut page = PanelComposition::new(&sheet)?;
        let data = sample();
        for p in rows {
            page.add(&Sheet::json(
                p["source_key"].as_str().unwrap(),
                "排行",
                &data,
            )?)?;
        }
        page.finish()
    }
    #[test]
    fn pages_hold_their_shape_and_refuse_oversized_rasters_before_allocation() -> Result<()> {
        let sheet = build(&setup(3, 8)?)?;
        let svg = sheet.svg();
        assert_eq!(svg.matches("<svg ").count(), 9);
        assert_eq!(svg.matches("&lt;script&gt;").count(), 8);
        assert!(svg.contains("标题 &lt;&amp;&gt;") && !svg.contains("<script>"));
        let pixels = sheet.screen()?;
        assert!(pixels.width > pixels.height && pixels.height > 800);
        let narrow = build(&setup(1, 8)?)?;
        assert!(narrow.0.chart.workspace(320) > sheet.0.chart.workspace(320) * 4);
        let dir = tempfile::tempdir()?;
        let formats = Formats {
            png: true,
            ..Default::default()
        };
        assert!(
            narrow
                .save(dir.path(), formats, 1200, None, &|| Ok(None), &|| Ok(()))
                .is_err()
        );
        assert!(!dir.path().join("report_panels__4.png").exists());
        let (files, _) = sheet.save(
            dir.path(),
            formats,
            144,
            None,
            &|| Ok(Some(sheet.0.chart.workspace(144))),
            &|| Ok(()),
        )?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].chart_table.as_deref(), Some("report_panels__4"));
        Ok(())
    }

    #[test]
    fn archive_embeds_unselected_children_but_only_publishes_requested_images() -> Result<()> {
        let panel_rows = setup(2, 2)?;
        let layout = Sheet::json("report_panels__4", "图组", &panel_rows)?;
        let data = sample();
        let first = Sheet::json("term_ranking", "图一", &data)?;
        let second = Sheet::json("term_ranking__2", "图二", &data)?;
        let mut page = PanelComposition::new(&layout)?;
        page.add(&first)?;
        page.add(&second)?;
        let report = Report {
            title: "归档图组",
            summary: vec![],
            notes: vec![],
            sheets: vec![],
        };
        let dir = tempfile::tempdir()?;
        let formats = Formats {
            svg: true,
            png: true,
            html: true,
            ..Default::default()
        };
        let mut archive = report.archive(dir.path(), formats, 96)?;
        archive.add(second)?;
        archive.add(layout)?;
        archive.add_page(page)?;
        let files = archive.finish_files(&|| Ok(()), &|| Ok(None))?;
        assert_eq!(files.len(), 5);
        for key in ["report_panels__4", "term_ranking__2"] {
            for ext in ["png", "svg"] {
                let path = dir.path().join(format!("{key}.{ext}"));
                assert!(
                    path.is_file()
                        && files
                            .iter()
                            .any(|file| file.path == path
                                && file.chart_table.as_deref() == Some(key))
                );
                assert!(!dir.path().join(format!("term_ranking.{ext}")).exists());
            }
        }
        let html = std::fs::read_to_string(dir.path().join("report.html"))?;
        assert_eq!(html.matches("<svg ").count(), 2);
        assert_eq!(html.matches("查看图表数据").count(), 1);
        assert!(!html.contains(r#"<p class="panel-missing">"#));
        Ok(())
    }
    #[test]
    fn never_resolve_path_keys_or_substitute_a_different_figure() -> Result<()> {
        let mut rows = setup(2, 2)?;
        for key in [
            "../report_panels",
            "report_panels__1",
            "report_panels__0",
            "report_panels__02",
            "report_panels__2/../leak",
        ] {
            assert!(PanelComposition::new(&Sheet::json(key, key, &rows)?).is_err());
        }
        let mut page = PanelComposition::new(&Sheet::json("report_panels", "组合图", &rows)?)?;
        let data = sample();
        assert!(
            page.add(&Sheet::json("term_ranking__2", "错序", &data)?)
                .is_err()
        );
        assert!(
            page.add(&Sheet::json(
                "term_ranking",
                "错值",
                &[json!({"weight":4})]
            )?)
            .is_err()
        );
        assert!(page.finish().is_err());
        rows[1]["source_key"] = "term_ranking__../2".into();
        assert!(build(&rows).is_err());
        Ok(())
    }
}
