//! Deterministic horizontal word cloud. Measure with the same fonts and
//! shaper used for the final PNG, then pack padded rectangles along a spiral.
use super::{Chart, PALETTE, Result, Sheet, clip, escape, frame, ranking, svg_options};
use std::{cmp::Reverse, collections::BTreeMap, fmt::Write as _};

#[derive(Clone, Copy)]
struct Label {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Label {
    fn intersects(&self, b: &Self) -> bool {
        (self.x - b.x).abs() < (self.w + b.w) * 0.5 && (self.y - b.y).abs() < (self.h + b.h) * 0.5
    }
    fn place(&self, placed: &[Self], offset: f32) -> Option<Self> {
        for step in 0..1450 {
            let a = step as f32 * 0.195;
            let (s, c) = (a + offset).sin_cos();
            let x = 600. + c * a * 2.02;
            let y = 392. + s * a;
            if x - self.w * 0.5 < 42.
                || x + self.w * 0.5 > 1158.
                || y - self.h * 0.5 < 128.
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
    let Some((_, peak)) = words.first() else {
        return Ok(None);
    };
    let mut metrics = String::new();
    for (i, (term, _)) in words.iter().enumerate() {
        let _ = write!(
            metrics,
            r#"<text id="t{i}" font-size="48" font-weight="600" x="60" y="200">{}</text>"#,
            escape(&clip(term, 36))
        );
    }
    let tree = resvg::usvg::Tree::from_str(&frame("", "", &metrics), &svg_options())?;
    let mut body = String::new();
    let mut placed = vec![];
    for (i, (term, score)) in words.iter().enumerate() {
        let Some(node) = tree.node_by_id(&format!("t{i}")) else {
            continue;
        };
        let bounds = node.abs_bounding_box();
        let w = bounds.width().max(1.);
        let h = bounds.height().max(1.);
        let base = (score / peak.max(1e-10)).sqrt() as f32;
        let priority = (1. + (i as f32) * 0.16).sqrt();
        let mut size = (17. + 57. * base / priority).min(366. * 48. / w);
        for _ in 0..4 {
            let rate = size / 48.;
            let label = Label {
                x: 0.,
                y: 0.,
                w: w * rate * 1.08 + 12.,
                h: h * rate + 10.,
            };
            if let Some(hit) = label.place(&placed, 2.399_963 * i as f32) {
                let color = PALETTE[i % PALETTE.len()];
                let x = hit.x - (bounds.x() + w * 0.5 - 60.) * rate;
                let y = hit.y - (bounds.y() + h * 0.5 - 200.) * rate;
                let _ = write!(
                    body,
                    r#"<g><title>{} · {score:.5}</title><text x="{x:.2}" y="{y:.2}" font-size="{size:.2}" font-weight="600" fill="{color}">{}</text></g>"#,
                    escape(term),
                    escape(&clip(term, 36))
                );
                placed.push(hit);
                break;
            }
            size *= 0.83;
            if size < 15. {
                break;
            }
        }
    }
    if placed.is_empty() {
        return Ok(None);
    }
    Ok(Some(Chart {
        key: "keyword_wordcloud".into(),
        svg: frame(
            "关键词云",
            &format!("{} 个项目关键词  ·  按综合得分优先排布", placed.len()),
            &body,
        ),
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
                terms.push((label.to_string(), score));
            }
        } else {
            *coverage.entry(label.to_string()).or_default() += 1;
        }
    }
    terms.sort_by(|a, b| b.1.total_cmp(&a.1));
    if !terms.is_empty() {
        // The project-level score is distinct from the document count.
        let ranks = terms
            .iter()
            .take(options.top_n)
            .map(|(s, v)| (s.clone(), (v * 1e6).round() as u64))
            .collect::<Vec<_>>();
        out.push(Chart {
            key: "project_keywords".into(),
            svg: super::bars("项目关键词", "按综合得分降序", &ranks, PALETTE[1], true),
        });
    } else if !coverage.is_empty() {
        let mut list = coverage.into_iter().collect::<Vec<_>>();
        list.sort_by_key(|x| Reverse(x.1));
        out.push(Chart {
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
    terms.truncate(options.wordcloud_limit);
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
    fn packing_keeps_space_for_each_word() {
        let mut placed = vec![];
        for i in 0..50 {
            if let Some(p) = (Label {
                x: 0.,
                y: 0.,
                w: 200. - i as f32 * 2.,
                h: 46.,
            })
            .place(&placed, i as f32)
            {
                assert!(placed.iter().all(|v| !p.intersects(v)));
                placed.push(p);
            }
        }
        assert!(placed.len() > 36);
    }
}
