//! Explain the *published* branch of the selected table. Older archives
//! need not have the current graph, a complete request or all its fields.
use super::*;

fn stage(base: &str) -> Option<&'static str> {
    Some(match base {
        k if k.starts_with("research_") => "semantic_research",
        "group_compare_table" => "group_compare",
        "keyness_table" => "keyness_analysis",
        "technology_indicator_table" => "technology_indicators",
        "technology_classification_table" => "technology_classification",
        "cluster_evaluation_table" => "cluster_evaluation",
        "topic_summary_table" | "topic_term_table" | "document_topic_table" => "topic_modeling",
        "keyword_result" => "keyword_extraction",
        "similarity_table" => "similarity_analysis",
        "cooccurrence_table" => "cooccurrence_analysis",
        "graph_node_table" | "graph_edge_table" => "build_network",
        "graph_metric_table" => "graph_metrics",
        "community_table" => "community_detection",
        "institution_keyword_cooccurrence" => "institution_keyword_analysis",
        "document_group_summary" => "document_clustering",
        "institution_topic_cooccurrence" | "institution_group_summary" => {
            "institution_topic_analysis"
        }
        _ => return None,
    })
}

fn operation<'a>(trace: &'a Value, key: &str) -> Option<&'a Value> {
    let base = result_base(key);
    let ops = &trace["operations"];
    if let Some(id) = trace["analysis_outputs"][key]["node_id"].as_str()
        && let Some(op) = ops.get(format!("@{id}"))
    {
        return Some(op);
    }
    // The unqualified record can only describe the primary branch.
    if key != base {
        return None;
    }
    let kind = stage(base)?;
    ops.get(kind).or_else(|| {
        (kind == "institution_keyword_analysis")
            .then(|| ops.get("keyword_extraction"))
            .flatten()
    })
}

fn study<'a>(trace: &'a Value, key: &str) -> Option<&'a Value> {
    trace["operations"]
        .as_object()?
        .values()
        .map(|v| &v["details"])
        .find(|d| d["result_key"] == key && d["study_note"].is_string())
}

fn empty_reason<'a>(trace: &'a Value, key: &str) -> Option<&'a str> {
    let base = result_base(key);
    if base == "matrix_study" {
        return study(trace, key)?["empty_reason"].as_str();
    }
    if !base.starts_with("research_") {
        return None;
    }
    let data = &operation(trace, key)?["details"];
    data.get("research_coverage")
        .or_else(|| data.get("research"))?["empty_reasons"][base]
        .as_str()
}

/// Keep zero-output analyses inspectable in Results without inventing a
/// table row, changing result counts or making them available as graph inputs.
fn empty_comparisons<'a>(trace: &'a Value, keys: &mut Vec<&'a str>) {
    let published = trace["analysis_outputs"]
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys().map(String::as_str));
    let inspectable = [
        "group_compare_table",
        "keyness_table",
        "cluster_evaluation_table",
    ];
    for key in inspectable.into_iter().chain(published) {
        if inspectable.contains(&result_base(key))
            && !keys.contains(&key)
            && operation(trace, key).is_some_and(|op| op["output_count"] == 0)
        {
            keys.push(key);
        }
    }
}

pub(super) fn keys(project: &Project) -> Vec<&str> {
    let mut keys = project.result_keys();
    if let Some(run) = project.latest() {
        let trace = &run["execution_plan"];
        empty_comparisons(trace, &mut keys);
        for key in project.result_counts.iter().filter_map(|(k, &n)| {
            (n == 0 && (k.starts_with("research_") || result_base(k) == "matrix_study"))
                .then_some(k.as_str())
        }) {
            if empty_reason(trace, key).is_some() && !keys.contains(&key) {
                keys.push(key);
            }
        }
        for t in rows(&run["target_scope"]["outputs"]) {
            let key = field(t, "result_key");
            if project.result_counts.get(key) == Some(&0)
                && !keys.contains(&key)
                && rows(&run["node_runs"])
                    .iter()
                    .any(|n| n["node_id"] == t["node_id"] && n["status"] == "completed")
            {
                keys.push(key);
            }
        }
    }
    keys
}

pub(super) struct Description {
    title: String,
    summary: String,
    note: String,
}

