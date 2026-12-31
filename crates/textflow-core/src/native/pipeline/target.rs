//! Plan and archive just the requested dependencies. Local execution uses the
//! very same compiler, engine, approval checks, and publication transaction.
use super::{Plan, plan};
use crate::{
    model::field,
    workflow::{Node, Target, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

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

#[derive(Debug)]
pub(super) struct Scope {
    canvas: Workflow,
    summary: Value,
    resolved: Option<Box<Workflow>>,
}
impl Scope {
    pub(super) fn recompile(&self, keep: &std::collections::HashSet<String>) -> Result<Plan> {
        let targets = crate::model::rows(&self.summary["outputs"])
            .iter()
            .filter(|r| keep.contains(field(r, "node_id")))
            .map(|r| json!({"node_id":r["node_id"],"port_id":r["port_id"]}))
            .collect::<Vec<_>>();
        selected(
            self.canvas.clone(),
            self.resolved.clone(),
            &Value::Array(targets),
            Some(&self.summary["canvas_hash"]),
            self.summary.get("resume").cloned(),
        )
    }
}
pub(super) fn compile(canvas: Workflow, spec: &Value, expected: Option<&Value>) -> Result<Plan> {
    selected(canvas, None, spec, expected, None)
}
pub(super) fn resume(canvas: Workflow, path: crate::workflow::Continuation) -> Result<Plan> {
    let resume = json!({"node_id":path.request.node_id,"run_id":path.request.run_id,
        "label":path.label,"anchors":path.anchors,"dependencies":path.dependencies});
    selected(
        canvas,
        Some(Box::new(path.graph)),
        &json!(path.targets),
        None,
        Some(resume),
    )
}
fn selected(
    canvas: Workflow,
    resolved: Option<Box<Workflow>>,
    spec: &Value,
    expected: Option<&Value>,
    resume: Option<Value>,
) -> Result<Plan> {
    let targets: Vec<Target> =
        serde_json::from_value(spec.clone()).context("请指定节点编号和输出端口")?;
    let hash = canvas.snapshot_hash()?;
    ensure!(
        expected.is_none_or(|value| *value == hash),
        "画布已更改，请重新核对局部运行范围"
    );
    let mut plan = Plan::compile(
        resolved
            .as_deref()
            .unwrap_or(&canvas)
            .for_targets(&targets)?,
    )?;
    use textflow_compute::{DocumentOutput, Wire};
    let mut outputs = vec![];
    let mut documents = None;
    for target in &targets {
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
        outputs.push(
            json!({"node_id":n.node_id,"label":n.label,"port_id":port.port_id,
            "port_label":port.label,"result_key":key}),
        );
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
    let mut summary = json!({"canvas_hash":hash,"total_nodes":canvas.nodes.len(),"included_nodes":plan.graph.nodes.len(),"outputs":outputs});
    if let Some(resume) = resume {
        summary["resume"] = resume;
    }
    plan.target = Some(Box::new(Scope {
        canvas,
        summary,
        resolved,
    }));
    Ok(plan)
}
impl Plan {
    pub(super) fn target_output(&self, n: &Node, port: &str) -> Option<&str> {
        self.target.as_ref()?.summary["outputs"]
            .as_array()?
            .iter()
            .find(|v| v["node_id"] == n.node_id && v["port_id"] == port)?["result_key"]
            .as_str()
    }

    pub(super) fn verify_resume(&self, db: &rusqlite::Connection) -> Result<()> {
        let Some(scope) = &self.target else {
            return Ok(());
        };
        let resume = &scope.summary["resume"];
        for a in crate::model::rows(&resume["anchors"]) {
            if self.graph.node(field(a, "reader")).is_none() {
                continue;
            }
            let valid: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifacts WHERE artifact_id=?1 AND run_id=?2
                 AND node_id=?3 AND row_count=?4 AND kind='table' AND payload_json_gz IS NOT NULL)",
                rusqlite::params![
                    field(a, "artifact"),
                    field(resume, "run_id"),
                    field(a, "source"),
                    a["row_count"].as_i64()
                ],
                |r| r.get(0),
            )?;
            ensure!(
                valid,
                "找不到与运行记录一致的「{}」原表，未接入其他数据。",
                field(a, "label")
            );
        }
        Ok(())
    }

    pub(super) fn snapshot_scope(&self, params: &mut Value) {
        self.snapshot_failures(params);
        if let Some(scope) = &self.target {
            params["canvas_definition"] = json!(scope.canvas);
            params["target_scope"] = scope.summary.clone();
        }
    }
    pub(super) fn describe_scope(&self, run: &mut Value) {
        let Some(scope) = &self.target else { return };
        let desc = &scope.summary;
        let n = desc["outputs"].as_array().map_or(0, Vec::len);
        let first = &desc["outputs"][0];
        let name = if n == 1 && first["label"] == first["port_label"] {
            field(first, "label").to_string()
        } else if n == 1 {
            format!("{} · {}", field(first, "label"), field(first, "port_label"))
        } else {
            format!("{} 等 {n} 个输出", field(first, "label"))
        };
        let name = if let Some(resume) = desc.get("resume") {
            let input = resume["run_id"].as_str().unwrap_or("当前输入");
            format!("从「{}」继续 · {input} → {name}", field(resume, "label"))
        } else {
            name
        };
        run["target_scope"] = desc.clone();
        run["run_scope_summary"] = format!(
            "局部运行 · {name} · {}/{} 个节点。{}",
            self.graph.nodes.len(),
            scope.canvas.nodes.len(),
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
