use super::*;
use textflow_core::figure::{Connection, Network};
mod brush;
pub use brush::Brush;
mod visible;
use gpui_liquid_glass::components::{RankedItem, ranked_bars};
use std::collections::BTreeMap;

#[derive(Copy, Clone, Debug, PartialEq)]
struct Neighbor {
    score: f64,
    index: usize,
    center_target: bool,
}

#[derive(Default, Debug, PartialEq)]
struct Neighborhood {
    total: usize,
    best: Vec<Neighbor>,
}

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
pub(crate) enum NetworkOrder {
    #[default]
    Count,
    Score,
    Table,
}

impl Neighborhood {
    fn push(&mut self, hit: Neighbor, table_order: bool) {
        self.total += 1;
        let at = if table_order {
            self.best.len()
        } else {
            self.best.partition_point(|v| v.score >= hit.score)
        };
        if at < 8 {
            if self.best.len() == 8 {
                self.best.pop();
            }
            self.best.insert(at, hit);
        }
    }
}

pub(crate) fn pair_key(k: &str) -> bool {
    matches!(result_base(k), "semantic_neighbors" | "semantic_duplicates")
}

fn endpoints(target: bool) -> [&'static str; 3] {
    if target {
        ["target_unit_id", "target_doc_id", "target_title"]
    } else {
        ["source_unit_id", "source_doc_id", "source_title"]
    }
}

fn first_text<'a>(values: &[&'a Value]) -> &'a str {
    values
        .iter()
        .filter_map(|v| v.as_str())
        .find(|s| !s.trim().is_empty())
        .unwrap_or("")
}

fn identity(unit: &Value, doc: &Value) -> String {
    let unit = first_text(&[unit]);
    let doc = first_text(&[doc]);
    if !unit.is_empty() && !doc.is_empty() && unit != doc {
        format!("{unit}（文档 {doc}）")
    } else if unit.is_empty() {
        doc.to_owned()
    } else {
        unit.to_owned()
    }
}

fn edge_caption(id: &str, title: &str) -> String {
    let mut suffix = id.chars().rev().take(6).collect::<Vec<_>>();
    suffix.reverse();
    let id = if id.chars().count() > 12 {
        format!(
            "{}…{}",
            id.chars().take(4).collect::<String>(),
            suffix.into_iter().collect::<String>()
        )
    } else {
        id.to_owned()
    };
    if title.is_empty() || title == id || id.contains('#') {
        id
    } else {
        format!("{id} · {}", clip(title, 18))
    }
}

fn group_name(g: usize, semantic: bool, topic: bool) -> String {
    match (semantic, g) {
        (true, usize::MAX) => "未归组".into(),
        (true, 0) => "全部".into(),
        _ if topic => format!("主题 {g}"),
        _ => format!("组 {g}"),
    }
}

fn score_fields(k: &str) -> Option<(&'static str, &'static str)> {
    Some(match result_base(k) {
        "institution_keyword_cooccurrence" => ("contribution", "机构与关键词 · 贡献篇数合计"),
        "institution_topic_cooccurrence" => ("contribution", "机构与主题 · 贡献篇数合计"),
        "semantic_search" => ("score", "检索得分"),
        "semantic_rerank" => ("rerank_logit", "重排模型原分"),
        "semantic_topic_terms" => ("score", "主题词权重"),
        "research_novelty" => ("novelty", "相对前序文献的新颖度"),
        "research_transfer" => ("similarity", "论文与专利关联候选"),
        "research_routes" => ("similarity", "专利演化路径候选"),
        "research_convergence" => ("bridge_similarity", "技术融合线索 · 较低相似度"),
        "research_disciplines" => ("distance", "学科间余弦距离"),
        "research_institutions" => ("similarity", "机构研究方向相似度"),
        "research_emerging" => ("change_pp", "研究组份额增长 · 百分点"),
        "research_gaps" => ("gap_pp", "论文与专利覆盖差额 · 百分点"),
        "research_drift" => ("drift", "年度语义漂移"),
        _ => return None,
    })
}

fn score_label<'a>(k: &str, get: impl Fn(&'static str) -> &'a Value) -> String {
    let topic = || {
        get("topic_id")
            .as_i64()
            .map_or_else(|| "全体".to_owned(), |id| format!("组 {id}"))
    };
    match k {
        "research_transfer" | "research_routes" => format!(
            "{} → {}",
            string(get("source_doc_id")),
            string(get("target_doc_id"))
        ),
        "research_drift" => format!(
            "{}  ·  {} → {}",
            topic(),
            get("source_year"),
            get("target_year")
        ),
        "research_disciplines" | "research_institutions" => {
            format!("{}  ·  {}", string(get("source")), string(get("target")))
        }
        "research_emerging" => format!("{}  ·  {} 年", topic(), get("year")),
        "research_gaps" => topic(),
        "semantic_topic_terms" => format!("主题 {}  ·  {}", get("topic_id"), string(get("term"))),
        _ => {
            let id = first_text(&[get("unit_id"), get("doc_id")]);
            let info = first_text(&[get("title"), get("snippet")]);
            if info.is_empty() || info == id {
                id.to_owned()
            } else {
                format!("{id}  ·  {}", clip(info, 72))
            }
        }
    }
}

/// Give a reader enough context to check a ranked score in the table. Avoid
/// displaying a truncated prior window as an exhaustive comparison.
fn score_evidence<'a>(key: &str, get: impl Fn(&'static str) -> &'a Value) -> String {
    let value = |field| display(get(field));
    let mut lines = Vec::new();
    match key {
        "semantic_search" | "semantic_rerank" => {
            if !get("unit_id").is_null() {
                lines.push(identity(get("unit_id"), get("doc_id")));
            }
            if let Some(rank) = get("first_rank").as_u64() {
                lines.push(format!("初始名次 {rank}"));
            }
            if let Some(reason) = get("fallback_reason").as_str() {
                lines.push(reason.into());
            }
            if get("similarity").is_number() {
                lines.push(format!("余弦相似度 {}", value("similarity")));
            }
            if let Some(rank) = get("semantic_rank").as_u64() {
                lines.push(format!("语义名次 {rank}"));
            }
            if let Some(rank) = get("lexical_rank").as_u64() {
                lines.push(format!(
                    "BM25 名次 {rank} · 得分 {}",
                    value("lexical_score")
                ));
            } else if get("search_method") == "bm25_rrf" {
                lines.push("本条 BM25 未命中，词项贡献为 0".into());
            }
        }
        "research_novelty" => {
            lines.push(format!(
                "最接近的前例 {}（{} 年）",
                value("matched_doc_id"),
                value("matched_year")
            ));
            lines.push("仅衡量与更早文本的距离，不能判定首创。".into());
        }
        "research_transfer" | "research_routes" => {
            lines.push(format!(
                "{} 年 → {} 年",
                value("source_year"),
                value("target_year")
            ));
            lines.push("年份与相似度只提供线索，不能据此判定引用或技术转移。".into());
        }
        "research_convergence" => {
            lines.push(format!(
                "前例 {}（组 {}）和 {}（组 {}）",
                value("source_doc_a"),
                value("topic_a"),
                value("source_doc_b"),
                value("topic_b")
            ));
            lines.push("取与两篇前例相似度的较小值，需核对技术内容。".into());
        }
        "research_disciplines" | "research_institutions" | "research_drift" => {
            lines.push(format!(
                "两侧代表文档 {} 和 {}",
                value("source_doc_id"),
                value("target_doc_id")
            ));
            lines.push(format!(
                "参与计算 {} 篇和 {} 篇",
                value("source_documents"),
                value("target_documents")
            ));
            if key == "research_drift" && get("year_gap").as_i64().is_some_and(|y| y > 1) {
                lines.push(format!(
                    "观测间隔 {} 年，未对缺失年份插值。",
                    value("year_gap")
                ));
            }
        }
        "research_emerging" => {
            lines.push(format!(
                "当年 {} / {} 篇",
                value("documents"),
                value("total_documents")
            ));
            lines.push(format!(
                "{} 至 {} 年合计 {} / {} 篇",
                value("baseline_from"),
                value("baseline_to"),
                value("prior_documents"),
                value("prior_total")
            ));
        }
        "research_gaps" => {
            lines.push(format!(
                "论文 {} / {} 篇，专利 {} / {} 篇",
                value("papers"),
                value("total_papers"),
                value("patents"),
                value("total_patents")
            ));
            lines.push("仅比较样本内占比，不能据此断定存在研究空白。".into());
        }
        _ => (),
    }
    if let Some(n) = get("prior_count").as_u64() {
        let scope = if get("horizon_capped") == true {
            "（已达窗口上限，仅比较最近的候选）"
        } else {
            ""
        };
        lines.push(format!("前序候选 {n} 篇{scope}"));
    }
    lines.join("\n")
}

