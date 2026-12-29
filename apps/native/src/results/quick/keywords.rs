//! Use the workflow catalog for names, choices, default values and units.
//! The quick form keeps hidden drafts, but only applies the active algorithm.
use super::*;

fn active(method: &str, key: &str) -> bool {
    let graph = matches!(
        method,
        "textrank" | "positionrank" | "topicrank" | "multipartiterank"
    );
    match key {
        "yake_include_title" | "yake_include_keywords" | "yake_max_words" => {
            matches!(method, "yake" | "auto")
        }
        "rank_window" | "rank_damping" | "rank_iterations" => graph,
        "term_support" => graph || matches!(method, "rake" | "c_value" | "nc_value"),
        "nc_context_weight" => method == "nc_value",
        "project_scoring" => !matches!(method, "c_value" | "nc_value"),
        _ => true,
    }
}

pub(super) fn quick_visible(items: &[Item], key: &str) -> bool {
    let get = |name: &str| {
        items
            .iter()
            .find(|f| f.key == name)
            .map_or("", |f| f.value.as_str())
    };
    let method = get("keyword_method");
    let keywords = get("keywords") == "true";
    let clusters = get("clusters") == "true";
    match key {
        "keyword_method"
        | "top_k_per_doc"
        | "top_k_project"
        | "keyword_min_chars"
        | "project_scoring"
        | "project_min_docs"
        | "yake_include_title"
        | "yake_include_keywords"
        | "yake_max_words"
        | "rank_window"
        | "rank_damping"
        | "rank_iterations"
        | "term_support"
        | "nc_context_weight" => keywords && active(method, key),
        "_kw_body" => keywords && matches!(method, "yake" | "auto"),
        "_kw_title" => {
            keywords && active(method, "yake_include_title") && get("yake_include_title") == "true"
        }
        "_kw_keywords" => {
            keywords
                && active(method, "yake_include_keywords")
                && get("yake_include_keywords") == "true"
        }
        "cooccurrence_window" | "cross_sentence" => {
            matches!(get("cooccurrence_unit"), "" | "window")
        }
        "institution_keyword_counting" => keywords || clusters,
        "institution_keyword_aliases" | "institution_keyword_delimiters" => {
            (keywords || clusters) && get("institution_keyword_counting") != "whole"
        }
        "similarity_method" | "min_similarity" => get("similarity") == "true",
        "cluster_k" => clusters,
        "regex" => get("dictionary") == "true",
        "min_token_length" | "protect_negations" => get("short_reviews") != "true",
        "lemma_exceptions_text" => get("english_lemma") == "true",
        _ => true,
    }
}

fn note(key: &str, label: &str, value: String) -> Item {
    let mut item = Item::note(label, value);
    item.key = key.into();
    item
}

fn source_preview(doc: &Value) -> [Item; 3] {
    let extra = &doc["extra_metadata"];
    let body_names = rows(&extra["_body_fields"])
        .iter()
        .filter_map(Value::as_str)
        .take(6)
        .collect::<Vec<_>>()
        .join("、");
    let body_names = if body_names.is_empty() {
        "正文".to_owned()
    } else {
        clip(&body_names, 72)
    };
    let mut body = format!(
        "{} · {}\n{}\n正文经分词和过滤后参与。各字段独立生成短语。",
        clip(field(doc, "doc_id"), 38),
        body_names,
        clip(field(doc, "raw_text"), 160)
    );
    if rows(&extra["_body_fields"])
        .iter()
        .any(|name| name == &extra["_title_field"] || name == &extra["_keyword_field"])
    {
        body.push_str(
            "\n正文已包含标题或关键词列。关闭额外来源仍会分析正文中的内容，评测前请检查正文映射。",
        );
    }
    let sample = |key: &str, name: &str| {
        let value = field(doc, key);
        if value.trim().is_empty() {
            return "首篇缺少此字段，跳过。".to_owned();
        }
        let col = field(extra, name);
        if col.is_empty() {
            clip(value, 100)
        } else {
            format!("{} · {}", clip(col, 36), clip(value, 100))
        }
    };
    let title = field(doc, "title");
    let title_preview = if textflow_core::title_from_filename(title, extra) {
        if extra["_title_origin"] == "filename" {
            format!("「{}」来自文件名，仅用于显示，已排除。", clip(title, 60))
        } else {
            format!(
                "「{}」与文件名相同，旧记录缺少标题来源，已排除。",
                clip(title, 60)
            )
        }
    } else {
        sample("title", "_title_field")
    };
    [
        note("_kw_body", "YAKE 输入预览 · 首篇正文", body),
        note("_kw_title", "首篇标题", title_preview),
        note(
            "_kw_keywords",
            "首篇导入关键词",
            sample("keyword_field", "_keyword_field"),
        ),
    ]
}

