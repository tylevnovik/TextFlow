//! Vector audit describes the completed phase in either schedule. Durations
//! of operations sharing a phase overlap and must not be summed.
use super::{
    Computed,
    plan::{MatrixUse, PassNeeds},
};
use crate::{Algorithm, KeywordMethod, StageRun};

impl Computed {
    pub(super) fn record_vectors(&mut self, needs: PassNeeds<'_>, documents: usize) {
        let options = needs.options;
        let keywords = needs.keywords;
        let tables = &self.tables;
        let clusters = &self.clusters;
        let batches = &mut self.batches;
        let operations = &mut self.operations;
        if needs.matrix != MatrixUse::None {
            batches.push("tfidf");
        }
        if let Some(spec) = options.topic_model {
            batches.push(match spec.topic_algorithm {
                Algorithm::Nmf => "nmf",
                Algorithm::Lda => "lda",
            })
        }
        if options.institution_topic_k.is_some() {
            batches.push(match options.tuning.institution_topic_algorithm {
                crate::Algorithm::Lda => "institution_lda",
                crate::Algorithm::Nmf => "institution_nmf",
            })
        }
        // These projections share the measured vector phase. Other
        // keyword methods record their own elapsed time during extraction.
        let vector_run = |method, output_count, details| StageRun {
            method,
            duration_ms: self.vectors_ms,
            input_count: documents,
            output_count,
            samples: vec![],
            details,
        };
        if let Some(method) = keywords {
            batches.push(method.batch());
            if method == KeywordMethod::Tfidf {
                let name = if options.keyword_method == KeywordMethod::Auto {
                    "自动 · 平滑 TF-IDF"
                } else {
                    "平滑 TF-IDF"
                };
                let details = serde_json::json!({
                    "requested_keyword_method": options.keyword_method,
                    "keyword_method": method,
                    "source_fields": ["filtered_tokens"],
                    "timing_scope": "vectors",
                    "top_k_per_doc": options.top_k_per_doc,
                    "top_k_project": options.top_k_project,
                    "project_scoring": options.tuning.project_scoring.audit_name(),
                    "project_min_docs": options.tuning.project_min_docs,
                    "keyword_min_chars": options.tuning.keyword_min_chars
                });
                operations.insert(
                    "keyword_extraction".into(),
                    vector_run(name, tables.keyword_result.len(), details),
                );
            }
            if options.institution_keywords {
                let mut settings = serde_json::json!({
                    "institution_keyword_counting":options.tuning.institution_keyword_counting,
                    "institution_keyword_delimiters":options.tuning.institution_keyword_delimiters,
                    "institution_keyword_aliases":options.tuning.institution_keyword_aliases,
                    "institution_keyword_by_year":options.tuning.institution_keyword_by_year,
                    "institution_keyword_min_count":options.tuning.institution_keyword_min_count
                });
                if let Some(run) = operations.get_mut("keyword_extraction") {
                    for (key, value) in settings.as_object().unwrap() {
                        run.details[key] = value.clone();
                    }
                }
                settings["timing_scope"] = "vectors".into();
                operations.insert(
                    "institution_keyword_analysis".into(),
                    vector_run(
                        if options.tuning.institution_keyword_by_year {
                            "按机构、关键词与年份汇总"
                        } else {
                            "按机构、关键词跨年汇总"
                        },
                        tables.institution_keyword_cooccurrence.len(),
                        settings,
                    ),
                );
            }
        }
        if options.similarity {
            let (batch, method) = options.similarity_method.audit();
            batches.push(batch);
            let details = serde_json::json!({
                "timing_scope": "vectors",
                "similarity_method": options.similarity_method,
                "minimum": options.min_similarity,
                "limit": options.similarity_top_k,
                "feature_limit": options.similarity_feature_limit()
            });
            operations.insert(
                "similarity_analysis".into(),
                vector_run(method, tables.similarity_table.len(), details),
            );
        }
        if options.institution_topics && options.institution_topic_k.is_none() {
            let details = serde_json::json!({
                "timing_scope":"vectors",
                "input_port":if options.institution_keyword_members {"keyword_cluster_table_in"} else {"document_cluster_table_in"},
                "basis": if options.institution_keyword_members {"keyword_members"} else {"document_members"},
                "refitted":false,
                "institution_topic_by_year":options.tuning.institution_topic_by_year,
                "institution_topic_min_count":options.tuning.institution_topic_min_count,
                "institution_topic_counting":options.tuning.institution_topic_counting,
                "institution_topic_delimiters":options.tuning.institution_topic_delimiters,
                "institution_topic_aliases":options.tuning.institution_topic_aliases,
            });
            operations.insert(
                "institution_topic_analysis".into(),
                vector_run(
                    if options.institution_keyword_members {
                        "已有词簇 · 机构文档覆盖"
                    } else {
                        "文档聚类 · 机构与主题汇总"
                    },
                    tables.institution_topic_cooccurrence.len(),
                    details,
                ),
            );
        }
        if clusters.documents.is_some() {
            batches.push("spherical_document_clusters");
        }
        if clusters.terms.is_some() {
            batches.push("spherical_term_clusters");
        }
    }
}
