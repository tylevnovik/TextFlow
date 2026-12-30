pub mod figure;
mod keywords;
mod matrix;
mod semantic;
use crate::{ChartOptions, ExportOptions, Formats, Sheet, value_text};
use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{Arc, OnceLock},
};

const PALETTE: [&str; 8] = [
    "#1369DB", "#00867D", "#7351CC", "#DC7B18", "#CC4B62", "#1894BA", "#7B9943", "#B056BA",
];

pub(crate) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if !c.is_control() || matches!(c, '\n' | '\t' | '\r') => out.push(c),
            _ => (),
        }
    }
    out
}
pub(crate) fn clip(s: &str, n: usize) -> String {
    let mut part = s.chars();
    let mut out = part.by_ref().take(n).collect::<String>();
    if part.next().is_some() {
        out.push('…');
    }
    out
}

#[derive(Clone)]
pub(crate) struct Chart {
    pub key: String,
    pub svg: String,
    pub width_mm: u16,
    // Only needed for simultaneous PNG and HTML. A separate PNG may show
    // individual document labels beyond the HTML table preview.
    html_svg: Option<String>,
}

impl Chart {
    pub(crate) fn embedded(&self) -> &str {
        self.html_svg.as_deref().unwrap_or(&self.svg)
    }
}

fn frame(title: &str, subtitle: &str, body: &str) -> String {
    format!(
        r##"<svg width="1200" height="740" viewBox="0 0 1200 740" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="{title}">
<rect width="1200" height="740" fill="#ffffff" rx="20"/>
<g font-family="Microsoft YaHei UI,Microsoft YaHei,PingFang SC,Noto Sans CJK SC,SimHei,Arial,sans-serif" fill="#162840">
<rect x="45" y="45" width="7" height="48" rx="3" fill="#0870df"/>
<text x="71" y="82" font-size="36" font-weight="700">{title}</text>
<text x="1150" y="77" text-anchor="end" font-size="22" fill="#526A86">{subtitle}</text>
<path d="M45 121H1155M45 666H1155" stroke="#DDE6F4" stroke-width="2"/>
{body}
<text x="46" y="710" font-size="18" fill="#5B7190">TextFlow Studio</text>
</g></svg>"##
    )
}

fn ranking(title: &str, unit: &str, items: &[(String, u64)], color: &str, top_n: usize) -> String {
    bars(title, unit, &items[..items.len().min(top_n)], color, false)
}

fn bars(title: &str, unit: &str, items: &[(String, u64)], color: &str, scores: bool) -> String {
    let max = items.iter().map(|x| x.1).max().unwrap_or(1).max(1);
    let mut body = String::new();
    let advance = |c: char| match c {
        ' ' | '.' | ',' | '/' | 'i' | 'l' => 8,
        'a'..='z' | '0'..='9' => 14,
        _ => 22,
    };
    let label_width = items
        .iter()
        .map(|(name, _)| name.chars().map(advance).sum::<usize>())
        .max()
        .unwrap_or(0)
        .clamp(183, 455);
    let x = 120 + label_width;
    let track = if scores { 1020 - x } else { 1041 - x };
    let count = items.len().max(1);
    let step = (520 / count).min(108);
    let height = (step / 2).min(42);
    let top = -(height as i32) / 2;
    for (i, (name, n)) in items.iter().enumerate() {
        let y = 394 + step * i - step * (count - 1) / 2;
        let mut label = name.clone();
        if name.chars().map(advance).sum::<usize>() > label_width {
            let mut used = 22;
            label = name
                .chars()
                .take_while(|&c| {
                    used += advance(c);
                    used <= label_width
                })
                .collect();
            label.push('…');
        }
        let width = track as f64 * (*n as f64 / max as f64);
        let n = if scores {
            format!("{:.4}", *n as f64 / 1e6)
        } else {
            n.to_string()
        };
        let _ = write!(
            &mut body,
            r##"<g transform="translate(0,{y})"><title>{}</title>
<text x="45" y="8" font-size="18" fill="#6A7D92">{:02}</text>
<text x="90" y="8" font-size="21">{}</text>
<rect x="{x}" y="{top}" height="{height}" rx="6" width="{track}" fill="#EFF4FA"/>
<rect x="{x}" y="{top}" height="{height}" rx="6" width="{width:.2}" fill="{color}"/>
<text x="1154" y="8" font-size="21" text-anchor="end">{n}</text></g>"##,
            escape(&label),
            i + 1,
            escape(&label)
        );
    }
    frame(title, unit, &body)
}

