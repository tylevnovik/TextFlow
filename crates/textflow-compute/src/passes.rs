//! Repeated analysis nodes with a common prepared input. A pass can contain
//! at most one instance of an operator, plus any shared ancestors needed to
//! produce that instance. Only its explicitly bound outputs may be published.
mod instances;
use super::*;
pub use instances::Instance;
use projection::{Computed, Execution, Rows};
use serde::{Deserialize, Serialize};

use anyhow::Context;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisPass {
    pub options: Options,
    pub bindings: Vec<AnalysisBinding>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisBinding {
    pub node_id: String,
    pub operator: String,
    pub ordinal: usize,
    pub label: String,
}

pub fn result_key(base: &str, ordinal: usize) -> String {
    if ordinal > 1 {
        format!("{base}__{ordinal}")
    } else {
        base.to_string()
    }
}

/// Only recognize names emitted by this writer. Plugin keys remain intact.
pub fn result_base(key: &str) -> &str {
    if let Some((base, index)) = key.rsplit_once("__")
        && index.parse::<usize>().is_ok_and(|n| n > 1)
        && !index.starts_with(['0', '+'])
        && (operator(base).is_some()
            || crate::frame::STEPS.iter().any(|v| v.2 == base)
            || crate::frame::object::OPS.iter().any(|v| v.out == base)
            || matches!(
                base,
                "joined_table"
                    | "document_fields"
                    | "split_assignments"
                    | "time_bucket_assignments"
                    | "document_keyword_rows"
                    | "project_keyword_rows"
                    | "report_panels"
                    | "matched_table"
                    | "unmatched_table"
                    | "conditional_route_summary"
                    | "passed_table"
                    | "blocked_table"
                    | "result_gate_summary"
                    | "approved_payload"
                    | "blocked_payload"
                    | "review_gate_summary"
                    | "document_changes"
                    | "audit_table"
                    | "filtered_documents"
                    | "source_rows"
                    | "weighted_terms"
                    | "term_cloud"
                    | "term_ranking"
            ))
    {
        base
    } else {
        key
    }
}

macro_rules! analyses {
    ($($kind:literal => [$($table:literal),+] if |$o:ident| $active:expr;)+) => {
        pub fn analysis_outputs(operator:&str) -> &'static [&'static str]{
            match operator { $($kind=>&[$($table),+],)+ _=>&[] }
        }
        pub(super) const OPERATORS:&[&str]=&[$($kind),+];
        pub(super) fn operator(table:&str)->Option<&'static str>{
            match table { $($($table)|+ =>Some($kind),)+ _=>None }
        }
        pub(super) fn enabled(options:&Options,operator:&str)->bool{
            match operator { $($kind=>{let $o=options; $active},)+ _=>false }
        }
    }
}
analyses! {
    "semantic_embedding"=>["semantic_embedding"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_embedding"));
    "semantic_neighbors"=>["semantic_neighbors"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_neighbors"));
    "semantic_duplicates"=>["semantic_duplicates"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_duplicates"));
    "semantic_search"=>["semantic_search"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_search"));
    "semantic_rerank"=>["semantic_rerank"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_rerank"));
    "semantic_clusters"=>["semantic_clusters"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_clusters"));
    "semantic_projection"=>["semantic_projection"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_projection"));
    "semantic_topics"=>["semantic_topics","semantic_topic_terms"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_topics"));
    "semantic_keywords"=>["semantic_keywords"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_keywords"));
    "semantic_research"=>["research_novelty","research_transfer","research_convergence","research_disciplines","research_institutions","research_routes","research_emerging","research_gaps","research_drift"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_research"));
    "semantic_sentiment"=>["semantic_sentiment"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_sentiment"));
    "semantic_ner"=>["semantic_ner"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_ner"));
    "semantic_zero_shot"=>["semantic_zero_shot"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_zero_shot"));
    "semantic_stance"=>["semantic_stance"] if |o| o.semantic.as_ref().is_some_and(|s|s.enabled("semantic_stance"));
    "frequency_statistics"=>["frequency_table"] if |o| o.frequency;
    "term_document_analysis"=>["term_document_table"] if |o| o.term_document;
    "term_year_analysis"=>["term_year_table"] if |o| o.term_year;
    "cooccurrence_analysis"=>["cooccurrence_table"] if |o| o.cooccurrence;
    "similarity_analysis"=>["similarity_table"] if |o| o.similarity;
    "feature_term_selection"=>["selected_feature_terms"] if |o| o.feature_terms;
    "keyword_extraction"=>["keyword_result"] if |o| o.keywords;
    "document_clustering"=>["clustering_result","document_group_summary"] if |o| o.document_clusters;
    "keyword_clustering"=>["keyword_cluster_result"] if |o| o.keyword_clusters;
    "institution_keyword_analysis"=>["institution_keyword_cooccurrence"] if |o| o.institution_keywords;
    "institution_topic_analysis"=>["institution_topic_cooccurrence","institution_group_summary"] if |o| o.institution_topics;
    "topic_modeling"=>["topic_term_table","document_topic_table","topic_summary_table"] if |o| o.topic_model.is_some();
    "group_compare"=>["group_compare_table"] if |o| o.group_compare.is_some();
    "keyness_analysis"=>["keyness_table"] if |o| o.keyness.is_some();
    "focus_terms"=>["focus_term_summary"] if |o| o.focus.is_some();
    "cluster_evaluation"=>["cluster_evaluation_table"] if |o| o.cluster_evaluation;
    "build_network"=>["graph_node_table","graph_edge_table"] if |o| o.network.is_some();
    "graph_metrics"=>["graph_metric_table"] if |o| o.network.as_ref().is_some_and(|n|n.graph_metrics);
    "community_detection"=>["community_table"] if |o| o.network.as_ref().is_some_and(|n|n.community_method.is_some());
    "main_path_analysis"=>["main_path_table"] if |o| o.network.as_ref().is_some_and(|n|n.main_path_mode.is_some());
    "link_prediction"=>["link_prediction_table"] if |o| o.network.as_ref().is_some_and(|n|n.link_prediction_top_n.is_some());
    "technology_indicators"=>["technology_indicator_table"] if |o| o.technology.is_some();
    "technology_classification"=>["technology_classification_table"] if |o| o.technology.as_ref().is_some_and(|n|n.classification.is_some());
}

pub(super) fn validate(o: &Options) -> Result<()> {
    if o.analysis_passes.is_empty() {
        return Ok(());
    }
    let key = incremental::preparation_options(o, true)?;
    let mut nodes = HashSet::new();
    let mut published = HashSet::new();
    for p in &o.analysis_passes {
        let child = &p.options;
        ensure!(
            !p.bindings.is_empty()
                && child.analysis_passes.is_empty()
                && child.text_routes.is_empty()
                && child.corpus_stages.is_empty()
                && child.corpus_graph.is_none()
                && child.table_steps.is_empty(),
            "分析分支只接受当前语料上的独立分析"
        );
        ensure!(
            incremental::preparation_options(child, true)? == key,
            "共享词项的分支不能修改预处理或过滤参数"
        );
        validate_options(child)?;
        let mut seen = HashSet::new();
        for b in &p.bindings {
            let operator = b.operator.as_str();
            ensure!(
                !b.node_id.is_empty()
                    && nodes.insert(&b.node_id)
                    && seen.insert(operator)
                    && enabled(child, operator),
                "分析分支节点编号或算子无效「{}」",
                b.label
            );
            ensure!(
                b.ordinal > 0
                    && !(b.ordinal == 1 && enabled(o, operator))
                    && published.insert((operator, b.ordinal)),
                "分析分支的输出编号冲突「{}」",
                b.label
            );
        }
    }
    Ok(())
}

impl Execution<'_> {
    fn project_at(
        &self,
        index: usize,
        input: Rows<'_>,
        options: &Options,
        matrix: Option<&features::Shared<'_>>,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        self.calculate(input, options, matrix, progress)
            .map_err(|mut e| {
                if let Some(scope) = e.downcast_mut::<crate::AnalysisFailure>() {
                    scope.pass = index;
                }
                e
            })
    }

    pub fn analyze(
        &self,
        docs: &mut [prepare::Prepared],
        options: &Options,
        progress: &mut dyn FnMut(f32, &'static str),
    ) -> Result<Computed> {
        if options.analysis_passes.is_empty() {
            return self.calculate(Rows::Unique(docs), options, None, progress);
        }
        let (first, rest) = options.analysis_passes.split_first().unwrap();
        progress(0.51, "准备各分析共用的稀疏向量");
        let built = Instant::now();
        let shared = features::Shared::compile(docs, options, self.control)?;
        let millis = built.elapsed().as_secs_f64() * 1000.;
        let matrix = shared.as_ref();
        let docs = &*docs;
        let mut primary;
        // A caller already inside Rayon must stay available to its pool.
        // Blocking that worker to pump progress from the same pool can
        // deadlock several concurrent requests. Kernels still parallelize.
        let parallel = self.parallelism > 1
            && rayon::current_thread_index().is_none()
            && self.control.parallel_branches(self.token_count, 1_000_000)
            && options.semantic.is_none()
            && first.options.semantic.is_none();
        // Only the coordinator may invoke progress (it can borrow a DB
        // connection). Each projection reports 0.50..0.92 in its own space.
        let weight = 0.38 / (2 + rest.len()) as f32;
        let fraction = |step: f32| ((step - 0.50) / 0.42).clamp(0., 1.);
        let mut relay = |work: f32, msg| progress((0.54 + weight * work).min(0.92), msg);
        if parallel {
            // Bound speculation to two projections. Nested kernels use the
            // same Rayon pool, and only small progress messages leave it.
            relay(0., "并行计算独立分析分支");
            let (a, b) = std::thread::scope(|scope| -> Result<_> {
                let (send, recv) = std::sync::mpsc::channel();
                let job = std::thread::Builder::new()
                    .name("textflow-projections".to_owned())
                    .spawn_scoped(
                        scope,
                        runtime::bind_pool(move || {
                            runtime::install(|| {
                                let run = |index: usize, plan: &Options| {
                                    self.project_at(
                                        index + 1,
                                        Rows::Shared(docs),
                                        plan,
                                        matrix,
                                        &mut |step, msg| {
                                            let _ = send.send((index, step, msg));
                                        },
                                    )
                                };
                                rayon::join(|| run(0, options), || run(1, &first.options))
                            })
                        }),
                    )?;
                let mut work = [0.; 2];
                for (index, step, msg) in recv {
                    work[index] = fraction(step);
                    relay(work[0] + work[1], msg);
                }
                job.join()
                    .map_err(|_| anyhow::anyhow!("分析分支工作线程异常退出"))
            })?;
            self.control.check()?;
            primary = a?;
            primary.parallel_branches = true;
            primary.batches.push("parallel_analysis");
            publish(&mut primary, first, b?, docs.len(), 2)?;
            relay(2., "并行分析分支已完成");
        } else {
            relay(0., "分析共用语料上的各条分支");
            primary = self.calculate(Rows::Shared(docs), options, matrix, &mut |step, msg| {
                relay(fraction(step), msg)
            })?;
            relay(1., "处理第二条分析分支");
            let other = self.project_at(
                2,
                Rows::Shared(docs),
                &first.options,
                matrix,
                &mut |step, msg| relay(1. + fraction(step), msg),
            )?;
            publish(&mut primary, first, other, docs.len(), 2)?;
        }
        for (i, pass) in rest.iter().enumerate() {
            self.control.check()?;
            let before = (2 + i) as f32;
            relay(before, "处理其余分析分支");
            let other = self.project_at(
                i + 3,
                Rows::Shared(docs),
                &pass.options,
                matrix,
                &mut |step, msg| relay(before + fraction(step), msg),
            )?;
            publish(&mut primary, pass, other, docs.len(), i + 3)?;
        }
        if matrix.is_some() {
            primary.batches.push("shared_tfidf");
            primary.operations.insert("shared_tfidf".into(), StageRun{
                method:"共享稀疏 TF-IDF",duration_ms:millis,input_count:docs.len(),output_count:docs.len(),samples:vec![],
                details:serde_json::json!({"readers":std::iter::once(options).chain(options.analysis_passes.iter().map(|p|&p.options)).filter(|o|o.needs_matrix(o.resolved_keywords(docs))).count()})
            });
        }
        primary.batches.push("shared_token_stream");
        Ok(primary)
    }
}

/// Preserve each independent inference's timing and model audit on an
/// output that will actually be archived. A projection can omit its shared
/// embedding ancestor. A text route can also rename or hide the pass owner.
pub(super) fn rebind_semantic<'a>(
    operations: &mut std::collections::BTreeMap<String, StageRun>,
    bindings: impl IntoIterator<Item = (&'a AnalysisBinding, String)>,
) -> Result<()> {
    let mut groups = std::collections::BTreeMap::<String, Vec<(String, &str)>>::new();
    for (binding, source) in bindings {
        if !crate::semantic::NODES
            .iter()
            .any(|&(id, _)| id == binding.operator)
        {
            continue;
        }
        let stage = operations.get(&source).context("语义分析缺少审计记录")?;
        let owner = stage.details["shared_with"].as_str().unwrap_or(&source);
        groups
            .entry(owner.to_owned())
            .or_default()
            .push((source, &binding.node_id));
    }
    for (owner, mut members) in groups {
        // Keep the real owner even if a dependent output is published first.
        let index = members
            .iter()
            .position(|(src, _)| *src == owner)
            .unwrap_or(0);
        let (source, target) = members.swap_remove(index);
        if source != owner {
            let original = operations
                .remove(&owner)
                .context("语义分析的共享记录不存在")?;
            let receiver = operations
                .get_mut(&source)
                .context("语义分析缺少审计记录")?;
            let published_operator = receiver.details["semantic_operator"].take();
            receiver.duration_ms = original.duration_ms;
            receiver.details = original.details;
            receiver.details["semantic_operator"] = published_operator;
        }
        for (sibling, _) in members {
            let stage = operations
                .get_mut(&sibling)
                .context("语义分析缺少审计记录")?;
            stage.details["shared_with"] = format!("@{target}").into();
        }
    }
    Ok(())
}

fn publish(
    dest: &mut Computed,
    pass: &AnalysisPass,
    mut src: Computed,
    docs: usize,
    index: usize,
) -> Result<()> {
    features::merge_methods(&mut dest.batches, &src.batches);
    rebind_semantic(
        &mut src.operations,
        pass.bindings.iter().map(|b| (b, b.operator.clone())),
    )?;
    for binding in &pass.bindings {
        let op = binding.operator.as_str();
        if let Some(source) = src.checkpoints.remove(op) {
            dest.checkpoints
                .insert(format!("@{}", binding.node_id), source);
        }
        let mut count = 0;
        let outputs = analysis_outputs(op);
        for &base in outputs {
            let published = dest.tables.publish(&mut src.tables, base, binding)?;
            count += published;
        }
        let mut info = if let Some(run) = src.operations.remove(op) {
            run
        } else {
            let counts = matches!(
                op,
                "frequency_statistics"
                    | "term_document_analysis"
                    | "term_year_analysis"
                    | "cooccurrence_analysis"
            );
            let focused = pass.options.focus.as_ref().is_some_and(|f| {
                let projection = match op {
                    "frequency_statistics" => Projection::FrequencyStatistics,
                    "term_document_analysis" => Projection::TermDocumentAnalysis,
                    "term_year_analysis" => Projection::TermYearAnalysis,
                    "cooccurrence_analysis" => Projection::CooccurrenceAnalysis,
                    _ => return false,
                };
                f.consumers.contains(&projection)
            });
            let duration_ms = if focused {
                src.operations
                    .get("focused_statistics")
                    .context("缺少聚焦计数")?
                    .duration_ms
            } else if counts {
                src.statistics_ms
            } else {
                src.vectors_ms
            };
            StageRun {
                method: if counts {
                    "词项计数"
                } else {
                    "稀疏 TF-IDF"
                },
                duration_ms,
                input_count: docs,
                output_count: count,
                samples: vec![],
                details: serde_json::json!({"timing_scope":if counts{"statistics"}else{"vectors"}}),
            }
        };
        info.details["analysis_pass"] = index.into();
        info.details["output_ordinal"] = binding.ordinal.into();
        info.details["node_type"] = binding.operator.as_str().into();
        info.details["output_label"] = binding.label.as_str().into();
        if op == "document_clustering" {
            info.details["clustering"] = serde_json::to_value(&src.clusters.documents)?;
        }
        if op == "keyword_clustering" {
            info.details["clustering"] = serde_json::to_value(&src.clusters.terms)?;
        }
        dest.operations
            .insert(format!("@{}", binding.node_id), info);
    }
    dest.parallel_branches |= src.parallel_branches;
    Ok(())
}