#[derive(Default)]
pub struct Plot {
    figure: Option<std::result::Result<std::sync::Arc<RenderImage>, String>>,
    marks: Vec<textflow_core::figure::Mark>,
    terms: Vec<(usize, String)>,
    ranks: Vec<(String, u64, usize)>,
    title: &'static str,
    years: BTreeMap<String, Vec<(i64, u64, usize)>>,
    neighbors: BTreeMap<String, Neighborhood>,
    order: NetworkOrder,
    points: Vec<(f32, f32, usize, usize)>,
    groups: BTreeMap<usize, usize>,
    similar: BTreeMap<String, Neighborhood>,
    scores: Vec<(String, f64, usize)>,
    topic_colors: bool,
}
pub(crate) fn mapped(k: &str) -> bool {
    let k = result_base(k);
    matches!(k, "term_cloud" | "term_ranking") || textflow_core::figure::scene::family(k).is_some()
}
pub fn supported(k: &str) -> bool {
    let k = result_base(k);
    matches!(
        k,
        "cooccurrence_table"
            | "clustering_result"
            | "term_year_table"
            | "similarity_table"
            | "semantic_projection"
            | "term_cloud"
            | "term_ranking"
    ) || mapped(k)
        || fields(k).is_some()
        || pair_key(k)
        || score_fields(k).is_some()
}

fn fields(k: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match result_base(k) {
        "semantic_embedding" => ("doc_id", "token_estimate", "各文档的模型词元量"),
        "semantic_clusters" => ("cluster_id", "", "语义聚类分布"),
        "semantic_topics" => ("topic_id", "", "密度主题分布"),
        "semantic_keywords" => ("term", "", "语义关键词覆盖单元数"),
        "semantic_sentiment" => ("sentiment", "", "情感分布"),
        "semantic_stance" => ("stance", "", "立场分布"),
        "semantic_zero_shot" => ("label", "", "分类结果分布"),
        "semantic_ner" => ("entity_type", "", "实体识别次数"),
        "frequency_table" => ("term", "tf", "高频词"),
        "time_bucket_assignments" => ("time_bucket", "", "各时间段文档数"),
        "split_assignments" => ("split_name", "", "各子集文档数"),
        "group_compare_table" => ("term", "term_count", "所选分组的合计词频"),
        "keyness_table" => ("term", "comparison_term_count", "比较组中的词频"),
        "term_document_table" => ("term", "term_count_in_doc", "出现次数"),
        "audit_table" => ("rule_type", "occurrences", "规则命中"),
        "document_group_summary" => ("topic_label", "document_count", "各组文档数"),
        "institution_group_summary" => ("topic_label", "with_institution", "各组有机构的文档数"),
        "topic_summary_table" => ("topic_label", "document_count", "各主题文档数"),
        "document_topic_table" => ("topic_label", "", "各主题文档数"),
        "graph_node_table" | "graph_metric_table" => ("term", "degree", "网络节点度数"),
        "technology_classification_table" => ("technology_class", "", "各类技术词数"),
        "metadata_audit_table" => ("field", "", "字段更改"),
        "keyword_cluster_result" => ("topic_label", "", "各聚类词数"),
        "keyword_result" => ("keyword", "", "关键词覆盖文档数"),
        "selected_feature_terms" => ("selected", "", "特征词筛选"),
        "community_table" => ("community_id", "", "社群成员数"),
        _ => return None,
    })
}

fn rank_fields(
    key: &str,
    unit: Option<&str>,
) -> Option<(&'static str, &'static str, &'static str)> {
    match (key, unit) {
        ("group_compare_table", Some("document")) => {
            Some(("term", "document_count", "所选分组的含词文档数合计"))
        }
        ("keyness_table", Some("document")) => {
            Some(("term", "comparison_document_count", "比较组中的含词文档数"))
        }
        _ => fields(key),
    }
}

fn rank_heading(key: &str, fallback: &'static str, trace: Option<&Value>) -> SharedString {
    let Some(method) = trace.and_then(|run| keyword_method(run, key)) else {
        return fallback.into();
    };
    match result_base(key) {
        "keyword_result" => format!("{method} · 覆盖文档数").into(),
        "semantic_keywords" => format!("{method} · 覆盖单元数").into(),
        _ => fallback.into(),
    }
}

fn fraction(v: f64, lo: f64, hi: f64) -> f32 {
    if hi > lo {
        ((v - lo) / (hi - lo)) as f32
    } else {
        0.5
    }
}

#[cfg(feature = "capture")]
impl Analysis {
    pub fn plot_size(&self) -> usize {
        self.plot.ranks.len()
            + self.plot.scores.len()
            + self.plot.terms.len()
            + self.plot.points.len()
            + self.plot.similar.len()
    }
}
impl Plot {
    fn prepare_image(&mut self, key: &str, rows: &[Value]) {
        let result = textflow_core::figure::screen(key, rows)
            .map_err(|e| e.to_string())
            .and_then(|mut scene| {
                // GPUI takes premultiplied BGRA. Every preview is opaque.
                for pixel in scene.rgba.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let pixels = ::image::RgbaImage::from_raw(scene.width, scene.height, scene.rgba)
                    .ok_or_else(|| "图表预览尺寸与图像不一致".to_owned())?;
                self.marks = scene.marks;
                Ok(std::sync::Arc::new(RenderImage::new([
                    ::image::Frame::new(pixels),
                ])))
            });
        self.figure = Some(result);
    }