fn scatter(sheet: &Sheet<'_>) -> Result<Option<String>> {
    let mut points = Vec::new();
    let mut groups = BTreeMap::<usize, usize>::new();
    let mut xbounds = (f64::MAX, f64::MIN);
    let mut ybounds = (f64::MAX, f64::MIN);
    for i in 0..sheet.count {
        let r = sheet.row(i)?;
        let (Some(x), Some(y), Some(g)) =
            (r["x"].as_f64(), r["y"].as_f64(), r["cluster_id"].as_u64())
        else {
            continue;
        };
        xbounds = (xbounds.0.min(x), xbounds.1.max(x));
        ybounds = (ybounds.0.min(y), ybounds.1.max(y));
        *groups.entry(g as usize).or_default() += 1;
        points.push((x, y, g as usize));
    }
    if points.is_empty() {
        return Ok(None);
    }
    let mut body = String::new();
    for i in 0..6 {
        let _ = write!(
            body,
            r##"<path d="M45 {}H919" stroke="#E9EFF7" stroke-width="2"/>"##,
            153 + i * 96
        );
    }
    let map = |v, (min, max): (f64, f64)| -> f64 {
        if max > min {
            (v - min) / (max - min)
        } else {
            0.5
        }
    };
    let step = points.len().div_ceil(6000);
    let size = if points.len() < 150 { 9 } else { 5 };
    for &(x, y, g) in points.iter().step_by(step) {
        let _ = write!(
            body,
            r##"<circle cx="{:.2}" cy="{:.2}" r="{size}" fill="{}" fill-opacity=".76" stroke="#fff" stroke-width="1"/>"##,
            63. + 834. * map(x, xbounds),
            620. - 449. * map(y, ybounds),
            PALETTE[g % PALETTE.len()]
        );
    }
    for (i, (&g, &n)) in groups.iter().take(10).enumerate() {
        let y = 170 + 46 * i;
        let _ = write!(
            body,
            r##"<circle cx="974" cy="{y}" r="8" fill="{}"/><text x="995" y="{}" font-size="19">组 {g}</text>
<text x="1150" y="{}" text-anchor="end" font-size="19" fill="#526A86">{n} 篇</text>"##,
            PALETTE[g % PALETTE.len()],
            y + 6,
            y + 6
        );
    }
    let extra = if groups.len() > 10 {
        " · 图例显示前 10 组"
    } else {
        ""
    };
    let sample = if step > 1 { " · 散点抽样" } else { "" };
    Ok(Some(frame(
        "文档聚类",
        &format!("{} 篇 · {} 组{extra}{sample}", points.len(), groups.len()),
        &body,
    )))
}

