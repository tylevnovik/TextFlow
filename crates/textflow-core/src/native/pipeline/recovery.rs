//! Only a known, explicitly scoped failure can remove nodes. Recompile the
//! surviving terminal closures with the same compiler, rules and approvals.
//! Global errors (invalid graphs, cancellation, storage, admission) are never
//! interpreted as successful or retried by guessing which node to skip.
use super::{Plan, Value, Workflow, field, json, outputs, plan, views::Problems};
use crate::workflow::Node;
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) type Failures = BTreeMap<String, String>;

#[derive(Debug)]
pub(super) struct Isolated(pub Failures);
impl std::fmt::Display for Isolated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            self.0
                .values()
                .next()
                .map_or("运行分支未完成", String::as_str),
        )
    }
}

#[derive(Debug)]
pub(super) struct Partial {
    graph: Workflow,
    records: Vec<Value>,
    pub problems: Problems,
}

struct Remainder {
    active: Plan,
    keep: HashSet<String>,
    blocked: HashSet<String>,
}

impl Plan {
    /// Find the exact inference pass, including independently configured
    /// embeddings, ONNX backends and repeat classifiers.
    pub(super) fn unavailable_models(&self, missing: &HashSet<String>) -> Failures {
        let mut failed = Failures::new();
        if missing.is_empty() {
            return failed;
        }
        let rounds = std::iter::once(&self.options)
            .chain(self.options.text_routes.iter().map(|r| &r.options))
            .flat_map(|o| std::iter::once(o).chain(o.analysis_passes.iter().map(|p| &p.options)))
            .collect::<Vec<_>>();
        for n in self
            .ordered()
            .filter(|n| n.node_type.starts_with("semantic_"))
        {
            let Some(p) = rounds[self.pass(n) - 1].semantic.as_ref() else {
                continue;
            };
            let Some(model) = p.model_for_operator(&n.node_type) else {
                continue;
            };
            let names = [
                Some(model),
                p.backend
                    .needs_acceleration()
                    .then_some(textflow_models::acceleration::ID),
            ]
            .into_iter()
            .flatten()
            .filter(|id| missing.contains(*id))
            .map(|id| textflow_models::model(id).map_or_else(|_| id.to_owned(), |m| m.name.clone()))
            .collect::<Vec<_>>();
            if !names.is_empty() {
                failed.insert(
                    n.node_id.clone(),
                    format!(
                        "「{}」需要到模型中心准备「{}」。",
                        n.label,
                        names.join("」「")
                    ),
                );
            }
        }
        failed
    }

    fn upstream(&self, n: &Node, owners: &HashMap<String, usize>) -> Vec<String> {
        let mut sources = self
            .inputs(n)
            .filter_map(|(s, _, port)| {
                if s.bypassed() {
                    self.producer_of(n, port)
                        .map(|(real, _)| real.node_id.clone())
                } else {
                    Some(s.node_id.clone())
                }
            })
            .collect::<Vec<_>>();
        if plan::is_table_step(n)
            && let Ok(step) = self.table_instruction(n)
        {
            for key in step.frame_ports().iter().filter_map(|p| step.input_key(p)) {
                if let Some(&i) = owners.get(key) {
                    sources.push(self.graph.nodes[i].node_id.clone());
                }
            }
        }
        if matches!(
            n.node_type.as_str(),
            "tokenize" | "normalize_text" | "apply_dictionary_rules"
        ) {
            sources.extend(self.dictionaries.for_node(&n.node_id).iter().cloned());
        }
        sources.sort();
        sources.dedup();
        sources
    }

