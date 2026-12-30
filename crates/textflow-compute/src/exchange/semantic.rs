//! Run-specific interpretation for both freshly computed and archived HTML.
//! Never look up a currently installed model or re-apply today's defaults.
use serde_json::Value;
use std::collections::BTreeMap;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn number(value: &Value, before: &str, after: &str) -> String {
    value
        .as_u64()
        .map_or_else(String::new, |v| format!("{before}{v}{after}"))
}

fn threshold(value: &Value) -> String {
    value
        .as_f64()
        .filter(|v| (-1.0..=1.0).contains(v))
        .map_or_else(String::new, |v| format!("，最低余弦相似度为 {}", v as f32))
}

/// Accept (operation key, operation details) from a live report or a saved
/// execution plan. Aliases have no independent inference or model statistics.
pub fn semantic_notes<'a>(
    operations: impl IntoIterator<Item = (&'a str, &'a Value)>,
) -> Vec<String> {
    let mut groups = BTreeMap::new();
    let mut published = BTreeMap::<&str, BTreeMap<&str, u64>>::new();
    for (key, data) in operations {
        let owner = data["shared_with"].as_str().unwrap_or(key);
        let op = data["semantic_operator"].as_str().unwrap_or(key);
        if crate::semantic::NODES.iter().any(|&(name, _)| name == op) {
            published
                .entry(owner)
                .or_default()
                .insert(op, data["output_ordinal"].as_u64().unwrap_or(1));
        }
        if owner == key
            && (data["embedding"].is_object()
                || data["research"].is_object()
                || data["analysis"].is_object() && data["analysis"]["metric"] == "cosine"
                || data["batches"].is_array() && data["backend"].is_string()
                || crate::semantic::NODES
                    .iter()
                    .any(|&(name, _)| data[name].is_object()))
        {
            groups.insert(key, data);
        }
    }
    let mut out = Vec::new();
    for (key, data) in groups {
        let ops = published.remove(key).unwrap_or_default();
        let mut header = vec!["语义分析".to_owned()];
        for (field, label) in [("text_route", "文本路径"), ("analysis_pass", "分析分支")] {
            if let Some(n) = data[field].as_u64() {
                header.push(format!("{label} {n}"));
            }
        }
        for (op, ordinal) in &ops {
            if *ordinal > 1 {
                header.push(format!("{} · {ordinal}", super::table_label(op)));
            }
        }
        let e = &data["embedding"];
        let mut models = BTreeMap::new();
        for batch in data["batches"].as_array().into_iter().flatten() {
            let id = text(&batch["model"]);
            if !id.is_empty() {
                models.insert(id, crate::semantic::precision_label(batch));
            }
        }
        if let Some(id) = e["model"].as_str() {
            models.entry(id).or_insert("");
        }
        for key in [
            "semantic_sentiment",
            "semantic_ner",
            "semantic_zero_shot",
            "semantic_stance",
        ] {
            if let Some(id) = data[key]["model"].as_str() {
                models.entry(id).or_insert("");
            }
        }
        if !models.is_empty() {
            let labels: Vec<_> = models
                .into_iter()
                .map(|(id, precision)| {
                    if precision.is_empty() {
                        id.to_owned()
                    } else {
                        format!("{id} ({})", precision.to_ascii_uppercase())
                    }
                })
                .collect();
            header.push(labels.join("、"));
        }
        if let Some(backend) = data["backend"].as_str() {
            let name = crate::semantic::backend_label(backend);
            header.push(format!(
                "{name}{}",
                number(&data["threads"], " · 请求 ", " 个线程")
            ));
        }
        let mut line = header.join(" · ");
        line.push('。');
        if e.is_object() {
            let unit = match text(&e["unit"]) {
                "sentence" => "句子",
                "paragraph" => "段落",
                "document" => "文档",
                _ => "文本单元",
            };
            let source = match text(&e["source"]) {
                "original" => "原始正文",
                "title_body" => "标题与正文",
                "terms" => "过滤后的词项",
                _ => "所选文本",
            };
            line.push_str(&format!(
                "{source}按{unit}编码{}{}{}。长文本按各窗口的估计词元数加权平均后归一化。",
                number(&e["units"], "，共 ", " 个单元"),
                number(&e["dimensions"], "，向量维数为 ", ""),
                number(&e["skipped_empty"], "，跳过空文本 ", " 篇")
            ));
        }
        out.push(line);
        analysis(&mut out, data, &ops);
        research(&mut out, data);
        for (op, note) in [
            (
                "semantic_sentiment",
                "情感只区分正向与负向。模型来自中文酒店评论任务，请抽查本领域样本。",
            ),
            (
                "semantic_ner",
                "实体图按正文中的提及次数统计。同名提及可重复出现，字节区间从 0 起且不包含右端。",
            ),
            (
                "semantic_zero_shot",
                "零样本分类比较候选标签的蕴含分数。图表统计首选标签的文档数，分数受候选集合影响。",
            ),
            (
                "semantic_stance",
                "立场识别用蕴含、中性和矛盾推测对给定观点的态度。否定、转述和条件句需回到原文核对。",
            ),
        ] {
            let d = &data[op];
            if d.is_object() || ops.contains_key(op) {
                let mut note = note.to_owned();
                if op == "semantic_ner" {
                    let types = d["entity_types"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| {
                            crate::semantic::ENTITY_TYPES
                                .iter()
                                .find(|&&(id, _)| v == id)
                                .map(|&(_, label)| label)
                        })
                        .collect::<Vec<_>>();
                    if !types.is_empty() {
                        note.push_str(&format!(
                            "保留{}{}。",
                            types.join("、"),
                            number(&d["excluded_types"], "，按类型排除 ", " 处")
                        ));
                    }
                }
                if let Some(input) = d["input_source"].as_str() {
                    let source = match input {
                        "body" => "正文去掉同名标题行",
                        "title" => "仅标题",
                        _ => "导入正文",
                    };
                    let unit = match d["classification_unit"].as_str() {
                        Some("sentence") => "逐句分窗",
                        Some("paragraph") => "逐段分窗",
                        _ => "全文分窗",
                    };
                    note.push_str(&format!("本次读取{source}，{unit}，按窗口字数加权汇总。结果表按 Ctrl+E 可查原文与各窗分数。"));
                }
                if let Some(margin) = d["min_margin"].as_f64().filter(|v| *v > 0. && *v <= 1.) {
                    note.push_str(&format!(
                        "前两名分差低于 {} 时标为「待确认」。",
                        margin as f32
                    ));
                    if d["min_confidence"].as_f64().unwrap_or_default() == 0. {
                        note.push_str(&number(&d["low_confidence"], "待确认 ", " 篇。"));
                    }
                }
                if let Some(min) = d["min_confidence"].as_f64().filter(|v| *v > 0. && *v <= 1.) {
                    let min = min as f32;
                    let (decision, count) = if op == "semantic_ner" {
                        (
                            "不输出",
                            number(&d["low_confidence"], "。按置信度排除 ", " 处"),
                        )
                    } else {
                        (
                            "标为「待确认」并保留模型分数",
                            number(&d["low_confidence"], "。待确认 ", " 篇"),
                        )
                    };
                    note.push_str(&format!("置信度低于 {min} 时{decision}{count}。"));
                }
                out.push(note);
            }
        }
    }
    out
}

