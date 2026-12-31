//! Cumulative presentation levels. The engine always validates every active
//! value. A change of disclosure level is never saved to the workflow.
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    #[default]
    Basic,
    Advanced,
    Expert,
}
impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => "基础",
            Self::Advanced => "高级",
            Self::Expert => "专家",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Basic => "node-tier-basic",
            Self::Advanced => "node-tier-advanced",
            Self::Expert => "node-tier-expert",
        }
    }
}
pub fn parameter_tier(kind: &str, key: &str) -> Tier {
    use Tier::*;
    // Plugins own their controls. A key called seed is not necessarily the
    // same control as an internal algorithm's seed.
    if kind.starts_with("wasm_") {
        return Basic;
    }
    match (kind, key) {
        ("matrix_stability", "stability_runs") => Basic,
        ("semantic_search", "bm25_k1" | "bm25_b") => Expert,
        ("matrix_study" | "semantic_research", "prior_limit" | "top_k" | "min_similarity")
        | ("term_matrix" | "vector_matrix", "order_field")
        | ("group_institutions", "delimiters")
        | ("network_chart", "vertex_extent")
        | ("correlate_columns", "minimum_pairs")
        | ("semantic_stance" | "semantic_zero_shot" | "semantic_sentiment", "min_margin")
        | ("save_svg" | "save_png", "chart_top_n" | "wordcloud_limit") => Advanced,
        ("network_chart", "vertex_size_field" | "vertex_match") => Advanced,
        (
            _,
            "seed"
            | "cloud_seed"
            | "show_brand"
            | "topic_seed"
            | "institution_topic_seed"
            | "institution_nmf_iterations"
            | "institution_lda_iterations"
            | "evaluation_seed"
            | "leiden_seed"
            | "leiden_restarts"
            | "rank_damping"
            | "rank_iterations"
            | "nmf_iterations"
            | "lda_iterations"
            | "document_iterations"
            | "keyword_iterations"
            | "projection_iterations"
            | "cluster_iterations"
            | "pagerank_iterations"
            | "pagerank_damping"
            | "stability_runs"
            | "topic_stability_runs"
            | "topic_quality_terms"
            | "silhouette_samples"
            | "nc_context_weight"
            | "normalization_order"
            | "regex_rule_priority"
            | "configuration_version"
            | "rrf_constant"
            | "batch_size"
            | "tokenizer_backend"
            | "inference_backend"
            | "backend"
            | "window_chars",
        ) => Expert,
        (
            "clean_text",
            "strip_control_chars"
            | "normalize_whitespace"
            | "normalize_punctuation"
            | "full_half_width_normalize"
            | "lowercase_english"
            | "remove_emoji"
            | "remove_special_chars",
        ) => Advanced,
        ("group_institutions", "aliases") => Advanced,
        ("corpus_input", "preserve_selection_order") => Advanced,
        ("matrix_clusters", "start_mode") | ("vector_matrix", "model_name") => Advanced,
        (
            "tokenize",
            "phrase_matching"
            | "protect_negations"
            | "english_lemma"
            | "lemma_exceptions_text"
            | "split_hyphenated_terms"
            | "split_slash_terms"
            | "normalize_camel_case"
            | "preserve_english_case"
            | "keep_original_order"
            | "min_token_length_before_filter"
            | "enable_ngrams"
            | "ngram_min"
            | "ngram_max",
        ) => Advanced,
        ("filter_terms", "filter_by_pos" | "keep_single_char_important_terms") => Advanced,
        (
            "keyword_extraction",
            "keyword_min_chars"
            | "project_scoring"
            | "project_min_docs"
            | "yake_include_title"
            | "yake_include_keywords"
            | "yake_max_words"
            | "rank_window"
            | "term_support",
        ) => Advanced,
        ("join_results", "left_artifact" | "right_artifact")
        | ("result_gate", "metric_artifact" | "metric_name_field" | "metric_field") => Advanced,
        (
            _,
            "heat_limit" | "heat_domain" | "x_caption" | "y_caption" | "plot_labels" | "grid_lines"
            | "bar_order" | "x_range" | "y_range" | "x_log" | "y_log" | "moving" | "keep_label"
            | "outgoing_only" | "lower_field" | "upper_field",
        ) if kind.ends_with("_chart") => Advanced,
        (
            "compose_report",
            "page_width_mm" | "panel_axes" | "common_legend" | "comparison_basis",
        ) => Advanced,
        ("map_terms", "minimum" | "term_group_field")
        | ("sort_rows", "keep_ties")
        | ("convert_column" | "derive_column", "invalid") => Advanced,
        (
            _,
            "conflict_resolution"
            | "check_rewritten_stopwords"
            | "split_delimiters"
            | "keep_first_institution"
            | "year_source_field"
            | "cross_sentence"
            | "pair_min_docs"
            | "pair_limit"
            | "cluster_breakdown"
            | "evaluation_k_values"
            | "institution_topic_aliases"
            | "institution_topic_delimiters"
            | "institution_keyword_aliases"
            | "institution_keyword_delimiters"
            | "document_label_terms"
            | "keyword_label_terms"
            | "topic_label_rules"
            | "min_documents"
            | "min_rate_difference"
            | "smoothing"
            | "p_adjustment"
            | "significance_level"
            | "leiden_resolution"
            | "link_min_common"
            | "lexical_weight"
            | "semantic_weight"
            | "candidate_limit"
            | "mmr_lambda"
            | "export_vectors"
            | "chart_dpi"
            | "preview_rows"
            | "csv_utf8_bom"
            | "xlsx_freeze"
            | "xlsx_autofilter"
            | "scale_min"
            | "scale_max"
            | "point_limit"
            | "palette"
            | "figure_width_mm"
            | "font_family"
            | "font_weight"
            | "font_scale"
            | "show_legend"
            | "point_scale"
            | "line_style"
            | "cloud_scale"
            | "cloud_spacing"
            | "rank_ascending"
            | "rank_values"
            | "axis_label"
            | "annotate",
        ) => Advanced,
        _ => Basic,
    }
}

