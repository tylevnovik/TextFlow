//! Plan and archive just the requested dependencies. Local execution uses the
//! very same compiler, engine, approval checks, and publication transaction.
use super::{Inspection, Issue, Plan, check, plan};
use crate::{
    model::{Workspace, field},
    workflow::{Continuation, Node, Target, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

impl Node {
    pub fn can_target(&self) -> bool {
        let kind = self.node_type.as_str();
        !self.bypassed()
            && !self.outputs.is_empty()
            && !plan::SINKS.contains(&kind)
            && !plan::RESOURCES.contains(&kind)
            && !matches!(kind, "note" | "group")
    }
}

impl Workflow {
    /// Preprocessing may read the project dictionary for normalization or
    /// tokenization even when a later dictionary application isn't selected.
    /// Preserve the exact active rule selectors and overlays in that case.
    pub fn for_targets(&self, targets: &[Target]) -> Result<Workflow> {
        let sub = self.ancestors(targets, &[])?;
        if !sub.nodes.iter().any(|n| {
            !n.bypassed()
                && matches!(
                    n.node_type.as_str(),
                    "tokenize" | "normalize_text" | "apply_dictionary_rules"
                )
        }) {
            return Ok(sub);
        }
        let routing = plan::dictionary::Routing::resolve(self, Some(&sub))?;
        let rules = sub
            .nodes
            .iter()
            .flat_map(|n| routing.for_node(&n.node_id))
            .map(String::as_str)
            .collect::<Vec<_>>();
        if rules.is_empty() {
            return Ok(sub);
        }
        self.ancestors(targets, &rules)
    }
}

/// A background inspection of the editor's marked nodes. It can describe
/// a picker, but callers must resolve that picker before submitting a run.
#[derive(Debug)]
pub struct TargetPreview {
    targets: Vec<Target>,
    pub canvas_hash: String,
    pub included_nodes: usize,
    pub total_nodes: usize,
    pub requires_text: bool,
    pub levels: Vec<Vec<String>>,
    pub models: Vec<String>,
}
impl TargetPreview {
    pub fn candidates(&self) -> &[Target] {
        &self.targets
    }

    pub fn choose_one(&self) -> bool {
        alternatives(&self.targets)
    }

    pub fn request(&self, choice: Option<usize>) -> Result<&[Target]> {
        match (self.choose_one(), choice) {
            (true, Some(i)) => Ok(std::slice::from_ref(
                self.targets.get(i).context("请重新选择输出")?,
            )),
            (false, None) => Ok(&self.targets),
            _ => anyhow::bail!("请重新选择输出"),
        }
    }
}

fn alternatives(targets: &[Target]) -> bool {
    targets.len() > 1 && targets.iter().all(|t| t.node_id == targets[0].node_id)
}

fn candidates(g: &Workflow, marked: &[String]) -> Result<Vec<Target>> {
    let chosen = marked.iter().map(String::as_str).collect::<HashSet<_>>();
    let eligible = g
        .nodes
        .iter()
        .filter(|n| chosen.contains(n.node_id.as_str()) && n.can_target())
        .map(|n| n.node_id.as_str())
        .collect::<HashSet<_>>();
    ensure!(
        !eligible.is_empty(),
        "请选择有数据输出的节点。局部运行不写文件，可选择导出前的节点。"
    );
    let inner = g
        .edges
        .iter()
        .filter(|e| eligible.contains(e.to_node.as_str()))
        .map(|e| e.from_node.as_str())
        .collect::<HashSet<_>>();
    Ok(g.nodes
        .iter()
        .filter(|n| eligible.contains(n.node_id.as_str()) && !inner.contains(n.node_id.as_str()))
        .flat_map(|n| {
            n.outputs
                .iter()
                .filter(|p| n.port_enabled(&p.port_id))
                .map(|p| Target::new(n, &p.port_id))
        })
        .collect())
}

impl Workspace {
    /// Inspect an exact set of outlets, including the terminal outlets in a
    /// continuation's already resolved graph. No history rows are read here.
    pub fn inspect_targets(
        &self,
        graph: &Workflow,
        targets: &[Target],
    ) -> Result<Inspection, Issue> {
        let plan = Source::Draft(graph).selected(Outlets::Exact(targets))?;
        check::inspect(plan, Some(self), graph)
    }

    /// Resolve a selection in canvas order, including conditional ports.
    /// The worker rechecks both the hash and the submitted outlets under lock.
    pub fn preview_targets(
        &self,
        canvas: &Workflow,
        marked: &[String],
    ) -> Result<TargetPreview, Issue> {
        let targets = candidates(canvas, marked)?;
        let outlets = if alternatives(&targets) {
            Outlets::OneOf(&targets)
        } else {
            Outlets::Exact(&targets)
        };
        let plan = Source::Draft(canvas).selected(outlets)?;
        let included_nodes = plan.graph.nodes.len();
        let info = check::inspect(plan, Some(self), canvas)?;
        let canvas_hash = canvas.snapshot_hash()?;
        Ok(TargetPreview {
            targets,
            canvas_hash,
            included_nodes,
            total_nodes: canvas.nodes.len(),
            requires_text: !info.table_only,
            models: info.models,
            levels: info.levels,
        })
    }
}

/// Candidate outlets from one node are alternatives in the editor. A saved
/// request, a continuation and a multi-node selection name an exact set.
#[derive(Clone, Copy)]
enum Outlets<'a> {
    Exact(&'a [Target]),
    OneOf(&'a [Target]),
}
impl<'a> Outlets<'a> {
    fn all(self) -> &'a [Target] {
        match self {
            Self::Exact(all) | Self::OneOf(all) => all,
        }
    }

    fn bind(self, plan: &mut Plan) -> Result<Vec<Output>> {
        let Self::OneOf(choices) = self else {
            return bind_outputs(plan, self.all());
        };
        // All outlets of one node have the same ancestors. Validate each
        // possible request separately on the same graph. Only a document
        // selection can change the stop stage and the corpus output wire.
        let (first, others) = choices.split_first().context("请先选择一个输出端口")?;
        let stage = plan.options.document_output;
        let wire = plan.options.corpus_graph.as_ref().map(|g| g.output.clone());
        for t in others {
            bind_outputs(plan, std::slice::from_ref(t))?;
            plan.options.document_output = stage;
            if let (Some(graph), Some(wire)) = (&mut plan.options.corpus_graph, &wire) {
                graph.output.clone_from(wire);
            }
        }
        bind_outputs(plan, std::slice::from_ref(first))
    }
}

fn bind_outputs(plan: &mut Plan, targets: &[Target]) -> Result<Vec<Output>> {
    use textflow_compute::{DocumentOutput, Wire};
    let mut outputs = vec![];
    let mut documents = None;
    for target in targets {
        let n = plan.graph.node(&target.node_id).context("目标节点不存在")?;
        let port = n
            .outputs
            .iter()
            .find(|p| p.port_id == target.port_id)
            .context("目标端口不存在")?;
        let id = port.port_id.as_str();
        let mut key = plan.result_key(n, id);
        if matches!(
            id,
            "corpus"
                | "deduped_corpus"
                | "normalized_corpus"
                | "clean_corpus"
                | "sampled_corpus"
                | "selected_corpus"
                | "selected_documents"
                | "matched_corpus"
                | "unmatched_corpus"
                | "filtered_corpus"
        ) {
            ensure!(
                !plan.has("tokenize") && documents.is_none(),
                "请单独选择一条分词前的语料输出，其他输出可分别运行。"
            );
            let stage = match n.node_type.as_str() {
                "clean_text" => DocumentOutput::Clean,
                "normalize_text" => DocumentOutput::Normalized,
                _ => DocumentOutput::Corpus,
            };
            documents = Some((
                stage,
                Wire {
                    node: n.node_id.clone(),
                    unmatched: id == "unmatched_corpus",
                },
            ));
            key = "text_documents".into();
        } else if id == "focused_token_corpus" {
            ensure!(documents.is_none(), "请单独选择一条聚焦词项输出");
            documents = Some((
                DocumentOutput::Focus,
                Wire {
                    node: n.node_id.clone(),
                    unmatched: false,
                },
            ));
            key = "focused_documents".into();
        } else if matches!(id, "token_corpus" | "filtered_token_corpus") {
            key = textflow_compute::result_key("filtered_documents", plan.stream_of(n));
            ensure!(
                plan.owners()
                    .get(&key)
                    .is_some_and(|&i| plan.graph.nodes[i].node_id == n.node_id),
                "请单独选择此分词路径的输出"
            );
        }
        outputs.push(Output {
            target: target.clone(),
            label: n.label.clone(),
            port_label: port.label.clone(),
            result_key: key,
        });
    }
    if let Some((stage, wire)) = documents {
        if stage == DocumentOutput::Corpus
            && let Some(graph) = &mut plan.options.corpus_graph
        {
            graph.output = wire;
        }
        plan.options.document_output = Some(stage);
        textflow_compute::validate_options(&plan.options)?;
    }
    Ok(outputs)
}

#[derive(Debug, serde::Serialize)]
struct Output {
    #[serde(flatten)]
    target: Target,
    label: String,
    port_label: String,
    result_key: String,
}

/// The worker retains the complete original canvas for publication, including
/// during an isolated retry. Inspection borrows the draft and copies only the
/// selected dependency closure. Neither path can accept a client-supplied graph.
#[derive(Debug)]
struct Snapshot {
    canvas: Workflow,
    hash: String,
    continuation: Option<Continuation>,
}

#[derive(Debug)]
pub(super) struct Scope {
    outputs: Vec<Output>,
    snapshot: Option<Arc<Snapshot>>,
}

enum Source<'a> {
    Draft(&'a Workflow),
    Run(&'a Arc<Snapshot>),
}

impl Source<'_> {
    fn selected(self, outlets: Outlets<'_>) -> Result<Plan> {
        let (graph, snapshot) = match self {
            Self::Draft(draft) => (draft, None),
            Self::Run(snapshot) => (
                snapshot
                    .continuation
                    .as_ref()
                    .map_or(&snapshot.canvas, |p| &p.graph),
                Some(Arc::clone(snapshot)),
            ),
        };
        let mut plan = Plan::compile(graph.for_targets(outlets.all())?)?;
        let outputs = outlets.bind(&mut plan)?;
        plan.target = Some(Box::new(Scope { outputs, snapshot }));
        Ok(plan)
    }
}

impl Scope {
    pub(super) fn recompile(
        &self,
        keep: &HashSet<String>,
        draft: Option<&Workflow>,
    ) -> Result<Plan> {
        let targets = self
            .outputs
            .iter()
            .filter(|output| keep.contains(&output.target.node_id))
            .map(|output| output.target.clone())
            .collect::<Vec<_>>();
        let source = match &self.snapshot {
            Some(snapshot) => Source::Run(snapshot),
            None => Source::Draft(draft.context("缺少局部运行的原始画布")?),
        };
        source.selected(Outlets::Exact(&targets))
    }

    fn summary(&self, snapshot: &Snapshot, included: usize) -> Value {
        let mut summary = json!({"canvas_hash":snapshot.hash,"total_nodes":snapshot.canvas.nodes.len(),
            "included_nodes":included,"outputs":self.outputs});
        if let Some(path) = &snapshot.continuation {
            summary["resume"] = json!({"node_id":path.request.node_id,"run_id":path.request.run_id,
                "label":path.label,"anchors":path.anchors,"dependencies":path.dependencies});
        }
        summary
    }
}

pub(super) fn compile(canvas: Workflow, spec: &Value, expected: Option<&Value>) -> Result<Plan> {
    let hash = canvas.snapshot_hash()?;
    ensure!(
        expected.is_none_or(|value| *value == hash),
        "画布已更改，请重新核对局部运行范围"
    );
    let targets: Vec<Target> =
        serde_json::from_value(spec.clone()).context("请指定节点编号和输出端口")?;
    let snapshot = Arc::new(Snapshot {
        canvas,
        hash,
        continuation: None,
    });
    Source::Run(&snapshot).selected(Outlets::Exact(&targets))
}

pub(super) fn resume(canvas: Workflow, hash: String, path: Continuation) -> Result<Plan> {
    let snapshot = Arc::new(Snapshot {
        canvas,
        hash,
        continuation: Some(path),
    });
    let path = snapshot.continuation.as_ref().expect("continuation");
    Source::Run(&snapshot).selected(Outlets::Exact(&path.targets))
}

impl Plan {
    pub(super) fn target_output(&self, n: &Node, port: &str) -> Option<&str> {
        self.target
            .as_ref()?
            .outputs
            .iter()
            .find(|o| o.target.node_id == n.node_id && o.target.port_id == port)
            .map(|o| o.result_key.as_str())
    }

    fn recorded_scope(&self) -> Option<(&Scope, &Snapshot)> {
        let scope = self.target.as_deref()?;
        Some((scope, scope.snapshot.as_deref()?))
    }

    pub(super) fn verify_resume(&self, db: &rusqlite::Connection) -> Result<()> {
        let Some((_, snapshot)) = self.recorded_scope() else {
            return Ok(());
        };
        let Some(path) = &snapshot.continuation else {
            return Ok(());
        };
        for a in &path.anchors {
            if self.graph.node(&a.reader).is_none() {
                continue;
            }
            let valid: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifacts WHERE artifact_id=?1 AND run_id=?2
                 AND node_id=?3 AND row_count=?4 AND kind='table' AND payload_json_gz IS NOT NULL)",
                rusqlite::params![
                    a.artifact,
                    path.request.run_id,
                    a.source,
                    i64::try_from(a.row_count)?
                ],
                |r| r.get(0),
            )?;
            ensure!(
                valid,
                "找不到与运行记录一致的「{}」原表，未接入其他数据。",
                a.label
            );
        }
        Ok(())
    }

    pub(super) fn snapshot_scope(&self, params: &mut Value) {
        self.snapshot_failures(params);
        if let Some((scope, snapshot)) = self.recorded_scope() {
            params["canvas_definition"] = json!(snapshot.canvas);
            params["target_scope"] = scope.summary(snapshot, self.graph.nodes.len());
        }
    }
    pub(super) fn describe_scope(&self, run: &mut Value) {
        let Some((scope, snapshot)) = self.recorded_scope() else {
            return;
        };
        let n = scope.outputs.len();
        let first = &scope.outputs[0];
        let name = if n == 1 && first.label == first.port_label {
            first.label.clone()
        } else if n == 1 {
            format!("{} · {}", first.label, first.port_label)
        } else {
            format!("{} 等 {n} 个输出", first.label)
        };
        let name = if let Some(path) = &snapshot.continuation {
            let input = path.request.run_id.as_deref().unwrap_or("当前输入");
            format!("从「{}」继续 · {input} → {name}", path.label)
        } else {
            name
        };
        run["target_scope"] = scope.summary(snapshot, self.graph.nodes.len());
        run["run_scope_summary"] = format!(
            "局部运行 · {name} · {}/{} 个节点。{}",
            self.graph.nodes.len(),
            snapshot.canvas.nodes.len(),
            field(run, "run_scope_summary")
        )
        .into();
        run["output_summary"] =
            format!("局部运行 · {name}。{}", field(run, "output_summary")).into();
        let message = format!(
            "只运行目标和所需上游，共 {} 个节点。未执行其他分析、文件导出或整份报告。",
            self.graph.nodes.len()
        );
        let ended = run["ended_at"].clone();
        if let Some(logs) = run["logs"].as_array_mut() {
            logs.push(
                json!({"timestamp":ended,"level":"info","step":"局部运行","message":message}),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_filters_the_same_outlets_and_reuses_only_the_recorded_canvas() -> Result<()> {
        let registry = crate::workflow::registry();
        let mut draft = Workflow::default();
        let mut targets = Vec::new();
        for artifact in ["failed", "kept", "unselected"] {
            let id = draft.add(registry.get("table_input").unwrap(), Default::default());
            let node = draft.node_mut(&id).unwrap();
            node.config = json!({"artifact_id":artifact});
            targets.push(Target::new(node, "source_rows"));
        }
        let requested = &targets[..2];
        let failed = super::super::recovery::Failures::from([(
            requested[0].node_id.clone(),
            "missing source".into(),
        )]);
        let preview = Source::Draft(&draft).selected(Outlets::Exact(requested))?;
        assert!(preview.recorded_scope().is_none());
        let remaining = preview.remaining_plan(&failed, &draft)?;
        assert!(remaining.recorded_scope().is_none());

        let hash = draft.snapshot_hash()?;
        let run = compile(draft, &json!(requested), Some(&json!(hash)))?;
        let original = Arc::clone(run.target.as_ref().unwrap().snapshot.as_ref().unwrap());
        let active = run.isolate(&failed)?;
        assert_eq!(active.graph, remaining.graph);
        assert_eq!(active.graph.nodes.len(), 1);
        let survivor = &active.graph.nodes[0];
        assert_eq!(survivor.node_id, requested[1].node_id);
        assert_eq!(
            active.target_output(survivor, "source_rows"),
            remaining.target_output(survivor, "source_rows")
        );
        let (scope, snapshot) = active.recorded_scope().unwrap();
        assert!(std::ptr::eq(original.as_ref(), snapshot));
        assert_eq!(scope.outputs.len(), 1);
        assert_eq!(scope.outputs[0].target, requested[1]);
        let mut params = json!({});
        active.snapshot_scope(&mut params);
        assert_eq!(params["target_scope"]["canvas_hash"], hash);
        assert_eq!(params["target_scope"]["included_nodes"], 1);
        assert_eq!(params["target_scope"]["total_nodes"], 3);
        assert_eq!(
            params["requested_definition"]["nodes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(params["canvas_definition"], json!(snapshot.canvas));
        Ok(())
    }
}