fn analysis(out: &mut Vec<String>, data: &Value, ops: &BTreeMap<&str, u64>) {
    let a = &data["analysis"];
    let o = &data["analysis_options"];
    let graph = &a["neighbors"];
    let mut near = match text(&graph["method"]) {
        "hnsw" => format!(
            "使用 HNSW 近似近邻图{}。候选按余弦排序，可能漏掉真实近邻。",
            number(&graph["k"], "，建图宽度为 ", "")
        ),
        "exact" => format!(
            "分块精确比较各单元的余弦相似度{}。",
            number(&graph["k"], "，建图宽度为 ", "")
        ),
        _ => String::new(),
    };
    let pairs = o["neighbors"] == true || ops.contains_key("semantic_neighbors");
    let duplicates = o["duplicates"] == true || ops.contains_key("semantic_duplicates");
    if pairs || duplicates {
        let k = |field: &str| {
            o["top_k"].as_u64().map_or_else(
                || "前 K 个".to_owned(),
                |n| {
                    let limit = o[field].as_u64().filter(|&v| v > 0).unwrap_or(n);
                    format!("前 {} 个", n.min(limit))
                },
            )
        };
        near.push_str("两方向的候选合并，每对只列一次。");
        if pairs {
            near.push_str(&format!(
                "近邻表各单元取{}近邻{}。连线不表示引用。",
                k("neighbor_limit"),
                threshold(&o["min_similarity"])
            ));
        }
        if duplicates {
            near.push_str(&format!("查重各单元取{}近邻{}。只标记疑似重复，不删除原文。即使精确建图也可能遗漏候选以外的重复对。",k("duplicate_limit"),threshold(&o["duplicate_threshold"])));
        }
    }
    if !near.is_empty() {
        out.push(near);
    }
    let search = &a["search"];
    if search.is_object() || ops.contains_key("semantic_search") {
        let method = match text(&search["method"]) {
            "bm25_rrf" => {
                "采用 BM25 词项排名和全量余弦排名的倒数排名融合（RRF）。得分越大排名越高，不能与余弦值直接比较。"
            }
            "cosine" if search["hybrid_requested"] == true && search["lexical_matches"] == 0 => {
                "BM25 没有词项命中，已回退到全量余弦检索。得分为余弦相似度。"
            }
            "cosine" => "对所有单元计算查询向量的余弦相似度，以该值排序。",
            _ => "记录缺少具体评分方法，请在本次查询内比较名次。",
        };
        let query = search["query"]
            .as_str()
            .map_or_else(String::new, |value| format!("「{value}」"));
        let mut settings = String::new();
        if search["hybrid_requested"] == true || search["method"] == "bm25_rrf" {
            if let (Some(k1), Some(b), Some(c)) = (
                search["k1"].as_f64(),
                search["b"].as_f64(),
                search["rrf_constant"].as_f64(),
            ) {
                settings.push_str(&format!("词项参数 k1={k1}、b={b}，融合常数 {c}。"));
            }
            if let (Some(s), Some(l)) = (
                search["semantic_weight"].as_f64(),
                search["lexical_weight"].as_f64(),
            ) {
                settings.push_str(&format!("语义权重 {s}，词项权重 {l}。"));
            }
            if search["method"] == "bm25_rrf" {
                settings.push_str("各路贡献为权重除以常数与名次之和，词项未命中的贡献为 0。");
            }
        }
        let filter = threshold(
            search
                .get("min_similarity")
                .unwrap_or(&o["search_min_similarity"]),
        );
        let filter = if filter.is_empty() {
            filter
        } else {
            format!("按原始向量筛选{filter}。")
        };
        out.push(format!(
            "语义检索{query}中，{method}{settings}{filter}{}",
            number(&search["top_k"], "最多保留 ", " 项。")
        ));
    }
    if a["rerank"].is_object()
        || ops.contains_key("semantic_rerank")
        || data["batches"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|b| b["model"] == "mmarco-reranker")
    {
        let r = &a["rerank"];
        out.push(format!("重排只覆盖初排返回的候选。{}{}{}长文本取最高分窗口，重排原分不能当作概率或与初排得分直接比较。",
            number(&r["candidates"],"评分候选 "," 项。"),
            number(&r["limit"],"重排后最多保留 "," 项。"),
            number(&r["retained"],"实际保留 "," 项。")));
    }
    let c = &a["clusters"];
    if c["method"] == "spherical_kmeans" {
        let mut note = "语义聚类用球面 K 均值按方向分组".to_owned();
        note.push_str(&number(&o["cluster_k"], "，目标 ", " 组"));
        note.push_str(&number(&c["groups"], "，实际 ", " 组"));
        note.push_str(&number(&o["cluster_iterations"], "，最多迭代 ", " 次"));
        if c["converged"] == false {
            note.push_str("，达到迭代上限");
        }
        note.push('。');
        if c["initialization"] == "farthest_first" {
            note.push_str("从首个单元开始依次选取最远方向，重算时重新初始化。");
        }
        out.push(note);
    }
    let t = &a["topics"];
    if t.is_object() {
        let mut note = format!(
            "密度主题按高维近邻关系划分{}{}，用 c-TF-IDF 选择代表词。主题编号与语义聚类组号独立，−1 表示未归组。",
            number(&t["topics"], "，共 ", " 个主题"),
            number(&t["unassigned"], "，未归组 ", " 个单元")
        );
        note.push_str(&number(
            &t["terms_per_topic"],
            "每个主题最多保留 ",
            " 个代表词。",
        ));
        if t["single_unsplit_component"] == true {
            note.push_str("只有一个未分开的整体，请谨慎解释。");
        }
        out.push(note);
    }
    let projection = &a["projection"];
    let method = match text(&projection["method"]) {
        "umap" => "UMAP",
        "pca" if projection["requested"] == "umap" => "PCA（本次 UMAP 退回 PCA）",
        "pca" => "PCA",
        _ => "",
    };
    if !method.is_empty() {
        let iterations = if projection["method"] == "pca" && projection["requested"] == "umap" {
            String::new()
        } else {
            number(&o["projection_iterations"], "，设置迭代 ", " 次")
        };
        out.push(format!(
            "语义地图使用 {method} 二维投影{iterations}。图上距离会失真，请以原向量的余弦相似度复核。"
        ));
    }
    let phrases = &a["keywords"];
    if phrases.is_object() {
        let ranking = if phrases["method"] == "embedrank" {
            "EmbedRank 使用一至四词的候选短语，相关性为短语与内容词序列的向量余弦"
        } else {
            "KeyBERT 使用一至三词的候选短语，相关性为短语与原文本单元的向量余弦"
        };
        out.push(format!(
            "语义关键词由 {ranking}{}{}。",
            number(
                &phrases["candidate_limit"],
                "，每个单元最多比较 ",
                " 个候选"
            ),
            number(&phrases["keyword_k"], "，最多保留 ", " 个")
        ));
        if phrases["mmr"] == true {
            out.push(format!("MMR 去冗余的相关性权重为 {}。先选相关性最高的短语，后续按与已选短语的最大相似度扣分。请按排名阅读，score 保留原始相关性，mmr_score 是该轮选择分。", phrases["mmr_lambda"]));
        }
    }
}

