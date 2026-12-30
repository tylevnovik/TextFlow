//! Fused operations often have only a timing record. Use this instance's
//! configuration, since two copies of a node can use different methods.
use super::{field, plan};
use crate::workflow::Node;

pub(super) fn fallback(node: &Node, phrase_table: bool) -> &'static str {
    let cfg = &node.config;
    match node.node_type.as_str() {
        "tokenize" => {
            let phrases = phrase_table
                && cfg["use_phrase_lexicon"] != false
                && cfg["preserve_domain_phrases"] != false;
            match (field(cfg, "language_mode"), field(cfg, "tokenizer_backend")) {
                ("en", _) if phrases => "英文词切分与短语保护",
                ("en", _) => "英文词切分",
                ("zh", "character") => "汉字逐字切分",
                (_, "character") => "汉字逐字切分与英文分词",
                ("zh", "jieba_exact") => "中文 jieba-rs · 仅词典",
                (_, "jieba_exact") => "jieba-rs 仅词典与英文分词",
                ("zh", _) if phrases => "中文 jieba-rs 与短语保护",
                ("zh", _) => "中文 jieba-rs 分词",
                _ => "jieba-rs 与中英文分段切词",
            }
        }
        "apply_dictionary_rules" if cfg["conflict_resolution"] == "first_match" => {
            "同类规则首条优先 · 命中后停止"
        }
        "filter_terms" if cfg["filter_by_pos"] == true => "词频与中文词性过滤 · jieba-rs",
        "overlay_dictionary_rules" => "按节点顺序叠加本次临时规则",
        "select_dictionary_tables" => "按分表编号或类型选择规则",
        "clean_text" | "normalize_text" | "apply_dictionary_rules" | "filter_terms" => {
            "逐文档规则处理"
        }
        "feature_term_selection" => match field(cfg, "feature_ranking") {
            "coverage" => "特征词排序 · 覆盖文档数",
            "mean" => "特征词排序 · 篇均 TF-IDF",
            _ => "平滑 TF-IDF · 累计权重",
        },
        "keyword_extraction" => match field(cfg, "keyword_method") {
            "" | "engine" | "tfidf" => "平滑 TF-IDF",
            _ => "关键词提取",
        },
        "similarity_analysis" => match field(cfg, "similarity_method") {
            "jaccard" => "Jaccard 词项集合相似度 · 全局 Top K",
            "dice" => "Sørensen–Dice 词项集合相似度 · 全局 Top K",
            _ => "稀疏余弦相似度 · 全局 Top K",
        },
        "keyword_clustering" => match field(cfg, "keyword_weight") {
            "binary" => "球面 K 均值 · 二元词向量",
            "sqrt" => "球面 K 均值 · 词向量平方根权重",
            _ => "球面 K 均值 · 词向量",
        },
        "document_clustering" => match field(cfg, "document_weight") {
            "binary" => "球面 K 均值 · 二元文档向量与稀疏主成分投影",
            "sqrt" => "球面 K 均值 · 文档平方根权重与稀疏主成分投影",
            _ => "球面 K 均值 · 稀疏主成分投影",
        },
        "institution_topic_analysis" if cfg["institution_topic_basis"] == "keyword_members" => {
            "已有词簇 · 机构文档覆盖"
        }
        "institution_topic_analysis" => match (
            field(cfg, "institution_topic_algorithm"),
            cfg["institution_topic_by_year"] != false,
        ) {
            ("lda", true) => "LDA · 机构与年份汇总",
            ("lda", false) => "LDA · 机构跨年汇总",
            (_, true) => "NMF · 机构与年份汇总",
            (_, false) => "NMF · 机构跨年汇总",
        },
        "institution_keyword_analysis" if cfg["institution_keyword_by_year"] == false => {
            "按机构、关键词跨年汇总"
        }
        "institution_keyword_analysis" => "按机构、关键词与年份汇总",
        "frequency_statistics" => match field(cfg, "frequency_sort") {
            "coverage" => "词项计数 · 覆盖文档数优先",
            "average" => "词项计数 · 篇均次数优先",
            _ => "词项计数 · 总词频优先",
        },
        "cooccurrence_analysis" if cfg["cooccurrence_unit"] == "document" => "同篇共现",
        "cooccurrence_analysis" if cfg["cooccurrence_unit"] == "sentence" => "同句共现",
        "cooccurrence_analysis" => match field(cfg, "cooccurrence_score") {
            "pmi" => "窗口共现 · PMI",
            "npmi" => "窗口共现 · NPMI",
            "llr" => "窗口共现 · LLR",
            "count" => "窗口共现 · 原始次数",
            "share" => "窗口共现 · 保留词对中的占比",
            _ => "窗口共现 · 对数压缩",
        },
        "term_document_analysis" => "逐篇词项计数",
        "term_year_analysis" => "按年词项计数",
        kind if plan::SINKS.contains(&kind) => "本地文件导出",
        _ => "项目数据读取",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{CatalogEntry, Compatibility, Workflow};
    use anyhow::Result;
    use serde_json::{Value, json};
    use textflow_compute::{Query, analyze};

    #[test]
    fn trace_distinguishes_namesake_rankers_and_keeps_engine_methods() -> Result<()> {
        #[derive(serde::Deserialize)]
        struct Catalog {
            node_definitions: Vec<CatalogEntry>,
            port_compatibility: Compatibility,
        }
        let catalog: Catalog = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/native-catalog.json"
        )))?;
        let mut g = Workflow::default();
        let mut add = |kind: &str, values: Value| {
            let def = catalog
                .node_definitions
                .iter()
                .find(|d| d.kind == kind)
                .unwrap();
            let id = g.add(def, Default::default());
            let n = g.node_mut(&id).unwrap();
            n.label = kind.to_owned();
            for (key, value) in values.as_object().unwrap() {
                n.config[key] = value.clone();
            }
            id
        };
        let source = add("corpus_input", json!({}));
        let token = add("tokenize", json!({"tokenizer_backend":"character"}));
        let filter = add("filter_terms", json!({"min_token_length":1}));
        let coverage = add(
            "feature_term_selection",
            json!({"feature_ranking":"coverage"}),
        );
        let mean = add("feature_term_selection", json!({"feature_ranking":"mean"}));
        let words = add("keyword_extraction", json!({"keyword_method":"rake"}));
        let inst = add(
            "institution_keyword_analysis",
            json!({"institution_keyword_by_year":false}),
        );
        for (from, output, to, input) in [
            (&source, "corpus", &token, "corpus_in"),
            (&token, "token_corpus", &filter, "token_corpus_in"),
            (
                &filter,
                "filtered_token_corpus",
                &coverage,
                "token_corpus_in",
            ),
            (&filter, "filtered_token_corpus", &mean, "token_corpus_in"),
            (&filter, "filtered_token_corpus", &words, "token_corpus_in"),
            (&words, "keyword_table", &inst, "keyword_table_in"),
        ] {
            g.connect(from, output, to, input, &catalog.port_compatibility)?;
        }
        let plan = plan::Plan::compile(g)?;
        let report = analyze(Query {
            options: plan.options.clone(),
            documents: serde_json::from_value(json!([
                {"doc_id":"a","institution":"A","year":2022,"raw_text":"锂矿 lithium battery"},
                {"doc_id":"b","institution":"A","year":2023,"raw_text":"锂电 lithium energy"}
            ]))?,
            ..Default::default()
        })?;
        let trace = super::super::trace(&plan, &report, "graph", "terms", 0.);
        for (id, expected) in [
            (token, "汉字逐字切分与英文分词"),
            (coverage, "特征词排序 · 覆盖文档数"),
            (mean, "特征词排序 · 篇均 TF-IDF"),
            (words, "RAKE"),
            (inst, "按机构、关键词跨年汇总"),
        ] {
            assert_eq!(trace["algorithms"][&id]["method"], expected, "{id}");
        }
        Ok(())
    }

    #[test]
    fn labels_match_language_weighting_and_sparse_legacy_settings() {
        let name = |kind: &str, config| {
            fallback(
                &Node {
                    node_type: kind.to_owned(),
                    config,
                    ..Node::default()
                },
                true,
            )
        };
        assert_eq!(name("tokenize", json!({})), "jieba-rs 与中英文分段切词");
        assert_eq!(
            name(
                "tokenize",
                json!({"language_mode":"zh","tokenizer_backend":"jieba_exact"})
            ),
            "中文 jieba-rs · 仅词典"
        );
        assert_eq!(
            name(
                "tokenize",
                json!({"language_mode":"en","tokenizer_backend":"character","use_phrase_lexicon":false})
            ),
            "英文词切分"
        );
        assert_eq!(
            name("institution_keyword_analysis", json!({})),
            "按机构、关键词与年份汇总"
        );
        assert!(name("keyword_clustering", json!({"keyword_weight":"binary"})).contains("二元"));
        assert!(name("document_clustering", json!({"document_weight":"sqrt"})).contains("平方根"));
        assert!(
            name(
                "cooccurrence_analysis",
                json!({"cooccurrence_score":"share"})
            )
            .contains("占比")
        );
        assert!(name("frequency_statistics", json!({"frequency_sort":"average"})).contains("篇均"));
    }
}
