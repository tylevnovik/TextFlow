//! One stable category key per retained term. A current-view filter never
//! recolours a surviving group or changes its source row.
use super::{Chart, Result, Sheet, clip, escape, figure, keywords};
use anyhow::ensure;
use std::{collections::BTreeMap, fmt::Write as _};

struct Item {
    term: String,
    hint: String,
    weight: f64,
    row: usize,
    group: Option<usize>,
    placement: Option<(usize, keywords::Glyph)>,
}

fn legend(
    groups: &BTreeMap<usize, String>,
    style: &figure::Publication,
    colors: &[&str],
) -> String {
    if groups.is_empty() || !style.show_legend {
        return String::new();
    }
    let mut svg = String::new();
    let step = 1090. / groups.len() as f64;
    let size = style.size(17);
    let chars = (((step - 32.) / f64::from(size)).floor() as usize)
        .saturating_sub(2)
        .clamp(1, 32);
    for (i, (slot, name)) in groups.iter().enumerate() {
        let color = colors[slot % colors.len()];
        let x = 53. + i as f64 * step;
        let label = escape(&clip(name, chars));
        let title = escape(name);
        let index = slot + 1;
        let _ = write!(
            svg,
            r#"<g transform="translate({x},148)"><title>{title}</title><rect x="0" y="-9" width="16" height="16" rx="3" fill="{color}"/><text x="23" y="5" font-size="{size}">{index}·{label}</text></g>"#
        );
    }
    svg
}