fn research(out: &mut Vec<String>, data: &Value) {
    let r = &data["research"];
    if !r.is_object() {
        return;
    }
    let mut intro="研究趋势仅提供待核查的关联线索。文本相似不能证明引用、技术传承、知识转移、首创或因果关系。".to_owned();
    if let (Some(start), Some(end)) = (r["first_year"].as_i64(), r["last_year"].as_i64()) {
        intro.push_str(&format!("记录年份为 {start} 至 {end} 年。"));
    }
    intro.push_str(&number(&r["valid_years"], "年份有效的文献共 ", " 篇。"));
    intro.push_str(&number(&r["papers"], "按类型识别出论文 ", " 篇。"));
    intro.push_str(&number(&r["patents"], "识别出专利 ", " 件。"));
    intro.push_str(&number(&r["unclassified"], "未归入论文或专利 ", " 篇。"));
    if r["grouping"]["method"] == "spherical_kmeans" {
        intro.push_str(&format!(
            "研究分组由全样本独立进行球面 K 均值聚类{}，组号仅在本次研究统计内可比。",
            number(&r["grouping"]["groups"], "，共 ", " 组")
        ));
    }
    if let Some(key) = r["fields"]["kind"].as_str() {
        intro.push_str(&format!("类型取自「{key}」，按原值匹配。"));
        if let Some(n) = r["options"]["kind_aliases"].as_object().map(|m| m.len()) {
            intro.push_str(&format!("本次指定 {n} 条映射，优先于内置名称。"));
        }
        intro.push_str(&number(&r["types"]["missing"], "类型缺失 ", " 篇。"));
        intro.push_str(&number(&r["types"]["unrecognized"], "未匹配 ", " 篇。"));
        intro.push_str(&number(
            &r["types"]["explicit_other"],
            "指定为其他 ",
            " 篇。",
        ));
    }
    if r["grouping"]["method"] == "supplied" {
        let name = text(&r["fields"]["group"]);
        intro.push_str(&format!(
            "沿用「{name}」的正整数组号，未重新拟合。{}",
            number(&r["ungrouped"], "未分组 ", " 篇。")
        ));
    }
    out.push(intro);
    if let Some(reasons) = r["empty_reasons"].as_object() {
        for (k, v) in reasons {
            if let Some(message) = v.as_str() {
                out.push(format!(
                    "{}没有结果。{message}",
                    crate::semantic::title(k).unwrap_or(k)
                ));
            }
        }
    }
    let history = &r["history"];
    let options = if r["options"].is_object() {
        &r["options"]
    } else {
        &data["research_options"]
    };
    let limit = history["prior_limit_per_kind"]
        .as_u64()
        .or_else(|| options["prior_limit"].as_u64());
    let window = limit.map_or_else(String::new, |n| {
        format!("全体、论文和专利各有独立窗口，各取最近至多 {n} 篇。")
    });
    out.push(format!("时间对照只查严格早于目标年份的文献，同年不推断先后。{window}新颖度等于 1 减窗口内最高余弦，窗口截断可能抬高数值。"));
    out.push(format!("论文关联、专利路径和融合候选均设有阈值{}。每件专利对照早期论文{}，路径连接最相近的早期专利。融合分数取两个不同前例组中较低的相似度。",threshold(&options["min_similarity"]),number(&options["top_k"],"，最多保留 "," 篇")));
    let approximate = ["disciplines", "institutions"]
        .iter()
        .any(|k| r[*k]["index"]["method"] == "hnsw");
    out.push(format!("学科距离和机构相似度比较分数计量的向量重心，只列各标签近邻的并集。{}机构主题重叠率按各组占比的较小值求和，共同署名可能提高相似性。", if approximate {"本次使用 HNSW 近似查找，可能漏掉真实近邻。"}else{""}));
    out.push("新兴主题只列当年已分组文献占比高于前 3 个日历年合并占比的组。年度漂移为相邻观测年份的重心余弦距离，年份间隔可能超过一年。".into());
    out.push("覆盖差额为已分组论文占比减去已分组专利占比，仅列正差额。占比变化和差额按百分点表示。收录差异和小样本都能造成波动，无法据此断定存在研究空白。".into());
}

