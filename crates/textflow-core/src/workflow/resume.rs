//! A continuation starts at one real node and reaches the terminal data
//! outputs below it. Only explicitly selected, archived *tables* may cut an
//! incoming edge. Typed values must be rebuilt by their actual producers.
use super::{Node, Target, Workflow, registry};
use crate::model::{field, rows};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    pub node_id: String,
    /// Absent means use today's inputs with ordinary incremental checks.
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedInput {
    pub source: String,
    pub port: String,
    pub label: String,
    pub result_key: String,
    pub artifact: String,
    pub row_count: usize,
    pub reader: String,
    pub source_parameters_match: bool,
}

#[derive(Debug)]
pub struct Continuation {
    pub graph: Workflow,
    pub targets: Vec<Target>,
    pub request: Resume,
    pub label: String,
    pub anchors: Vec<SavedInput>,
    pub dependencies: Vec<String>,
}

impl Continuation {
    /// Bind the user's preview to the exact input artifacts and current
    /// settings. Never accept a graph, table payload or filesystem path from
    /// an execution request.
    pub fn stamp(&self) -> Result<String> {
        crate::native::snapshot_digest(&serde_json::json!([
            self.request,
            self.anchors,
            self.targets,
            self.graph
        ]))
    }
}

fn archived(run: &Value, n: &Node, port: &str) -> Result<SavedInput> {
    // Ordinal result suffixes are local to a run and can change after
    // inserting another instance. Resolve through the frozen port binding.
    fn one(mut it: Vec<&Value>) -> Option<&Value> {
        (it.len() == 1).then(|| it.remove(0))
    }
    let producer = one(rows(&run["node_runs"])
        .iter()
        .filter(|step| {
            step["node_id"] == n.node_id
                && step["node_type"] == n.node_type
                && step["status"] == "completed"
        })
        .collect())
    .with_context(|| {
        format!(
            "所选运行里没有唯一完成的「{}」实例。请选另一条记录，或使用当前输入。",
            n.label
        )
    })?;
    let output = one(rows(&producer["binding"]["outputs"])
        .iter()
        .filter(|o| {
            o["port"] == port
                && n.outputs
                    .iter()
                    .any(|p| p.port_id == port && o["kind"] == p.port_type)
        })
        .collect())
    .with_context(|| format!("无法核对「{}」的已保存端口 {port}", n.label))?;
    let key = field(output, "key");
    let table = one(rows(&run["artifacts"])
        .iter()
        .filter(|a| {
            a["kind"] == "table"
                && a["run_id"] == run["run_id"]
                && a["node_id"] == n.node_id
                && a["result_key"] == key
                && !key.is_empty()
        })
        .collect())
    .with_context(|| {
        format!(
            "所选运行未单独保存「{} · {}」的表。请先运行到此端口，或使用当前输入。",
            n.label,
            field(output, "label")
        )
    })?;
    let artifact = field(table, "artifact_id");
    let count = usize::try_from(table["row_count"].as_u64().context("归档行数缺失")?)?;
    ensure!(
        !artifact.is_empty()
            && !artifact.starts_with("table-src-")
            && count <= 100_000
            && (count > 0 || !rows(&table["columns"]).is_empty()),
        "历史输入需要列名和最多 10 万行，请先在原表中筛选"
    );
    let digest = textflow_compute::fingerprint(&(&n.node_type, &n.config))?;
    Ok(SavedInput {
        source_parameters_match: producer["binding"]["configuration"] == digest,
        source: n.node_id.clone(),
        port: port.into(),
        label: format!("{} · {}", field(producer, "label"), field(output, "label")),
        result_key: key.into(),
        artifact: artifact.into(),
        row_count: count,
        reader: String::new(),
    })
}

