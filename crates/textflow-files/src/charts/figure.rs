//! Save the exact marks chosen by the interactive chart. No re-ranking,
//! access to a live result table, file paths or user-supplied SVG fragments.
use super::{Chart, clip, escape, png};
pub mod publication;
pub mod scene;
use anyhow::{Result, ensure};
pub use publication::Publication;
use serde::{Deserialize, Serialize};
use std::{fmt::Write as _, fs, path::Path};

/// Hit targets are measured by the renderer, in the same 1200 × 740
/// coordinate system as the export. The row indexes the supplied slice.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    pub row: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub struct Preview {
    pub png: Vec<u8>,
    pub marks: Vec<Mark>,
}

/// An opaque, ready-to-paint preview. Do not round-trip a plotted image
/// through PNG and an asynchronous decoder after publishing its hit areas.
pub struct Screen {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub marks: Vec<Mark>,
}

pub fn screen(key: &str, rows: &[serde_json::Value]) -> Result<Screen> {
    let (chart, marks) = scene::draw(key, rows)?;
    let pixmap = super::rasterize(&chart, 192, 0)?;
    Ok(Screen {
        width: pixmap.width(),
        height: pixmap.height(),
        rgba: pixmap.take(),
        marks,
    })
}

pub fn term_preview(key: &str, rows: &[serde_json::Value]) -> Result<Vec<u8>> {
    Ok(term_scene(key, rows)?.png)
}
/// Render only the filtered, bounded chart rows. Use the same marks as PNG and HTML output.
pub fn term_scene(key: &str, rows: &[serde_json::Value]) -> Result<Preview> {
    let (chart, marks) = term_chart(key, rows)?;
    let mut bytes = Vec::new();
    super::preview_png(&chart, &mut bytes)?;
    Ok(Preview { png: bytes, marks })
}
#[derive(Default, Debug)]
pub struct LayoutStats {
    pub placed: usize,
    pub unmeasured: usize,
    pub no_room: usize,
}
/// Store every candidate's original position or the reason it was omitted.
/// An interactive subset never rearranges words or creates new placements.
pub fn mark_term_layout(key: &str, rows: &mut [serde_json::Value]) -> Result<LayoutStats> {
    let mut stats = LayoutStats::default();
    if rows.is_empty() {
        return Ok(stats);
    }
    let mut saved = vec![];
    let (_, marks) = term_chart_inner(key, rows, Some(&mut saved))?;
    if key == "term_cloud" {
        ensure!(saved.len() == rows.len(), "未取得完整的词云排版记录");
        for (i, rank, glyph) in saved {
            match glyph {
                super::keywords::Glyph::Placed { .. } => {}
                super::keywords::Glyph::Unmeasured => stats.unmeasured += 1,
                super::keywords::Glyph::NoRoom => stats.no_room += 1,
            }
            rows[i]["layout_status"] = glyph.status().into();
            rows[i]["cloud_layout"] = serde_json::to_string(&(rank, glyph))?.into();
        }
    } else {
        for m in &marks {
            rows[m.row]["layout_status"] = "已排入".into();
        }
    }
    stats.placed = marks.len();
    Ok(stats)
}
fn term_chart(key: &str, rows: &[serde_json::Value]) -> Result<(Chart, Vec<Mark>)> {
    term_chart_inner(key, rows, None)
}
fn term_chart_inner(
    key: &str,
    rows: &[serde_json::Value],
    capture: Option<&mut Vec<(usize, usize, super::keywords::Glyph)>>,
) -> Result<(Chart, Vec<Mark>)> {
    let max = if key == "term_cloud" { 160 } else { 16 };
    ensure!(
        matches!(key, "term_cloud" | "term_ranking") && !rows.is_empty() && rows.len() <= max,
        "没有可绘制的词项或超出上限"
    );
    ensure!(
        rows.iter().all(|r| ["view_spec", "view_title", "palette"]
            .into_iter()
            .all(|k| rows[0][k] == r[k])
            && r["term"].as_str().is_some_and(|t| !t.trim().is_empty())
            && r["weight"]
                .as_f64()
                .is_some_and(|w| w.is_finite() && w > 0.)),
        "图表规格或词项权重已失效"
    );
    let sheet = crate::Sheet::json(key, "词项与权重", rows)?;
    let mut marks = Vec::new();
    let chart = super::mapped_scene(&sheet, key, &mut marks, capture)?
        .ok_or_else(|| anyhow::anyhow!("没有正权重的词项"))?;
    Ok((chart, marks))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct View {
    pub key: String,
    pub title: String,
    pub query: String,
    /// Classification results filtered to model decisions awaiting review.
    #[serde(default)]
    pub pending_only: bool,
    pub sort: Option<(String, bool)>,
    pub sort_label: String,
    pub visible: usize,
    pub loaded: usize,
    pub total: usize,
    pub rank_limit: Option<usize>,
    /// Zero-based row index in the source table, independent of display order.
    pub selected: usize,
    /// Additional highlighted rows, in source order. The scope is still the
    /// complete filtered figure, distinct from a saved subset of evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub highlighted: Vec<usize>,
    pub selection: String,
    pub plot: Plot,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Plot {
    Mapped {
        indices: Vec<usize>,
        rows: Vec<serde_json::Value>,
    },
    Network(Network),
    Bars {
        bars: Vec<Bar>,
        vertical: bool,
        metric: String,
    },
    Scatter {
        points: Vec<Point>,
        legend: Vec<Group>,
        groups: usize,
        step: usize,
    },
    Pair {
        a: Document,
        b: Document,
        method: String,
        score: f64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Network {
    pub center: String,
    pub identity: String,
    pub metric: String,
    pub order: String,
    pub limit: usize,
    pub total: usize,
    pub links: Vec<Connection>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Connection {
    pub name: String,
    pub identity: String,
    pub quantity: String,
    pub value: f64,
    pub tooltip: String,
    pub strength: f32,
    pub index: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Bar {
    pub name: String,
    pub value: f64,
    pub quantity: String,
    pub index: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub plot_x: f32,
    pub plot_y: f32,
    pub group: String,
    pub color: u32,
    pub label: String,
    pub index: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub color: u32,
    pub count: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub institution: String,
    pub year: String,
}

fn label(value: &str, chars: usize) -> String {
    // SVG folds runs of spaces. Keep those spaces out of the truncation
    // budget so legends and filter labels do not disappear prematurely.
    escape(&clip(
        &value.split_whitespace().collect::<Vec<_>>().join(" "),
        chars,
    ))
}

fn network(svg: &mut String, n: &Network) -> Result<String> {
    let len = n.links.len();
    ensure!(
        (1..=10).contains(&len) && len <= n.total && len <= n.limit && !n.identity.is_empty(),
        "网络中心或显示范围无效"
    );
    let mut nodes = String::new();
    for (i, edge) in n.links.iter().enumerate() {
        let left = i % 2 == 0;
        let count = if left { len.div_ceil(2) } else { len / 2 };
        let y = 156. + (i / 2) as f32 * 416. / count as f32 + 208. / count as f32;
        let (x, end) = if left { (44, 378) } else { (822, 822) };
        let w = 1.8 + 7. * edge.strength.clamp(0., 1.);
        let opacity = 0.36 + 0.6 * edge.strength.clamp(0., 1.);
        writeln!(
            svg,
            r##"<path d="M600 364 C{bend} 364 {bend} {y} {end} {y}" stroke="#008779" fill="none" stroke-width="{w}" opacity="{opacity}"/>"##,
            bend = if left { 442 } else { 758 }
        )?;
        // SVG is often shared as a standalone image. Keep the full interactive
        // tooltip and identifiers in the explicitly exported JSON snapshot.
        writeln!(
            nodes,
            r##"<g transform="translate({x},{y})"><title>{0} · {1}</title>
<rect y="-30" width="334" height="60" rx="14" fill="#F1F7FC" stroke="#DAE6F1"/>
<text x="16" y="8" font-size="21">{0}</text>
<text x="318" y="8" text-anchor="end" font-size="20" font-weight="700" fill="#007768">{1}</text></g>"##,
            label(&edge.name, if edge.quantity.len() > 7 { 8 } else { 10 }),
            label(&edge.quantity, 11)
        )?;
    }
    svg.push_str(&nodes);
    writeln!(
        svg,
        r##"<g><title>{0}</title><rect x="461" y="325" width="278" height="78" rx="39" fill="#135FD0"/>
<text x="600" y="373" font-size="24" text-anchor="middle" font-weight="700" fill="white">{0}</text></g>"##,
        label(&n.center, 9)
    )?;
    Ok(format!(
        "{} · {} · {} / {} 条关系 · 线越粗，数值越大",
        n.metric, n.order, len, n.total
    ))
}

fn bars(svg: &mut String, list: &[Bar], vertical: bool, selected: usize) -> Result<()> {
    ensure!(
        !list.is_empty() && list.len() <= if vertical { 160 } else { 12 },
        "图条数量超出范围"
    );
    let hi = list.iter().map(|v| v.value).fold(0., f64::max);
    let lo = list.iter().map(|v| v.value).fold(0., f64::min);
    if vertical {
        let step = 1096. / list.len() as f64;
        let w = (step * 0.62).min(72.);
        let every = list.len().div_ceil(17);
        writeln!(
            svg,
            r##"<path d="M52 535H1148" stroke="#DCE6F0" stroke-width="2"/>"##
        )?;
        for (i, b) in list.iter().enumerate() {
            let cx = 52. + (i as f64 + 0.5) * step;
            let height = if hi > 0. { 352. * b.value / hi } else { 0. };
            let y = 535. - height;
            let color = if b.index == selected {
                "#145ED0"
            } else {
                "#74B3E4"
            };
            writeln!(
                svg,
                r#"<rect x="{}" y="{y}" width="{w}" height="{height}" rx="4" fill="{color}"><title>{} · {}</title></rect>"#,
                cx - w / 2.,
                label(&b.name, 5),
                label(&b.quantity, 6)
            )?;
            if i % every == 0 {
                writeln!(
                    svg,
                    r#"<text x="{cx}" y="567" text-anchor="middle" font-size="18">{}</text><text x="{cx}" y="{}" text-anchor="middle" font-size="18">{}</text>"#,
                    label(&b.name, 5),
                    y - 9.,
                    label(&b.quantity, 6)
                )?;
            }
        }
    } else {
        let pos = |n: f64| {
            if hi > lo {
                398. + 602. * (n - lo) / (hi - lo)
            } else {
                398.
            }
        };
        let zero = pos(0.);
        let step = 407. / list.len() as f64;
        for (i, b) in list.iter().enumerate() {
            let y = 161. + (i as f64 + 0.5) * step;
            let color = if b.value < 0. {
                "#B83B57"
            } else if b.index == selected {
                "#145ED0"
            } else {
                "#008779"
            };
            let value = pos(b.value);
            writeln!(
                svg,
                r##"<g transform="translate(0,{y})"><title>{} · {}</title>
<text x="48" y="7" fill="#68839F" font-size="18">{:02}</text><text x="92" y="7" font-size="20">{}</text>
<rect x="398" width="602" y="-8" height="16" rx="6" fill="#EBF1F7"/>
<rect x="{}" y="-8" width="{}" height="16" rx="6" fill="{color}"/>
<path d="M{zero} -14V14" stroke="#72869C" stroke-width="1.3"/>
<text x="1154" y="7" text-anchor="end" font-size="20" font-weight="700" fill="{color}">{}</text></g>"##,
                label(&b.name, 13),
                label(&b.quantity, 11),
                i + 1,
                label(&b.name, 13),
                zero.min(value),
                (value - zero).abs(),
                label(&b.quantity, 11)
            )?;
        }
    }
    Ok(())
}

fn scatter(
    svg: &mut String,
    points: &[Point],
    legend: &[Group],
    groups: usize,
    selected: usize,
) -> Result<()> {
    ensure!(
        !points.is_empty() && points.len() <= 1401 && legend.len() <= 8 && groups >= legend.len(),
        "散点或分组数量超出范围"
    );
    for i in 0..=4 {
        let x = 65 + i * 204;
        let y = 181 + i * 95;
        writeln!(
            svg,
            r##"<path d="M{x} 181V561M65 {y}H881" stroke="#DFE8F2"/>"##
        )?;
    }
    for point in points {
        let x = 65. + point.plot_x.clamp(0., 1.) * 816.;
        let y = 181. + point.plot_y.clamp(0., 1.) * 380.;
        let chosen = point.index == selected;
        writeln!(
            svg,
            r##"<circle cx="{x}" cy="{y}" r="{}" stroke="{}" stroke-width="2" fill="#{:06X}" opacity="{}"><title>原表第 {} 行 · X {:.4} · Y {:.4}</title></circle>"##,
            if chosen {
                11
            } else if points.len() > 180 {
                5
            } else {
                8
            },
            if chosen { "#143D65" } else { "white" },
            point.color & 0xffffff,
            if chosen { 1. } else { 0.8 },
            point.index.saturating_add(1),
            point.x,
            point.y
        )?;
    }
    for (i, g) in legend.iter().enumerate() {
        let y = 203 + 41 * i;
        writeln!(
            svg,
            r##"<g transform="translate(920,{y})"><circle r="8" fill="#{:06X}"/><text x="20" y="7" font-size="19">{}</text><text x="230" y="7" text-anchor="end" font-size="19">{}</text></g>"##,
            g.color & 0xffffff,
            label(&g.name, 8),
            g.count
        )?;
    }
    if groups > legend.len() {
        writeln!(
            svg,
            r##"<text x="920" y="547" font-size="18" fill="#5B7190">另有 {} 组</text>"##,
            groups - legend.len()
        )?;
    }
    Ok(())
}

fn pair(svg: &mut String, a: &Document, b: &Document, method: &str, score: f64) -> Result<()> {
    for (doc, x, name, color) in [(a, 44, "A", "#145ED0"), (b, 770, "B", "#007768")] {
        writeln!(
            svg,
            r##"<g transform="translate({x},210)"><rect width="386" height="310" rx="18" fill="#F0F6FC"/>
<text x="24" y="54" font-size="21" fill="{color}">文档 {name} · {}</text>"##,
            label(&doc.id, 11)
        )?;
        for i in 0..3 {
            let value = doc.title.chars().skip(i * 13).take(13).collect::<String>();
            writeln!(
                svg,
                r#"<text x="24" y="{}" font-size="24" font-weight="700">{}</text>"#,
                113 + i * 35,
                escape(&value)
            )?;
        }
        writeln!(
            svg,
            r##"<text x="24" y="247" font-size="19" fill="#526A86">{}</text>
<text x="24" y="277" font-size="19" fill="#526A86">{}</text></g>"##,
            label(&doc.institution, 16),
            label(&doc.year, 12)
        )?;
    }
    writeln!(
        svg,
        r##"<text x="600" y="341" font-size="38" font-weight="700" text-anchor="middle">{:.2}%</text>
<rect x="475" y="368" width="250" height="9" rx="4" fill="#DFE8F2"/>
<rect x="475" y="368" width="{}" height="9" rx="4" fill="#007768"/>
<text x="600" y="427" font-size="20" text-anchor="middle">{}</text>"##,
        score * 100.,
        score.clamp(0., 1.) * 250.,
        label(method, 14)
    )?;
    Ok(())
}

/// Read the physical page of a bounded published figure without shaping
/// its text or allocating an image. Other result tables have no page.
pub fn page_width(row: &serde_json::Value) -> u16 {
    row["view_spec"]
        .as_str()
        .filter(|s| s.len() <= 8192)
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|spec| spec.get("publication").unwrap_or(&spec)["figure_width_mm"].as_u64())
        .filter(|w| (60..=210).contains(w))
        .unwrap_or_default() as u16
}

impl View {
    pub fn png_workspace(&self, dpi: u32) -> u64 {
        let mm = if let Plot::Mapped { rows, .. } = &self.plot {
            rows.first().map_or(0, page_width)
        } else {
            0
        };
        super::png_workspace_for(dpi, mm)
    }
    fn marked(&self, mut chart: Chart, marks: &[Mark], indices: &[usize]) -> Result<Chart> {
        if self.highlighted.is_empty() {
            return Ok(chart);
        }
        let mut selected = self
            .highlighted
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(selected.len() == self.highlighted.len(), "选集里有重复的行");
        let mut overlay = String::from(
            r##"<g aria-label="选集" stroke="#ae4900" stroke-width="3" fill="#ffb900" fill-opacity="0.15">"##,
        );
        for m in marks {
            if indices.get(m.row).is_some_and(|i| selected.remove(i)) {
                writeln!(
                    overlay,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" rx="3"/>"#,
                    m.x, m.y, m.w, m.h
                )?;
            }
        }
        ensure!(selected.is_empty(), "选集包含未显示的行，请刷新后重新选择");
        overlay.push_str("</g>");
        let end = chart
            .svg
            .rfind("</svg>")
            .ok_or_else(|| anyhow::anyhow!("图形未完成"))?;
        chart.svg.insert_str(end, &overlay);
        Ok(chart)
    }
    fn render(&self, project: &str, source: &str) -> Result<Chart> {
        ensure!(
            self.visible > 0
                && self.visible <= self.loaded
                && self.loaded <= self.total
                && self.selected < self.loaded,
            "图表范围已失效，请刷新结果后再保存"
        );
        ensure!(
            self.highlighted.is_empty() || matches!(self.plot, Plot::Mapped { .. }),
            "当前图不支持独立选集"
        );
        let mut body = String::new();
        let description = match &self.plot {
            Plot::Mapped { indices, rows } => {
                let key = self
                    .key
                    .rsplit_once("__")
                    .filter(|(_, n)| n.parse::<usize>().is_ok_and(|i| i > 1))
                    .map_or(self.key.as_str(), |(base, _)| base);
                ensure!(
                    indices.len() == rows.len()
                        && rows.len() == self.visible
                        && indices.iter().all(|&i| i < self.loaded)
                        && indices
                            .iter()
                            .collect::<std::collections::BTreeSet<_>>()
                            .len()
                            == rows.len(),
                    "图表范围或记录顺序已失效"
                );
                let (chart, marks) = scene::draw(key, rows)?;
                return self.marked(chart, &marks, indices);
            }
            Plot::Network(n) => network(&mut body, n)?,
            Plot::Bars {
                bars: list,
                vertical,
                metric,
            } => {
                bars(&mut body, list, *vertical, self.selected)?;
                format!("{metric}    ·    共 {} 项", list.len())
            }
            Plot::Scatter {
                points,
                legend,
                groups,
                step,
            } => {
                scatter(&mut body, points, legend, *groups, self.selected)?;
                if *step > 1 {
                    format!(
                        "每 {step} 项抽取一点，保留当前选中项    ·    显示 {} 点",
                        points.len()
                    )
                } else {
                    format!(
                        "显示 {} 点    ·    颜色区分组别，外圈标注选中项",
                        points.len()
                    )
                }
            }
            Plot::Pair {
                a,
                b,
                method,
                score,
            } => {
                pair(&mut body, a, b, method, *score)?;
                "同一条结果记录中的两篇文档".to_owned()
            }
        };
        let mut range = format!("筛选后 {} / {} 行", self.visible, self.total);
        if self.pending_only {
            range.push_str(" · 只看待确认");
        }
        if self.loaded < self.total {
            write!(range, " · 预览 {} 行", self.loaded)?;
        }
        if let Some(n) = self.rank_limit {
            write!(range, " · 仅前 {n} 项")?;
        }
        if !self.query.is_empty() {
            write!(range, " · 搜索「{}」", clip(&self.query, 14))?;
        }
        write!(range, " · 表格{}", clip(&self.sort_label, 12))?;
        Ok(Chart {
            key: self.key.clone(),
            html_svg: None,
            axis_data: None,
            page: None,
            width_mm: 0,
            svg: format!(
                r##"<svg width="1200" height="740" viewBox="0 0 1200 740" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="{}">
<rect width="1200" height="740" fill="#FFFFFF"/>
<g font-family="Microsoft YaHei UI,Microsoft YaHei,PingFang SC,Noto Sans CJK SC,SimHei,Arial,sans-serif" fill="#172D43">
<rect x="44" y="33" width="7" height="40" rx="3" fill="#145ED0"/>
<text x="69" y="65" font-size="32" font-weight="700">{}</text>
<text x="1154" y="63" text-anchor="end" fill="#496989" font-size="23">{}</text>
<text x="46" y="115" font-size="20" fill="#466580">{}</text>
<path d="M44 140H1156M44 638H1156" stroke="#DFE8F2" stroke-width="2"/>
{body}
<text x="46" y="614" font-size="19" fill="#365777">{}</text>
<text x="46" y="674" font-size="18" fill="#496989">{}</text>
<text x="46" y="711" font-size="17" fill="#56718C">{}</text>
<text x="1154" y="711" font-size="17" text-anchor="end" fill="#56718C">TextFlow Studio · 当前图</text>
</g></svg>"##,
                label(&self.title, 20),
                label(&self.title, 20),
                label(project, 16),
                label(&description, 51),
                label(&self.selection, 55),
                label(&range, 59),
                label(source, 80)
            ),
        })
    }

    /// Render once. Vector and raster files contain the same marks and labels.
    pub fn save(&self, stage: &Path, project: &str, source: &str) -> Result<()> {
        let chart = self.render(project, source)?;
        fs::write(stage.join("当前图.svg"), &chart.svg)?;
        png(&chart, &stage.join("当前图.png"), 320)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(plot: Plot) -> View {
        View {
            key: "cooccurrence_table".into(),
            title: "共现网络".into(),
            query: "数据".into(),
            pending_only: false,
            sort: Some(("cooccurrence_count".into(), true)),
            sort_label: "按共现次数降序".into(),
            visible: 58,
            loaded: 1342,
            total: 1342,
            rank_limit: None,
            selected: 1,
            highlighted: vec![],
            selection: "中心 · 数据".into(),
            plot,
        }
    }
    #[test]
    fn escaped_network_keeps_the_current_labels_and_has_a_valid_raster() -> Result<()> {
        let words = [
            "治理",
            "数据安全",
            "共享",
            "数据质量",
            "技术",
            "开放",
            "隐私",
            "<敏感>&",
        ];
        let links = words
            .iter()
            .enumerate()
            .map(|(i, &name)| Connection {
                name: name.into(),
                identity: name.into(),
                quantity: (32 - 3 * i).to_string(),
                value: (32 - 3 * i) as f64,
                tooltip: format!("仅限复核-提示 × {name}"),
                strength: 1. - i as f32 / 10.,
                index: i,
            })
            .collect();
        let chart = view(Plot::Network(Network {
            center: "数据".into(),
            identity: "仅限复核-编号".into(),
            metric: "共现窗口数".into(),
            order: "从高到低，同值按表格顺序".into(),
            limit: 8,
            total: 58,
            links,
        }));
        let dir = tempfile::tempdir()?;
        chart.save(
            dir.path(),
            "城市与知识流动",
            "run-01ab2cd · cooccurrence_table",
        )?;
        let svg = fs::read_to_string(dir.path().join("当前图.svg"))?;
        for part in [
            "城市与知识流动",
            "数据质量",
            "&lt;敏感&gt;&amp;",
            "8 / 58",
            "共现窗口数",
            "按共现次数降序",
            "run-01ab2cd",
            "线越粗，数值越大",
        ] {
            assert!(svg.contains(part), "{part}");
        }
        assert!(!svg.contains("<敏感>"));
        assert!(!svg.contains("仅限复核"));
        let snapshot = serde_json::to_string(&chart)?;
        assert!(snapshot.contains("仅限复核-提示") && snapshot.contains("仅限复核-编号"));
        let raster = fs::read(dir.path().join("当前图.png"))?;
        assert_eq!(&raster[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(raster[16..20].try_into()?), 1800);
        assert_eq!(u32::from_be_bytes(raster[20..24].try_into()?), 1110);
        Ok(())
    }
    #[test]
    fn scores_years_scatter_and_document_pairs_form_valid_svg() -> Result<()> {
        let bars = |vertical| Plot::Bars {
            bars: [1.5, 0., if vertical { 0.3 } else { -0.5 }]
                .into_iter()
                .enumerate()
                .map(|(i, v)| Bar {
                    name: (2000 + i).to_string(),
                    value: v,
                    quantity: v.to_string(),
                    index: i,
                })
                .collect(),
            vertical,
            metric: "得分".into(),
        };
        let point = Point {
            x: 2.,
            y: -1.,
            plot_x: 0.5,
            plot_y: 0.6,
            group: "第 1 组".into(),
            color: 0x1567cc,
            label: "仅限复核-文档甲".into(),
            index: 1,
        };
        let scatter = Plot::Scatter {
            points: vec![point],
            legend: vec![Group {
                name: "第 1 组".into(),
                count: 1,
                color: 0x1567cc,
            }],
            groups: 1,
            step: 1,
        };
        let doc = |id: &str| Document {
            id: id.into(),
            title: format!("文档 {id}"),
            institution: "图书馆".into(),
            year: "2028".into(),
        };
        let pair = Plot::Pair {
            a: doc("A"),
            b: doc("B"),
            method: "余弦相似度".into(),
            score: 0.233,
        };
        for chart in [bars(false), bars(true), scatter, pair] {
            let view = view(chart);
            let svg = view.render("项目 & <test>", "run-a")?.svg;
            if matches!(view.plot, Plot::Scatter { .. }) {
                assert!(svg.contains("原表第 2 行") && !svg.contains("仅限复核"));
                assert!(serde_json::to_string(&view)?.contains("仅限复核-文档甲"));
            }
            assert!(!svg.contains("<test>"));
            resvg::usvg::Tree::from_str(&svg, &super::super::svg_options())?;
        }
        Ok(())
    }
}
