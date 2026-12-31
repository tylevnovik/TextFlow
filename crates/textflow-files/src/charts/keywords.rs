//! Deterministic horizontal word cloud. Measure with the same fonts and
//! shaper used for the final PNG, then pack padded rectangles along a spiral.
use super::figure::{Publication, publication::Scaling};
use super::{Chart, PALETTE, Result, Sheet, clip, escape, ranking, svg_options};
use std::{cmp::Reverse, collections::BTreeMap, fmt::Write as _};

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Label {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Label {
    fn intersects(&self, b: &Self) -> bool {
        (self.x - b.x).abs() < (self.w + b.w) * 0.5 && (self.y - b.y).abs() < (self.h + b.h) * 0.5
    }
    fn place(&self, placed: &[Self], offset: f32, legend: bool) -> Option<Self> {
        for step in 0..1450 {
            let a = step as f32 * 0.195;
            let (s, c) = (a + offset).sin_cos();
            let x = 600. + c * a * 2.02;
            let y = if legend { 415. } else { 392. } + s * a;
            if x - self.w * 0.5 < 42.
                || x + self.w * 0.5 > 1158.
                || y - self.h * 0.5 < if legend { 174. } else { 128. }
                || y + self.h * 0.5 > 658.
            {
                continue;
            }
            let candidate = Self { x, y, ..*self };
            if !placed.iter().any(|p| p.intersects(&candidate)) {
                return Some(candidate);
            }
        }
        None
    }
}
pub(super) fn cloud(words: &[(String, f64)]) -> Result<Option<Chart>> {
    let words = words
        .iter()
        .enumerate()
        .map(|(i, (term, score))| Word {
            term,
            hint: term,
            score: *score,
            color: PALETTE[i % PALETTE.len()],
        })
        .collect::<Vec<_>>();
    let style = Publication::default();
    let saved = arrange(&words, &style, false)?;
    weighted_cloud(
        &words,
        &saved,
        ("关键词云", "个项目关键词  ·  按综合得分优先排布"),
        "keyword_wordcloud",
        "",
        &mut Vec::new(),
        &style,
    )
}
pub(super) struct Word<'a> {
    pub term: &'a str,
    pub hint: &'a str,
    pub score: f64,
    pub color: &'a str,
}
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Glyph {
    Unmeasured,
    NoRoom,
    Placed {
        #[serde(rename = "bounds")]
        box_: Label,
        x: f32,
        y: f32,
        size: f32,
    },
}
impl Glyph {
    pub(super) fn status(self) -> &'static str {
        match self {
            Self::Placed { .. } => "已排入",
            Self::NoRoom => "未排入，空间不足",
            Self::Unmeasured => "未排入，未取得字形尺寸",
        }
    }
}

