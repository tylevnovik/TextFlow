//! Standalone, deterministic text analysis. The GPUI worker and the command-line
//! program call the same library. Neither depends on CPython or the project DB.
#![forbid(unsafe_code)]
mod branches;
pub mod speech;
pub use branches::BranchCache;
mod cancellation;
pub use cancellation::{RunControl, Stopped};
mod associations;
pub use associations::sentence_segments;
mod contrast;
mod control;
mod language;
pub use language::research_field;
pub mod resources;
pub use textflow_language as semantic;
pub use textflow_wasm as wasm;
mod plugins;
pub use contrast::{Comparison, CountUnit, PAdjustment, Smoothing};
pub use control::{Condition, Operator, TableFailure, TableStep, Transform};
mod corpus;
mod dictionary;
mod evaluation;
pub use corpus::branches::{
    CorpusFailure, Instruction as CorpusInstruction, Operation as CorpusOperation,
    Program as CorpusProgram, Wire,
};
pub use corpus::{CorpusStep, changes::DocumentChanges, metadata::MetadataTable};
pub mod exchange;
mod features;
mod keyword_scopes;
pub use keyword_scopes::{KEYWORD_SCOPES, KeywordRows};
pub mod frame;
pub use features::topics::{Algorithm, TopicModel};
pub use features::yake::yake_field_tokens;
mod focus;
pub use focus::{Candidates, Focus, FocusVocabulary, Projection, TermSelection};
mod incremental;
mod institutions;
mod session;
use session::Cache;
pub use session::RuleSession;
mod snapshot;
mod stability;
pub use snapshot::{Snapshot, SnapshotCache, fingerprint};
mod model;
mod numeric;
pub use numeric::compare_numbers;
pub mod tuning;
pub use incremental::{Reuse, RowCache};
pub use tuning::AnalysisTuning;
mod technology;
pub use technology::{Technology, Thresholds};
mod topic_matching;
pub use topic_matching::match_topics;
mod network;
pub use network::{Backbone, Community, Network};
mod passes;
mod prepare;
pub use prepare::versions::{DocumentVersions, inspect_document};
pub use prepare::{PhrasePreview, ProgramCache, phrase_key, preview_phrase};
mod projection;
pub use projection::AnalysisFailure;
mod routes;
pub use model::*;
pub use passes::{
    AnalysisBinding, AnalysisPass, Instance, analysis_outputs, result_base, result_key,
};
pub use routes::{RouteOutput, RouteSummary, TextRoute};

use anyhow::{Result, ensure};
use prepare::Program;
use rayon::prelude::*;
use std::{collections::HashSet, io, time::Instant};
use textflow_kernels::{Request, runtime, shared_statistics};

/// Validate with precisely the same syntax the runtime accepts.
pub fn validate_pattern(source: &str, target: &str) -> Result<()> {
    prepare::pattern(source, target).map(drop)
}