    // Use the same terminal closures for an inspection as for a transaction.
    // Inspecting a scoped run must not accidentally recompile it as a full run.
    fn remainder(&self, failed: &Failures, draft: Option<&Workflow>) -> Result<Remainder> {
        let reason = failed.values().next().context("没有需要隔离的分支")?;
        let owners = self.owners();
        let mut parents = HashMap::new();
        let mut children = HashMap::<String, Vec<String>>::new();
        for n in self.ordered() {
            let inputs = self.upstream(n, &owners);
            for id in &inputs {
                children
                    .entry(id.clone())
                    .or_default()
                    .push(n.node_id.clone());
            }
            parents.insert(n.node_id.clone(), inputs);
        }
        let mut down = failed.keys().cloned().collect::<Vec<_>>();
        let mut blocked = HashSet::new();
        while let Some(id) = down.pop() {
            if blocked.insert(id.clone())
                && let Some(next) = children.get(&id)
            {
                down.extend(next.iter().cloned());
            }
        }
        // A shared report or file sink can be the *only* child of a
        // healthy branch. An unavailable sibling prevents the joint
        // delivery, but its other explicitly requested inputs still matter.
        // Do not turn arbitrary ancestors of a failed calculation (or a
        // gate) into new outputs. Scoped runs retain their original targets.
        let mut deliverables = HashSet::new();
        if self.target.is_none() {
            for n in self.ordered().filter(|n| {
                blocked.contains(&n.node_id)
                    && !failed.contains_key(&n.node_id)
                    && (n.node_type == "compose_report"
                        || plan::SINKS.contains(&n.node_type.as_str()) && outputs::enabled(n))
            }) {
                deliverables.extend(parents[&n.node_id].iter().map(String::as_str));
            }
        }
        let mut upstream = self
            .ordered()
            .filter(|n| {
                !blocked.contains(&n.node_id)
                    && (!children.contains_key(&n.node_id)
                        || deliverables.contains(n.node_id.as_str()))
                    && (n.can_target()
                        || (plan::SINKS.contains(&n.node_type.as_str()) && outputs::enabled(n)))
            })
            .map(|n| n.node_id.clone())
            .collect::<Vec<_>>();
        let mut keep = HashSet::new();
        while let Some(id) = upstream.pop() {
            if keep.insert(id.clone())
                && let Some(inputs) = parents.get(&id)
            {
                upstream.extend(inputs.iter().cloned());
            }
        }
        ensure!(!keep.is_empty() && keep.is_disjoint(&blocked), "{reason}");
        // Keep any bypass that still bridges two active ports. Unconnected
        // bypassed nodes cannot introduce a new source or new edges.
        for n in &self.graph.nodes {
            if n.bypassed() {
                keep.insert(n.node_id.clone());
            }
        }
        let active = if let Some(scope) = self.target.as_deref() {
            scope.recompile(&keep, draft)?
        } else {
            let mut graph = self.graph.clone();
            graph.nodes.retain(|n| keep.contains(&n.node_id));
            graph
                .edges
                .retain(|e| keep.contains(&e.from_node) && keep.contains(&e.to_node));
            graph.meta.remove("components");
            Self::compile(graph).with_context(|| format!("未能单独执行其他分支。{reason}"))?
        };
        // Implicit table selectors must continue to name the same producer.
        // A new ordinal cannot silently take the failed producer's place.
        let surviving = active.owners();
        for n in active.ordered() {
            ensure!(
                parents.get(&n.node_id) == Some(&active.upstream(n, &surviving)),
                "移除失败分支会改变「{}」的输入，请先明确连线。{reason}",
                n.label
            );
        }
        Ok(Remainder {
            active,
            keep,
            blocked,
        })
    }

    pub(super) fn remaining_plan(&self, failed: &Failures, draft: &Workflow) -> Result<Self> {
        Ok(self.remainder(failed, Some(draft))?.active)
    }

    pub(super) fn isolate(self, failed: &Failures) -> Result<Self> {
        if failed.is_empty() {
            return Ok(self);
        }
        let Remainder {
            mut active,
            keep,
            blocked,
        } = self.remainder(failed, None)?;
        let mut records = Vec::new();
        let mut problems = Problems::default();
        let bindings = self.bindings();
        for n in self.ordered().filter(|n| !keep.contains(&n.node_id)) {
            let (status, why) = if let Some(e) = failed.get(&n.node_id) {
                ("failed", e.clone())
            } else if n.node_type == "save_html_report" && outputs::enabled(n) {
                (
                    "awaiting_confirmation",
                    "部分分支未完成。核对结果并确认后再生成报告。".to_owned(),
                )
            } else if blocked.contains(&n.node_id) {
                ("blocked", "依赖的上游未完成，未执行这一步。".to_owned())
            } else {
                (
                    "skipped",
                    "这一步仅供未完成的分支使用，本次没有发布结果。".to_owned(),
                )
            };
            problems.mark(n, status, why);
            records.push(json!({"node_id":n.node_id,"node_type":n.node_type,"label":n.label,
                "status":status,"duration_ms":0.0,"output_ports":[],"output_previews":{},"cache_hit":false,
                "binding":bindings.nodes.get(&n.node_id)}));
        }
        active.partial = Some(Box::new(Partial {
            graph: self.into_graph(),
            records,
            problems,
        }));
        Ok(active)
    }

