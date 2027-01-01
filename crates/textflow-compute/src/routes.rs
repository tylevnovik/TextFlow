//! Materialize alternative preprocessing paths independently. The input is
//! snapshotted once. Each path gets its own selected corpus, cache fingerprint,
//! analysis plan and saved token stream. All table gates run after publication.
mod share;
use super::*;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
pub(super) use share::Shared;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextRoute {
    pub options: Options,
    /// Unique preparation steps on this path, indexed by operator.
    pub steps: BTreeMap<String, String>,
    /// Analyses published by this path. Operations shared by several
    /// projections on the same path still have exactly one owner.
    pub outputs: Vec<RouteOutput>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteOutput {
    pub local: usize,
    pub binding: AnalysisBinding,
}

#[derive(Debug, Serialize, Clone)]
pub struct RouteSummary {
    pub documents: usize,
    pub tokens: usize,
    pub reused: usize,
    pub enabled_rules: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dictionary_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_from: Option<usize>,
    pub duration_ms: f64,
    pub preparation_ms: f64,
    pub statistics_ms: f64,
    pub vectors_ms: f64,
    pub analysis_passes: usize,
}

impl RouteSummary {
    fn from_run(r: &Report) -> Self {
        Self {
            documents: r.document_count,
            enabled_rules: r.enabled_rules,
            dictionary_sha256: r.scoped_dictionary.clone(),
            tokens: r.token_count,
            reused: r.reuse.as_ref().map_or(0, |r| r.hits),
            shared_from: r.reuse.as_ref().and_then(|r| r.shared_from),
            duration_ms: r.duration_ms,
            preparation_ms: r.preparation_ms,
            statistics_ms: r.statistics_ms,
            vectors_ms: r.vectors_ms,
            analysis_passes: r.options.analysis_passes.len() + 1,
        }
    }
}

fn has_output(o: &Options, operator: &str, ordinal: usize) -> bool {
    ordinal == 1 && passes::enabled(o, operator)
        || o.analysis_passes
            .iter()
            .flat_map(|p| &p.bindings)
            .any(|b| b.operator == operator && b.ordinal == ordinal)
}

pub(super) fn validate(o: &Options) -> Result<()> {
    if o.text_routes.is_empty() {
        return Ok(());
    }
    ensure!(o.include_tokens, "多路文本处理需要保存逐篇词项");
    let mut names = HashSet::new();
    let mut nodes = o
        .analysis_passes
        .iter()
        .flat_map(|p| &p.bindings)
        .map(|b| &b.node_id)
        .collect::<HashSet<_>>();
    for route in &o.text_routes {
        let branch = &route.options;
        ensure!(
            branch.text_routes.is_empty() && branch.table_steps.is_empty() && branch.include_tokens,
            "额外分词路径不能嵌套其他路径或控制步骤"
        );
        ensure!(
            !route.name.trim().is_empty() && (!route.steps.is_empty() || !route.outputs.is_empty()),
            "每条分词路径都需要处理节点"
        );
        for (kind, id) in &route.steps {
            ensure!(
                matches!(
                    kind.as_str(),
                    "clean_text"
                        | "normalize_text"
                        | "tokenize"
                        | "apply_dictionary_rules"
                        | "filter_terms"
                ) && !id.trim().is_empty()
                    && nodes.insert(id),
                "处理节点未定义或编号重复"
            );
        }
        validate_options(branch)?;
        let mut claimed = HashSet::new();
        for child in &route.outputs {
            let AnalysisBinding {
                node_id,
                operator,
                ordinal,
                ..
            } = &child.binding;
            ensure!(
                !node_id.trim().is_empty()
                    && nodes.insert(node_id)
                    && !analysis_outputs(operator).is_empty()
                    && child.local > 0
                    && *ordinal > 0
                    && claimed.insert((operator, child.local))
                    && has_output(branch, operator, child.local),
                "分词路径的分析输出缺失或重复"
            );
            ensure!(
                !has_output(o, operator, *ordinal) && names.insert((operator, *ordinal)),
                "分词路径不能覆盖其他路径的结果表"
            );
        }
    }
    Ok(())
}

pub(super) fn run(
    mut query: Query,
    recorded: Option<snapshot::Digests>,
    cache: &mut Cache<'_>,
    control: &RunControl,
    progress: &mut dyn FnMut(f32, &'static str),
) -> Result<Report> {
    let start = Instant::now();
    control.check()?;
    ensure!(query.stage == Stage::Raw, "多路分词需要原始文本输入");
    validate_options(&query.options)?;
    let hashes = if let Some(v) = recorded {
        v
    } else {
        snapshot::Digests {
            input: snapshot::record(&query, io::sink())?,
            dictionary: snapshot::record(&query.rules, io::sink())?,
        }
    };
    let mut shared = Shared::new(&query.options)?;
    let routes = std::mem::take(&mut query.options.text_routes);
    let controls = std::mem::take(&mut query.options.table_steps);
    // Reserve 0.94 for table operations, including runs with many routes.
    let scale = 0.93 / (routes.len() + 1) as f32;
    let mut execute = |query: Query, i: usize| {
        super::run_impl(
            query,
            Some(hashes.clone()),
            cache,
            Some(&mut shared),
            control,
            &mut |done, msg| progress((i as f32 + done) * scale, msg),
        )
        .map_err(|mut error| {
            if let Some(scope) = error.downcast_mut::<crate::AnalysisFailure>() {
                scope.route = i + 1;
            }
            if let Some(crate::CorpusFailure::Stream(route)) =
                error.downcast_mut::<crate::CorpusFailure>()
            {
                *route = i + 1;
            }
            error
        })
    };
    // A new route is allowed to consume and reorder its input, or to select
    // a different subset. Never retain a raw corpus copy for every route.
    let mut source = query.documents;
    let rules = query.rules;
    let mut first = execute(
        Query {
            stage: Stage::Raw,
            documents: source.clone(),
            rules: rules.clone(),
            options: query.options,
        },
        0,
    )?;
    let mut seen = HashSet::new();
    let mut changes = BTreeSet::new();
    let mut collect = |r: &Report| {
        seen.extend(
            r.tables
                .filtered_documents
                .iter()
                .map(|doc| doc.doc_id.clone()),
        );
        if let Some(cache) = &r.reuse {
            changes.extend(cache.changed.iter().cloned());
        }
    };
    collect(&first);
    first.routes.push(RouteSummary::from_run(&first));
    for (at, path) in routes.iter().enumerate() {
        control.check()?;
        let documents = if at + 1 == routes.len() {
            std::mem::take(&mut source)
        } else {
            source.clone()
        };
        let report = execute(
            Query {
                stage: Stage::Raw,
                documents,
                rules: rules.clone(),
                options: path.options.clone(),
            },
            at + 1,
        )
        .with_context(|| format!("处理分支「{}」", path.name))?;
        collect(&report);
        first.routes.push(RouteSummary::from_run(&report));
        first.publish_route(report, path, at + 2)?;
    }
    first.document_count = seen.len();
    if let Some(cache) = &mut first.reuse {
        cache.misses = changes.len();
        cache.hits = seen.len().saturating_sub(changes.len());
        cache.changed = changes.into_iter().collect();
    }
    first.batches.push("text_routes");
    if shared.used_prefix() {
        first.batches.push("shared_normalization");
    }
    if first.routes.iter().any(|r| r.shared_from.is_some()) {
        first.batches.push("shared_preparation");
    }
    first.options.text_routes = routes;
    first.options.table_steps = controls;
    if !first.options.table_steps.is_empty() {
        progress(0.94, "汇总文本分支并执行表格操作");
        crate::control::execute_steps(
            &first.options,
            &mut first.tables,
            &mut first.operations,
            control,
        )?;
        first.batches.push("table_operations");
    }
    control.check()?;
    first.duration_ms = start.elapsed().as_secs_f64() * 1000.;
    Ok(first)
}

impl Report {
    fn publish_route(&mut self, mut branch: Report, path: &TextRoute, route: usize) -> Result<()> {
        crate::features::merge_methods(&mut self.batches, &branch.batches);
        if let (Some(summary), Some(path)) = (&mut self.reuse, &branch.reuse) {
            summary.program_reused |= path.program_reused;
        }
        if branch.batches.contains(&"reused_rule_program")
            && !self.batches.contains(&"reused_rule_program")
        {
            self.batches.push("reused_rule_program");
        }
        // Shared corpus operators may be evaluated on several token routes.
        // Keep one copy of each exact decision list per original node.
        for audit in std::mem::take(&mut branch.tables.document_changes) {
            if !self.tables.document_changes.contains(&audit) {
                self.tables.document_changes.push(audit);
            }
        }
        self.token_count += branch.token_count;
        self.phrase_labels.append(&mut branch.phrase_labels);
        self.enabled_rules = self.enabled_rules.max(branch.enabled_rules);
        self.parallelism = self.parallelism.max(branch.parallelism);
        self.parallel_branches |= branch.parallel_branches;
        self.preparation_ms += branch.preparation_ms;
        for (kind, id) in &path.steps {
            let fields: &[&str] = match kind.as_str() {
                "clean_text" => &["raw_text", "clean_text"],
                "normalize_text" => &["normalized_text"],
                "tokenize" => &["tokens", "phrase_hits", "word_rules"],
                "apply_dictionary_rules" => &["applied_tokens"],
                _ => &["filtered_tokens", "preparation", "drop_examples"],
            };
            let samples = branch
                .stage_previews
                .iter()
                .map(|s| {
                    let mut v = json!({"doc_id":s["doc_id"],"title":s["title"]});
                    for f in fields {
                        v[f] = s[f].clone()
                    }
                    v
                })
                .collect();
            self.operations.insert(format!("@{id}"),StageRun{
                method:"文本分支预处理",duration_ms:branch.preparation_ms,
                input_count:branch.document_count,output_count:branch.document_count,samples,
                details:json!({"text_route":route,"timing_scope":"preparation","enabled_rules":branch.enabled_rules,"preparation":branch.preparation,
                     "shared_from":branch.reuse.as_ref().and_then(|c| c.shared_from),
                     "reused_documents":branch.reuse.as_ref().map_or(0,|c|c.hits)})
            });
        }
        let stream = AnalysisBinding {
            operator: "text_route".into(),
            ordinal: route,
            node_id: String::new(),
            label: path.name.clone(),
        };
        for base in ["audit_table", "filtered_documents"] {
            self.tables.publish(&mut branch.tables, base, &stream)?;
        }
        if path.outputs.iter().any(|out| {
            matches!(
                out.binding.operator.as_str(),
                "keyword_extraction" | "semantic_keywords"
            )
        }) && let Some(lengths) = branch.keyword_prefixes.remove("filtered_documents")
        {
            self.keyword_prefixes
                .insert(result_key("filtered_documents", route), lengths);
        }
        // Global node IDs are allowed to differ from pass-local IDs. The
        // table source and its audit must resolve through the same ordinal.
        let local_keys = path
            .options
            .analysis_passes
            .iter()
            .flat_map(|p| &p.bindings)
            .map(|b| ((b.operator.as_str(), b.ordinal), b.node_id.as_str()))
            .collect::<BTreeMap<_, _>>();
        let publications = path
            .outputs
            .iter()
            .map(|output| {
                let op = output.binding.operator.as_str();
                let key = local_keys
                    .get(&(op, output.local))
                    .map_or_else(|| op.to_owned(), |id| format!("@{id}"));
                (output, key)
            })
            .collect::<Vec<_>>();
        passes::rebind_semantic(
            &mut branch.operations,
            publications.iter().map(|(o, k)| (&o.binding, k.clone())),
        )?;
        for (route_output, source) in publications {
            let binding = &route_output.binding;
            let kind = &binding.operator;
            let key = format!("@{}", binding.node_id);
            if let Some(run) = branch.checkpoints.remove(&source) {
                self.checkpoints.insert(key.clone(), run);
            }
            let explicit = branch.operations.remove(&source);
            let mut count = 0;
            for &base in analysis_outputs(kind) {
                count += self.tables.publish_from(
                    &mut branch.tables,
                    base,
                    route_output.local,
                    binding,
                )?;
            }
            let mut operation = if let Some(op) = explicit {
                op
            } else {
                let stat = matches!(
                    kind.as_str(),
                    "frequency_statistics"
                        | "term_year_analysis"
                        | "term_document_analysis"
                        | "cooccurrence_analysis"
                );
                let duration = if stat {
                    branch.statistics_ms
                } else {
                    branch.vectors_ms
                };
                StageRun {
                    method: if stat {
                        "词项计数"
                    } else {
                        "稀疏 TF-IDF"
                    },
                    duration_ms: duration,
                    input_count: branch.document_count,
                    output_count: count,
                    samples: vec![],
                    details: json!({"timing_scope":if stat{"statistics"}else{"vectors"}}),
                }
            };
            operation.details["text_route"] = route.into();
            operation.details["output_ordinal"] = binding.ordinal.into();
            operation.details["node_type"] = binding.operator.as_str().into();
            operation.details["output_label"] = binding.label.as_str().into();
            self.operations.insert(key, operation);
        }
        if let Some(info) = branch.operations.remove("shared_tfidf") {
            self.operations
                .insert(format!("shared_tfidf__{route}"), info);
        }
        Ok(())
    }
}