#[cfg(test)]
mod tests {
    use super::semantic_notes;
    use serde_json::{Value, json};

    #[test]
    fn search_methods_include_the_recorded_query_and_fusion_settings() {
        let details = json!({"embedding":{"model":"test"},"analysis":{"search":{
            "method":"bm25_rrf", "query":"通勤", "k1":1.7, "b":0.4, "rrf_constant":19,
            "semantic_weight":2.5,"lexical_weight":1.25, "min_similarity":0.35,"top_k":12
        }}});
        let note = semantic_notes([("semantic_search", &details)]).join("\n");
        for part in [
            "通勤",
            "k1=1.7",
            "b=0.4",
            "常数 19",
            "语义权重 2.5",
            "词项权重 1.25",
            "0.35",
            "12 项",
        ] {
            assert!(note.contains(part), "{note}");
        }
    }

    #[test]
    fn aliases_preserve_thresholds_and_search_method_once_per_owner() {
        let owner = json!({
            "semantic_operator":"semantic_embedding","text_route":2,"analysis_pass":3,
            "backend":"rten","threads":4,"batches":[{"model":"bge-fixture","precision":"int8"}],"embedding":{"model":"bge-fixture","dimensions":512,"unit":"sentence","source":"original"},
            "analysis_options":{"top_k":3,"min_similarity":0.65,"duplicate_threshold":0.98,"neighbors":true,"duplicates":true},
            "analysis":{"neighbors":{"method":"hnsw","k":15},"search":{"method":"bm25_rrf","top_k":3}}
        });
        let alias =
            json!({"semantic_operator":"semantic_search","shared_with":"@e","output_ordinal":2});
        let other = json!({"embedding":{"model":"other-model"},"analysis":{"neighbors":{"method":"exact","k":2}}});
        let lines = semantic_notes([
            ("@search", &alias),
            ("@e", &owner),
            ("semantic_embedding", &other),
        ])
        .join("\n");
        for expected in [
            "语义检索 · 2",
            "文本路径 2",
            "分析分支 3",
            "HNSW",
            "宽度为 15",
            "前 3 个",
            "0.65",
            "0.98",
            "BM25",
            "RRF",
            "分块精确",
            "other-model",
            "INT8",
            "候选以外",
            "请求 4 个线程",
        ] {
            assert!(lines.contains(expected), "{expected}: {lines}");
        }
        assert_eq!(lines.matches("bge-fixture").count(), 1);
        assert_eq!(lines.matches("BM25").count(), 1);
    }

