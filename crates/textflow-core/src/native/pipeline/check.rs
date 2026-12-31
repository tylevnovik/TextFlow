//! Explain the same port-aware plan that will run. Never touch the workspace,
//! tokenize input, compile dictionaries, or create output files during inspection.
mod columns;
mod research;
use super::plan::{Plan, SINKS};
use crate::workflow::{Node, Workflow};
use crate::{model::Workspace, resources::Forecast};
use std::collections::HashSet;

#[derive(Debug)]
pub struct Inspection {
    pub bindings: super::BindingReport,
    pub table_only: bool,
    pub models: Vec<String>,
    pub independent: Vec<String>,
    pub levels: Vec<Vec<String>>,
    pub outputs: Vec<(String, usize)>,
    pub fused: Vec<Vec<String>>,
    pub analysis_passes: Vec<Vec<String>>,
    pub route_names: Vec<String>,
    pub pass_routes: Vec<usize>,
    pub skipped: Vec<String>,
    selection: super::input::Selection,
    has_later_steps: bool,
    tokenize: bool,
    options: textflow_compute::Options,
    dictionary: Option<(HashSet<String>, u64)>,
}
impl Inspection {
    /// The same compiled branch options and input predicate as the worker.
    /// Table headers only have total entry counts. Execution checks enabled
    /// rows from the transaction again before doing any analysis.
    pub fn forecast(&self, ws: &Workspace) -> Forecast {
        if self.table_only {
            return Forecast::new(
                ws.corpus.input_size(std::iter::empty()),
                &self.options,
                crate::thread_limit(),
            );
        }
        let mut input = ws.corpus.input_size(
            ws.corpus
                .iter()
                .enumerate()
                .filter(|(_, row)| self.selection.matches(row))
                .map(|(i, _)| i),
        );
        if !self.tokenize {
            input.stage = textflow_compute::Stage::Filtered;
            input.tokens = Some(0);
        }
        if let Some((tables, extra)) = &self.dictionary {
            input.rules = ws
                .rule_count(tables, self.options.uses_regex_rules())
                .saturating_add(*extra);
        }
        Forecast::new(input, &self.options, crate::thread_limit())
    }
    /// Count initial inputs only. Later corpus stages may change membership.
    pub fn preview_input(&self, docs: &[serde_json::Value]) -> super::InputPreview {
        if self.table_only {
            return self.selection.preview(&[], false);
        }
        let mut preview = self.selection.preview(docs, self.has_later_steps);
        preview.research_coverage = self.study_inputs(docs);
        preview
    }
}

#[derive(Debug)]
pub struct Issue {
    pub node_id: Option<String>,
    pub message: String,
}

#[derive(Debug)]
pub(super) struct At(pub String);
impl std::fmt::Display for At {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("请检查节点连接或配置")
    }
}

pub(super) fn failure(n: &Node, msg: String) -> anyhow::Error {
    anyhow::anyhow!(msg).context(At(n.node_id.clone()))
}

