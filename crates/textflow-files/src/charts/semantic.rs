//! Static SVG used by both HTML and PNG, including saved-run re-exports.
//! Only allow-listed table names become filenames. User labels stay in text
//! nodes and are XML-escaped. Rendering never runs tokenization or inference.
mod geometry;
#[cfg(test)]
mod tests;
use super::{Chart, PALETTE, Result, Sheet, clip, escape, frame, ranking, value_text};
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write as _};

// Only restrict individual records. Aggregates such as a topic name can be
// shared by many rows, so they keep their labels and their original grouping.
#[derive(Clone, Copy)]
enum DocumentLabels {
    Original,
    Preview(usize),
}

impl DocumentLabels {
    fn hidden(self, row: usize) -> bool {
        matches!(self, Self::Preview(limit) if row >= limit)
    }

    // Short IDs keep the tail and SVG folds whitespace. Bound the source
    // first, so neither can expose a suffix omitted by the HTML cell.
    fn text(self, value: &str) -> &str {
        if let Self::Preview(_) = self
            && let Some((end, _)) = value.char_indices().nth(crate::report::PREVIEW_CELL_CHARS)
        {
            &value[..end]
        } else {
            value
        }
    }

    fn row_label(row: usize) -> String {
        format!("原表第 {} 行", row + 1)
    }
}

fn first<'a>(row: &'a Value, fields: &[&str]) -> &'a str {
    fields
        .iter()
        .filter_map(|s| row[*s].as_str())
        .find(|s| !s.trim().is_empty())
        .unwrap_or("")
}

fn caption(label: &str, max_chars: usize) -> String {
    let compact = label.split_whitespace().collect::<Vec<_>>().join(" ");
    escape(&clip(&compact, max_chars))
}

// Allow common digit-heavy IDs to share the label with a title. Wide
// Latin capitals and full-width text must still clear the zero line.
fn score_caption(name: &str) -> String {
    let mut used = 0;
    let mut plain = String::new();
    for part in name.split_whitespace() {
        if !plain.is_empty() {
            plain.push(' ');
            used += 7;
        }
        for c in part.chars() {
            used += match c {
                '0'..='9' | 'a'..='z' if c != 'm' && c != 'w' => 13,
                '.' | ',' | '·' | '-' | '/' => 8,
                _ => 20,
            };
            if used > 364 {
                plain.push('…');
                return escape(&plain);
            }
            plain.push(c);
        }
    }
    escape(&plain)
}

fn score_name(key: &str, row: &Value, labels: DocumentLabels) -> String {
    let topic = || {
        row["topic_id"]
            .as_i64()
            .map_or_else(|| "全体".into(), |t| format!("组 {t}"))
    };
    match key {
        "semantic_topic_terms" => {
            format!("主题 {}  ·  {}", row["topic_id"], value_text(&row["term"]))
        }
        "research_transfer" | "research_routes" => format!(
            "{} → {}",
            geometry::short_id(labels.text(first(row, &["source_doc_id"]))),
            geometry::short_id(labels.text(first(row, &["target_doc_id"])))
        ),
        "research_disciplines" | "research_institutions" => format!(
            "{}  ·  {}",
            clip(first(row, &["source"]), 7),
            clip(first(row, &["target"]), 7)
        ),
        "research_drift" => format!(
            "{}  ·  {} → {}",
            topic(),
            row["source_year"],
            row["target_year"]
        ),
        "research_emerging" => format!("{}  ·  {} 年", topic(), row["year"]),
        "research_gaps" => topic(),
        _ => {
            let id = labels.text(first(row, &["unit_id", "doc_id"]));
            let title = labels.text(first(row, &["title", "snippet"]));
            if title.is_empty() || title == id {
                id.to_owned()
            } else {
                format!("{}  ·  {}", geometry::short_id(id), clip(title, 40))
            }
        }
    }
}