    #[test]
    fn reports_independent_limits_and_withheld_decisions_without_raw_labels() {
        let owner = json!({
            "embedding":{"model":"fixture"},
            "analysis_options":{
                "top_k":6, "neighbors":true, "duplicates":true,
                "neighbor_limit":2, "duplicate_limit":18, "search_min_similarity":0.63,
                "cluster_iterations":17,"projection_iterations":72
            },
            "analysis":{
                "search":{"method":"bm25_rrf","top_k":5},
                "rerank":{"limit":3,"candidates":4,"retained":3},
                "topics":{"terms_per_topic":8},
                "clusters":{"method":"spherical_kmeans"},
                "projection":{"method":"umap"}
            },
            "semantic_ner":{"entity_types":["PER","ORG","private"],"min_confidence":0.8,"low_confidence":2,"excluded_types":1},
            "semantic_stance":{"hypotheses":["private claim"],"min_confidence":0.76,"low_confidence":5}
        });
        let notes = semantic_notes([("semantic_embedding", &owner)]).join("\n");
        for expected in [
            "近邻表各单元取前 2 个",
            "查重各单元取前 6 个",
            "最低余弦相似度为 0.63",
            "评分候选 4 项",
            "重排后最多保留 3 项",
            "最多迭代 17 次",
            "设置迭代 72 次",
            "最多保留 8 个代表词",
            "保留人名、机构",
            "按类型排除 1 处",
            "按置信度排除 2 处",
            "置信度低于 0.76",
            "待确认 5 篇",
        ] {
            assert!(notes.contains(expected), "{expected}: {notes}");
        }
        assert!(!notes.contains("private"));
    }