    // Keep the physical table index even when the chart reorders, filters
    // or groups records. Small charts keep all points. Large scatters use
    // the same sample as the renderer, plus the currently selected point.
    fn choices<'a>(
        &'a self,
        key: &str,
        selected: usize,
        flip: bool,
        cell: impl Fn(usize, &str) -> &'a Value + 'a,
    ) -> Box<dyn Iterator<Item = (usize, String)> + 'a> {
        let key = result_base(key);
        if self.figure.is_some() {
            return Box::new(self.terms.iter().cloned());
        }
        if pair_key(key) {
            let [u, d, _] = endpoints(flip);
            let center = first_text(&[cell(selected, u), cell(selected, d)]);
            let Some(nodes) = self.similar.get(center) else {
                return Box::new(std::iter::empty());
            };
            let extra = cell(selected, "similarity")
                .as_f64()
                .filter(|_| !nodes.best.iter().any(|hit| hit.index == selected))
                .map(|score| Neighbor {
                    score,
                    index: selected,
                    center_target: flip,
                });
            return Box::new(nodes.best.iter().copied().chain(extra).map(move |hit| {
                let [unit, doc, title] = endpoints(!hit.center_target);
                let i = hit.index;
                let id = first_text(&[cell(i, unit), cell(i, doc)]);
                let name = edge_caption(id, first_text(&[cell(i, title)]));
                (i, format!("{name} · {:.3}", hit.score))
            }));
        }
        if key == "term_year_table" {
            let term = first_text(&[cell(selected, "term")]);
            return Box::new(
                self.years
                    .get(term)
                    .into_iter()
                    .flatten()
                    .map(|(year, n, i)| (*i, format!("{year} 年 · {n}"))),
            );
        }
        if key == "cooccurrence_table" {
            let term = first_text(&[cell(selected, if flip { "term_b" } else { "term_a" })]);
            return Box::new(
                self.neighbors
                    .get(term)
                    .into_iter()
                    .flat_map(|n| n.best.iter())
                    .map(move |hit| {
                        let key = if hit.center_target {
                            "term_a"
                        } else {
                            "term_b"
                        };
                        (
                            hit.index,
                            format!(
                                "{} · {}",
                                string(cell(hit.index, key)),
                                display(&json!(hit.score))
                            ),
                        )
                    }),
            );
        }
        if matches!(key, "semantic_projection" | "clustering_result") {
            let semantic = key == "semantic_projection";
            let step = self.scatter_step();
            return Box::new(
                self.points
                    .iter()
                    .enumerate()
                    .filter(move |(at, point)| at.is_multiple_of(step) || point.3 == selected)
                    .map(move |(_, &(_, _, group, i))| {
                        let group = group_name(group, semantic, self.topic_colors);
                        let title =
                            first_text(&[cell(i, "title"), cell(i, "unit_id"), cell(i, "doc_id")]);
                        (i, format!("{} · {group} · {}", i + 1, clip(title, 30)))
                    }),
            );
        }
        if score_fields(key).is_some() {
            return Box::new(
                self.scores
                    .iter()
                    .map(|(name, n, i)| (*i, format!("{name} · {n:.4}"))),
            );
        }
        Box::new(
            self.ranks
                .iter()
                .map(|(name, n, i)| (*i, format!("{name} · {n}"))),
        )
    }

    fn scatter_step(&self) -> usize {
        self.points.len().div_ceil(1400).max(1)
    }

    #[cfg(test)]
    fn from_packed(key: &str, indices: &[usize], table: &table::Packed) -> Self {
        Self::packed(key, indices, table, NetworkOrder::default())
    }
    pub fn packed(
        key: &str,
        indices: &[usize],
        table: &table::Packed,
        order: NetworkOrder,
    ) -> Self {
        let key = result_base(key);
        let unit = indices
            .first()
            .and_then(|&i| table.cell(i, "count_unit").as_str());
        if let Some((label, measure, title)) = rank_fields(key, unit)
            && !matches!(label, "rule_type" | "selected" | "topic_id" | "cluster_id")
            && let Some((names, codes)) = table.column(label)
            && names.iter().all(Value::is_string)
        {
            let metric = table.column(measure);
            let scope = (key == "keyword_result")
                .then(|| table.column("scope"))
                .flatten();
            let mut counts = vec![(0u64, usize::MAX); names.len()];
            for &i in indices {
                if scope.is_some_and(|(values, ids)| values[ids[i] as usize] == "project") {
                    continue;
                }
                let by = if measure.is_empty() {
                    1
                } else {
                    metric
                        .and_then(|(values, ids)| values[ids[i] as usize].as_u64())
                        .unwrap_or(0)
                };
                let (total, first) = &mut counts[codes[i] as usize];
                if *first == usize::MAX {
                    *first = i;
                }
                *total = total.saturating_add(by);
            }
            let mut rows = counts
                .into_iter()
                .enumerate()
                .filter_map(|(k, (n, i))| {
                    let name = names[k].as_str()?;
                    (i != usize::MAX && !name.is_empty()).then_some((name, n, i))
                })
                .collect::<Vec<_>>();
            let order =
                |a: &(&str, u64, usize), b: &(&str, u64, usize)| b.1.cmp(&a.1).then(a.0.cmp(b.0));
            if rows.len() > 9 {
                rows.select_nth_unstable_by(9, order);
                rows.truncate(9)
            }
            rows.sort_unstable_by(order);
            return Self {
                title,
                ranks: rows
                    .into_iter()
                    .map(|(name, n, i)| (name.to_owned(), n, i))
                    .collect(),
                ..Default::default()
            };
        }
        Self::from_cells(key, indices, order, |i, k| table.cell(i, k))
    }
    #[cfg(test)]
    fn prepare(key: &str, records: &[Value], indices: &[usize]) -> Self {
        Self::dynamic(key, records, indices, NetworkOrder::default())
    }
    pub fn dynamic(key: &str, records: &[Value], indices: &[usize], order: NetworkOrder) -> Self {
        Self::from_cells(key, indices, order, |i, k| &records[i][k])
    }
    fn from_cells<'a>(
        key: &str,
        indices: &[usize],
        order: NetworkOrder,
        cell: impl Fn(usize, &str) -> &'a Value,
    ) -> Self {
        let key = result_base(key);
        let mut plot = Self::default();
        if textflow_core::figure::scene::family(key).is_some() {
            let mut rows = Vec::new();
            let spec = indices
                .first()
                .and_then(|&i| cell(i, "view_spec").as_str())
                .and_then(|s| serde_json::from_str::<textflow_core::figure::scene::Spec>(s).ok());
            for &i in indices.iter().take(4096) {
                let mut row = serde_json::Map::new();
                for &column in textflow_core::figure::scene::fields(key) {
                    row.insert(column.into(), cell(i, column).clone());
                }
                let label = cell(i, "label").as_str().unwrap_or_default();
                let series = cell(i, "series").as_str().unwrap_or_default();
                let value = cell(i, "y")
                    .as_f64()
                    .map(|n| n.to_string())
                    .unwrap_or_default();
                let info = if key == "heatmap_plot" && cell(i, "weight").is_number() {
                    let n = cell(i, "weight").as_f64().unwrap_or_default();
                    let reason = cell(i, "mark_reason").as_str().unwrap_or_default();
                    if spec.as_ref().is_some_and(|s| s.mode == "standardized") {
                        format!("组内有效 {n} 行 · {reason}")
                    } else {
                        format!("配对 {n} 行 · {reason}")
                    }
                } else if key == "heatmap_plot" && cell(i, "missing") == true {
                    "未观测".to_string()
                } else if cell(i, "missing") == true {
                    "缺年补零".to_string()
                } else {
                    String::new()
                };
                let hint = if key == "network_plot" {
                    let endpoint = |id: &str, side: &str| {
                        let name = cell(i, side).as_str().unwrap_or_default();
                        if name.is_empty() {
                            id.to_owned()
                        } else {
                            format!("{id}（{name}）")
                        }
                    };
                    let sep = if spec.as_ref().is_some_and(|s| s.directed) {
                        "→"
                    } else {
                        "—"
                    };
                    format!(
                        "{} {sep} {} · 边权 {value}",
                        endpoint(label, "source_group"),
                        endpoint(series, "target_group")
                    )
                } else {
                    format!("{series} {label} · {value} {info}")
                        .trim()
                        .to_owned()
                };
                plot.terms.push((i, hint));
                rows.push(Value::Object(row));
            }
            plot.prepare_image(key, &rows);
            return plot;
        }
        if matches!(key, "term_cloud" | "term_ranking") {
            let rows = indices.iter().take(if key=="term_cloud" {160} else {16}).map(|&i| {
                let term=cell(i,"term");
                let weight=cell(i,"weight");
                let group=cell(i,"term_group");
                let category=group.as_str().filter(|s|!s.is_empty()).map_or(String::new(),|s|format!("{s} · "));
                plot.terms.push((i, format!("{category}{} · {}", term.as_str().unwrap_or_default(), weight)));
                serde_json::json!({"term":term, "weight":weight, "palette":cell(i,"palette"),"cloud_layout":cell(i,"cloud_layout"), "view_title":cell(i,"view_title"),"view_spec":cell(i,"view_spec"),"term_group":group,"group_order":cell(i,"group_order")})
            }).collect::<Vec<_>>();
            plot.prepare_image(key, &rows);
            return plot;
        }
        let unit = indices
            .first()
            .and_then(|&i| cell(i, "count_unit").as_str());
        if let Some((label, measure, title)) = rank_fields(key, unit) {
            plot.title = title;
            let mut buckets = BTreeMap::new();
            for &i in indices {
                if key == "keyword_result" && cell(i, "scope") == "project" {
                    continue;
                }
                let name = if key == "semantic_clusters" {
                    format!("组 {}", string(cell(i, label)))
                } else if key == "semantic_topics" {
                    if cell(i, label).as_i64() == Some(-1) {
                        "未归入主题".to_owned()
                    } else {
                        format!(
                            "主题 {} · {}",
                            string(cell(i, label)),
                            string(cell(i, "label"))
                        )
                    }
                } else if label == "selected" {
                    if cell(i, label) == true {
                        "已选用".to_string()
                    } else {
                        "未选用".to_string()
                    }
                } else if label == "rule_type" {
                    dictionary::dictionary_label(cell(i, label).as_str().unwrap_or_default())
                        .to_owned()
                } else {
                    string(cell(i, label))
                };
                if name.is_empty() {
                    continue;
                }
                let v = buckets.entry(name).or_insert((0u64, i));
                v.0 = v.0.saturating_add(if measure.is_empty() {
                    1
                } else {
                    cell(i, measure)
                        .as_u64()
                        .unwrap_or(u64::from(measure == "occurrences"))
                });
            }
            plot.ranks = buckets
                .into_iter()
                .map(|(label, (v, i))| (label, v, i))
                .collect();
            plot.ranks.sort_by_key(|x| std::cmp::Reverse(x.1));
            plot.ranks.truncate(9);
        } else if pair_key(key) {
            let mut map = std::collections::HashMap::<&str, Neighborhood>::new();
            for &i in indices {
                let Some(score) = cell(i, "similarity").as_f64().filter(|x| x.is_finite()) else {
                    continue;
                };
                let ids = [false, true].map(|target| {
                    let [unit, doc, _] = endpoints(target);
                    first_text(&[cell(i, unit), cell(i, doc)])
                });
                if ids.iter().any(|id| id.is_empty()) || ids[0] == ids[1] {
                    continue;
                }
                for (side, name) in ids.into_iter().enumerate() {
                    map.entry(name).or_default().push(
                        Neighbor {
                            score,
                            index: i,
                            center_target: side == 1,
                        },
                        false,
                    );
                }
            }
            plot.similar = map
                .into_iter()
                .map(|(key, hits)| (key.to_owned(), hits))
                .collect();
        } else if let Some((metric, title)) = score_fields(key) {
            plot.title = title;
            if metric == "contribution" {
                let mut sums = BTreeMap::new();
                for &i in indices {
                    let name = cell(i, "institution").as_str().unwrap_or_default();
                    let n = cell(i, metric)
                        .as_f64()
                        .or_else(|| cell(i, "cooccurrence_count").as_f64())
                        .unwrap_or_default();
                    if !name.is_empty() {
                        sums.entry(name).or_insert((0., i)).0 += n;
                    }
                }
                plot.scores = sums
                    .into_iter()
                    .map(|(name, (n, i))| (name.to_owned(), n, i))
                    .collect();
                plot.scores.sort_by(|a, b| b.1.total_cmp(&a.1));
                plot.scores.truncate(9);
                return plot;
            }
            for &i in indices {
                let Some(score) = cell(i, metric).as_f64().filter(|s| s.is_finite()) else {
                    continue;
                };
                let at = plot.scores.partition_point(|(_, v, _)| *v >= score);
                if at < 9 {
                    let label = score_label(key, |k| cell(i, k));
                    plot.scores.insert(at, (label, score, i));
                    plot.scores.truncate(9);
                }
            }
        } else if key == "term_year_table" {
            for &i in indices {
                if let Some(year) = cell(i, "year").as_i64() {
                    plot.years
                        .entry(string(cell(i, "term")))
                        .or_default()
                        .push((year, cell(i, "tf_in_year").as_u64().unwrap_or(0), i));
                }
            }
            for values in plot.years.values_mut() {
                values.sort_by_key(|v| v.0)
            }
        } else if key == "cooccurrence_table" {
            let mut neighbors = std::collections::HashMap::<&str, Neighborhood>::new();
            // Preserve visible table order on ties. Rows from old tables without
            // scores stay comparable by count after switching result tables.
            plot.order = if order == NetworkOrder::Score
                && !indices
                    .iter()
                    .all(|&i| cell(i, "score").as_f64().is_some_and(f64::is_finite))
            {
                NetworkOrder::Count
            } else {
                order
            };
            for &i in indices {
                let ids = ["term_a", "term_b"].map(|k| cell(i, k).as_str().unwrap_or_default());
                if ids.iter().any(|id| id.is_empty()) || ids[0] == ids[1] {
                    continue;
                }
                let score = cell(
                    i,
                    if plot.order == NetworkOrder::Score {
                        "score"
                    } else {
                        "cooccurrence_count"
                    },
                )
                .as_f64()
                .unwrap_or(0.);
                for (side, term) in ids.into_iter().enumerate() {
                    neighbors.entry(term).or_default().push(
                        Neighbor {
                            score,
                            index: i,
                            center_target: side == 1,
                        },
                        plot.order == NetworkOrder::Table,
                    );
                }
            }
            plot.neighbors = neighbors
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect();
        } else if matches!(key, "clustering_result" | "semantic_projection") {
            let semantic = key == "semantic_projection";
            plot.topic_colors = semantic
                && !indices
                    .iter()
                    .any(|&i| cell(i, "cluster_id").as_u64().is_some())
                && indices
                    .iter()
                    .any(|&i| cell(i, "topic_id").as_i64().is_some());
            let coords = indices
                .iter()
                .filter_map(|&i| {
                    Some((
                        cell(i, "x").as_f64()?,
                        cell(i, "y").as_f64()?,
                        if semantic {
                            if plot.topic_colors {
                                match cell(i, "topic_id").as_i64() {
                                    Some(t) if t < 0 => usize::MAX,
                                    Some(t) => t as usize,
                                    None => 0,
                                }
                            } else {
                                cell(i, "cluster_id").as_u64().unwrap_or(0) as usize
                            }
                        } else {
                            cell(i, "cluster_id").as_u64()? as usize
                        },
                        i,
                    ))
                })
                .collect::<Vec<_>>();
            let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
            for &(x, y, g, _) in &coords {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
                *plot.groups.entry(g).or_default() += 1;
            }
            plot.points = coords
                .into_iter()
                .map(|(x, y, g, i)| (fraction(x, x0, x1), 1. - fraction(y, y0, y1), g, i))
                .collect();
        }
        plot
    }
}