impl Workflow {
    pub fn continuation(&self, request: &Resume, history: &[Value]) -> Result<Continuation> {
        let nodes = self
            .nodes
            .iter()
            .map(|n| (n.node_id.as_str(), n))
            .collect::<HashMap<_, _>>();
        ensure!(
            nodes.len() == self.nodes.len(),
            "画布节点编号重复，请先修复"
        );
        let start = nodes
            .get(request.node_id.as_str())
            .context("找不到起始节点")?;
        ensure!(start.can_target(), "请选择有数据输出的起始节点");
        let mut children = HashMap::<&str, Vec<&str>>::new();
        let mut incoming = HashMap::<&str, Vec<&str>>::new();
        for e in &self.edges {
            children.entry(&e.from_node).or_default().push(&e.to_node);
            incoming.entry(&e.to_node).or_default().push(&e.from_node);
        }
        let mut pending = vec![start.node_id.as_str()];
        let mut downstream = HashSet::new();
        let mut parents = HashSet::new();
        while let Some(id) = pending.pop() {
            if !downstream.insert(id) {
                continue;
            }
            if let Some(ids) = children.get(id) {
                for &child in ids {
                    let n = nodes.get(child).context("下游连线已失效，请重新连接")?;
                    // A file sink, including HTML, is never a continuation target.
                    if n.can_target() || n.bypassed() {
                        pending.push(child);
                        if n.can_target() {
                            parents.insert(id);
                        }
                    }
                }
            }
        }
        // Propagate the fact that a bypass has a real consumer without
        // treating a dangling bypass as an output.
        let mut bypass = parents.iter().copied().collect::<Vec<_>>();
        while let Some(id) = bypass.pop() {
            if nodes[id].bypassed() {
                for &parent in incoming.get(id).into_iter().flatten() {
                    if downstream.contains(parent) && parents.insert(parent) {
                        bypass.push(parent);
                    }
                }
            }
        }
        let targets = self
            .nodes
            .iter()
            .filter(|n| {
                downstream.contains(n.node_id.as_str())
                    && !parents.contains(n.node_id.as_str())
                    && n.can_target()
            })
            .flat_map(|n| {
                n.outputs
                    .iter()
                    .filter(|p| n.port_enabled(&p.port_id))
                    .map(|p| Target::new(n, &p.port_id))
            })
            .collect::<Vec<_>>();
        ensure!(
            !targets.is_empty(),
            "没有可继续运行的下游输出，请检查环路和旁路"
        );
        let mut graph = self.for_targets(&targets)?;
        let mut anchors = Vec::new();
        if let Some(id) = request.run_id.as_deref() {
            let mut matching = history.iter().filter(|r| {
                !id.is_empty()
                    && r["run_id"] == id
                    && r["workflow_id"] == self.workflow_id
                    && matches!(field(r, "status"), "completed" | "partial")
            });
            let run = matching.next().context("请选择当前工作流已有结果的运行")?;
            ensure!(matching.next().is_none(), "运行记录编号重复，不能确定来源");
            anchors = self.anchor_inputs(&mut graph, &downstream, &targets, run)?;
        }
        let dependencies = graph
            .nodes
            .iter()
            .filter(|n| {
                !downstream.contains(n.node_id.as_str())
                    && !n.bypassed()
                    && !anchors.iter().any(|a| a.reader == n.node_id)
            })
            .map(|n| n.label.clone())
            .collect();
        Ok(Continuation {
            graph,
            targets,
            anchors,
            label: start.label.clone(),
            request: request.clone(),
            dependencies,
        })
    }