    #[test]
    fn missing_history_and_empty_matches_do_not_invent_parameters() {
        assert!(
            semantic_notes([
                ("frequency_statistics", &Value::Null),
                ("semantic_embedding", &json!({}))
            ])
            .is_empty()
        );
        let data = json!({"embedding":{"model":"legacy"},"analysis":{"search":{"method":"cosine","hybrid_requested":true,"lexical_matches":0}}});
        let lines = semantic_notes([
            ("semantic_embedding", &data),
            (
                "semantic_duplicates",
                &json!({"shared_with":"semantic_embedding"}),
            ),
        ])
        .join("\n");
        assert!(lines.contains("BM25") && lines.contains("回退") && lines.contains("疑似重复"));
        for guessed in ["RRF", "0.94", "近邻图", "前 10", "RTen"] {
            assert!(!lines.contains(guessed), "{lines}");
        }
    }

    #[test]
    fn research_and_classification_caveats_do_not_publish_private_hypotheses() {
        let data = json!({
            "embedding":{"model":"test"},
            "analysis":{"clusters":{"method":"spherical_kmeans","groups":2,"initialization":"farthest_first"},"topics":{"topics":3,"unassigned":5},"projection":{"method":"pca","requested":"umap"}},
            "research":{"first_year":2014,"last_year":2020,"valid_years":23,"grouping":{"method":"spherical_kmeans","groups":4},
                "history":{"prior_limit_per_kind":120},"options":{"min_similarity":0.7,"top_k":3}},
            "semantic_ner":{"model":"ner"},"semantic_zero_shot":{"model":"nli","hypotheses":["private label"]},
            "semantic_stance":{"model":"nli","hypotheses":["private claim"]},"semantic_sentiment":{"model":"review-model"}
        });
        let lines = semantic_notes([("@query", &data)]).join("\n");
        for expected in [
            "最远方向",
            "实际 2 组",
            "密度主题",
            "未归组 5",
            "UMAP 退回 PCA",
            "2014 至 2020",
            "23 篇",
            "共 4 组",
            "120 篇",
            "前 3 个日历年",
            "因果",
            "0.7",
            "百分点",
            "同年",
            "提及次数",
            "立场",
            "正向",
            "首选标签",
        ] {
            assert!(lines.contains(expected), "{expected}: {lines}");
        }
        assert!(!lines.contains("private"));
    }

    #[test]
    fn exported_html_has_the_recorded_method_and_escapes_model_names() -> anyhow::Result<()> {
        let mut report = crate::analyze(serde_json::from_value(
            json!({"documents":[{"doc_id":"a","raw_text":"text"}]}),
        )?)?;
        let mut op = crate::StageRun::elapsed(std::time::Instant::now(), "语义检索", 1, 1);
        op.details = json!({"embedding":{"model":"unsafe<id>"},"analysis":{"search":{"method":"cosine","top_k":1}}});
        report.operations.insert("semantic_search".into(), op);
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("export");
        crate::exchange::export_with(
            &report,
            &path,
            textflow_files::Formats {
                html: true,
                ..Default::default()
            },
        )?;
        let html = std::fs::read_to_string(path.join("report.html"))?;
        assert!(
            html.contains("余弦相似度")
                && html.contains("unsafe&lt;id&gt;")
                && !html.contains("unsafe<id>")
        );
        Ok(())
    }
}