fn group_color(g: usize, p: Palette) -> u32 {
    let colors = [
        brand(p),
        teal(p),
        p.card[3],
        p.amber,
        p.minus,
        0x7ea23f,
        0xda62c3,
        0x22a7c9,
    ];
    colors[g % colors.len()]
}
impl Studio {
    pub(crate) fn chart_choices(&self) -> Box<dyn Iterator<Item = (usize, String)> + '_> {
        let Some(selected) = self.grid.items.selected else {
            return Box::new(std::iter::empty());
        };
        self.analysis
            .plot
            .choices(&self.analysis.key, selected, self.analysis.flip, |i, k| {
                self.cell(i, k)
            })
    }

    pub(crate) fn select_chart_item(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if pair_key(&self.analysis.key) || result_base(&self.analysis.key) == "cooccurrence_table" {
            self.analysis.flip = x_flip(self, i);
        }
        self.select_point(i, w, cx);
    }

    fn select_point(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.grid.items.position(index) {
            self.analysis.compact_chart = false;
            self.grid.items.select_at(at);
            self.grid.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn figure_marks(
        &self,
        image: &std::sync::Arc<RenderImage>,
        h: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let scale = ((h - 24.) / 740.)
            .min((self.panel_width - 86.) / 1200.)
            .max(0.01);
        let plot = &self.analysis.plot;
        let stage = div()
            .relative()
            .flex_shrink_0()
            .w(px(1200. * scale))
            .h(px(740. * scale))
            .child(
                img(image.clone())
                    .object_fit(ObjectFit::Contain)
                    .size_full(),
            )
            .children(plot.marks.iter().enumerate().filter_map(|(ordinal, m)| {
                let (index, label) = plot.terms.get(m.row)?;
                let index = *index;
                let tip = format!("{label} · 单击定位，双击追溯。Ctrl 多选，Shift 框选可见标记");
                let chosen = self.analysis.brush.contains(index);
                let hit = div()
                    .id(("figure-mark", ordinal))
                    .size_full()
                    .cursor_pointer()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(transparent_black())
                    .when(chosen, |d| {
                        d.border_2()
                            .border_color(rgb(0xae4900))
                            .bg(rgba(0xffb90029))
                    })
                    .hover(move |d| d.border_color(rgb(brand(p))).bg(rgba(0x2599ef14)))
                    .aria_label(tip.clone())
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        let m = e.modifiers();
                        if m.control || m.platform || m.shift {
                            s.brush_mark(index, m.shift, w, cx);
                            return;
                        }
                        s.analysis.brush = Default::default();
                        s.select_chart_item(index, w, cx);
                        if e.click_count() >= 2
                            && s.grid.items.selected == Some(index)
                            && s.can_trace()
                        {
                            s.request_trace(w, cx);
                        }
                    }));
                let width = (m.w * scale).max(14.);
                let height = (m.h * scale).max(14.);
                Some(
                    overview::tutorial::probe(format!("figure-hit-{ordinal}"), hit)
                        .absolute()
                        .left(px((m.x + m.w / 2.) * scale - width / 2.))
                        .top(px((m.y + m.h / 2.) * scale - height / 2.))
                        .w(px(width))
                        .h(px(height)),
                )
            }));
        let area = row().w_full().justify_center().items_center().child(stage);
        #[cfg(feature = "capture")]
        let area = area.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("figure-stage", &bounds, cx);
        });
        area
    }

    pub(super) fn chart(&self, h: f32, p: Palette, cx: &Context<Self>) -> Div {
        let plot = &self.analysis.plot;
        let mut wrap = paper(p)
            .h(px(h))
            .flex_shrink_0()
            .px(px(17.))
            .py(px(12.))
            .gap(px(9.));
        let record = self.selected();
        let Some(r) = record.as_deref() else {
            return div();
        };
        let key = result_base(&self.analysis.key);
        if let Some(figure) = &plot.figure {
            return match figure {
                Ok(image) => wrap
                    .relative()
                    .child(self.figure_marks(image, h, p, cx))
                    .child(
                        div()
                            .absolute()
                            .right(px(10.))
                            .bottom(px(8.))
                            .child(self.save_chart_button(h, p, cx)),
                    ),
                Err(reason) => wrap.child(tiny(format!("图表预览失败 · {reason}"), p)),
            };
        }
        if key == "semantic_projection" {
            let method = field(r, "method").to_ascii_uppercase();
            return wrap
                .child(
                    row()
                        .child(heading(format!("语义地图   ·   {method}"), p))
                        .child(gap())
                        .child(tiny(
                            format!("{} 个点   ·   点击定位", count(plot.points.len())),
                            p,
                        ))
                        .child(self.save_chart_button(h, p, cx)),
                )
                .child(self.scatter(p, h, cx));
        }
        if pair_key(key) || key == "cooccurrence_table" {
            let Some(graph) = self.network_view(r, h) else {
                return div();
            };
            let semantic = pair_key(key);
            let direction = if plot.order == NetworkOrder::Table {
                "按表序"
            } else {
                "降序"
            };
            let info = format!(
                "{} / {} 条 · {}{direction}",
                graph.links.len(),
                count(graph.total),
                graph.metric
            );
            return wrap
                .child(
                    row()
                        .gap(px(7.))
                        .child(heading(visible::network_title(key), p).min_w_0())
                        .child(tiny(info, p).min_w_0())
                        .child(gap())
                        .when(!semantic, |d| {
                            d.child(
                                mini(
                                    "network-options",
                                    Icon::SlidersHorizontal,
                                    "设置关系数量与排序",
                                    p,
                                )
                                .guided(self, p)
                                .on_click(
                                    cx.listener(move |s, _, w, cx| s.network_options(h, w, cx)),
                                ),
                            )
                        })
                        .child(
                            link(
                                "flip-pair",
                                if semantic {
                                    "切换中心"
                                } else {
                                    "切换中心词"
                                },
                                p,
                            )
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.analysis.flip = !s.analysis.flip;
                                cx.notify();
                            })),
                        )
                        .child(self.save_chart_button(h, p, cx)),
                )
                .child(self.network(&graph.center, &graph.links, p, cx));
        }
        if score_fields(key).is_some() {
            let title = if key == "semantic_search" {
                retrieval::label(self.retrieval_score())
            } else {
                plot.title
            };
            let info = row()
                .child(heading(title, p))
                .child(gap())
                .when(self.panel_width > 615., |d| {
                    d.child(tiny("点击图条定位对应记录", p))
                })
                .when(!plot.scores.is_empty(), |d| {
                    d.child(self.save_chart_button(h, p, cx))
                });
            if plot.scores.is_empty() {
                return wrap
                    .child(info)
                    .child(tiny("当前筛选范围内没有可比较的分数", p));
            }
            let limit = visible::score_limit(h);
            let bars = &plot.scores[..limit.min(plot.scores.len())];
            let upper = bars[0].1.max(0.);
            let lower = bars[bars.len() - 1].1.min(0.);
            let zero = fraction(0., lower, upper);
            return wrap.child(info).child(col().gap(px(3.)).children(
                bars.iter().enumerate().map(|(order, (name, v, i))| {
                    let index = *i;
                    let selected = Some(index) == self.grid.items.selected;
                    let endpoint = fraction(*v, lower, upper);
                    let color = if *v < 0. {
                        p.minus
                    } else if selected {
                        brand(p)
                    } else {
                        teal(p)
                    };
                    let value = if key == "semantic_search" {
                        search_number(*v)
                    } else {
                        format!("{v:.4}")
                    };
                    let evidence = score_evidence(key, |field| self.cell(index, field));
                    let mut label = format!("{name}\n{title} {value}");
                    if !evidence.is_empty() {
                        label.push('\n');
                        label.push_str(&evidence);
                    }
                    tap(("result-score", index))
                        .w_full()
                        .h(px(29.))
                        .gap(px(8.))
                        .aria_label(label.clone())
                        .rounded(px(6.))
                        .px(px(5.))
                        .when(selected, |d| d.bg(tint(brand(p), 14)))
                        .hover(move |s| s.bg(tint(p.blue, 18)))
                        .child(tiny(format!("{:02}", order + 1), p).flex_shrink_0())
                        .child(
                            text(name.to_owned(), 13., ink(p))
                                .w(relative(0.42))
                                .truncate(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(7.))
                                .rounded(px(3.))
                                .relative()
                                .bg(rgb(line(p)))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(-2.))
                                        .h(px(11.))
                                        .w(px(1.))
                                        .left(relative(zero))
                                        .bg(rgb(muted(p))),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(relative(zero.min(endpoint)))
                                        .w(relative((endpoint - zero).abs()))
                                        .rounded(px(3.))
                                        .h_full()
                                        .bg(rgb(color)),
                                ),
                        )
                        .child(
                            bold(value, 13., color)
                                .w(px(76.))
                                .text_right()
                                .flex_shrink_0(),
                        )
                        .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                        .on_click(cx.listener(move |s, _, w, cx| s.select_point(index, w, cx)))
                }),
            ));
        }
        if result_base(&self.analysis.key) == "similarity_table" {
            let score = r["similarity"].as_f64().unwrap_or_default();
            let doc = |suffix: &str, color: u32| {
                let title = string(&r[format!("title_{suffix}")]);
                let info = ["institution", "year"]
                    .map(|field| string(&r[format!("{field}_{suffix}")]))
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join("   ·   ");
                let id = string(&r[format!("doc_id_{suffix}")]);
                col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .justify_center()
                    .rounded(px(11.))
                    .bg(tint(color, 13))
                    .px(px(14.))
                    .gap(px(if h > 184. { 7. } else { 3. }))
                    .child(bold(format!("文档 {suffix}   ·   {id}"), 12., color).truncate())
                    .child(
                        bold(
                            if title.is_empty() {
                                "未命名文档".to_owned()
                            } else {
                                title
                            },
                            if h > 184. { 17. } else { 14. },
                            ink(p),
                        )
                        .truncate(),
                    )
                    .when(!info.is_empty(), |d| d.child(tiny(info, p)))
            };
            let method = visible::similarity_method(r);
            return wrap
                .child(
                    row()
                        .child(heading("相似文档", p))
                        .child(gap())
                        .child(tiny("选择下方记录，对照两篇文档", p))
                        .child(self.save_chart_button(h, p, cx)),
                )
                .child(
                    row()
                        .flex_1()
                        .min_h_0()
                        .items_stretch()
                        .gap(px(16.))
                        .child(doc("a", brand(p)))
                        .child(
                            col()
                                .w(px(if self.panel_width > 780. { 148. } else { 100. }))
                                .justify_center()
                                .gap(px(6.))
                                .items_center()
                                .child(bold(
                                    format!("{:.2}%", score * 100.),
                                    if h > 184. { 24. } else { 19. },
                                    ink(p),
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(5.))
                                        .bg(rgb(line(p)))
                                        .rounded_full()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .w(relative(score.clamp(0., 1.) as f32))
                                                .h_full()
                                                .rounded_full()
                                                .bg(gradient(brand(p), teal(p), 90.)),
                                        ),
                                )
                                .child(tiny(method.to_string(), p)),
                        )
                        .child(doc("b", teal(p))),
                );
        }
        if result_base(&self.analysis.key) == "clustering_result" {
            return wrap
                .child(
                    row()
                        .child(heading("文档聚类", p))
                        .child(gap())
                        .child(tiny(
                            format!("{} 个分组   ·   点击圆点定位文档", plot.groups.len()),
                            p,
                        ))
                        .child(self.save_chart_button(h, p, cx)),
                )
                .child(self.scatter(p, h, cx));
        }
        if result_base(&self.analysis.key) == "term_year_table" {
            let term = field(r, "term");
            let Some(all) = plot.years.get(term) else {
                return div();
            };
            let bars = visible::years(all, self.panel_width, self.grid.items.selected);
            let max = bars.iter().map(|v| v.1).max().unwrap_or(1).max(1);
            return wrap
                .child(
                    row()
                        .child(heading(format!("「{}」的年度词频", clip(term, 16)), p))
                        .child(gap())
                        .child(tiny(
                            format!("显示 {} / {} 个有记录的年份", bars.len(), all.len()),
                            p,
                        ))
                        .child(self.save_chart_button(h, p, cx)),
                )
                .child(
                    row()
                        .flex_1()
                        .items_end()
                        .children(bars.iter().map(|&(year, v, i)| {
                            let active = Some(i) == self.grid.items.selected;
                            tap(("year-point", i))
                                .aria_label(format!("{year} 年 {v} 次"))
                                .flex_col()
                                .flex_1()
                                .gap(px(3.))
                                .items_center()
                                .rounded(px(7.))
                                .hover(move |s| s.bg(tint(p.blue, 18)))
                                .child(bold(
                                    v.to_string(),
                                    12.,
                                    if active { brand(p) } else { muted(p) },
                                ))
                                .child(
                                    div()
                                        .w(relative(0.62))
                                        .max_w(px(48.))
                                        .h(px(((h - 105.) * v as f32 / max as f32).max(2.)))
                                        .rounded_t(px(5.))
                                        .bg(if active {
                                            gradient(0x109ad7, 0x225ed3, 180.)
                                        } else {
                                            gradient(0x79c4ea, 0x5392e8, 180.)
                                        }),
                                )
                                .child(tiny(year.to_string(), p))
                                .on_click(cx.listener(move |s, _, w, cx| s.select_point(i, w, cx)))
                        })),
                );
        }
        if plot.ranks.is_empty() {
            return div();
        }
        let limit = visible::rank_limit(h);
        let bars = ranked_bars(
            "result-bars",
            p,
            brand(p),
            plot.ranks.iter().take(limit).map(|(label, n, i)| {
                RankedItem::new(
                    format!("r{i}"),
                    self.phrase_title(label).unwrap_or(label).to_owned(),
                    *n,
                    *i,
                )
            }),
            cx.listener(|s, &i: &usize, w, cx| s.select_point(i, w, cx)),
        );
        let (label, value) = self.rank_detail(key, r);
        let title = self.rank_title();
        let hint = if self.panel_width < 620. {
            "点击定位"
        } else {
            "点击图条定位对应记录"
        };
        wrap = wrap.child(
            row()
                .child(heading(title, p).min_w_0())
                .child(gap())
                .when(self.panel_width > 475., |d| {
                    d.child(tiny(hint, p).flex_shrink_0())
                })
                .child(self.save_chart_button(h, p, cx)),
        );
        wrap.child(
            row()
                .flex_1()
                .items_stretch()
                .gap(px(21.))
                .map(|d| self.orb_mark(d.relative(), crate::coach::Subject::Reading))
                .child(col().flex_1().child(bars))
                .child(
                    col()
                        .w(relative(0.36))
                        .rounded(px(12.))
                        .bg(rgb(wash(p)))
                        .justify_center()
                        .px(px(16.))
                        .gap(px(5.))
                        .when(h > 185., |d| d.child(tiny("当前选中", p)))
                        .child(bold(label, 19., ink(p)).truncate())
                        .child(tiny(value, p).truncate())
                        .when(key == "frequency_table", |d| {
                            d.child(tiny(self.frequency_detail(r).1, p).truncate())
                        }),
                ),
        )
    }
    fn rank_title(&self) -> SharedString {
        // The full key identifies the publishing branch, even though both
        // archived and packed plots aggregate by the base table schema.
        let trace = self.analysis.quick.as_ref().or_else(|| {
            self.project()
                .and_then(Project::latest)
                .map(|run| &run["execution_plan"])
        });
        rank_heading(&self.analysis.key, self.analysis.plot.title, trace)
    }
    fn rank_detail(&self, key: &str, r: &Value) -> (String, String) {
        let item = fields(&self.analysis.key).map_or("", |v| v.0);
        let label = if key == "semantic_clusters" {
            format!("组 {}", r["cluster_id"])
        } else if key == "semantic_topics" {
            if r["topic_id"] == -1 {
                "未归入主题".to_owned()
            } else {
                format!("主题 {}", r["topic_id"])
            }
        } else if item == "selected" {
            field(r, "term").to_owned()
        } else if item == "rule_type" {
            dictionary::dictionary_label(field(r, item)).to_owned()
        } else {
            string(&r[item])
        };
        let label = self.phrase_title(&label).unwrap_or(&label).to_owned();
        let value = match result_base(&self.analysis.key) {
            "frequency_table" => self.frequency_detail(r).0,
            "term_document_table" => format!(
                "文档内 {} 次   ·   {}",
                r["term_count_in_doc"],
                field(r, "doc_id")
            ),
            "selected_feature_terms" => {
                format!("得分 {}   ·   第 {} 位", display(&r["score"]), r["rank"])
            }
            "institution_group_summary" => format!(
                "有机构 {} / {} 篇   ·   过滤 {} 个单元",
                r["with_institution"], r["document_count"], r["excluded_cells"]
            ),
            "document_group_summary" | "topic_summary_table" => {
                format!("{} 篇   ·   {}", r["document_count"], field(r, "top_terms"))
            }
            "semantic_keywords" if r["mmr_score"].is_number() => {
                format!("第 {} 位  ·  MMR {}", r["rank"], display(&r["mmr_score"]))
            }
            "keyword_result" | "semantic_keywords" => {
                format!("得分 {}   ·   第 {} 位", display(&r["score"]), r["rank"])
            }
            "semantic_clusters" => format!(
                "{} 项   ·   与中心的相似度 {}",
                r["size"],
                display(&r["similarity"])
            ),
            "semantic_topics" => string(&r["label"]),
            "semantic_embedding" => format!("{}  ·  {} 维", field(r, "model"), r["dimensions"]),
            "semantic_sentiment" => format!("正向得分 {}", display(&r["positive_score"])),
            "semantic_stance" => string(&r["claim"]),
            "semantic_zero_shot" => format!("得分 {}", display(&r["score"])),
            "semantic_ner" => string(&r["entity"]),
            "audit_table" => format!(
                "{}  →  {}",
                field(r, "source_term"),
                match field(r, "action") {
                    "drop" => "移除",
                    "replace" | "protect" => field(r, "target_term"),
                    "keep" => "保留",
                    v => v,
                }
            ),
            "keyword_cluster_result" => {
                format!("{}  ·  分组 {}", field(r, "term"), r["cluster_id"])
            }
            _ => self
                .grid
                .items
                .ordinal()
                .map_or_else(String::new, |i| format!("当前行  ·  {}", count(i))),
        };
        (label, value)
    }
    fn scatter(&self, p: Palette, h: f32, cx: &Context<Self>) -> Div {
        let plot = &self.analysis.plot;
        let selected = self.grid.items.selected;
        let points = &plot.points;
        let semantic = result_base(&self.analysis.key) == "semantic_projection";
        let label = selected
            .map(|i| {
                let title = first_text(&[self.cell(i, "title")]);
                if semantic {
                    edge_caption(
                        first_text(&[self.cell(i, "unit_id"), self.cell(i, "doc_id")]),
                        title,
                    )
                } else {
                    title.to_owned()
                }
            })
            .unwrap_or_default();
        let point_color = |g| {
            if semantic && g == usize::MAX {
                muted(p)
            } else {
                group_color(g, p)
            }
        };
        let step = plot.scatter_step();
        let mut stage = div().relative().flex_1().m(px(9.));
        for f in [0., 0.25, 0.5, 0.75, 1.] {
            stage = stage
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(relative(f))
                        .w_full()
                        .h(px(1.))
                        .bg(rgb(line(p))),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(f))
                        .top_0()
                        .h_full()
                        .w(px(1.))
                        .bg(rgb(line(p))),
                );
        }
        for &(x, y, g, i) in plot.scatter_points(selected) {
            let picked = Some(i) == selected;
            let group = group_name(g, semantic, plot.topic_colors);
            let ident = if semantic {
                format!(
                    "   ·   {}",
                    identity(self.cell(i, "unit_id"), self.cell(i, "doc_id"))
                )
            } else {
                String::new()
            };
            let tooltip = format!(
                "{group}{ident}  ·  {}\nx = {}   y = {}",
                clip(self.cell(i, "title").as_str().unwrap_or_default(), 120),
                display(self.cell(i, "x")),
                display(self.cell(i, "y"))
            );
            let color = point_color(g);
            let d = if picked {
                16.
            } else if points.len() > 180 {
                7.
            } else {
                11.
            };
            stage = stage.child(
                div()
                    .id(("point", i))
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .mt(px(-d / 2.))
                    .ml(px(-d / 2.))
                    .cursor_pointer()
                    .aria_label(tooltip.clone())
                    .size(px(d))
                    .rounded_full()
                    .bg(tint(color, if picked { 255 } else { 187 }))
                    .border(px(if picked { 2.2 } else { 1. }))
                    .border_color(rgb(area(p)))
                    .when(picked, |d| {
                        d.shadow(vec![
                            BoxShadow::new(px(0.), px(0.), tint(color, 70).into())
                                .spread_radius(px(3.)),
                        ])
                    })
                    .hover(move |s| s.bg(rgb(color)).border_color(rgb(color)))
                    .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| s.select_point(i, w, cx))),
            );
        }
        let shown = visible::group_limit(h);
        let legend = col()
            .w(relative(0.28))
            .gap(px(4.))
            .justify_center()
            .child(bold(label, 13., ink(p)).truncate())
            .children(plot.groups.iter().take(shown).map(|(&g, &n)| {
                row()
                    .gap(px(7.))
                    .child(dot(point_color(g)))
                    .child(tiny(group_name(g, semantic, plot.topic_colors), p).truncate())
                    .child(gap())
                    .child(
                        tiny(
                            format!("{} {}", count(n), if semantic { "项" } else { "篇" }),
                            p,
                        )
                        .flex_shrink_0(),
                    )
            }))
            .when(plot.groups.len() > shown || step > 1, |d| {
                d.child(tiny(
                    if step > 1 {
                        format!("每 {step} {}显示一点", if semantic { "项" } else { "篇" })
                    } else {
                        format!("还有 {} 组", plot.groups.len() - shown)
                    },
                    p,
                ))
            });
        row()
            .flex_1()
            .items_stretch()
            .gap(px(19.))
            .child(stage)
            .child(legend)
    }

    fn network(&self, center: &str, nodes: &[Connection], p: Palette, cx: &Context<Self>) -> Div {
        let connections = nodes
            .iter()
            .enumerate()
            .map(|(j, node)| {
                let right = j % 2 == 1;
                let count = if right {
                    nodes.len() / 2
                } else {
                    nodes.len().div_ceil(2)
                };
                let y = (j / 2) as f32 / count as f32 + 0.5 / count as f32;
                (if right { 0.78 } else { 0.22 }, y, node.strength)
            })
            .collect::<Vec<_>>();
        let edges = connections.clone();
        div()
            .relative()
            .flex_1()
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, w, _| {
                        let at =
                            |x: f32, y: f32| b.origin + point(b.size.width * x, b.size.height * y);
                        for (x, y, ratio) in edges {
                            let mut path = PathBuilder::stroke(px(1. + ratio * 3.5));
                            path.move_to(at(0.5, 0.5));
                            path.cubic_bezier_to(
                                at(x, y),
                                at(0.5 + (x - 0.5) * 0.65, 0.5),
                                at(0.5 + (x - 0.5) * 0.43, y),
                            );
                            if let Ok(line) = path.build() {
                                w.paint_path(line, tint(teal(p), (ratio * 116.) as u8 + 61))
                            }
                        }
                    },
                )
                .size_full(),
            )
            .child(
                row()
                    .absolute()
                    .left(relative(0.39))
                    .top(relative(0.5))
                    .mt(px(-17.))
                    .h(px(34.))
                    .w(relative(0.22))
                    .px(px(12.))
                    .justify_center()
                    .rounded(px(16.))
                    .bg(rgb(brand(p)))
                    .child(
                        bold(
                            center.to_owned(),
                            14.,
                            if p.dark { 0x122847 } else { 0xffffff },
                        )
                        .truncate(),
                    ),
            )
            .children(nodes.iter().zip(connections).map(|(node, (x, y, _))| {
                let i = node.index;
                let label = node.tooltip.clone();
                tap(("neighbor", i))
                    .absolute()
                    .aria_label(label.clone())
                    .left(relative(if x > 0.5 { 0.74 } else { 0. }))
                    .top(relative(y))
                    .mt(px(-14.))
                    .w(relative(0.26))
                    .h(px(28.))
                    .rounded(px(10.))
                    .bg(rgb(wash(p)))
                    .border_1()
                    .border_color(rgb(line(p)))
                    .gap(px(6.))
                    .px(px(11.))
                    .hover(move |d| d.border_color(rgb(teal(p))))
                    .child(text(node.name.clone(), 13., ink(p)).min_w_0().truncate())
                    .child(gap())
                    .child(bold(node.quantity.clone(), 13., teal(p)).flex_shrink_0())
                    .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| s.select_chart_item(i, w, cx)))
            }))
    }
}

