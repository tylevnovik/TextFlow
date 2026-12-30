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
        (
            _,
            "seed"
            | "topic_seed"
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
        ("corpus_input", "preserve_selection_order") => Advanced,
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
        ("map_terms", "minimum")
        | ("sort_rows", "keep_ties")
        | ("convert_column" | "derive_column", "invalid") => Advanced,
        (
            _,
            "conflict_resolution"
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
            | "axis_label"
            | "annotate",
        ) => Advanced,
        _ => Basic,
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