pub fn inspect_workflow(workflow: &Workflow) -> Result<Inspection, Issue> {
    inspect(workflow, None)
}
impl Workspace {
    pub fn inspect_workflow(&self, workflow: &Workflow) -> Result<Inspection, Issue> {
        inspect(workflow, Some(self))
    }
}
fn inspect(workflow: &Workflow, ws: Option<&Workspace>) -> Result<Inspection, Issue> {
    let mut plan = Plan::compile(workflow.clone()).map_err(|error| {
        let at = error.downcast_ref::<At>().map(|v| v.0.clone());
        Issue {
            node_id: at,
            message: format!("{error:#}"),
        }
    })?;
    let levels = plan
        .batches
        .iter()
        .map(|ns| {
            ns.iter()
                .map(|&i| plan.graph.nodes[i].label.clone())
                .collect()
        })
        .collect();
    let outputs = plan
        .ordered()
        .filter(|n| SINKS.contains(&n.node_type.as_str()) && super::outputs::enabled(n))
        .map(|n| {
            (
                n.label.clone(),
                super::outputs::delivery_keys(&plan, n).len(),
            )
        })
        .collect();
    let fused = plan
        .groups()
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|g| g.into_iter().map(|n| n.label.clone()).collect())
        .collect();
    let skipped = workflow
        .nodes
        .iter()
        .filter(|n| n.bypassed())
        .map(|n| n.label.clone())
        .collect();
    let mut analysis_passes = Vec::new();
    if plan.pass_count() > 1 {
        analysis_passes.resize_with(plan.pass_count(), Vec::new);
        for node in plan.ordered() {
            if !textflow_compute::analysis_outputs(&node.node_type).is_empty() {
                analysis_passes[plan.pass(node) - 1].push(node.label.clone());
            }
        }
    }
    let mut invalid = plan.invalid_overlays();
    if let Some(project) = ws.and_then(|w| w.current_project.as_ref()) {
        invalid.extend(
            plan.invalid_tables(
                project
                    .dictionary_set
                    .collections
                    .values()
                    .flat_map(|c| c.tables.iter().map(|t| (t.id.clone(), t.enabled))),
            ),
        );
    }
    let remaining = if let Some((id, message)) = invalid.first_key_value() {
        Some(
            Plan::compile(workflow.clone())
                .and_then(|p| p.isolate(&invalid))
                .map_err(|_| Issue {
                    node_id: Some(id.clone()),
                    message: message.clone(),
                })?,
        )
    } else {
        None
    };
    let usable = remaining.as_ref().unwrap_or(&plan);
    let dictionary = if usable.has("dictionary_input") {
        let (selected, extra) = usable.rule_selection().map_err(|error| Issue {
            node_id: error.downcast_ref::<At>().map(|at| at.0.clone()),
            message: format!("{error:#}"),
        })?;
        Some((selected, extra.len() as u64))
    } else {
        None
    };
    if let Some(pr) = ws.and_then(|w| w.current_project.as_ref())
        && !pr.table_sources.is_empty()
    {
        plan.describe_sources(&pr.table_sources);
    }
    let mut bindings = plan.bindings();
    for (id, msg) in &invalid {
        if let Some(b) = bindings.nodes.get_mut(id) {
            b.notices.push(msg.clone());
        }
    }
    let mut independent = invalid.values().cloned().collect::<Vec<_>>();
    if let Some(ws) = ws {
        let missing = plan
            .options
            .required_models()
            .into_iter()
            .filter(|id| {
                !ws.models
                    .iter()
                    .any(|s| s.id == *id && s.state == textflow_models::State::Ready)
            })
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        let mut unavailable = plan.unavailable_models(&missing);
        for node in plan.ordered().filter(|n| {
            super::plan::plugin(&n.node_type).is_some() && ws.definition(&n.node_type).is_none()
        }) {
            unavailable.insert(
                node.node_id.clone(),
                format!("「{}」所需的插件未安装或停用。", node.label),
            );
        }
        for (id, msg) in &unavailable {
            if let Some(b) = bindings.nodes.get_mut(id) {
                b.notices.push(msg.clone());
            }
        }
        if !unavailable.is_empty()
            && Plan::compile(workflow.clone())
                .and_then(|p| {
                    let mut all = invalid.clone();
                    all.extend(unavailable.clone());
                    p.isolate(&all)
                })
                .is_ok()
        {
            independent.extend(unavailable.into_values());
        }
    }
    let mut schemas = columns::Columns::default();
    let mut blocked = std::collections::BTreeMap::new();
    let mut viable = !plan.table_only();
    let mut failure = None;
    for n in plan.ordered() {
        let notice = if plan
            .inputs(n)
            .any(|(s, _, _)| blocked.contains_key(&s.node_id))
        {
            Some("上游字段需要修正，当前路径将跳过。".to_owned())
        } else {
            schemas
                .visit(
                    n,
                    bindings.nodes.get_mut(&n.node_id).expect("plan binding"),
                    ws,
                )
                .err()
                .map(|e| format!("{e:#}"))
        };
        if let Some(why) = notice {
            if failure.is_none() {
                failure = Some(Issue {
                    node_id: Some(n.node_id.clone()),
                    message: why.clone(),
                });
            }
            bindings
                .nodes
                .get_mut(&n.node_id)
                .expect("plan binding")
                .notices
                .push(why.clone());
            blocked.insert(n.node_id.clone(), why);
        } else if n.node_type != "table_input" && !SINKS.contains(&n.node_type.as_str()) {
            viable = true;
        }
    }
    if !viable && let Some(error) = failure {
        return Err(error);
    }
    Ok(Inspection {
        independent,
        bindings,
        table_only: plan.table_only(),
        dictionary,
        tokenize: plan.has("tokenize"),
        models: plan
            .options
            .required_models()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        route_names: plan.route_names().into_iter().map(String::from).collect(),
        pass_routes: plan.pass_routes(),
        analysis_passes,
        levels,
        outputs,
        fused,
        skipped,
        selection: plan.selection,
        has_later_steps: plan.options.corpus_graph.is_some()
            || !plan.options.corpus_stages.is_empty(),
        options: plan.options,
    })
}