fn x_flip(s: &Studio, i: usize) -> bool {
    s.grid.items.selected.is_some_and(|j| {
        if pair_key(&s.analysis.key) {
            let [u, d, _] = endpoints(s.analysis.flip);
            let [v, e, _] = endpoints(true);
            first_text(&[s.cell(j, u), s.cell(j, d)]) == first_text(&[s.cell(i, v), s.cell(i, e)])
        } else {
            s.cell(j, if s.analysis.flip { "term_b" } else { "term_a" }) == s.cell(i, "term_b")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::Plot;
    use serde_json::json;

    fn chart_title(key: &str, trace: &serde_json::Value) -> String {
        let (_, _, fallback) = super::fields(key).unwrap();
        super::rank_heading(key, fallback, Some(trace)).to_string()
    }

    #[test]
    fn keyword_rank_headings_resolve_shared_owners_and_individual_branches() {
        let trace = json!({
            "analysis_outputs":{
                "keyword_result__2":{"node_id":"terms"},
                "semantic_keywords__3":{"node_id":"phrases"}
            },
            "operations":{
                "keyword_extraction":{"details":{"keyword_method":"yake"}},
                "@terms":{"details":{"keyword_method":"nc_value"}},
                "semantic_keywords":{"details":{"shared_with":"semantic_embedding"}},
                "semantic_embedding":{"details":{"analysis":{"keywords":{"method":"document_phrase_cosine"}}}},
                "@phrases":{"details":{"semantic_operator":"semantic_keywords","shared_with":"@embed"}},
                "@embed":{"details":{"analysis":{"keywords":{"method":"embedrank","mmr":true}}}}
            }
        });
        assert_eq!(chart_title("keyword_result", &trace), "YAKE · 覆盖文档数");
        assert_eq!(
            chart_title("keyword_result__2", &trace),
            "NC-Value · 覆盖文档数"
        );
        assert_eq!(
            chart_title("semantic_keywords", &trace),
            "KeyBERT · 覆盖单元数"
        );
        assert_eq!(
            chart_title("semantic_keywords__3", &trace),
            "EmbedRank + MMR · 覆盖单元数"
        );
    }

    #[test]
    fn incomplete_audits_preserve_generic_titles_and_quick_uses_actual_method() {
        let trace = json!({
            "options":{"keyword_method":"rake"},
            "operations":{
                "keyword_extraction":{"details":{"requested_keyword_method":"auto"}},
                "semantic_keywords":{"details":{"shared_with":"missing"}}
            }
        });
        assert_eq!(chart_title("keyword_result", &trace), "关键词覆盖文档数");
        assert_eq!(
            chart_title("semantic_keywords", &trace),
            "语义关键词覆盖单元数"
        );
        let quick =
            json!({"keyword_label":"自动 · 平滑 TF-IDF","options":{"keyword_method":"auto"}});
        assert_eq!(chart_title("keyword_result", &quick), "TF-IDF · 覆盖文档数");
        assert_eq!(chart_title("frequency_table", &quick), "高频词");
        assert_eq!(chart_title("keyword_result__2", &quick), "关键词覆盖文档数");
    }
    #[test]
    fn semantic_scatter_can_use_topics_or_no_groups_and_preserves_physical_rows() {
        let rows = [
            json!({"unit_id":"D#2","doc_id":"D","x":0.25,"y":1.,"topic_id":-1}),
            json!({"unit_id":"D#4","doc_id":"D","x":0.25,"y":-1.,"topic_id":9}),
            json!({"unit_id":"E#3","doc_id":"E","x":0.3,"y":0.0,"topic_id":8}),
        ];
        let plot = Plot::prepare("semantic_projection", &rows, &[1, 0]);
        assert_eq!(plot.points, [(0.5, 1., 9, 1), (0.5, 0., usize::MAX, 0)]);
        assert!(plot.topic_colors);
        assert_eq!(super::group_name(usize::MAX, true, true), "未归组");
        assert_eq!(super::group_name(0, true, false), "全部");
        let rows = [json!({"doc_id":"E","x":1.,"y":0.})];
        let plot = Plot::prepare("semantic_projection", &rows, &[0]);
        assert_eq!(plot.points, [(0.5, 0.5, 0, 0)]);
        assert!(!plot.topic_colors);
    }

    #[test]
    fn semantic_network_uses_unit_identity_and_orders_both_endpoints() {
        let rows = [
            json!({"source_doc_id":"D","target_doc_id":"D","source_unit_id":"D#1","target_unit_id":"D#2","similarity":0.9}),
            json!({"source_doc_id":"D","target_doc_id":"D","source_unit_id":"D#2","target_unit_id":"D#3","similarity":0.98}),
            json!({"source_doc_id":"D","target_doc_id":"D","source_unit_id":"D#4","target_unit_id":"D#2","similarity":-0.3}),
        ];
        for key in ["semantic_neighbors", "semantic_duplicates"] {
            let plot = Plot::prepare(key, &rows, &[0, 2, 1]);
            assert_eq!(plot.similar.len(), 4);
            let edges = &plot.similar["D#2"].best;
            assert_eq!(edges.iter().map(|e| e.index).collect::<Vec<_>>(), [1, 0, 2]);
            assert!(!edges[0].center_target);
            assert!(edges[1].center_target);
            assert_eq!(edges[2].score, -0.3);
            assert_eq!(Plot::prepare(key, &rows, &[0]).similar["D#2"].total, 1);
        }
    }

    #[test]
    fn research_hints_reference_the_actual_horizon_and_do_not_claim_causality() {
        let row =
            json!({"source_year":2001,"target_year":2011,"prior_count":512,"horizon_capped":true});
        let hint = super::score_evidence("research_transfer", |k| &row[k]);
        assert!(
            hint.contains("2001 年 → 2011 年") && hint.contains("512 篇") && hint.contains("上限")
        );
        assert!(hint.contains("不能据此判定"));
        let row = json!({"doc_id":"R","matched_doc_id":"Q","matched_year":1980,"prior_count":8,"horizon_capped":false});
        let hint = super::score_evidence("research_novelty", |k| &row[k]);
        assert!(hint.contains("Q") && hint.contains("1980") && !hint.contains("上限"));
        let row = json!({"papers":8,"patents":2,"total_papers":60,"total_patents":45});
        let hint = super::score_evidence("research_gaps", |k| &row[k]);
        assert!(hint.contains("8 / 60") && hint.contains("2 / 45"));
    }

    #[test]
    fn network_preview_carries_total_degree_over_its_display_limit() {
        let rows: Vec<_> = (0..40)
            .map(|i| {
                json!({
                    "source_doc_id":"R", "target_doc_id":format!("S{i}"),"similarity":i as f64/40.
                })
            })
            .collect();
        let plot = Plot::prepare("semantic_neighbors", &rows, &(0..40).collect::<Vec<_>>());
        let n = &plot.similar["R"];
        assert_eq!(n.total, 40);
        assert_eq!(n.best.len(), 8);
        assert_eq!(n.best[0].index, 39);
    }

    #[test]
    fn signed_rerank_results_and_growth_tables_retain_real_scores() {
        let rows = [
            json!({"doc_id":"a","rerank_logit":-2.3,"score":0.9}),
            json!({"doc_id":"b","rerank_logit":1.5,"score":0.45}),
            json!({"doc_id":"c","rerank_logit":0.0,"score":0.55}),
        ];
        let scores = Plot::prepare("semantic_rerank", &rows, &[0, 1, 2]).scores;
        assert_eq!(
            scores,
            [
                ("b".into(), 1.5, 1),
                ("c".into(), 0., 2),
                ("a".into(), -2.3, 0)
            ]
        );
        let growth = [json!({"topic_id":3,"change_pp":4.75,"year":2024})];
        let scores = Plot::prepare("research_emerging", &growth, &[0]).scores;
        assert_eq!(scores[0].1, 4.75);
        assert!(scores[0].0.contains("2024"));
        assert!(
            Plot::prepare("research_novelty", &growth, &[0])
                .scores
                .is_empty()
        );
    }

    #[test]
    fn packed_semantics_match_dynamic_cells_at_different_filter_positions() {
        let records=(0..6000).map(|i|json!({
            "doc_id":format!("D{i}"),"source_doc_id":format!("D{}",i%1500),
            "target_doc_id":format!("D{}",1500+i%37),"similarity":i as f64/6000.,
            "rank":i,"score":i as f64/6000.,"topic_id":i%23,"label":format!("主题 {}",i%23),
            "x":(i%31) as f64,"y":(i%17) as f64,"entity_type":if i%2==0 {"地点"}else{"机构"},
        })).collect::<Vec<_>>();
        let packed =
            crate::table::Packed::decode(&serde_json::to_vec(&records).unwrap(), records.len())
                .unwrap();
        let indices = (0..records.len()).rev().step_by(3).collect::<Vec<_>>();
        for key in [
            "semantic_projection",
            "semantic_neighbors",
            "semantic_topics",
            "semantic_ner",
            "semantic_search",
        ] {
            assert!(super::supported(key));
            let actual = Plot::from_packed(key, &indices, &packed);
            let expected = Plot::prepare(key, &records, &indices);
            assert_eq!(actual.points, expected.points);
            assert_eq!(actual.similar, expected.similar);
            assert_eq!(actual.scores, expected.scores);
            assert_eq!(actual.ranks, expected.ranks);
        }
    }

    #[test]
    fn institution_charts_sum_fractional_credit_and_accept_legacy_rows() {
        for key in [
            "institution_keyword_cooccurrence",
            "institution_topic_cooccurrence",
        ] {
            let rows = vec![
                serde_json::json!({"institution":"甲","cooccurrence_count":1,"contribution":0.5}),
                serde_json::json!({"institution":"甲","cooccurrence_count":1,"contribution":0.25}),
                serde_json::json!({"institution":"乙","cooccurrence_count":1}),
            ];
            let chart = super::Plot::prepare(key, &rows, &[0, 1, 2]);
            assert_eq!(
                chart.scores,
                vec![("乙".into(), 1., 2), ("甲".into(), 0.75, 0)]
            );
        }
    }
    #[test]
    fn packed_ranks_keep_ties_zeros_and_first_visible_record() {
        let records=(0..11000).map(|i|json!({"term":format!("数据{}",i%201),"term_count_in_doc":i%7,"keyword":format!("词{}",i%69),"scope":if i%3==0{"project"}else{"document"}})).collect::<Vec<_>>();
        let packed =
            crate::table::Packed::decode(&serde_json::to_vec(&records).unwrap(), records.len())
                .unwrap();
        let ids = (0..records.len()).rev().step_by(5).collect::<Vec<_>>();
        for key in ["term_document_table", "keyword_result"] {
            assert_eq!(
                Plot::from_packed(key, &ids, &packed).ranks,
                Plot::prepare(key, &records, &ids).ranks
            );
        }
    }
    #[test]
    fn chart_choices_keep_each_visible_row_in_tiny_filtered_examples() {
        let records = (0..6).map(|i| json!({
            "doc_id":format!("文档{i}"), "title":format!("案例{i}"), "token_estimate": i+1,
            "cluster_id":1,"x":i,"y":0,"score":i as f64 / 10.,
            "term":"中心词","year":2020+i,"tf_in_year":i+1,
            "term_a":"中心词","term_b":format!("邻居{i}"),"cooccurrence_count":i+1,
            "source_doc_id":"中心文档","target_doc_id":format!("文档{i}"),"similarity":i as f64 / 10.
        })).collect::<Vec<_>>();
        for key in [
            "semantic_embedding",
            "semantic_search",
            "clustering_result",
            "semantic_projection",
            "term_year_table",
            "cooccurrence_table",
            "semantic_neighbors",
            "semantic_duplicates",
        ] {
            for ids in [&[3][..], &[4, 1, 3][..]] {
                let plot = Plot::prepare(key, &records, ids);
                let mut expected = ids.to_vec();
                expected.sort_unstable();
                let mut actual = plot
                    .choices(key, 3, false, |i, k| &records[i][k])
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                actual.sort_unstable();
                assert_eq!(actual, expected, "{key}");
                if key == "cooccurrence_table" || super::pair_key(key) {
                    assert_eq!(
                        plot.choices(key, 3, true, |i, k| &records[i][k])
                            .map(|(i, _)| i)
                            .collect::<Vec<_>>(),
                        [3],
                        "{key}"
                    );
                }
            }
        }
    }

    #[test]
    fn chart_choices_preserve_focus_outside_a_large_scatter_sample() {
        let mut plot = Plot::default();
        plot.points.extend((0..2800).map(|i| (0., 0., 1, i)));
        let empty = serde_json::Value::Null;
        let indices = plot
            .choices("clustering_result", 3, false, |_, _| &empty)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert_eq!(indices.len(), 1401);
        assert_eq!(&indices[..4], &[0, 2, 3, 4]);
    }

    #[test]
    fn use_visible_rows_and_both_directions() {
        let rows = [
            json!({"term_a":"甲","term_b":"乙","cooccurrence_count":157}),
            json!({"term_a":"乙","term_b":"丙","cooccurrence_count":312}),
        ];
        let plot = Plot::prepare("cooccurrence_table", &rows, &[0, 1]);
        assert_eq!(plot.neighbors["乙"].best[0].index, 1);
        assert_eq!(plot.neighbors["乙"].best[0].score, 312.);
        assert_eq!(
            Plot::prepare("cooccurrence_table", &rows, &[0]).neighbors["乙"]
                .best
                .len(),
            1
        );
    }
    #[test]
    fn aggregate_hits_and_document_counts_without_summary_duplicates() {
        let records = [
            json!({"rule_type":"stopwords","occurrences":4}),
            json!({"rule_type":"stopwords"}),
        ];
        let chart = Plot::prepare("audit_table", &records, &[0, 1]);
        assert_eq!(chart.ranks[0].1, 5);
        let records = [
            json!({"keyword":"知识","scope":"doc"}),
            json!({"keyword":"知识","scope":"project"}),
        ];
        let chart = Plot::prepare("keyword_result", &records, &[0, 1]);
        assert_eq!(chart.ranks[0].1, 1);
        assert!(super::supported("similarity_table"));
    }
    #[test]
    fn scatter_degenerate_axes_keep_original_indices() {
        let rows = [
            json!({"cluster_id":2,"x":0.3,"y":1.}),
            json!({"cluster_id":1,"x":0.3,"y":-2.}),
        ];
        let plot = Plot::prepare("clustering_result", &rows, &[1, 0]);
        assert_eq!(plot.points[0], (0.5, 1., 1, 1));
        assert_eq!(plot.groups[&2], 1);
    }
}
