//! One analytical projection of a prepared token stream. The common case
//! can still consume owned tokens. Additional projections borrow the same
//! corpus and get their own typed tables, vector axes and timing information.
use super::*;
pub(crate) mod plan;
use plan::{MatrixUse, PassNeeds};

/// A precise operator address within a Compute request. Indices count
/// from one within the current route. The app resolves them to node IDs.
#[derive(Debug)]
pub struct AnalysisFailure {
    pub operator: &'static str,
    pub route: usize,
    pub pass: usize,
    message: String,
}
impl std::fmt::Display for AnalysisFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
pub(super) fn at(kind: &'static str) -> impl FnOnce(anyhow::Error) -> anyhow::Error {
    move |e| {
        let message = e.to_string();
        e.context(AnalysisFailure {
            operator: kind,
            route: 1,
            pass: 1,
            message,
        })
    }
}

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Computed {
    pub checkpoints: std::collections::BTreeMap<String, String>,
    pub tables: Tables,
    pub operations: std::collections::BTreeMap<String, StageRun>,
    pub clusters: Clusters,
    pub batches: Vec<&'static str>,
    pub statistics_ms: f64,
    pub vectors_ms: f64,
    pub parallel_branches: bool,
}

pub(super) enum Rows<'a> {
    Unique(&'a mut [prepare::Prepared]),
    Shared(&'a [prepare::Prepared]),
}
impl Rows<'_> {
    fn view(&self) -> &[prepare::Prepared] {
        match self {
            Self::Unique(rows) => rows,
            Self::Shared(rows) => rows,
        }
    }
}