/// Cheap option checks shared with the desktop workflow inspector.
pub fn validate_options(o: &Options) -> Result<()> {
    if let Some(plan) = &o.semantic {
        plan.validate()?;
    }
    o.tuning.validate()?;
    ensure!(
        !o.needs_sentence_boundaries() || o.keep_original_order,
        "按句共现或限制窗口跨句时，请在分词中保留原词序"
    );
    contrast::validate(o)?;
    routes::validate(o)?;
    passes::validate(o)?;
    ensure!(
        o.min_token_length > 0 && o.min_term_frequency > 0,
        "最小词长和最小词频必须为正数"
    );
    ensure!(
        o.max_token_length == 0 || o.max_token_length >= o.min_token_length,
        "最大词长应不小于最小词长，填 0 表示不限"
    );
    ensure!(o.min_document_frequency > 0, "最少出现文档数必须为正数");
    ensure!(
        !o.enable_ngrams
            || (2..=5).contains(&o.ngram_min) && (o.ngram_min..=5).contains(&o.ngram_max),
        "n-gram 的范围为 2 至 5"
    );
    ensure!(
        !o.cooccurrence || (1..=128).contains(&o.cooccurrence_window) && o.min_cooccurrence > 0,
        "共现窗口为 1 至 128，最低共现次数须为正数"
    );
    ensure!(
        o.semantic.is_some()
            || o.uses_counts()
            || o.uses_vectors()
            || o.include_tokens
            || o.document_output.is_some()
            || o.corpus_graph.is_some()
            || !o.corpus_stages.is_empty()
            || o.group_compare.is_some()
            || o.keyness.is_some(),
        "请至少选择一张统计表"
    );
    ensure!(
        !o.cluster_evaluation || o.document_clusters,
        "聚类评价需要文档聚类结果"
    );
    if let Some(tech) = &o.technology {
        ensure!(o.term_year, "技术指标需要词项年度表");
        ensure!(
            !tech.use_graph_metrics || o.network.as_ref().is_some_and(|v| v.graph_metrics),
            "缺少技术指标的网络输入"
        );
        tech.validate()?;
    }
    if let Some(network) = &o.network {
        ensure!(o.cooccurrence, "构建网络需要共现统计");
        network.validate()?;
    }
    if let Some(spec) = o.topic_model {
        spec.validate()?;
    }
    if o.institution_keyword_members {
        ensure!(
            o.institution_topics
                && o.keyword_clusters
                && o.institution_topic_k.is_none()
                && !o.institution_topic_from_tokens(),
            "沿用词簇需要接入关键词聚类，不能同时重新拟合主题"
        );
    }
    if o.institution_topic_from_tokens() {
        ensure!(
            o.institution_topics && matches!(o.institution_topic_k, Some(1..=32)),
            "旧版词项输入需要启用机构主题分析并设置 1 至 32 个主题"
        );
    } else if let Some(k) = o.institution_topic_k {
        ensure!(
            o.institution_topics && o.keyword_clusters && (1..=32).contains(&k),
            "机构主题分析需要关键词聚类输入和 1 至 32 个主题"
        );
    }
    if let Some(f) = &o.focus {
        f.validate(o)?;
    }
    if let Some(b) = &o.branches {
        ensure!(
            (1..=32).contains(&b.keyword_cluster_k) && b.similarity_feature_count != Some(0),
            "请检查分支聚类数和相似度特征词数量"
        );
    }
    ensure!(
        !o.similarity || ((0.0..=1.0).contains(&o.min_similarity) && o.similarity_top_k > 0),
        "最低相似度应在 0 至 1 之间，文档对数量须为正数"
    );
    ensure!(
        !o.uses_vectors() || o.feature_term_count != Some(0),
        "特征词数量须为正数"
    );
    ensure!(
        !(o.keywords || o.institution_keywords)
            || (o.top_k_per_doc > 0 && (!o.keywords || o.top_k_project > 0)),
        "关键词数量须为正数"
    );
    ensure!(
        !o.uses_clustering() || (1..=32).contains(&o.cluster_k),
        "聚类数须在 1 至 32 之间"
    );
    Ok(())
}
/// Validate a request without executing any analysis or loading model weights.
pub fn validate_query(input: &Query) -> Result<()> {
    validate(input).map(|_| ())
}
fn validate(input: &Query) -> Result<bool> {
    validate_options(&input.options)?;
    let bound = |o: &Options| {
        o.focus
            .as_ref()
            .and_then(|f| f.term_set.as_ref())
            .is_none_or(|set| set.terms.is_some())
    };
    for o in
        std::iter::once(&input.options).chain(input.options.text_routes.iter().map(|r| &r.options))
    {
        o.validate_dictionary(input.rules.len())?;
        ensure!(
            bound(o) && o.analysis_passes.iter().all(|p| bound(&p.options)),
            "请先读取并核对所选词集合，无法使用未绑定的输入"
        );
    }
    let mut ids = HashSet::new();
    if let Some(out) = input.options.document_output {
        if out == DocumentOutput::Focus {
            ensure!(
                input.options.focus.is_some(),
                "逐篇聚焦词项需要连接聚焦节点"
            );
        } else {
            let o = &input.options;
            ensure!(
                input.stage == Stage::Filtered
                    && !o.include_tokens
                    && !o.uses_counts()
                    && !o.uses_vectors()
                    && o.semantic.is_none()
                    && o.analysis_passes.is_empty()
                    && o.group_compare.is_none()
                    && o.keyness.is_none()
                    && o.text_routes.is_empty(),
                "逐篇文本在分词前停止，请将分析另接分支"
            );
        }
    }
    let mut cjk = false;
    for (i, d) in input.documents.iter().enumerate() {
        ensure!(
            !d.doc_id.trim().is_empty() && ids.insert(&d.doc_id),
            "第 {} 行文档编号缺失或重复",
            i + 1
        );
        let supplied = match input.stage {
            Stage::Raw => d.raw_text.is_some(),
            Stage::Tokens => d.tokens.is_some(),
            Stage::Filtered => d.filtered_tokens.is_some(),
        };
        ensure!(
            supplied,
            "文档 {} 缺少 {:?} 阶段的输入",
            d.doc_id,
            input.stage
        );
        if !cjk && let Some(raw) = &d.raw_text {
            cjk = prepare::has_han(raw);
        }
    }
    Ok(cjk)
}