pub(super) fn append(studio: &Studio, fields: &mut Vec<Item>, ids: &[String]) {
    let picker = |key| studio.method_picker("keyword_extraction", key);
    fields.extend(picker("keyword_method"));
    fields.extend(
        picker("yake_include_title")
            .map(|f| f.hint("只使用实际标题。未映射标题时，文件名仅用于显示。")),
    );
    fields.extend(picker("yake_include_keywords"));
    if let Some(first) = ids.first().and_then(|id| {
        studio
            .ws
            .corpus
            .iter()
            .find(|row| field(row, "doc_id") == id)
    }) {
        fields.extend(source_preview(first));
    }
    for key in [
        "yake_max_words",
        "rank_window",
        "rank_damping",
        "rank_iterations",
        "term_support",
        "nc_context_weight",
        "top_k_per_doc",
        "top_k_project",
        "keyword_min_chars",
        "project_scoring",
        "project_min_docs",
    ] {
        fields.extend(picker(key));
    }
}

pub(super) fn configure(v: &Value, out: &mut Value) -> Result<()> {
    let method = field(v, "keyword_method");
    for (key, label, min, max) in [
        ("top_k_per_doc", "每文档关键词数", 1, usize::MAX),
        ("top_k_project", "项目关键词数", 1, usize::MAX),
        ("project_min_docs", "项目词最少覆盖篇数", 1, usize::MAX),
        ("keyword_min_chars", "候选词最短字符数", 1, 256),
        ("yake_max_words", "YAKE 短语最多词数", 1, 3),
        ("rank_window", "词图窗口大小", 0, 64),
        ("rank_iterations", "图排序最多迭代轮数", 1, 1000),
        ("term_support", "短语内部最少重复次数", 1, 100),
    ] {
        if !active(method, key) || v.get(key).is_none() {
            continue;
        }
        let n = field(v, key)
            .trim()
            .parse::<usize>()
            .with_context(|| format!("{label}须为整数"))?;
        if key == "rank_window" {
            ensure!(
                n == 0 || (2..=max).contains(&n),
                "词图窗口为 0（自动）或 2 至 64"
            );
        } else if max == usize::MAX {
            ensure!(n >= min, "{label}须为正整数");
        } else {
            ensure!(
                (min..=max).contains(&n),
                "{label}须为 {min} 至 {max} 的整数"
            );
        }
        if matches!(key, "top_k_per_doc" | "top_k_project") {
            out[key] = n.into();
        } else {
            out["tuning"][key] = n.into();
        }
    }
    for (key, label, max) in [
        ("rank_damping", "图排序阻尼系数", 0.99),
        ("nc_context_weight", "NC-Value 上下文权重", 1.),
    ] {
        if active(method, key) && v.get(key).is_some() {
            let n = field(v, key)
                .trim()
                .parse::<f64>()
                .with_context(|| format!("{label}须为数字"))?;
            ensure!((0.0..=max).contains(&n), "{label}须在 0 至 {max} 之间");
            out["tuning"][key] = n.into();
        }
    }
    for key in ["yake_include_title", "yake_include_keywords"] {
        if active(method, key)
            && let Some(enabled) = v[key].as_bool()
        {
            out["tuning"][key] = enabled.into();
        }
    }
    if active(method, "project_scoring")
        && let Some(scoring) = v["project_scoring"].as_str()
    {
        ensure!(
            matches!(scoring, "coverage" | "mean" | "maximum" | "documents"),
            "请选择项目汇总方式"
        );
        out["tuning"]["project_scoring"] = scoring.into();
    }
    Ok(())
}

pub(super) fn summary(meta: &Value) -> String {
    let options = &meta["options"];
    let details = &meta["operations"]["keyword_extraction"]["details"];
    let scoring = match field(details, "project_scoring") {
        "mean" => "入选篇均分",
        "maximum" => "入选篇最高分",
        "documents" => "入选文档数",
        "corpus" => "全语料术语得分",
        _ => "均分 × 对数覆盖权重",
    };
    let mut note = format!(
        "{}，每篇前 {} 个，项目取前 {} 个\n按{scoring}排序，至少覆盖 {} 篇，候选最少 {} 个字符",
        meta["keyword_label"].as_str().unwrap_or("TF-IDF"),
        options["top_k_per_doc"],
        options["top_k_project"],
        details["project_min_docs"].as_u64().unwrap_or(1),
        details["keyword_min_chars"].as_u64().unwrap_or(1)
    );
    if details["field_boundaries"] == "separate" {
        let counts = &details["source_document_counts"];
        let source = |enabled: &str, key: &str| {
            if details[enabled] == false {
                "已关闭".to_owned()
            } else {
                format!("{} 篇", counts[key])
            }
        };
        note.push_str(&format!("\n按字段独立提取，最多 {} 词。正文 {} 篇，标题{}，导入关键词{}。排除文件名标题 {} 篇，回退到词频 {} 篇。",
            details["yake_max_words"],counts["filtered_tokens"],source("yake_include_title","title"),source("yake_include_keywords","keyword_field"),details["synthetic_titles_excluded"],details["fallback_documents"]));
    }
    let params = &details["parameters"];
    if let Some(window) = params["window"].as_u64() {
        let width = if window == 0 {
            "比较全文".to_owned()
        } else if params["requested_window"] == 0 {
            format!("自动（{window}）")
        } else {
            window.to_string()
        };
        note.push_str(&format!(
            "\n词图窗口{width}，阻尼系数 {}，最多 {} 轮。短语内部最少重复 {} 次。",
            params["damping"], params["max_iterations"], params["min_repeated_occurrences"]
        ));
    }
    if let Some(support) = params["min_support"].as_u64() {
        note.push_str(&format!("\n短语内部最少重复 {support} 次。"));
    }
    if let Some(weight) = params["context_weight"].as_f64() {
        note.push_str(&format!("NC-Value 上下文权重 {weight}。"));
    }
    note
}