/// Resolve font metrics and collisions once. Repainting (including an
/// archived subset) uses only the saved boxes and local text, never SVG input.
pub(super) fn arrange(words: &[Word<'_>], style: &Publication, legend: bool) -> Result<Vec<Glyph>> {
    let Some(peak) = words.first().map(|w| w.score) else {
        return Ok(vec![]);
    };
    let mut result = vec![Glyph::Unmeasured; words.len()];
    let mut metrics = String::new();
    let weight = style.cloud_weight();
    let rotation = if style.cloud_seed == 0 {
        0.
    } else {
        // Use all 32 seed bits without adding a PRNG dependency.
        let turn = style.cloud_seed.wrapping_mul(0x9e37_79b9);
        ((f64::from(turn) / 4294967296.) * std::f64::consts::TAU) as f32
    };
    for (i, Word { term, .. }) in words.iter().enumerate() {
        let _ = write!(
            metrics,
            r#"<text id="t{i}" font-size="48" font-weight="{weight}" x="60" y="200">{}</text>"#,
            escape(&clip(term, 36))
        );
    }
    let metrics_style = Publication {
        figure_width_mm: 0,
        ..style.clone()
    };
    let tree = resvg::usvg::Tree::from_str(&metrics_style.frame("", "", &metrics), &svg_options())?;
    let mut placed = vec![];
    for (i, Word { score, .. }) in words.iter().enumerate() {
        let Some(node) = tree.node_by_id(&format!("t{i}")) else {
            continue;
        };
        result[i] = Glyph::NoRoom;
        let bounds = node.abs_bounding_box();
        let w = bounds.width().max(1.);
        let h = bounds.height().max(1.);
        let relative = score / peak;
        let base = match style.cloud_scale {
            Scaling::Balanced => relative.sqrt() / (1. + i as f64 * 0.16).sqrt(),
            Scaling::Root => relative.sqrt(),
            Scaling::Linear => relative,
            Scaling::Log => score.ln_1p() / peak.ln_1p(),
        } as f32;
        let mut size =
            ((17. + 57. * base) * f32::from(style.font_scale) / 100.).min(366. * 48. / w);
        let pad = f32::from(style.cloud_spacing);
        for _ in 0..4 {
            let rate = size / 48.;
            let label = Label {
                x: 0.,
                y: 0.,
                w: w * rate * 1.08 + pad + 2.,
                h: h * rate + pad,
            };
            if let Some(hit) = label.place(&placed, rotation + 2.399_963 * i as f32, legend) {
                let x = hit.x - (bounds.x() + w * 0.5 - 60.) * rate;
                let y = hit.y - (bounds.y() + h * 0.5 - 200.) * rate;
                result[i] = Glyph::Placed {
                    box_: hit,
                    x,
                    y,
                    size,
                };
                placed.push(hit);
                break;
            }
            size *= 0.83;
            if size < 15. {
                break;
            }
        }
    }
    Ok(result)
}
pub(super) fn weighted_cloud(
    words: &[Word<'_>],
    saved: &[Glyph],
    (title, caption): (&str, &str),
    key: &str,
    legend: &str,
    marks: &mut Vec<super::figure::Mark>,
    style: &Publication,
) -> Result<Option<Chart>> {
    anyhow::ensure!(saved.len() == words.len(), "词项和排版记录数量不符");
    let mut body = legend.to_owned();
    let weight = style.cloud_weight();
    let mut placed = Vec::new();
    for (
        i,
        (
            Word {
                term,
                hint,
                score,
                color,
            },
            &glyph,
        ),
    ) in words.iter().zip(saved).enumerate()
    {
        if let Glyph::Placed {
            box_: hit,
            x,
            y,
            size,
        } = glyph
        {
            anyhow::ensure!(
                (0.0..=1200.).contains(&x)
                    && (0.0..=740.).contains(&y)
                    && size > 0.
                    && size <= 90.
                    && hit.w > 0.
                    && hit.h > 0.
                    && hit.x - hit.w * 0.5 >= 41.99
                    && hit.y - hit.h * 0.5 >= if legend.is_empty() { 127.99 } else { 173.99 }
                    && hit.x + hit.w * 0.5 <= 1158.01
                    && hit.y + hit.h * 0.5 <= 658.01
                    && !placed.iter().any(|b| hit.intersects(b)),
                "词云排版记录越界或重叠"
            );
            let _ = write!(
                body,
                r#"<g><title>{1} · {score:.5}</title><text x="{x:.2}" y="{y:.2}" font-size="{size:.2}" font-weight="{weight}" fill="{color}">{0}</text></g>"#,
                escape(&clip(term, 36)),
                escape(hint)
            );
            marks.push(super::figure::Mark {
                row: i,
                x: hit.x - hit.w * 0.5,
                y: hit.y - hit.h * 0.5,
                w: hit.w,
                h: hit.h,
            });
            placed.push(hit);
        }
    }
    if placed.is_empty() {
        return Ok(None);
    }
    Ok(Some(Chart {
        width_mm: style.figure_width_mm,
        html_svg: None,
        axis_data: None,
        page: None,
        key: key.into(),
        svg: style.frame(title, &format!("{} {caption}", placed.len()), &body),
    }))
}
pub(super) fn projects(
    sheet: &Sheet<'_>,
    out: &mut Vec<Chart>,
    cache: Option<&crate::ExportCache>,
    options: crate::ChartOptions,
) -> Result<()> {
    let mut terms = vec![];
    let mut coverage = BTreeMap::<String, u64>::new();
    for i in sheet.chart_rows.clone() {
        let row = sheet.row(i)?;
        let Some(label) = row["keyword"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        if row["scope"] == "project" {
            if let Some(score) = row["score"].as_f64().filter(|v| v.is_finite() && *v > 0.) {
                let rank = row["rank"].as_u64().filter(|&r| r > 0).unwrap_or(u64::MAX);
                terms.push((label.to_string(), score, rank));
            }
        } else {
            *coverage.entry(label.to_string()).or_default() += 1;
        }
    }
    // Rounded scores can tie. Use the saved project rank for ties, keeping
    // the original order for old files with no rank.
    terms.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.2.cmp(&b.2)));
    if !terms.is_empty() {
        // The project-level score is distinct from the document count.
        let ranks = terms
            .iter()
            .take(options.top_n)
            .map(|(s, v, _)| (s.clone(), (v * 1e6).round() as u64))
            .collect::<Vec<_>>();
        out.push(Chart {
            width_mm: 0,
            html_svg: None,
            axis_data: None,
            page: None,
            key: "project_keywords".into(),
            svg: super::bars("项目关键词", "按综合得分降序", &ranks, PALETTE[1], true),
        });
    } else if !coverage.is_empty() {
        let mut list = coverage.into_iter().collect::<Vec<_>>();
        list.sort_by_key(|x| Reverse(x.1));
        out.push(Chart {
            width_mm: 0,
            html_svg: None,
            axis_data: None,
            page: None,
            key: "project_keywords".into(),
            svg: ranking(
                "关键词覆盖",
                "按文档数降序 · 篇",
                &list,
                PALETTE[1],
                options.top_n,
            ),
        });
    }
    let terms = terms
        .into_iter()
        .take(options.wordcloud_limit)
        .map(|(term, score, _)| (term, score))
        .collect::<Vec<_>>();
    let layout = match cache {
        Some(cache) => cache.layout(&terms, || cloud(&terms))?,
        None => cloud(&terms)?,
    };
    if let Some(cloud) = layout {
        out.push(cloud);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounded_project_scores_respect_stored_rank_independent_of_doc_rows() -> Result<()> {
        let rows = [
            serde_json::json!({"scope":"project","rank":2,"keyword":"second","score":1.0}),
            serde_json::json!({"scope":"doc","rank":1,"keyword":"document","score":4.0}),
            serde_json::json!({"scope":"project","rank":1,"keyword":"first","score":1.0}),
        ];
        let sheet = Sheet::json("keyword_result", "关键词", &rows)?;
        let mut charts = vec![];
        projects(
            &sheet,
            &mut charts,
            None,
            crate::ChartOptions {
                top_n: 1,
                ..Default::default()
            },
        )?;
        let svg = &charts[0].svg;
        assert!(
            svg.contains("<title>first</title>")
                && !svg.contains("second")
                && !svg.contains("document")
        );
        Ok(())
    }
    #[test]
    fn packing_keeps_space_for_each_word() {
        let mut placed = vec![];
        for i in 0..50 {
            if let Some(p) = (Label {
                x: 0.,
                y: 0.,
                w: 200. - i as f32 * 2.,
                h: 46.,
            })
            .place(&placed, i as f32, false)
            {
                assert!(placed.iter().all(|v| !p.intersects(v)));
                placed.push(p);
            }
        }
        assert!(placed.len() > 36);
    }
}