pub(super) fn mapped_scene(
    s: &Sheet<'_>,
    base: &str,
    marks: &mut Vec<figure::Mark>,
    capture: Option<&mut Vec<(usize, usize, keywords::Glyph)>>,
) -> Result<Option<Chart>> {
    let first = s.row(0)?;
    let style = figure::Publication::terms(&first)?;
    let title = escape(&clip(
        first["view_title"].as_str().unwrap_or(s.label),
        style.cap(18),
    ));
    let cloud = base == "term_cloud";
    let grouped = first["group_order"].as_u64().unwrap_or_default() > 0;
    let palette: &[&str] = match first["palette"].as_str() {
        Some("ink") => &["#233752"],
        Some("earth") if grouped => &[
            "#953f21", "#816913", "#7f4c53", "#606f38", "#364f75", "#79437e", "#145f55", "#472e29",
        ],
        Some("earth") => &["#953f21", "#b06c20", "#7f4c53", "#606f38"],
        _ if grouped => &[
            "#1553ad", "#12766a", "#924120", "#72358b", "#805600", "#a12452", "#475c26", "#263947",
        ],
        _ => &["#1553ad", "#12766a", "#3951a3", "#016b89"],
    };
    let mut items = vec![];
    let mut groups = BTreeMap::new();
    for i in 0..s.count.min(if cloud { 160 } else { 16 }) {
        let row = s.row(i)?;
        if let (Some(term), Some(weight)) = (row["term"].as_str(), row["weight"].as_f64())
            && weight > 0.
            && weight.is_finite()
        {
            let number = row["group_order"].as_u64().unwrap_or_default();
            let category = row["term_group"].as_str().unwrap_or_default();
            ensure!(
                number <= 8,
                "词项图最多展示 8 类。请调低展示数量，或在映射前按类别筛选。"
            );
            ensure!(
                (number > 0) == grouped && category.is_empty() != grouped,
                "词项类别或序号不一致"
            );
            let (label, hint, group) = if grouped {
                let slot = number as usize - 1;
                ensure!(
                    groups.entry(slot).or_insert_with(|| category.to_owned()) == category,
                    "同一序号对应多个类别"
                );
                (
                    format!("{number}·{term}"),
                    format!("{category} · {term}"),
                    Some(slot),
                )
            } else {
                (term.to_string(), term.to_string(), None)
            };
            let placement = if cloud && !row["cloud_layout"].is_null() {
                let raw = row["cloud_layout"]
                    .as_str()
                    .filter(|s| s.len() <= 512)
                    .ok_or_else(|| anyhow::anyhow!("请使用保存的词云排版记录"))?;
                Some(serde_json::from_str::<(usize, keywords::Glyph)>(raw)?)
            } else {
                None
            };
            items.push(Item {
                placement,
                term: label,
                hint,
                weight,
                row: i,
                group,
            });
        }
    }
    if items.is_empty() {
        return Ok(None);
    }
    let frozen = cloud && items.iter().any(|i| i.placement.is_some());
    if frozen {
        let mut ranks = std::collections::BTreeSet::new();
        ensure!(
            items.iter().all(|item| item
                .placement
                .is_some_and(|(i, _)| i < 160 && ranks.insert(i))),
            "词云的排版顺序重复或不完整"
        );
        items.sort_by_key(|item| item.placement.unwrap().0);
    } else {
        items.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    }
    let color = |i: usize, item: &Item| palette[item.group.unwrap_or(i) % palette.len()];
    let mut body = legend(&groups, &style, palette);
    if cloud {
        let words = items
            .iter()
            .enumerate()
            .map(|(i, item)| keywords::Word {
                term: &item.term,
                hint: &item.hint,
                score: item.weight,
                color: color(item.placement.map_or(i, |(rank, _)| rank), item),
            })
            .collect::<Vec<_>>();
        let boxes = if frozen {
            items
                .iter()
                .map(|item| item.placement.unwrap().1)
                .collect::<Vec<_>>()
        } else {
            keywords::arrange(&words, &style, !body.is_empty())?
        };
        if let Some(capture) = capture {
            capture.extend(
                items
                    .iter()
                    .zip(&boxes)
                    .enumerate()
                    .map(|(i, (item, &glyph))| {
                        (item.row, item.placement.map_or(i, |(k, _)| k), glyph)
                    }),
            );
        }
        let chart = keywords::weighted_cloud(
            &words,
            &boxes,
            (&title, &format!("项已排入 · 候选 {} 项", items.len())),
            base,
            &body,
            marks,
            &style,
        )?;
        ensure!(
            !frozen || chart.is_some(),
            "选中的词都没有排进原图。请扩大筛选范围或调整词云版式后运行。"
        );
        for mark in marks {
            mark.row = items[mark.row].row;
        }
        return Ok(chart);
    }
    let (middle, span) = if body.is_empty() {
        (390, 504)
    } else {
        (414, 472)
    };
    let step = (span / items.len()).min(86);
    let peak = items[0].weight;
    if style.rank_ascending {
        items.sort_by(|a, b| a.weight.total_cmp(&b.weight));
    }
    let (label_size, value_size) = (style.size(21), style.size(20));
    for (i, item) in items.iter().enumerate() {
        let y = middle + step * i - step * (items.len() - 1) / 2;
        marks.push(figure::Mark {
            row: item.row,
            x: 40.,
            y: y as f32 - 14.,
            w: 1110.,
            h: 28.,
        });
        let w = item.weight;
        let width = 560. * (w / peak);
        let color = color(i, item);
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
            escape(&item.hint),
            escape(&clip(&item.term, style.cap(13)))
        );
    }
    Ok(Some(Chart {
        width_mm: style.figure_width_mm,
        key: base.into(),
        html_svg: None,
        axis_data: None,
        page: None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn categories_keep_colour_and_number_in_subsets_and_single_ink() -> Result<()> {
        let term = |n: usize| {
            json!({"term":"同名","term_group":format!("组 {n} <&>"),"group_order":n,"weight":2*n,
            "view_title":"类别","palette":"ocean","view_spec":"{}"})
        };
        let rows = (1..=8).map(term).collect::<Vec<_>>();
        for key in ["term_cloud", "term_ranking"] {
            let (full, hits) = figure::scene::draw(key, &rows)?;
            let (single, _) = figure::scene::draw(key, &rows[7..])?;
            for svg in [full.svg, single.svg] {
                assert!(
                    svg.contains("#263947")
                        && svg.contains("8·同名")
                        && svg.contains("组 8 &lt;&amp;&gt;")
                );
            }
            assert!(hits.iter().all(|m| m.y >= 174.));
            let mut last = term(8);
            last["palette"] = "ink".into();
            last["view_spec"] = json!({"show_legend":false}).to_string().into();
            let (ink, _) = figure::scene::draw(key, &[last])?;
            assert!(
                ink.svg.contains("#233752")
                    && ink.svg.contains("8·同名")
                    && !ink.svg.contains("8·组")
            );
            assert!(figure::scene::draw(key, &[term(9)]).is_err());
            let mut changed = term(2);
            changed["group_order"] = 1.into();
            assert!(figure::scene::draw(key, &[term(1), changed]).is_err());
        }
        Ok(())
    }
}