    pub(super) fn snapshot_failures(&self, params: &mut Value) {
        if let Some(partial) = &self.partial {
            params["requested_definition"] = json!(partial.graph);
            params["unpublished_nodes"] = json!(partial.records);
        }
    }
    pub(super) fn omitted_records(&self, run: &mut Value) {
        if let Some(partial) = &self.partial {
            if let Some(records) = run["node_runs"].as_array_mut() {
                records.extend(partial.records.iter().cloned());
                let order = partial
                    .graph
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.node_id.as_str(), i))
                    .collect::<HashMap<_, _>>();
                records.sort_by_key(|r| {
                    order
                        .get(field(r, "node_id"))
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            }
            run["execution_plan"]["requested_node_count"] = partial.graph.nodes.len().into();
            run["execution_plan"]["executed_node_count"] = self.graph.nodes.len().into();
        }
    }
}

impl Plan {
    pub(super) fn bind_ready(
        self,
        db: &rusqlite::Connection,
        workspace: &std::path::Path,
        programs: &mut crate::native::plugins::Programs,
        failed: &Failures,
    ) -> Result<Self> {
        let mut faults = failed.clone();
        faults.extend(self.dictionary_failures(db)?);
        let mut plugins = HashMap::new();
        for n in self.ordered() {
            let Some(digest) = plan::plugin(&n.node_type) else {
                continue;
            };
            let module = plugins.entry(digest.to_owned()).or_insert_with(|| {
                programs
                    .load(workspace, digest)
                    .map_err(|e| format!("{e:#}"))
            });
            if let Err(error) = module {
                faults.insert(n.node_id.clone(), format!("「{}」{error}", n.label));
            }
        }
        if self.options.uses_models() {
            let inventory = crate::native::models::store(workspace)?.inventory()?;
            let missing = self
                .options
                .required_models()
                .into_iter()
                .filter(|id| {
                    !inventory
                        .iter()
                        .any(|s| s.id == *id && s.state == textflow_models::State::Ready)
                })
                .map(str::to_owned)
                .collect::<HashSet<_>>();
            faults.extend(self.unavailable_models(&missing));
        }
        let mut plan = self.isolate(&faults)?;
        let resolve = |hash: &str| {
            plugins
                .get(hash)
                .and_then(|v| v.as_ref().ok())
                .cloned()
                .context("请先核对插件版本和启用状态")
        };
        plan.options.bind_plugins(resolve)?;
        for task in plan.after.values_mut() {
            if let textflow_compute::Transform::WasmTable(ref mut spec) = task.action {
                spec.bind(resolve(&spec.sha256)?)?;
            }
        }
        Ok(plan)
    }

    pub(super) fn identify(&self, error: anyhow::Error) -> anyhow::Error {
        if let Some(scope) = error.downcast_ref::<textflow_compute::CorpusFailure>() {
            use textflow_compute::CorpusFailure::{Node, Stream};
            if let Some(n) = self.ordered().find(|n| match scope {
                Node(id) => n.node_id == *id,
                Stream(i) => n.node_type == "tokenize" && self.stream_of(n) == *i,
            }) {
                return failed_node(n, error);
            }
        }
        if let Some(scope) = error.downcast_ref::<textflow_compute::AnalysisFailure>() {
            // Pass numbers in a TextRoute are local. Bind the error to an
            // exact pass of the saved graph even for repeated operators.
            let prior = self.options.text_routes.iter().map(|t| &t.options);
            let offset = std::iter::once(&self.options)
                .chain(prior)
                .take(scope.route.saturating_sub(1))
                .map(|o| o.analysis_passes.len() + 1)
                .sum::<usize>();
            if let Some(node) = self.ordered().find(|n| {
                n.node_type == scope.operator
                    && self.stream_of(n) == scope.route
                    && self.pass(n) == offset + scope.pass
            }) {
                return failed_node(node, error);
            }
        }
        if let Some(step) = error.downcast_ref::<textflow_compute::TableFailure>()
            && let Some(n) = self
                .ordered()
                .filter(|n| plan::is_table_step(n) && !self.after.contains_key(&n.node_id))
                .nth(step.index)
        {
            return failed_node(n, error);
        }
        error
    }
}
pub(super) fn failed_node(n: &Node, error: anyhow::Error) -> anyhow::Error {
    let mut reasons = Vec::new();
    for cause in error.chain() {
        let detail = cause.to_string();
        if reasons.last() != Some(&detail) {
            reasons.push(detail)
        }
    }
    let msg = format!("「{}」{}", n.label, reasons.join(" · "));
    error.context(Isolated(Failures::from([(n.node_id.clone(), msg)])))
}