// Rendering, validation and guided navigation must agree. A dependency gives
// one valid route to reveal the field, never a value to apply automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterState {
    Shown,
    Hidden,
    Requires(&'static str, &'static str),
    /// A prerequisite with no fixed enum value, e.g. an actual field of
    /// the user's input. Offer an instruction, never a fabricated value.
    NeedsInput(&'static str, &'static str),
}

/// These settings apply only to a fitted model. A connected document
/// clustering supplies its own assignments regardless of dormant settings.
pub fn institution_fit_control(key: &str) -> bool {
    matches!(
        key,
        "topic_model_k"
            | "institution_topic_algorithm"
            | "institution_topic_seed"
            | "institution_nmf_iterations"
            | "institution_lda_iterations"
    )
}

pub fn parameter_state<'a>(kind: &str, key: &str, get: impl Fn(&str) -> &'a str) -> ParameterState {
    use ParameterState::*;
    let method = get("keyword_method");
    let require = |on: bool, key: &'static str, value: &'static str| {
        if on { Shown } else { Requires(key, value) }
    };
    let equals = |key: &'static str, value: &'static str| require(get(key) == value, key, value);
    let ranker = matches!(
        method,
        "textrank" | "positionrank" | "topicrank" | "multipartiterank"
    );
    match (kind, key) {
        ("apply_dictionary_rules", "check_rewritten_stopwords") => {
            if get("apply_stopwords") == "false" {
                Requires("apply_stopwords", "true")
            } else {
                require(
                    [
                        "apply_standard_terms",
                        "apply_synonym_map",
                        "apply_near_synonym_map",
                    ]
                    .iter()
                    .any(|k| get(k) != "false"),
                    "apply_standard_terms",
                    "true",
                )
            }
        }
        ("compose_report", "comparison_basis") => require(
            matches!(get("panel_axes"), "x" | "y" | "both") || get("common_legend") == "true",
            "panel_axes",
            "y",
        ),
        ("matrix_neighbors", "query_object") => equals("neighbor_mode", "single"),
        ("group_institutions", "year_field") => equals("time_scope", "year"),
        ("group_institutions", "delimiters" | "aliases") => {
            require(get("counting") != "whole", "counting", "fractional")
        }
        ("matrix_study", key) => {
            use textflow_compute::semantic::semantic::research::Metric;
            let m = Metric::find(get("study_metric")).unwrap_or(Metric::Novelty);
            let applies = |m: Metric| match key {
                "kind_field" | "kind_aliases" => m.needs_kind(),
                "year_field" => m.needs_year(),
                "title_field" | "prior_limit" => m.history(),
                "research_group_field" => m.accepts_groups(),
                "min_similarity" => m.history() && m != Metric::Novelty,
                "top_k" => m.accepts_top_k(),
                "discipline_field" => m == Metric::Disciplines,
                "institution_field" => m == Metric::Institutions,
                _ => true,
            };
            if applies(m) {
                Shown
            } else if let Some(example) = Metric::ALL.into_iter().find(|m| applies(*m)) {
                Requires("study_metric", example.key())
            } else {
                Hidden
            }
        }
        ("semantic_research", "cluster_k") if !get("research_group_field").is_empty() => {
            NeedsInput(
                "research_group_field",
                "仅在需要重新拟合分组时，清空已有分组列。",
            )
        }
        ("institution_topic_analysis", k)
            if get("institution_topic_basis") == "document_members"
                && (k == "institution_topic_basis" || institution_fit_control(k)) =>
        {
            NeedsInput(
                "document_cluster_table_in",
                "当前按文档聚类汇总。分组与算法由上游文档聚类决定。",
            )
        }
        ("institution_topic_analysis", k) if institution_fit_control(k) => {
            if get("institution_topic_basis") != "refit" {
                Requires("institution_topic_basis", "refit")
            } else {
                match k {
                    "institution_nmf_iterations" => equals("institution_topic_algorithm", "nmf"),
                    "institution_lda_iterations" => equals("institution_topic_algorithm", "lda"),
                    _ => Shown,
                }
            }
        }
        ("class_scores", "id_field" | "score_columns" | "task_name") => {
            equals("score_source", "columns")
        }
        ("table_input", "table_text") => equals("artifact_id", ""),
        ("table_input", "history_rows")
            if get("history_rows").is_empty()
                && (get("artifact_id").is_empty()
                    || get("artifact_id").starts_with("table-src-")
                    || get("artifact_id") == "@choose_file") =>
        {
            NeedsInput(
                "artifact_id",
                "选择项目中已保存的历史表。尚无历史表时，先运行产生表格的流程。",
            )
        }
        ("heatmap_chart", "heat_limit" | "heat_domain") => require(
            matches!(get("plot_mode"), "raw" | "standardized"),
            "plot_mode",
            "raw",
        ),
        ("heatmap_chart", "pair_count_field" | "pair_status_field" | "pair_method_field") => {
            equals("plot_mode", "correlation")
        }
        ("distribution_chart", "bins") => equals("plot_mode", "histogram"),
        ("trend_chart", "gap_policy" | "moving") => {
            require(get("plot_mode") != "ordered", "plot_mode", "line")
        }
        ("trend_chart", "y_log") => require(get("plot_mode") != "stacked", "plot_mode", "line"),
        ("trend_chart", "series_focus") if get("series_field").trim().is_empty() => NeedsInput(
            "series_field",
            "先填写用于区分各条线的列名，再指定其中的一个值。",
        ),
        ("scatter_chart", "keep_label") if get("label_field").trim().is_empty() => {
            NeedsInput("label_field", "先设置对象标签列，才能按标签保留指定点。")
        }
        ("network_chart", "vertex_x_field" | "vertex_y_field" | "vertex_extent") => {
            equals("plot_mode", "fixed")
        }
        ("network_chart", "seed") => require(get("plot_mode") != "fixed", "plot_mode", "force"),
        ("network_chart", "depth" | "outgoing_only") if get("centre").trim().is_empty() => {
            NeedsInput(
                "centre",
                "先填写图中已有的中心节点名称，才能限定周围的关系范围。",
            )
        }
        ("value_chart", "lower_field" | "upper_field") => {
            if get("plot_mode") != "grouped" {
                Requires("plot_mode", "grouped")
            } else if get("share") == "true" {
                Requires("share", "false")
            } else {
                equals("combine", "reject")
            }
        }
        ("fill_missing", "data_type" | "replacement") => equals("missing_mode", "fill"),
        ("fill_missing", "new_field") => equals("missing_mode", "flag"),
        ("aggregate_rows" | "pivot_rows", "value_field") => {
            require(get("aggregation") != "count", "aggregation", "sum")
        }
        ("filter_rows", "values_text") => require(
            !matches!(get("operator"), "missing" | "present"),
            "operator",
            "eq",
        ),
        ("derive_column", "concat_separator") => equals("calculation", "concat"),
        ("derive_column", "constant")
            if !get("other_field").is_empty()
                && !matches!(get("calculation"), "length" | "ln" | "trim" | "lowercase") =>
        {
            NeedsInput("other_field", "如需使用常数，请先清空右侧列。")
        }
        ("derive_column", "other_field" | "constant") => require(
            !matches!(get("calculation"), "length" | "ln" | "trim" | "lowercase")
                && (key == "other_field" || get("other_field").is_empty()),
            "calculation",
            "add",
        ),
        ("corpus_input", "selected_doc_ids" | "preserve_selection_order") => {
            equals("mode", "selected_documents")
        }
        (
            "corpus_input",
            "year_from" | "year_to" | "source_values" | "institution_values" | "category_values",
        ) => equals("mode", "filtered_subset"),
        ("tokenize", "ngram_min" | "ngram_max") => equals("enable_ngrams", "true"),
        ("vector_matrix", "vector_field") => equals("vector_format", "vector"),
        ("vector_matrix", "features") => equals("vector_format", "wide"),
        ("matrix_clusters", "seed") => equals("start_mode", "seed"),
        ("cooccurrence_analysis", "cooccurrence_window" | "cross_sentence") => {
            equals("cooccurrence_unit", "window")
        }
        ("community_detection", "leiden_seed" | "leiden_resolution" | "leiden_restarts") => {
            equals("community_method", "leiden")
        }
        ("build_network", "edge_source") => equals("binary_edges", "false"),
        ("graph_metrics", "path_distance") => equals("unweighted_paths", "false"),
        (
            "institution_keyword_analysis",
            "institution_keyword_aliases" | "institution_keyword_delimiters",
        ) => require(
            get("institution_keyword_counting") != "whole",
            "institution_keyword_counting",
            "full",
        ),
        (
            "institution_topic_analysis",
            "institution_topic_aliases" | "institution_topic_delimiters",
        ) => require(
            get("institution_topic_counting") != "whole",
            "institution_topic_counting",
            "full",
        ),
        ("tokenize", "lemma_exceptions_text") => equals("english_lemma", "true"),
        ("semantic_keywords", "mmr_lambda") => equals("mmr", "true"),
        (
            "semantic_search",
            "bm25_k1" | "bm25_b" | "rrf_constant" | "semantic_weight" | "lexical_weight",
        ) => equals("hybrid", "true"),
        ("normalize_text", "regex_rule_priority") => equals("apply_regex_rules", "true"),
        ("normalize_text", "normalization_order") if get("normalize_numbers") != "true" => {
            Requires("normalize_numbers", "true")
        }
        ("normalize_text", "normalization_order") => equals("normalize_time_expr", "true"),
        ("sample_corpus", "seed") => equals("sample_mode", "random"),
        ("sample_corpus", "sample_size") => {
            require(get("_sample_by") != "ratio", "_sample_by", "size")
        }
        ("sample_corpus", "sample_ratio") => equals("_sample_by", "ratio"),
        ("select_partition", "partition_field") => equals("mode", "annotate"),
        ("select_partition", "labels_text") => equals("mode", "select"),
        ("split_corpus", "seed") => equals("split_strategy", "ratio"),
        ("keyword_extraction", "project_scoring") => require(
            !matches!(method, "c_value" | "nc_value"),
            "keyword_method",
            "tfidf",
        ),
        (
            "keyword_extraction",
            "yake_include_title" | "yake_include_keywords" | "yake_max_words",
        ) => require(matches!(method, "yake" | "auto"), "keyword_method", "yake"),
        ("keyword_extraction", "rank_window" | "rank_damping" | "rank_iterations") => {
            require(ranker, "keyword_method", "textrank")
        }
        ("keyword_extraction", "term_support") => require(
            ranker || matches!(method, "rake" | "c_value" | "nc_value"),
            "keyword_method",
            "rake",
        ),
        ("keyword_extraction", "nc_context_weight") => equals("keyword_method", "nc_value"),
        ("topic_modeling", "nmf_iterations") => equals("topic_algorithm", "nmf"),
        ("topic_modeling", "lda_iterations") => equals("topic_algorithm", "lda"),
        ("focus_terms", "selected_only") => require(
            !matches!(get("term_source"), "keywords" | "term_set"),
            "term_source",
            "feature_terms",
        ),
        ("focus_terms", "project_keywords_only") => require(
            !matches!(get("term_source"), "feature_terms" | "term_set"),
            "term_source",
            "keywords",
        ),
        ("save_csv" | "save_png" | "save_svg" | "save_xlsx" | "save_html_report", _) => {
            let switch = match kind {
                "save_csv" => "export_csv",
                "save_png" => "export_png",
                "save_svg" => "export_svg",
                "save_xlsx" => "export_xlsx",
                _ => "export_html_report",
            };
            require(key == switch || get(switch) != "false", switch, "true")
        }
        _ => Shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choices_and_tuning_are_separate() {
        assert_eq!(
            parameter_tier("keyword_extraction", "keyword_method"),
            Tier::Basic
        );
        assert_eq!(
            parameter_tier("keyword_extraction", "rank_window"),
            Tier::Advanced
        );
        assert_eq!(
            parameter_tier("keyword_extraction", "rank_iterations"),
            Tier::Expert
        );
        assert_eq!(parameter_tier("wasm_unrelated", "seed"), Tier::Basic);
    }
}

#[cfg(test)]
mod dependency_tests {
    use super::*;
    #[test]
    fn a_metric_suggestion_actually_reveals_the_field() {
        use textflow_compute::semantic::semantic::research::Metric;
        for selected in Metric::ALL {
            for key in [
                "kind_field",
                "kind_aliases",
                "research_group_field",
                "institution_field",
                "discipline_field",
                "title_field",
                "year_field",
                "prior_limit",
                "min_similarity",
                "top_k",
            ] {
                let state = |choice: Metric| parameter_state("matrix_study", key, |_| choice.key());
                match state(selected) {
                    ParameterState::Shown => {}
                    ParameterState::Requires("study_metric", metric) => {
                        assert_eq!(state(Metric::find(metric).unwrap()), ParameterState::Shown)
                    }
                    state => panic!("{selected:?}.{key} not reachable: {state:?}"),
                }
            }
        }
    }
    #[test]
    fn an_optional_text_field_requires_real_input_not_an_assumed_column() {
        for (kind, key, parent) in [
            ("trend_chart", "series_focus", "series_field"),
            ("network_chart", "depth", "centre"),
            ("scatter_chart", "keep_label", "label_field"),
        ] {
            assert!(
                matches!(parameter_state(kind,key,|_|""),ParameterState::NeedsInput(k,_) if k==parent)
            );
            assert_eq!(
                parameter_state(kind, key, |_| "我的列"),
                ParameterState::Shown
            );
        }
        assert!(matches!(
            parameter_state("table_input", "history_rows", |_| ""),
            ParameterState::NeedsInput("artifact_id", _)
        ));
    }
}