fn signed(
    sheet: &Sheet<'_>,
    key: &str,
    title: &str,
    subtitle: &str,
    metric: &str,
    top_n: usize,
    labels: DocumentLabels,
) -> Result<Option<String>> {
    let mut best: Vec<(String, f64)> = Vec::new();
    for i in 0..sheet.count {
        let row = sheet.row(i)?;
        let Some(value) = row[metric].as_f64().filter(|n| n.is_finite()) else {
            continue;
        };
        let at = best.partition_point(|v| v.1 >= value);
        if at < top_n {
            let name = if labels.hidden(i) {
                DocumentLabels::row_label(i)
            } else {
                score_name(key, &row, labels)
            };
            best.insert(at, (name, value));
            best.truncate(top_n);
        }
    }
    if best.is_empty() {
        return Ok(None);
    }
    let high = best[0].1.max(0.);
    let low = best[best.len() - 1].1.min(0.);
    let map = |value: f64| {
        if high > low {
            489. + 531. * ((value - low) / (high - low))
        } else {
            489.
        }
    };
    let zero = map(0.);
    let mut body = String::new();
    let n = best.len();
    let step = (494 / n).min(90);
    for (i, (name, value)) in best.into_iter().enumerate() {
        let y = 394 + step * i - step * (n - 1) / 2;
        let x = map(value);
        let (left, width) = (x.min(zero), (x - zero).abs());
        let color = if value < 0. { "#C55167" } else { PALETTE[0] };
        let number = if value.abs() >= 1000. || (value != 0. && value.abs() < 0.0001) {
            format!("{value:.3e}")
        } else if key == "semantic_search" {
            format!("{value:.5}")
        } else {
            format!("{value:.4}")
        };
        let _ = write!(
            body,
            r##"<g transform="translate(0,{y})"><title>{}</title>
<text x="45" y="7" font-size="17" fill="#6A7D92">{:02}</text>
<text x="90" y="7" font-size="19">{}</text>
<rect x="489" y="-9" width="531" height="18" rx="5" fill="#EFF4FA"/>
<rect x="{left:.3}" width="{width:.3}" y="-9" height="18" fill="{color}" rx="4"/>
<path d="M{zero:.2} -13v26" stroke="#879BB3" stroke-width="1.5"/>
<text x="1155" y="7" text-anchor="end" font-size="20">{number}</text></g>"##,
            escape(&name),
            i + 1,
            score_caption(&name)
        );
    }
    Ok(Some(frame(title, subtitle, &body)))
}

fn counts(
    sheet: &Sheet<'_>,
    key: &str,
    title: &str,
    unit: &str,
    field: &str,
    top_n: usize,
    labels: DocumentLabels,
) -> Result<Option<String>> {
    let mut totals = BTreeMap::<String, (u64, usize)>::new();
    for i in 0..sheet.count {
        let row = sheet.row(i)?;
        let label = value_text(&row[field]);
        if label.is_empty() {
            continue;
        }
        let label = match key {
            "semantic_topics" if row["topic_id"] == -1 => "未归入主题".into(),
            "semantic_topics" => format!("主题 {label} · {}", value_text(&row["label"])),
            "semantic_clusters" => format!("组 {label}"),
            _ => label,
        };
        let count = if key == "semantic_embedding" {
            row["token_estimate"].as_u64().unwrap_or(0)
        } else {
            1
        };
        // Use real document IDs for totals and tie-breaking. Substitute the
        // first source row only for display, after all windows were grouped.
        let (item, _) = totals.entry(label).or_insert((0, i));
        *item = item.saturating_add(count);
    }
    if totals.is_empty() {
        return Ok(None);
    }
    let mut ranks: Vec<_> = totals
        .into_iter()
        .map(|(name, (total, row))| {
            let label = if labels.hidden(row) {
                DocumentLabels::row_label(row)
            } else {
                name
            };
            (label, total)
        })
        .collect();
    ranks.sort_by_key(|r| std::cmp::Reverse(r.1));
    Ok(Some(ranking(title, unit, &ranks, PALETTE[1], top_n)))
}

fn search_caption(row: &Value, rerank: bool, top_n: usize) -> String {
    let fallback = row["search_method"] == "cosine"
        && row["hybrid_requested"] == true
        && row["lexical_matches"] == 0;
    let method = match row["search_method"].as_str() {
        Some("bm25_rrf") => "排名融合分（RRF）",
        Some("cosine") if fallback => "BM25 无命中，回退到余弦相似度",
        Some("cosine") => "余弦相似度",
        _ => "检索分（方法未记录）",
    };
    let query = row["query"]
        .as_str()
        .map_or_else(String::new, |q| format!("{} · ", escape(&clip(q, 10))));
    if rerank {
        let initial = if fallback {
            " · 初排回退到余弦"
        } else {
            ""
        };
        format!("{query}重排模型原分{initial} · 前 {top_n} 项")
    } else {
        format!("{query}{method} · 前 {top_n} 项")
    }
}

