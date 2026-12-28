//! Explain the same port-aware plan that will run. Never touch the workspace,
//! tokenize input, compile dictionaries, or create output files during inspection.
use super::plan::{Plan, SINKS};
use crate::workflow::{Node, Workflow};
use crate::{model::Workspace, resources::Forecast};
use std::collections::HashSet;

#[derive(Debug)]
pub struct Inspection {
    pub models: Vec<String>,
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
        self.selection.preview(docs, self.has_later_steps)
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
    let plan = Plan::compile(workflow.clone()).map_err(|error| {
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
        .map(|n| (n.label.clone(), plan.output_keys(n).len()))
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
    let dictionary = if plan.has("dictionary_input") {
        let (selected, extra) = plan.rule_selection().map_err(|error| Issue {
            node_id: plan
                .ordered()
                .find(|n| n.node_type == "overlay_dictionary_rules")
                .map(|n| n.node_id.clone()),
            message: format!("{error:#}"),
        })?;
        Some((selected, extra.len() as u64))
    } else {
        None
    };
    Ok(Inspection {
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