#[cfg(test)]
mod tests {
    use super::{Item, options, quick_visible, source_preview, summary};
    use serde_json::json;

    #[test]
    fn quick_keyword_settings_only_apply_to_the_selected_method() {
        let mut input = json!({
            "keywords":true,"keyword_method":"auto",
            "min_token_length":"2","min_term_frequency":"1","cooccurrence_window":"5","min_cooccurrence":"1",
            "top_k_per_doc":"8","top_k_project":"32","project_scoring":"documents","project_min_docs":"2",
            "keyword_min_chars":"2","yake_include_title":false,"yake_include_keywords":true,"yake_max_words":"2",
            "rank_damping":"NaN"
        });
        let o = options(&input).unwrap();
        assert_eq!(o["top_k_per_doc"], 8);
        assert_eq!(o["top_k_project"], 32);
        assert_eq!(o["tuning"]["project_scoring"], "documents");
        assert_eq!(o["tuning"]["project_min_docs"], 2);
        assert_eq!(o["tuning"]["keyword_min_chars"], 2);
        assert_eq!(o["tuning"]["yake_include_title"], false);
        assert_eq!(o["tuning"]["yake_include_keywords"], true);
        assert_eq!(o["tuning"]["yake_max_words"], 2);
        assert!(o["tuning"].get("rank_damping").is_none());
        input["yake_max_words"] = "4".into();
        assert!(options(&input).is_err());
        input["keyword_method"] = "textrank".into();
        assert!(options(&input).is_err());
        input["rank_damping"] = "0.7".into();
        let graph = options(&input).unwrap();
        assert_eq!(graph["tuning"]["rank_damping"], 0.7);
        assert!(graph["tuning"].get("yake_include_title").is_none());
        for (n, ok) in [(0, true), (1, false), (2, true), (64, true), (65, false)] {
            input["rank_window"] = n.to_string().into();
            assert_eq!(options(&input).is_ok(), ok, "window {n}");
        }
        input["keyword_method"] = "nc_value".into();
        input["nc_context_weight"] = "1".into();
        let terms = options(&input).unwrap();
        assert!(terms["tuning"].get("project_scoring").is_none());
        assert_eq!(terms["tuning"]["nc_context_weight"], 1.0);
        input["keywords"] = false.into();
        input["top_k_per_doc"] = "0".into();
        assert!(options(&input).unwrap().get("top_k_per_doc").is_none());
    }

    #[test]
    fn keyword_details_report_resolved_settings_and_disabled_sources() {
        let describe =
            |details| summary(&json!({"operations":{"keyword_extraction":{"details":details}}}));
        let graph = describe(
            json!({"parameters":{"window":10,"requested_window":0,"damping":0.74,"max_iterations":67,"min_repeated_occurrences":4}}),
        );
        for part in ["自动（10）", "0.74", "67 轮", "4 次"] {
            assert!(graph.contains(part), "{graph}");
        }
        let terms = describe(json!({"parameters":{"min_support":3,"context_weight":0.3}}));
        assert!(terms.contains("3 次") && terms.contains("权重 0.3"));
        let yake = describe(
            json!({"field_boundaries":"separate","source_document_counts":{"title":0},"yake_include_title":true,"yake_include_keywords":false}),
        );
        assert!(yake.contains("标题0 篇") && yake.contains("导入关键词已关闭"));
    }

    #[test]
    fn visible_preview_tracks_source_toggles_and_explains_filename_labels() {
        let mut items = [
            Item::flag("keywords", "", true),
            Item::line("keyword_method", "", "yake"),
            Item::flag("yake_include_title", "", true),
            Item::flag("yake_include_keywords", "", false),
        ];
        assert!(quick_visible(&items, "_kw_title"));
        assert!(!quick_visible(&items, "_kw_keywords"));
        items[1].value = "tfidf".into();
        assert!(!quick_visible(&items, "yake_include_title"));
        assert!(!quick_visible(&items, "_kw_title"));
        assert!(quick_visible(&items, "top_k_project"));
        items[0].value = "false".into();
        assert!(!quick_visible(&items, "top_k_project"));
        let samples = source_preview(
            &json!({"doc_id":"001","title":"feedback","raw_text":"充电速度很快",
            "extra_metadata":{"_title_origin":"filename","_body_fields":["评价内容"]}}),
        );
        assert!(samples[0].value.contains("评价内容") && samples[0].value.contains("充电速度很快"));
        assert!(samples[1].value.contains("已排除"));
        assert!(samples[2].value.contains("缺少"));
    }
}