fn comparison_summary(data: &Value) -> String {
    if data["groups"] == 0 {
        return "没有可用分组，请核对分组字段和过滤规则".into();
    }
    if let Some(reason) = data["baseline_reason"]
        .as_str()
        .filter(|_| data["baseline_status"] != "available")
    {
        return format!("{reason}，无法比较");
    }
    if data["comparison_group"] == "" {
        return "未指定比较组，请选择与基准组不同的分组".into();
    }
    if data["comparison_group"].is_string() && data["comparison_group"] == data["baseline_group"] {
        return "比较组与基准组相同，无法检验".into();
    }
    for (key, msg) in [
        ("missing_groups", "没有找到分组"),
        ("empty_groups", "分组没有可用词项"),
    ] {
        if let Some(label) = data[key][0].as_str() {
            return format!("{msg}「{label}」，请核对分组值和过滤规则");
        }
    }
    if data["retained_count"] == 0 {
        return "没有保留的词，请核对词频、覆盖篇数与筛选条件".into();
    }
    let unit = match data["count_unit"].as_str() {
        Some("document") => "每万篇",
        Some("token") => "每万词次",
        _ => return "旧记录缺少计数设置，极大比值请先核对基准组词频".into(),
    };
    let baseline = field(data, "baseline_group");
    let target = field(data, "comparison_group");
    let group = if target.is_empty() {
        "各组".to_string()
    } else {
        format!("「{target}」")
    };
    let mut summary = format!("{unit}差值 = {group} − 基准「{baseline}」");
    if let Some(n) = data["sparse_count"].as_u64().filter(|&n| n > 0) {
        summary.push_str(&format!(" · 有 {n} 个词的期望频数偏低，谨慎解读 p 值"));
    }
    summary
}

pub(super) fn for_table(trace: &Value, key: &str) -> Option<Description> {
    let base = result_base(key);
    if base == "matrix_study" {
        let d = study(trace, key)?;
        let note = field(d, "study_note");
        return Some(Description {
            title: "矩阵研究 · 样本和来源".into(),
            summary: d["empty_reason"].as_str().unwrap_or(note).to_owned(),
            note: note.to_owned(),
        });
    }
    let kind = stage(base)?;
    let op = operation(trace, key).unwrap_or(&Value::Null);
    let data = &op["details"];
    if let Some(reason) = empty_reason(trace, key) {
        return Some(Description {
            title: format!("{} · 0 行", result_name(base)),
            summary: reason.to_owned(),
            note: format!(
                "{reason}\n请在运行详情核对实际输入、类型映射和分组。空表只说明这批材料和设置未产生符合条件的记录。"
            ),
        });
    }
    let mut note = textflow_core::method_note(kind, data)?;
    let summary = if matches!(kind, "group_compare" | "keyness_analysis") {
        comparison_summary(data)
    } else if kind == "topic_modeling"
        && let Some(names) = data["topic_quality"]["unmatched_labels"]
            .as_array()
            .filter(|n| !n.is_empty())
    {
        let message = format!("{} 条主题命名未匹配，请核对代表词或编号", names.len());
        note = format!(
            "未匹配的名称有 {}。{note}",
            names
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("、")
        );
        message
    } else if base == "document_topic_table" {
        "看「样本类型」找代表和边界，分差越小越需要回看原文".into()
    } else if kind == "cluster_evaluation" && data["population"] == 0 {
        "没有有效文档，请检查分词、停用词和特征筛选".into()
    } else if kind == "cluster_evaluation"
        && let Some(reason) = data["evaluation_note"].as_str()
        && (data["sample_count"] == 0
            || data["sampled_clusters"] != data["cluster_count"]
            || data["requested_k"] != data["cluster_count"]
            || data["db_defined"] == false)
    {
        reason.to_owned()
    } else {
        note.split('。').next().unwrap_or_default().to_owned()
    };
    let mut title = result_name(base).to_string();
    if let Some(label) = trace["analysis_outputs"][key]["label"]
        .as_str()
        .or_else(|| data["output_label"].as_str())
        .filter(|s| !s.trim().is_empty() && *s != title)
    {
        title.push_str(&format!(" · {label}"));
    }
    if let Some(method) = op["method"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains("近三年与前五年"))
    {
        title.push_str(&format!(" · {method}"));
    }
    Some(Description {
        title,
        summary,
        note,
    })
}