pub(super) fn render(
    sheet: &Sheet<'_>,
    key: &str,
    top_n: usize,
    preview: Option<usize>,
    png: bool,
) -> Result<Option<Chart>> {
    let individual = matches!(
        key,
        "semantic_projection"
            | "semantic_neighbors"
            | "semantic_duplicates"
            | "semantic_embedding"
            | "semantic_search"
            | "semantic_rerank"
            | "research_novelty"
            | "research_transfer"
            | "research_routes"
            | "research_convergence"
    );
    let limited = preview.filter(|_| individual).map(DocumentLabels::Preview);
    let labels = if png {
        DocumentLabels::Original
    } else {
        limited.unwrap_or(DocumentLabels::Original)
    };
    let Some(svg) = render_svg(sheet, key, top_n, labels)? else {
        return Ok(None);
    };
    let html_svg = if png && let Some(labels) = limited {
        // A failed second read must not fall back to the unrestricted PNG.
        Some(
            render_svg(sheet, key, top_n, labels)?
                .ok_or_else(|| anyhow::anyhow!("未能生成 HTML 预览图"))?,
        )
    } else {
        None
    };
    Ok(Some(Chart {
        width_mm: 0,
        key: key.to_owned(),
        svg,
        html_svg,
        axis_data: None,
        page: None,
    }))
}

fn render_svg(
    sheet: &Sheet<'_>,
    key: &str,
    top_n: usize,
    labels: DocumentLabels,
) -> Result<Option<String>> {
    let count =
        |title: &str, unit: &str, f: &str| counts(sheet, key, title, unit, f, top_n, labels);
    let score =
        |title: &str, unit: &str, f: &str| signed(sheet, key, title, unit, f, top_n, labels);
    let svg = match key {
        "semantic_projection" => geometry::scatter(sheet, labels)?,
        "semantic_neighbors" | "semantic_duplicates" => geometry::network(sheet, key, labels)?,
        "semantic_embedding" => count(
            "模型词元量",
            &format!("各文档全部推理窗口合计 · 前 {top_n} 项"),
            "doc_id",
        )?,
        "semantic_keywords" => count(
            "语义关键词",
            &format!("按匹配单元数排序 · 前 {top_n} 项"),
            "term",
        )?,
        "semantic_clusters" => count(
            "语义聚类分布",
            &format!("按组内单元数排序 · 前 {top_n} 项"),
            "cluster_id",
        )?,
        "semantic_topics" => count(
            "密度主题分布",
            &format!("按主题单元数排序 · 前 {top_n} 项"),
            "topic_id",
        )?,
        "semantic_sentiment" => count("情感分布", "各类别文档数", "sentiment")?,
        "semantic_stance" => count("立场分布", "各类别文档数", "stance")?,
        "semantic_zero_shot" => count(
            "零样本分类",
            &format!("各标签文档数 · 前 {top_n} 项"),
            "label",
        )?,
        "semantic_ner" => count(
            "实体识别",
            &format!("各类实体出现次数 · 前 {top_n} 项"),
            "entity_type",
        )?,
        "semantic_search" | "semantic_rerank" => {
            if sheet.count == 0 {
                return Ok(None);
            }
            let rerank = key == "semantic_rerank";
            let caption = search_caption(sheet.row(0)?.as_ref(), rerank, top_n);
            if rerank {
                score("相关性重排", &caption, "rerank_logit")?
            } else {
                score("语义检索", &caption, "score")?
            }
        }
        "semantic_topic_terms" => score(
            "主题代表词",
            &format!("类别词权重 · 前 {top_n} 项"),
            "score",
        )?,
        "research_novelty" => score(
            "历年新颖度",
            &format!("相对前序文献的余弦距离 · 前 {top_n} 项"),
            "novelty",
        )?,
        "research_transfer" => score(
            "论文与专利关联",
            &format!("按相似度排序的待复核线索 · 前 {top_n} 项"),
            "similarity",
        )?,
        "research_routes" => score(
            "技术演化路径",
            &format!("前序专利相似度 · 前 {top_n} 项"),
            "similarity",
        )?,
        "research_convergence" => score(
            "技术融合线索",
            &format!("两组前例中的较低相似度 · 前 {top_n} 项"),
            "bridge_similarity",
        )?,
        "research_disciplines" => score(
            "学科语义距离",
            &format!("表内学科对的余弦距离 · 前 {top_n} 项"),
            "distance",
        )?,
        "research_institutions" => score(
            "机构方向相似度",
            &format!("机构重心余弦 · 前 {top_n} 项"),
            "similarity",
        )?,
        "research_emerging" => score("新兴主题", "相对前三年合并占比的增长 · 百分点", "change_pp")?,
        "research_gaps" => score("覆盖缺口线索", "论文与专利占比之差 · 百分点", "gap_pp")?,
        "research_drift" => score(
            "年度语义漂移",
            &format!("相邻观测年份的重心余弦距离 · 前 {top_n} 项"),
            "drift",
        )?,
        _ => None,
    };
    Ok(svg)
}