    fn anchor_inputs(
        &self,
        graph: &mut Workflow,
        downstream: &HashSet<&str>,
        targets: &[Target],
        run: &Value,
    ) -> Result<Vec<SavedInput>> {
        let registry = registry();
        let reader = registry.get("table_input").context("缺少数据表输入节点")?;
        let out = reader.outputs.first().context("数据表没有输出端口")?;
        let index = graph
            .nodes
            .iter()
            .map(|n| (n.node_id.as_str(), n))
            .collect::<HashMap<_, _>>();
        let mut incoming = HashMap::<&str, Vec<usize>>::new();
        for (i, e) in graph.edges.iter().enumerate() {
            incoming.entry(&e.to_node).or_default().push(i);
        }
        let mut queue = graph
            .nodes
            .iter()
            .filter(|n| downstream.contains(n.node_id.as_str()))
            .map(|n| n.node_id.as_str())
            .collect::<Vec<_>>();
        let mut cuts = BTreeMap::<(String, String), Vec<usize>>::new();
        let mut seen = HashSet::new();
        while let Some(id) = queue.pop() {
            if !seen.insert(id) {
                continue;
            }
            let target = index[id];
            if !downstream.contains(id) && !target.bypassed() {
                ensure!(
                    !target.inputs.is_empty() && crate::views::is_view(&target.node_type),
                    "「{}」需要保留原始数据类型，所选记录不能直接提供这种输入。请使用当前输入或从下游表格继续。",
                    target.label
                );
            }
            for &i in incoming.get(id).into_iter().flatten() {
                let edge = &graph.edges[i];
                if downstream.contains(edge.from_node.as_str()) {
                    continue;
                }
                let source = index[edge.from_node.as_str()];
                let port = target
                    .inputs
                    .iter()
                    .find(|p| p.port_id == edge.to_port)
                    .with_context(|| {
                        format!("「{}」缺少输入端口 {}", target.label, edge.to_port)
                    })?;
                ensure!(
                    target.port_enabled(&edge.to_port) && source.port_enabled(&edge.from_port),
                    "连接到了未启用的端口，请检查「{}」",
                    target.label
                );
                if !target.bypassed()
                    && !source.bypassed()
                    && registry.compatibility.can_link(out, port)
                {
                    let original = source
                        .outputs
                        .iter()
                        .find(|p| p.port_id == edge.from_port)
                        .context("找不到历史输入对应的输出端口")?;
                    registry.compatibility.role(
                        source,
                        original,
                        target,
                        port,
                        incoming[id]
                            .iter()
                            .filter(|&&j| j != i)
                            .map(|&j| &graph.edges[j]),
                    )?;
                    cuts.entry((edge.from_node.clone(), edge.from_port.clone()))
                        .or_default()
                        .push(i);
                } else {
                    queue.push(&edge.from_node);
                }
            }
        }
        ensure!(
            !cuts.is_empty(),
            "此范围没有可替换的历史表输入，请使用当前输入"
        );
        // Never skip a required gate or turn an unconfirmed review into a
        // verified input by replacing the edge on the other side of a table.
        for n in &graph.nodes {
            ensure!(
                seen.contains(n.node_id.as_str())
                    || n.bypassed()
                    || !matches!(
                        n.node_type.as_str(),
                        "manual_review_gate" | "result_gate" | "apply_review"
                    ),
                "历史输入会跳过「{}」的核对，请使用当前输入",
                n.label
            );
        }
        let mut expanded = self.clone();
        let mut anchors = Vec::new();
        for ((id, port), edges) in cuts {
            let source = index[id.as_str()];
            let mut input = archived(run, source, &port)?;
            if source.node_type == "matrix_neighbors" && !input.source_parameters_match {
                for &i in &edges {
                    let target = index[graph.edges[i].to_node.as_str()];
                    ensure!(
                        target.node_type != "edge_graph"
                            || target.config["direction"] != "directed",
                        "近邻的设置与原运行不同，无法确认原始方向。请核对设置后使用当前输入。"
                    );
                }
            }
            let reader_id = expanded.add(reader, source.position);
            let node = expanded
                .node_mut(&reader_id)
                .context("无法添加历史表输入")?;
            node.label = format!("历史输入 · {}", input.label);
            node.config["artifact_id"] = input.artifact.clone().into();
            input.reader = reader_id;
            for i in edges {
                graph.edges[i].from_node.clone_from(&input.reader);
                graph.edges[i].from_port.clone_from(&out.port_id);
            }
            anchors.push(input);
        }
        expanded.edges = std::mem::take(&mut graph.edges);
        *graph = expanded.for_targets(targets)?;
        ensure!(
            !graph
                .nodes
                .iter()
                .any(|n| !n.bypassed() && n.node_type == "corpus_input"),
            "所选分支还要读取当前语料。请改用当前输入，或在画布上明确连接历史表和语料。"
        );
        Ok(anchors)
    }
}