impl Description {
    pub(super) fn render(self, p: Palette, cx: &Context<Studio>) -> Div {
        let Self {
            title,
            summary,
            note,
        } = self;
        row()
            .flex_shrink_0()
            .min_w_0()
            .gap(px(6.))
            .child(link("result-method", "计算方法", p).on_click(cx.listener(
                move |s, _, w, cx| {
                    s.show(
                        Form::new("计算方法", vec![Item::note(&title, &note)]),
                        w,
                        cx,
                    );
                },
            )))
            .child(tiny(summary, p).min_w_0().flex_1())
    }
}

#[cfg(test)]
mod tests {
    use super::{empty_comparisons, for_table};
    use serde_json::json;
    #[test]
    fn methods_resolve_each_table_and_do_not_borrow_an_unrelated_primary() {
        let mut trace = json!({
            "analysis_outputs":{"keyword_result__2":{"node_id":"k","label":"仅正文"}},
            "operations":{
                "keyword_extraction":{"details":{"keyword_method":"yake","source_fields":["title","filtered_tokens"],"project_scoring":"mean"}},
                "@k":{"details":{"keyword_method":"yake","source_fields":["filtered_tokens"],"project_scoring":"maximum"}}
            }
        });
        let note = for_table(&trace, "keyword_result__2").unwrap();
        assert!(
            note.title.contains("仅正文")
                && note.note.contains("最大值")
                && !note.note.contains("标题")
        );
        trace["operations"].as_object_mut().unwrap().remove("@k");
        let note = for_table(&trace, "keyword_result__2").unwrap();
        assert!(note.note.contains("未记录") && !note.note.contains("平均值"));
        assert!(
            for_table(&trace, "keyword_result")
                .unwrap()
                .note
                .contains("平均值")
        );
    }
    #[test]
    fn evaluation_explains_an_empty_branch_and_missing_sample_groups() {
        let trace = json!({
            "analysis_outputs":{"cluster_evaluation_table__2":{"node_id":"empty"}},
            "operations":{
                "cluster_evaluation":{"output_count":3,"details":{"sample_count":1,"sampled_clusters":1,"cluster_count":2,"requested_k":2,"evaluation_note":"只抽到 1/2 组"}},
                "@empty":{"output_count":0,"details":{"population":0,"excluded_empty":3,"space":"tfidf","document_weight":"sqrt","metric":"cosine"}}
            }
        });
        let mut keys = vec!["cluster_evaluation_table"];
        empty_comparisons(&trace, &mut keys);
        assert_eq!(
            keys,
            ["cluster_evaluation_table", "cluster_evaluation_table__2"]
        );
        assert_eq!(for_table(&trace, keys[0]).unwrap().summary, "只抽到 1/2 组");
        let empty = for_table(&trace, keys[1]).unwrap();
        assert!(empty.summary.contains("没有有效文档"));
        assert!(empty.note.contains("平方根") && empty.note.contains("排除 3 篇"));
    }

    #[test]
    fn empty_compared_groups_still_have_a_visible_reason() {
        let trace = json!({
            "analysis_outputs":{"keyness_table__2":{"node_id":"k"}},
            "operations":{
                "group_compare":{"output_count":0,"details":{"groups":0}},
                "keyness_analysis":{"output_count":1,"details":{"groups":1,"baseline_reason":"无基准数据","baseline_status":"baseline_missing"}},
                "@k":{"output_count":0,"details":{"groups":1,"missing_groups":["甲"]}}
            }
        });
        let mut keys = vec!["keyness_table"];
        empty_comparisons(&trace, &mut keys);
        assert_eq!(
            keys,
            ["keyness_table", "group_compare_table", "keyness_table__2"]
        );
        for (key, reason) in [
            ("keyness_table", "无基准数据"),
            ("group_compare_table", "没有可用分组"),
            ("keyness_table__2", "没有找到分组"),
        ] {
            assert!(for_table(&trace, key).unwrap().summary.contains(reason));
        }
    }
    #[test]
    fn empty_research_outputs_follow_their_own_instances() {
        let trace = json!({
            "analysis_outputs":{"research_routes__2":{"node_id":"second"}},
            "operations":{
                "semantic_research":{"details":{"research_coverage":{"empty_reasons":{"research_routes":"没有更早的专利"}}}},
                "@second":{"details":{"research":{"empty_reasons":{"research_routes":"相似度未达标"}}}}
            }
        });
        assert_eq!(
            for_table(&trace, "research_routes").unwrap().summary,
            "没有更早的专利"
        );
        assert_eq!(
            for_table(&trace, "research_routes__2").unwrap().summary,
            "相似度未达标"
        );
        assert!(for_table(&trace, "research_routes__3").is_none());
    }
}