#[cfg(test)]
pub(crate) fn build(
    sheets: &[Sheet<'_>],
    cache: Option<&crate::ExportCache>,
) -> Result<Vec<Chart>> {
    configured(sheets, cache, ChartOptions::default())
}

#[cfg(test)]
pub(crate) fn configured(
    sheets: &[Sheet<'_>],
    cache: Option<&crate::ExportCache>,
    options: ChartOptions,
) -> Result<Vec<Chart>> {
    configured_with_sources(
        sheets,
        cache,
        ExportOptions {
            charts: options,
            ..Default::default()
        },
        Formats {
            png: true,
            ..Default::default()
        },
        |_| {},
    )
}

/// Record the source key for each chart that actually rendered. Some
/// tables yield no chart and a keyword table can produce two images.
pub(crate) fn configured_with_sources(
    sheets: &[Sheet<'_>],
    cache: Option<&crate::ExportCache>,
    options: ExportOptions,
    formats: Formats,
    mut record: impl FnMut(&str),
) -> Result<Vec<Chart>> {
    let mut out = Vec::new();
    for s in sheets.iter().filter(|s| s.count > 0) {
        let (base, index) = s
            .key
            .rsplit_once("__")
            .filter(|(_, n)| !n.starts_with(['0', '+']) && n.parse::<usize>().is_ok_and(|i| i > 1))
            .map_or((s.key, None), |(base, n)| (base, Some(n)));
        let start = out.len();
        if base.starts_with("semantic_") || base.starts_with("research_") {
            let preview = (formats.html && options.include_charts).then_some(options.preview_rows);
            out.extend(semantic::render(
                s,
                base,
                options.charts.top_n,
                preview,
                formats.images(),
            )?);
        } else {
            render_sheet(s, base, &mut out, cache, options.charts)?;
        }
        for _ in &out[start..] {
            record(s.key);
        }
        if let Some(index) = index {
            let caption = if figure::scene::family(base).is_some() {
                format!("第 {index} 份")
            } else {
                escape(&clip(s.label, 42))
            };
            for chart in &mut out[start..] {
                chart.key.push_str("__");
                chart.key.push_str(index);
                for svg in std::iter::once(&mut chart.svg).chain(chart.html_svg.iter_mut()) {
                    // Never rewrite a user's title or a term named like the product.
                    let footer =
                        r##"<text x="46" y="710" font-size="18" fill="#5B7190">TextFlow Studio"##;
                    if let Some(i) = svg.rfind(footer) {
                        svg.insert_str(i + footer.len(), &format!(" · {caption}"));
                    }
                }
            }
        }
    }
    Ok(out)
}
fn mapped_chart(s: &Sheet<'_>, base: &str) -> Result<Option<Chart>> {
    mapped_scene(s, base, &mut Vec::new())
}
fn mapped_scene(s: &Sheet<'_>, base: &str, marks: &mut Vec<figure::Mark>) -> Result<Option<Chart>> {
    let first = s.row(0)?;
    let style = figure::Publication::terms(&first)?;
    let title = escape(&clip(
        first["view_title"].as_str().unwrap_or(s.label),
        style.cap(18),
    ));
    let palette: &[&str] = match first["palette"].as_str() {
        Some("earth") => &["#953f21", "#b06c20", "#7f4c53", "#606f38"],
        Some("ink") => &["#233752"],
        _ => &["#1553ad", "#12766a", "#3951a3", "#016b89"],
    };
    let cloud = base == "term_cloud";
    let mut items = vec![];
    for i in 0..s.count.min(if cloud { 160 } else { 16 }) {
        let row = s.row(i)?;
        if let (Some(term), Some(w)) = (row["term"].as_str(), row["weight"].as_f64())
            && w > 0.
            && w.is_finite()
        {
            items.push((term.to_string(), w, i));
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    items.sort_by(|a, b| b.1.total_cmp(&a.1));
    if cloud {
        let words = items
            .iter()
            .map(|(name, w, _)| (name.clone(), *w))
            .collect::<Vec<_>>();
        let chart = keywords::weighted_cloud(
            &words,
            &title,
            &format!("项已排入 · 候选 {} 项", items.len()),
            base,
            palette,
            marks,
            &style,
        )?;
        for mark in marks {
            mark.row = items[mark.row].2;
        }
        return Ok(chart);
    }
    let mut body = String::new();
    let step = (504 / items.len()).min(86);
    let peak = items[0].1;
    if style.rank_ascending {
        items.sort_by(|a, b| a.1.total_cmp(&b.1));
    }
    let (label_size, value_size) = (style.size(21), style.size(20));
    for (i, (term, w, row)) in items.iter().enumerate() {
        let y = 390 + step * i - step * (items.len() - 1) / 2;
        marks.push(figure::Mark {
            row: *row,
            x: 40.,
            y: y as f32 - 14.,
            w: 1110.,
            h: 28.,
        });
        let width = 560. * (w / peak);
        let color = palette[i % palette.len()];
        let number = if !style.rank_values {
            String::new()
        } else if w.to_string().len() > 12 {
            format!("{w:.5e}")
        } else {
            w.to_string()
        };
        let _ = write!(
            body,
            r##"<g transform="translate(0,{y})"><title>{} · {w}</title><text x="45" y="7" font-size="{label_size}">{}</text><rect x="365" y="-10" height="20" width="560" fill="#eaf0f6" rx="5"/><rect x="365" y="-10" height="20" width="{width:.2}" fill="{color}" rx="5"/><text x="1150" y="7" text-anchor="end" font-size="{value_size}">{number}</text></g>"##,
            escape(term),
            escape(&clip(term, style.cap(13)))
        );
    }
    Ok(Some(Chart {
        width_mm: style.figure_width_mm,
        key: base.into(),
        html_svg: None,
        svg: style.frame(
            &title,
            if style.rank_ascending {
                "所选项按权重升序"
            } else {
                "按权重降序"
            },
            &body,
        ),
    }))
}
fn render_sheet(
    s: &Sheet<'_>,
    base: &str,
    out: &mut Vec<Chart>,
    cache: Option<&crate::ExportCache>,
    options: ChartOptions,
) -> Result<()> {
    let top_n = options.top_n;
    if figure::scene::family(base).is_some() {
        anyhow::ensure!(s.count <= 4096, "单图超过 4096 个标记");
        let rows = (0..s.count)
            .map(|i| s.row(i).map(|v| v.into_owned()))
            .collect::<Result<Vec<_>>>()?;
        out.push(figure::scene::draw(base, &rows)?.0);
        return Ok(());
    }
    if matches!(base, "term_cloud" | "term_ranking") {
        if let Some(chart) = mapped_chart(s, base)? {
            out.push(chart);
        }
        return Ok(());
    }
    let (key, title, unit, field, metric, color) = match base {
        "keyword_result" => {
            keywords::projects(s, out, cache, options)?;
            return Ok(());
        }
        "institution_topic_cooccurrence" => {
            if let Some(chart) = matrix::heatmap(s)? {
                out.push(chart);
            }
            return Ok(());
        }
        "keyword_cluster_result" | "technology_classification_table" => {
            let (id, label, name, caption) = if base == "keyword_cluster_result" {
                (
                    "keyword_clusters",
                    "topic_label",
                    "关键词聚类",
                    "每组包含的关键词数",
                )
            } else {
                (
                    "technology_classes",
                    "technology_class",
                    "技术分类",
                    "每类包含的技术词数",
                )
            };
            let mut counts = BTreeMap::new();
            for i in 0..s.count {
                let r = s.row(i)?;
                let mut group = value_text(&r[label]);
                if base == "keyword_cluster_result" {
                    group = format!("{} · {}", value_text(&r["cluster_id"]), group);
                }
                *counts.entry(group).or_default() += 1;
            }
            let mut ranks = counts.into_iter().collect::<Vec<_>>();
            ranks.sort_by_key(|r| std::cmp::Reverse(r.1));
            out.push(Chart {
                width_mm: 0,
                html_svg: None,
                key: id.into(),
                svg: ranking(name, caption, &ranks, PALETTE[2], top_n),
            });
            return Ok(());
        }
        "frequency_table" => ("frequency", "高频词", "按词频降序 · 次", "term", "tf", 0),
        "cooccurrence_table" => (
            "cooccurrence",
            "高频共现词对",
            match s
                .chart_rows
                .clone()
                .next()
                .map(|i| s.row(i))
                .transpose()?
                .as_ref()
                .and_then(|row| row["count_unit"].as_str())
            {
                Some("document") => "同篇共现 · 篇",
                Some("sentence") => "同句共现 · 句",
                _ => "窗口内共现 · 次",
            },
            "term_a",
            "cooccurrence_count",
            1,
        ),
        "topic_summary_table" => (
            "topics",
            "主题分布",
            "按文档数降序 · 篇",
            "topic_label",
            "document_count",
            2,
        ),
        "clustering_result" => {
            if let Some(svg) = scatter(s)? {
                out.push(Chart {
                    width_mm: 0,
                    html_svg: None,
                    key: "clusters".into(),
                    svg,
                });
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    let mut records = Vec::with_capacity(top_n + 1);
    for i in s.chart_rows.clone() {
        let row = s.row(i)?;
        let Some(n) = row[metric].as_u64() else {
            continue;
        };
        let pos = records.partition_point(|(_, v)| *v >= n);
        if pos < top_n {
            let mut name = value_text(&row[field]);
            if base == "cooccurrence_table" {
                name = format!(
                    "{} · {}",
                    clip(&name, 9),
                    clip(&value_text(&row["term_b"]), 9)
                );
            }
            records.insert(pos, (name, n));
            records.truncate(top_n);
        }
    }
    if !records.is_empty() {
        out.push(Chart {
            width_mm: 0,
            html_svg: None,
            key: key.into(),
            svg: ranking(title, unit, &records, PALETTE[color], top_n),
        });
    }
    Ok(())
}

/// Overlap the one-time system font scan with upstream work, if an
/// export will need text shaping. No global Rayon pool is created here.
pub fn warm_fonts() {
    let _ = svg_options();
}

fn svg_options() -> usvg::Options<'static> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    usvg::Options {
        fontdb: FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                Arc::new(fonts)
            })
            .clone(),
        ..Default::default()
    }
}

fn dimensions(dpi: u32, width_mm: u16) -> (u32, u32) {
    if width_mm == 0 {
        let scale = dpi as f32 * 1.5 / 320.;
        return ((1200. * scale).ceil() as u32, (740. * scale).ceil() as u32);
    }
    let pixels = f64::from(dpi) * f64::from(width_mm) / 25.4;
    (
        pixels.round() as u32,
        (pixels * 740. / 1200.).round() as u32,
    )
}

/// The RGBA raster and an allowance for encoder and rendering scratch.
/// The vector tree and shared fonts depend on the actual chart.
pub fn png_workspace(dpi: u32) -> u64 {
    png_workspace_for(dpi, 0)
}

pub fn png_workspace_for(dpi: u32, width_mm: u16) -> u64 {
    let (width, height) = dimensions(dpi, width_mm);
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(8)
        .saturating_add(1 << 20)
}

pub(crate) fn png(chart: &Chart, path: &Path, dpi: u32) -> Result<()> {
    render_png(chart, File::create_new(path)?, dpi)
}

fn render_png(chart: &Chart, out: impl std::io::Write, dpi: u32) -> Result<()> {
    raster(chart, out, dpi, chart.width_mm)
}

/// Preview resolution stays constant across different print sizes.
fn preview_png(chart: &Chart, out: impl std::io::Write) -> Result<()> {
    raster(chart, out, 192, 0)
}

fn raster(chart: &Chart, out: impl std::io::Write, dpi: u32, width_mm: u16) -> Result<()> {
    anyhow::ensure!(
        (72..=1200).contains(&dpi) && (width_mm == 0 || (60..=210).contains(&width_mm)),
        "请检查图表尺寸或 DPI"
    );
    let tree = usvg::Tree::from_str(&chart.svg, &svg_options())?;
    let (width, height) = dimensions(dpi, width_mm);
    // usvg resolves millimetres to CSS pixels. Scale the resolved viewport
    // once, independent of the global installation's logical DPI.
    let transform = if chart.width_mm == 0 {
        let scale = dpi as f32 * 1.5 / 320.;
        tiny_skia::Transform::from_scale(scale, scale)
    } else {
        tiny_skia::Transform::from_scale(
            width as f32 / tree.size().width(),
            height as f32 / tree.size().height(),
        )
    };
    let mut pixels = tiny_skia::Pixmap::new(width, height).context("无法分配图表像素")?;
    pixels.fill(tiny_skia::Color::WHITE);
    resvg::render(&tree, transform, &mut pixels.as_mut());
    let pp_meter = (dpi as f64 / 0.0254).round() as u32;
    let mut out = BufWriter::new(out);
    let mut png = png::Encoder::new(&mut out, width, height);
    png.set_pixel_dims(Some(png::PixelDimensions {
        xppu: pp_meter,
        yppu: pp_meter,
        unit: png::Unit::Meter,
    }));
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.set_compression(png::Compression::Fast);
    let mut png = png.write_header()?;
    png.write_image_data(pixels.data())?;
    png.finish()?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}