pub(super) struct Execution<'a> {
    pub stream: Option<String>,
    pub sources: &'a language::Sources,
    pub token_count: usize,
    pub parallelism: usize,
    pub labels: &'a contrast::Labels,
    pub control: &'a RunControl,
}
impl Execution<'_> {
    pub(super) fn fresh(
        &self,
        mut input: Rows<'_>,
        needs: PassNeeds<'_>,
        matrix: Option<&features::Shared<'_>>,
        report: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        let options = needs.options;
        let Execution {
            stream: _,
            sources,
            token_count,
            parallelism,
            labels,
            control,
        } = *self;
        // Keep the last 26 percentage points for language inference, which
        // follows *all* statistics, including late network/technology steps.
        // Some independent classical analyses have overlapping milestones.
        let mut last = 0.50_f32;
        let mut emit = |fraction: f32, message| {
            last = last.max(fraction.min(0.92));
            report(last, message);
        };
        let mut progress = |fraction: f32, message| {
            let fraction = if options.semantic.is_some() {
                0.50 + (fraction - 0.50) * (0.16 / 0.42)
            } else {
                fraction
            };
            emit(fraction, message);
        };
        let docs = input.view();
        let mut tables = Tables::default();
        let mut operations = std::collections::BTreeMap::new();
        let mut batches = Vec::new();
        let mut clusters = Clusters::default();
        let mut statistics_ms = 0.;
        let mut vectors_ms = 0.;
        control.check()?;
        let mut count_request = Request {
            frequency: options.frequency,
            by_document: options.term_document,
            by_year: options.term_year,
            // Pair support and term margins now share a dedicated sweep.
            cooccurrence: None,
        };
        let focus_request = options.focus.as_ref().map(|f| f.split(&mut count_request));
        let raw_counts =
            count_request.frequency || count_request.by_document || count_request.by_year;
        let counts = || {
            shared_statistics(
                docs.iter()
                    .map(|d| (d.id.as_ref(), d.year, d.tokens.iter().map(String::as_str))),
                count_request,
            )
        };
        let parallel_branches = parallelism > 1
            && options.uses_vectors()
            && raw_counts
            && control.parallel_branches(token_count, 2_000_000);
        let mut statistics = None;
        if options.uses_vectors() {
            let keywords = needs.keywords;
            let uses_tfidf = needs.matrix != MatrixUse::None;
            if parallel_branches {
                progress(
                    0.56,
                    if keywords.is_some() {
                        "并行统计词项与提取关键词"
                    } else {
                        "并行统计词项与 TF-IDF 特征"
                    },
                );
                control.check()?;
                let (vectors, outputs) = runtime::install(|| {
                    rayon::join(
                        || {
                            let start = Instant::now();
                            let result = features::project(
                                (docs, matrix, control),
                                needs,
                                &mut tables,
                                &mut clusters,
                                &mut operations,
                                &mut |_, _| {},
                            );
                            vectors_ms = start.elapsed().as_secs_f64() * 1000.;
                            result
                        },
                        || {
                            let start = Instant::now();
                            let result = counts();
                            statistics_ms = start.elapsed().as_secs_f64() * 1000.;
                            result
                        },
                    )
                });
                vectors?;
                statistics = Some(outputs);
            } else {
                progress(
                    0.56,
                    if keywords.is_some() {
                        "提取关键词与术语"
                    } else {
                        "计算 TF-IDF 特征与文档关联"
                    },
                );
                control.check()?;
                let start = Instant::now();
                features::project(
                    (docs, matrix, control),
                    needs,
                    &mut tables,
                    &mut clusters,
                    &mut operations,
                    &mut progress,
                )?;
                vectors_ms = start.elapsed().as_secs_f64() * 1000.;
            }
            if uses_tfidf {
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
                duration_ms: vectors_ms,
                input_count: docs.len(),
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
                let (batch, method) = match options.similarity_method {
                    SimilarityMethod::Cosine => {
                        ("sparse_cosine_top_k", "稀疏余弦相似度 · 全局 Top K")
                    }
                    SimilarityMethod::Jaccard => (
                        "sparse_jaccard_top_k",
                        "Jaccard 词项集合相似度 · 全局 Top K",
                    ),
                    SimilarityMethod::Dice => (
                        "sparse_dice_top_k",
                        "Sørensen–Dice 词项集合相似度 · 全局 Top K",
                    ),
                };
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
        if options.cluster_evaluation {
            batches.push("cluster_evaluation");
        }
        if options.group_compare.is_some() || options.keyness.is_some() {
            progress(0.75, "计算分组词频与关键性");
            control.check()?;
            labels.run(docs, None, options, &mut tables, &mut operations);
            batches.push("group_statistics");
        }
        if raw_counts && statistics.is_none() {
            progress(0.78, "统计词频、文档、年份和共现");
            control.check()?;
            let start = Instant::now();
            statistics = Some(
                if options.include_tokens
                    || options.cooccurrence
                    || options.semantic.is_some()
                    || options.focus.is_some()
                    || options.preview_stages
                    || !matches!(&input, Rows::Unique(_))
                {
                    counts()
                } else if let Rows::Unique(docs) = &mut input {
                    shared_statistics(
                        docs.iter_mut()
                            .map(|d| (d.id.as_ref(), d.year, std::mem::take(&mut d.tokens))),
                        count_request,
                    )
                } else {
                    unreachable!()
                },
            );
            statistics_ms = start.elapsed().as_secs_f64() * 1000.;
        }
        let docs = input.view();
        let mut frequency_total = token_count;
        if let (Some(cfg), Some(req)) = (&options.focus, focus_request) {
            progress(0.84, "按候选词聚焦和统计");
            control.check()?;
            let output = cfg.run(docs, &mut tables, req, &mut operations, options, labels);
            let all = statistics.get_or_insert_with(Default::default);
            if req.frequency {
                all.0 = output.rows.0;
                frequency_total = output.total;
            }
            if req.by_document {
                all.1 = output.rows.1;
            }
            if req.by_year {
                all.2 = output.rows.2;
            }
            batches.push("focus_terms");
        }
        if let Some((mut freq, mut by_doc, mut years, _)) = statistics {
            use crate::tuning::FrequencySort;
            use std::collections::HashMap;
            let cfg = &options.tuning;
            if cfg.frequency_min_tf > 1 || cfg.frequency_min_df > 1 {
                freq.retain(|(_, tf, df, ..)| {
                    *tf >= cfg.frequency_min_tf && *df >= cfg.frequency_min_df
                });
            }
            // The shared kernel orders both sets by descending frequency, so
            // a streaming cutoff preserves its deterministic tie breakers.
            if cfg.document_min_count > 1 || cfg.document_term_limit > 0 {
                let mut kept = vec![
                    0usize;
                    if cfg.document_term_limit > 0 {
                        docs.len()
                    } else {
                        0
                    }
                ];
                by_doc.retain(|&(_, i, n)| {
                    if n < cfg.document_min_count {
                        return false;
                    }
                    if kept.is_empty() {
                        return true;
                    }
                    kept[i] += 1;
                    kept[i] <= cfg.document_term_limit
                });
            }
            if cfg.annual_min_tf > 1 || cfg.annual_min_df > 1 || cfg.annual_term_limit > 0 {
                let mut kept = HashMap::<i64, usize>::new();
                years.retain(|&(_, year, tf, df, _)| {
                    if tf < cfg.annual_min_tf || df < cfg.annual_min_df {
                        return false;
                    }
                    if cfg.annual_term_limit == 0 {
                        return true;
                    }
                    let seen = kept.entry(year).or_default();
                    *seen += 1;
                    *seen <= cfg.annual_term_limit
                });
            }
            batches.push("token_statistics");
            tables.frequency_table = freq
                .into_iter()
                .map(|(term, tf, df, first_year, last_year)| Frequency {
                    word_length: term.chars().count(),
                    term,
                    tf,
                    df,
                    first_year,
                    last_year,
                    ratio: tf as f64 / frequency_total.max(1) as f64,
                    avg_per_doc: tf as f64 / df as f64,
                    retained_tokens: frequency_total,
                    documents_in_scope: docs.len(),
                    coverage_ratio: df as f64 / docs.len().max(1) as f64,
                })
                .collect();
            if cfg.frequency_sort != FrequencySort::Total {
                tables.frequency_table.sort_unstable_by(|a, b| {
                    match cfg.frequency_sort {
                        FrequencySort::Coverage => b.df.cmp(&a.df),
                        _ => b.avg_per_doc.total_cmp(&a.avg_per_doc),
                    }
                    .then_with(|| b.tf.cmp(&a.tf))
                    .then_with(|| a.term.cmp(&b.term))
                });
            }
            tables.term_document_table = by_doc
                .into_iter()
                .map(|(term, i, term_count_in_doc)| {
                    let d = &docs[i];
                    TermDoc {
                        term,
                        doc_id: d.id.clone(),
                        title: d.title.clone(),
                        year: d.year,
                        source: d.source.clone(),
                        term_count_in_doc,
                        document_order: i + 1,
                    }
                })
                .collect();
            tables.term_year_table = years
                .into_iter()
                .map(|(term, year, tf, df, size)| TermYear {
                    term,
                    year,
                    tf_in_year: tf,
                    df_in_year: df,
                    ratio_in_year: tf as f64 / size as f64,
                })
                .collect();
        }
        if options.cooccurrence {
            progress(0.86, "汇总词对、覆盖篇数和关联强度");
            let info = associations::project(docs, sources, options, &mut tables, control)
                .map_err(at("cooccurrence_analysis"))?;
            if info.details["focused"] == true
                && let Some(run) = operations.get_mut("focused_statistics")
            {
                run.output_count += info.output_count;
                run.duration_ms += info.duration_ms;
            }
            statistics_ms += info.duration_ms;
            operations.insert("cooccurrence_analysis".into(), info);
            if !batches.contains(&"token_statistics") {
                batches.push("token_statistics");
            }
        }
        if let Some(network) = &options.network {
            progress(0.88, "分析网络与社群");
            control.check()?;
            network.run(&mut tables, &mut operations, control, &options.tuning);
            control.check()?;
            batches.push("network");
        }
        if let Some(tech) = &options.technology {
            progress(0.92, "计算技术指标与分类依据");
            control.check()?;
            tech.run(&mut tables, &mut operations, &options.tuning)
                .map_err(at("technology_indicators"))?;
            batches.push("technology");
        }

        if let Some(spec) = &options.semantic {
            let timer = Instant::now();
            sources
                .project(spec, docs, control, &mut tables, &mut operations, &mut emit)
                .map_err(|e| {
                    if let Some(failure) = e.downcast_ref::<crate::semantic::ConsumerFailure>() {
                        at(failure.operator)(e)
                    } else {
                        e
                    }
                })?;
            batches.push("semantic_inference");
            vectors_ms += timer.elapsed().as_secs_f64() * 1000.;
        }
        Ok(Computed {
            checkpoints: Default::default(),
            tables,
            operations,
            clusters,
            batches,
            parallel_branches,
            statistics_ms,
            vectors_ms,
        })
    }
}