pub fn analyze(query: Query) -> Result<Report> {
    analyze_with_progress(query, |_, _| {})
}

/// Prepare independently by document, synchronize corpus-wide counts only when
/// needed, then project the four compatible tables using a single shared scan.
pub fn analyze_with_progress(
    query: Query,
    mut progress: impl FnMut(f32, &'static str),
) -> Result<Report> {
    analyze_with_cache(query, None, &mut progress)
}

pub fn analyze_with_cache(
    query: Query,
    cache: Option<&mut dyn RowCache>,
    progress: impl FnMut(f32, &'static str),
) -> Result<Report> {
    run_query(query, None, cache.into(), &RunControl::default(), progress)
}

pub fn analyze_cancellable(
    query: Query,
    control: &RunControl,
    progress: impl FnMut(f32, &'static str),
) -> Result<Report> {
    run_query(query, None, Cache::None, control, progress)
}

/// The admission event precedes computation, even for a blocked request.
/// On success it carries the decision recorded in the returned report.
pub enum AnalysisEvent<'a> {
    Admission(&'a resources::Decision),
    Progress(f32, &'static str),
}

pub fn analyze_monitored(
    query: Query,
    control: &RunControl,
    observe: impl FnMut(AnalysisEvent<'_>),
) -> Result<Report> {
    run_monitored(query, None, Cache::None, control, observe)
}

fn run_query(
    query: Query,
    recorded: Option<snapshot::Digests>,
    cache: Cache<'_>,
    control: &RunControl,
    mut progress: impl FnMut(f32, &'static str),
) -> Result<Report> {
    run_monitored(query, recorded, cache, control, |e| {
        if let AnalysisEvent::Progress(p, message) = e {
            progress(p, message);
        }
    })
}

fn run_monitored(
    query: Query,
    recorded: Option<snapshot::Digests>,
    mut cache: Cache<'_>,
    control: &RunControl,
    mut observe: impl FnMut(AnalysisEvent<'_>),
) -> Result<Report> {
    control.check()?;
    let decision = control.admission(&query)?;
    observe(AnalysisEvent::Admission(&decision));
    let mut progress = |p, msg| observe(AnalysisEvent::Progress(p, msg));
    let control = control.scheduled(&decision);
    if decision.mode == resources::Mode::Staggered {
        progress(0.01, "保留工作线程，依次执行独立分析分支");
    } else if matches!(
        decision.mode,
        resources::Mode::Serial | resources::Mode::Reduced
    ) {
        progress(0.01, "正在按系统预留量调整工作线程");
    }
    // One decision covers all routes, even if they share preparation.
    let mut report = decision.run(|| {
        if !query.options.text_routes.is_empty() {
            routes::run(query, recorded, &mut cache, &control, &mut progress)
        } else {
            run_impl(query, recorded, &mut cache, None, &control, &mut progress)
        }
    })?;
    control.check()?;
    control.check_memory_now()?;
    report.resources = Some(decision);
    Ok(report)
}
fn run_impl(
    query: Query,
    recorded: Option<snapshot::Digests>,
    cache: &mut Cache<'_>,
    mut shared: Option<&mut routes::Shared>,
    control: &RunControl,
    progress: &mut dyn FnMut(f32, &'static str),
) -> Result<Report> {
    let started = Instant::now();
    progress(0.05, "校验语料与词表");
    control.check()?;
    let cjk = validate(&query)?;
    let (input_sha256, dictionary_digest) = match recorded {
        Some(snapshot::Digests { input, dictionary }) => (input, Some(dictionary)),
        None => (snapshot::record(&query, io::sink())?, None),
    };
    let Query {
        stage,
        mut documents,
        options,
        rules,
    } = query;
    let scoped_dictionary = options.scoped_digest(&rules)?;
    let dictionary_digest = scoped_dictionary.clone().or(dictionary_digest);
    let mut tables = Tables::default();
    let mut operations = std::collections::BTreeMap::new();
    let mut batches = Vec::new();
    let text_only = options
        .document_output
        .is_some_and(|stage| stage != DocumentOutput::Focus);
    if let Some(graph) = &options.corpus_graph {
        progress(0.10, "处理语料分支和分配表");
        control.check()?;
        ensure!(options.corpus_stages.is_empty(), "请使用一种语料处理计划");
        graph.run(
            &mut documents,
            &mut tables,
            &mut operations,
            options.preview_stages,
            control,
        )?;
        if !text_only && documents.is_empty() {
            return Err(
                anyhow::anyhow!("语料分支中没有剩余文档，请检查筛选与路由条件")
                    .context(CorpusFailure::Stream(1)),
            );
        }
        batches.push("corpus_graph");
    } else if !options.corpus_stages.is_empty() {
        progress(0.10, "处理元数据、筛选与抽样");
        control.check()?;
        corpus::apply(
            &options.corpus_stages,
            &mut documents,
            &mut tables,
            &mut operations,
            options.preview_stages,
        )?;
        if !text_only && documents.is_empty() {
            return Err(
                anyhow::anyhow!("语料处理后没有剩余文档，请检查筛选与抽样条件")
                    .context(CorpusFailure::Stream(1)),
            );
        }
        batches.push("corpus_selection");
    }
    let inspection_start = Instant::now();
    let mut text = prepare::project_text(&options, &mut documents, &rules, &mut tables, control)?;
    let projection_time = if text_only {
        batches.push("project_documents");
        inspection_start.elapsed().as_secs_f64() * 1000.
    } else {
        0.
    };
    let stream = if let Some(dict) = dictionary_digest
        .as_deref()
        .filter(|_| control.branches.is_some())
    {
        Some(branches::stream(stage, &documents, &options, dict)?)
    } else {
        None
    };
    let labels = contrast::Labels::read(&documents, &options);
    let mut sources = language::Sources::read(&documents, &options);
    let document_count = documents.len();
    let mut parallelism = if stage != Stage::Filtered && document_count >= 16 {
        runtime::threads()
    } else {
        1
    };
    progress(0.13, "编译规则与统计计划");
    control.check()?;
    let prepare_start = Instant::now();
    let (mut before, reuse) =
        if let Some((from, data)) = shared.as_mut().and_then(|s| s.load(&documents)) {
            progress(0.32, "共用已处理的词项，重新计算过滤条件");
            drop(documents);
            (
                data,
                Some(Reuse {
                    hits: document_count,
                    shared_from: Some(from),
                    ..Reuse::default()
                }),
            )
        } else if let (Stage::Raw, Cache::Rows(rows)) = (stage, &mut *cache) {
            progress(0.32, "核对文档指纹与逐篇处理结果");
            control.check()?;
            let (before, summary) = incremental::prepare(
                (
                    documents,
                    shared.as_deref().and_then(routes::Shared::prefix),
                ),
                &options,
                &rules,
                cjk,
                *rows,
                dictionary_digest.as_deref(),
                control,
            )?;
            (before, Some(summary))
        } else {
            let program = if let (Stage::Raw, Cache::Program(slot), Some(digest)) =
                (stage, cache, dictionary_digest.as_deref())
            {
                use sha2::Digest;
                let fingerprint = incremental::prefix(&options, digest, cjk)?
                    .finalize()
                    .into();
                let (compiled, hit) =
                    Program::incremental(&options, &rules, cjk, false, fingerprint, Some(slot))?;
                if hit {
                    batches.push("reused_rule_program");
                }
                compiled
            } else {
                Program::compile(stage, &options, &rules, cjk)?
            };
            progress(0.32, "处理文档与词项");
            control.check()?;
            let prefix = shared.as_deref().and_then(routes::Shared::prefix);
            let docs = if parallelism > 1 {
                runtime::install(|| {
                    documents
                        .into_par_iter()
                        .enumerate()
                        .map(|row| {
                            control.check()?;
                            program.prepare(row, prefix)
                        })
                        .collect::<Result<Vec<_>>>()
                })
            } else {
                documents
                    .into_iter()
                    .enumerate()
                    .map(|row| {
                        control.check()?;
                        program.prepare(row, prefix)
                    })
                    .collect::<Result<Vec<_>>>()
            }?;
            (program.before_filter(docs), None)
        };
    control.check()?;
    if let Some(shared) = shared {
        shared.retain(&before);
    }
    let preparation = if stage != Stage::Filtered {
        before.filter(&options)
    } else {
        Preparation {
            empty_documents: if text_only {
                text.empty
            } else {
                before.docs.iter().filter(|d| d.tokens.is_empty()).count()
            },
            ..Default::default()
        }
    };
    let enabled_rules = if text_only {
        text.enabled
    } else {
        before.enabled
    };
    let mut docs = before.docs;
    match stage {
        Stage::Raw => batches.push("clean+normalize+tokenize+dictionary"),
        Stage::Tokens => batches.push("dictionary"),
        Stage::Filtered => (),
    }
    if stage != Stage::Filtered {
        if options.min_term_frequency > 1 {
            batches.push("term_totals")
        }
        batches.push("filter");
    }
    let phrase_labels = prepare::phrase_labels(&options, &rules, &docs);
    drop(rules);
    // Auto can resolve to TF-IDF once we know the retained token count.
    // In that case there is no need to realign a large corpus to raw text.
    let phrase_rankers = std::iter::once(&options)
        .chain(options.analysis_passes.iter().map(|p| &p.options))
        .any(|o| {
            o.resolved_keywords(&docs)
                .is_some_and(|m| m != KeywordMethod::Tfidf)
        });
    if options.uses_rankers() {
        if phrase_rankers {
            features::align_keywords(&mut docs, &sources, control)?;
        }
        if !options.uses_models() && !options.needs_sentence_boundaries() {
            // Lexical projections only need the compact gap flags.
            sources = language::Sources::default();
        }
    }
    let preparation_ms = prepare_start.elapsed().as_secs_f64() * 1000. + projection_time;
    let mut stage_previews = std::mem::take(&mut text.previews);
    let token_count = docs.iter().map(|row| row.tokens.len()).sum::<usize>();
    if options.uses_models()
        || token_count >= 16_384
        || (document_count >= 4 && phrase_rankers)
        || ((options.similarity || !options.analysis_passes.is_empty()) && document_count >= 512)
    {
        parallelism = runtime::threads();
    }
    let setup = projection::Execution {
        stream,
        sources: &sources,
        token_count,
        parallelism,
        labels: &labels,
        control,
    };
    let projection::Computed {
        checkpoints,
        tables: mut analysis,
        operations: ops,
        clusters,
        batches: analysis_steps,
        parallel_branches,
        statistics_ms,
        vectors_ms,
        ..
    } = setup.analyze(&mut docs, &options, progress)?;
    batches.extend(analysis_steps);
    operations.extend(ops);
    analysis
        .document_changes
        .append(&mut tables.document_changes);
    analysis
        .declared_columns
        .append(&mut tables.declared_columns);
    analysis.extra.append(&mut tables.extra);
    analysis.instances.append(&mut tables.instances);
    analysis.audit_table.append(&mut tables.audit_table);
    tables = analysis;
    let mut keyword_prefixes = std::collections::BTreeMap::new();
    if options.include_tokens
        && options.enable_ngrams
        && options.keep_original_order
        && stage == Stage::Raw
        && operations.iter().any(|(key, op)| {
            // The main extractor can run solely to feed institution counts.
            (key != "keyword_extraction" || options.keywords)
                && excludes_appended_ngrams(&op.details)
        })
    {
        keyword_prefixes.insert(
            "filtered_documents".to_owned(),
            docs.iter().map(|row| row.keyword_tokens().len()).collect(),
        );
    }
    for row in &mut docs {
        if let Some(mut preview) = row.preview.take() {
            preview["filtered_tokens"] =
                serde_json::json!(row.tokens.iter().take(50).collect::<Vec<_>>());
            stage_previews.push(*preview);
        }
        tables.audit_table.append(&mut row.audit);
        if !options.include_tokens {
            drop(std::mem::take(&mut row.tokens));
        }
        if options.include_tokens {
            tables.filtered_documents.push(TokenRow {
                doc_id: row.id.clone(),
                year: row.year,
                filtered_tokens: std::mem::take(&mut row.tokens),
                phrase_hits: std::mem::take(&mut row.phrases),
            });
        }
    }
    if !options.table_steps.is_empty() {
        progress(0.93, "连接结果并检查放行条件");
        control.check()?;
        crate::control::execute_steps(&options, &mut tables, &mut operations, control)?;
        batches.push("table_operations");
    }
    progress(0.94, "整理统计表与审计记录");
    control.check()?;
    Ok(Report {
        checkpoints,
        resources: None,
        routes: Vec::new(),
        reuse,
        engine: "textflow-compute",
        version: env!("CARGO_PKG_VERSION"),
        input_sha256,
        stage,
        options,
        document_count,
        token_count,
        preparation,
        phrase_labels,
        enabled_rules,
        scoped_dictionary,
        batches,
        clusters,
        parallelism,
        parallel_branches,
        vectors_ms,
        statistics_ms,
        preparation_ms,
        stage_previews,
        operations,
        keyword_prefixes,
        duration_ms: started.elapsed().as_secs_f64() * 1000.,
        tables,
    })
}

impl Tables {
    pub fn view(&self, key: &str, limit: usize) -> Result<(usize, Vec<serde_json::Value>)> {
        fn page<T: serde::Serialize>(
            table: &[T],
            limit: usize,
        ) -> Result<(usize, Vec<serde_json::Value>)> {
            Ok((
                table.len(),
                table
                    .iter()
                    .take(limit)
                    .map(serde_json::to_value)
                    .collect::<serde_json::Result<Vec<_>>>()?,
            ))
        }
        match key {
            "frequency_table" => page(&self.frequency_table, limit),
            "term_document_table" => page(&self.term_document_table, limit),
            "term_year_table" => page(&self.term_year_table, limit),
            "cooccurrence_table" => page(&self.cooccurrence_table, limit),
            "similarity_table" => page(&self.similarity_table, limit),
            "selected_feature_terms" => page(&self.selected_feature_terms, limit),
            "keyword_result" => page(&self.keyword_result, limit),
            _ if KEYWORD_SCOPES.contains(&result_base(key)) => {
                page(self.scoped_keywords(key)?.rows, limit)
            }
            "institution_keyword_cooccurrence" => {
                page(&self.institution_keyword_cooccurrence, limit)
            }
            "clustering_result" => page(&self.clustering_result, limit),
            "keyword_cluster_result" => page(&self.keyword_cluster_result, limit),
            "topic_summary_table" => page(&self.topic_summary_table, limit),
            "institution_topic_cooccurrence" => page(&self.institution_topic_cooccurrence, limit),
            "audit_table" => page(&self.audit_table, limit),
            "filtered_documents" => page(&self.filtered_documents, limit),
            _ if self.instances.contains_key(key) => self.instances[key].view(limit),
            _ if self.extra.contains_key(key) => page(&self.extra[key], limit),
            _ => anyhow::bail!("未知统计表 {key}"),
        }
    }
}

pub const RESULT_KEYS: [&str; 14] = [
    "frequency_table",
    "term_document_table",
    "term_year_table",
    "cooccurrence_table",
    "similarity_table",
    "selected_feature_terms",
    "keyword_result",
    "institution_keyword_cooccurrence",
    "clustering_result",
    "keyword_cluster_result",
    "topic_summary_table",
    "institution_topic_cooccurrence",
    "audit_table",
    "filtered_documents",
];
