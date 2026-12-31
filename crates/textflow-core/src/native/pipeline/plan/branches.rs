//! Lower corpus and control edges by their actual source port. A linear
//! pipeline retains the compact representation used by the common path.
use super::{CORPUS, Plan};
use crate::{
    model::{field, rows},
    workflow::Node,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use textflow_compute::{
    CorpusInstruction, CorpusOperation, CorpusProgram, Options, TableStep, Transform, Wire,
};

pub(super) const TABLES: [&str; 4] = [
    "join_results",
    "conditional_router",
    "result_gate",
    "manual_review_gate",
];
pub(super) const BRANCHES: [&str; 6] = [
    "select_documents",
    "document_metadata",
    "merge_corpora",
    "bucket_by_time",
    "split_corpus",
    "select_partition",
];

pub(super) fn is_route(n: &Node) -> bool {
    n.node_type == "conditional_router"
        && !matches!(
            field(&n.config, "source_kind"),
            "table_field" | "comparison_result"
        )
}

impl Plan {
    pub(super) fn plugin_ordinal(&self, node: &Node) -> usize {
        1 + self
            .ordered()
            .take_while(|n| n.node_id != node.node_id)
            .filter(|n| super::plugin(&n.node_type).is_some())
            .count()
    }
    fn wire<'a>(&'a self, mut n: &'a Node, mut port: &'a str) -> Result<Wire> {
        let mut bypass;
        while n.bypassed() {
            ensure!(
                CORPUS.contains(&n.node_type.as_str())
                    || matches!(n.node_type.as_str(), "clean_text" | "normalize_text"),
                "无法跳过「{}」的多个输出，请先检查语料分支",
                n.label
            );
            bypass = self.inputs(n).filter(|v| v.2 == "corpus_in");
            let (source, key, _) = bypass.next().context("停用节点没有连接语料")?;
            ensure!(
                bypass.next().is_none(),
                "跳过的节点含多个输入，无法确定来源"
            );
            n = source;
            port = key;
        }
        let kind = n.node_type.as_str();
        let unmatched = if is_route(n) {
            ensure!(
                matches!(port, "matched_corpus" | "unmatched_corpus"),
                "请选择条件路由的语料端口"
            );
            port == "unmatched_corpus"
        } else {
            ensure!(
                (matches!(
                    kind,
                    "corpus_input" | "merge_corpora" | "select_partition" | "select_documents"
                ) || CORPUS.contains(&kind))
                    && !port.ends_with("_table"),
                "「{}」未提供可用的语料端口",
                n.label
            );
            false
        };
        Ok(Wire {
            node: n.node_id.clone(),
            unmatched,
        })
    }
    fn corpus_inputs(&self, n: &Node) -> Result<Vec<Wire>> {
        let sources = self
            .inputs(n)
            .filter(|(_, _, port)| {
                *port != "dictionary_set_in"
                    || !matches!(n.node_type.as_str(), "normalize_text" | "tokenize")
            })
            .map(|(source, port, name)| {
                ensure!(
                    name == "corpus_in",
                    "「{}」按语料处理，请只连接语料输入或更改条件来源",
                    n.label
                );
                self.wire(source, port)
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            !sources.is_empty() && (n.node_type == "merge_corpora" || sources.len() == 1),
            "请检查「{}」的语料输入数量",
            n.label
        );
        Ok(sources)
    }
    pub(in crate::native::pipeline) fn table_instruction(&self, n: &Node) -> Result<TableStep> {
        let mut inputs = BTreeMap::new();
        for (source, port, name) in self.inputs(n) {
            ensure!(!source.bypassed(), "「{}」的上游已停用", n.label);
            ensure!(name != "corpus_in", "表格条件路由需要连接表格端口");
            ensure!(
                !matches!(port, "matched_table" | "unmatched_table") || !is_route(source),
                "请先将条件来源改为表格字段"
            );
            ensure!(
                inputs
                    .insert(name.to_string(), self.result_key(source, port))
                    .is_none(),
                "「{}」的同一端口连接了多张表",
                n.label
            );
        }
        if let Some(hash) = super::plugin(&n.node_type) {
            ensure!(
                inputs.len() == 1 && inputs.contains_key("table_in"),
                "请为「{}」连接一张输入表",
                n.label
            );
            ensure!(
                n.outputs.len() == 1 && n.outputs[0].port_id == "wasm_table",
                "「{}」的输出端口无效",
                n.label
            );
            let mut spec = textflow_compute::wasm::Step::new(
                hash.into(),
                n.label.clone(),
                self.plugin_ordinal(n),
                n.config.clone(),
            )?;
            spec.node_id = n.node_id.clone();
            return Ok(TableStep {
                inputs,
                action: Transform::WasmTable(spec),
            });
        }
        let required = match n.node_type.as_str() {
            "manual_review_gate" => Some("payload_in"),
            "conditional_router" => Some("table_in"),
            _ => None,
        };
        if let Some(name) = required {
            ensure!(inputs.contains_key(name), "「{}」缺少输入表", n.label);
        }
        let action = serde_json::from_value(json!({"step":n.node_type,"config":n.config}))
            .with_context(|| format!("请检查「{}」的放行条件或连接键", n.label))?;
        let instruction = TableStep { inputs, action };
        let required: &[(&str, &str)] = match n.node_type.as_str() {
            "join_results" => &[("left_table_in", "左表"), ("right_table_in", "右表")],
            "result_gate" => &[("metric_table_in", "指标表")],
            _ => &[],
        };
        for &(port, label) in required {
            if !instruction.inputs.contains_key(port) {
                return Err(super::super::check::failure(
                    n,
                    format!(
                        "「{}」缺少{label}（{port}）。请把上游表连到这个端口。",
                        n.label
                    ),
                ));
            }
        }
        Ok(instruction)
    }
    pub(super) fn compile_branches(&self, o: &mut Options) -> Result<()> {
        let root = self
            .node("corpus_input")
            .context("缺少语料输入")?
            .node_id
            .clone();
        let mut stages = vec![];
        let mut head = Wire {
            node: root.clone(),
            unmatched: false,
        };
        let mut linear = true;
        let mut types = HashSet::<&str>::new();
        for n in self.ordered() {
            let kind = n.node_type.as_str();
            if !CORPUS.contains(&kind) && !BRANCHES.contains(&kind) && !is_route(n) {
                continue;
            }
            let mut step = json!({"step":kind,"config":n.config});
            let inputs = if kind == "select_documents" {
                ensure!(
                    self.producer_of(n, "table_in").is_some()
                        && self.inputs(n).filter(|x| x.2 == "table_in").count() == 1,
                    "请连接一张文档编号表"
                );
                let (source, port) = self
                    .producer_of(n, "corpus_in")
                    .context("请连接要回选的原语料")?;
                ensure!(self.inputs(n).count() == 2, "请检查回选语料的两个输入端口");
                ensure!(step["config"].is_object(), "回选语料的参数格式有误");
                step["config"]["ids"] = Value::Null;
                vec![self.wire(source, port)?]
            } else if kind == "select_partition" {
                let (assignment, _) = self.producer_of(n, "assignment_in").ok_or_else(|| {
                    super::super::check::failure(
                        n,
                        "请连接语料切分或时间分桶的分配表。".to_string(),
                    )
                })?;
                ensure!(
                    matches!(
                        assignment.node_type.as_str(),
                        "split_corpus" | "bucket_by_time"
                    ),
                    "请直接连接原始分配表"
                );
                ensure!(step["config"].is_object(), "回选参数格式有误");
                step["config"]["assignment"] = json!(assignment.node_id);
                self.corpus_inputs(assignment)?
            } else {
                self.corpus_inputs(n)?
            };
            let action = if CORPUS.contains(&kind) {
                let cfg = serde_json::from_value(step)
                    .with_context(|| format!("请检查「{}」的参数", n.label))?;
                if !types.insert(kind) || inputs[0] != head {
                    linear = false;
                }
                CorpusOperation::Process(cfg)
            } else {
                linear = false;
                serde_json::from_value(step)
                    .with_context(|| format!("请检查「{}」的参数", n.label))?
            };
            if let CorpusOperation::SelectPartition(selection) = &action {
                selection
                    .validate()
                    .map_err(|err| super::super::check::failure(n, err.to_string()))?;
            }
            if let CorpusOperation::SelectDocuments(selection) = &action {
                selection
                    .validate()
                    .map_err(|err| super::super::check::failure(n, err.to_string()))?;
            }
            if let CorpusOperation::DocumentMetadata(projection) = &action {
                projection
                    .columns()
                    .map_err(|err| super::super::check::failure(n, err.to_string()))?;
            }
            if !matches!(
                kind,
                "split_corpus" | "bucket_by_time" | "document_metadata"
            ) {
                head = Wire {
                    node: n.node_id.clone(),
                    unmatched: false,
                };
            }
            stages.push(CorpusInstruction {
                id: n.node_id.clone(),
                inputs,
                action,
            });
        }
        let first = ["clean_text", "normalize_text", "tokenize"]
            .into_iter()
            .find_map(|k| self.node(k));
        let output = if let Some(node) = first {
            self.corpus_inputs(node)?.remove(0)
        } else {
            Wire {
                node: root.clone(),
                unmatched: false,
            }
        };
        if linear && head == output {
            for item in stages {
                if let CorpusOperation::Process(cfg) = item.action {
                    o.corpus_stages.push(cfg);
                }
            }
        } else {
            o.corpus_graph = Some(CorpusProgram {
                root,
                stages,
                output,
            });
        }
        use textflow_compute::DocumentOutput;
        if !self.has("tokenize") {
            o.document_output = if self.has("normalize_text") {
                Some(DocumentOutput::Normalized)
            } else if self.has("clean_text") {
                Some(DocumentOutput::Clean)
            } else if o.corpus_stages.is_empty() && o.corpus_graph.is_none() {
                Some(DocumentOutput::Corpus)
            } else {
                None
            };
        }
        Ok(())
    }
    pub(in crate::native::pipeline) fn bind_sources(
        &mut self,
        sources: &[Value],
    ) -> HashSet<String> {
        let mut wanted = self
            .graph
            .nodes
            .iter()
            .filter(|n| !n.bypassed() && n.node_type == "table_input")
            .map(|n| field(&n.config, "artifact_id"))
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        for src in sources {
            if wanted.is_empty() {
                break;
            }
            let id = field(src, "id");
            if wanted.remove(id) {
                self.sources.insert(
                    id.into(),
                    crate::native::table_source::Description::read(src),
                );
                self.history_headers
                    .insert(id.into(), crate::views::Schema::archive(src));
            }
        }
        wanted
    }
    pub(in crate::native::pipeline) fn bind_project_inputs(&mut self, m: &Value) {
        // A zero-row snapshot cannot recover its column order by inspecting
        // the first record. Resolve the archive metadata in the same project.
        let mut wanted = self.bind_sources(rows(&m["table_sources"]));
        if !wanted.is_empty() {
            for a in rows(&m["run_history"])
                .iter()
                .rev()
                .flat_map(|run| rows(&run["artifacts"]))
            {
                let id = field(a, "artifact_id");
                if a["kind"] == "table" && wanted.remove(id) {
                    let columns = crate::views::Schema::archive(a);
                    self.history_runs
                        .insert(id.into(), field(a, "run_id").into());
                    self.history_headers.insert(id.into(), columns);
                    if wanted.is_empty() {
                        break;
                    }
                }
            }
        }
        for node in self
            .checked
            .graph
            .nodes
            .iter()
            .filter(|n| !n.bypassed() && n.node_type == "apply_review")
        {
            let version = field(&node.config, "review_set");
            self.review_sets
                .entry(version.to_owned())
                .or_insert_with(|| {
                    crate::views::reviews::bind(m, version).map_err(|e| format!("{e:#}"))
                });
        }
        for task in self
            .options
            .table_steps
            .iter_mut()
            .chain(self.after.values_mut())
        {
            if let Transform::ManualReviewGate(ref mut review) = task.action {
                let id = review.review_id.trim();
                review.status = rows(&m["review_tasks"])
                    .iter()
                    .find(|r| !id.is_empty() && (r["review_id"] == id || r["id"] == id))
                    .and_then(|r| r["status"].as_str())
                    .map(|s| s.trim().to_lowercase());
            }
        }
    }
}

impl Plan {
    /// Lower table operations only when concrete pass and route ordinals are known.
    /// Text-only requests remain self-contained and replayable by Compute.
    pub(super) fn bind_tables(&mut self) -> Result<()> {
        let mut counts = std::collections::HashMap::<&str, usize>::new();
        for n in self.ordered().filter(|n| super::is_table_step(n)) {
            *counts.entry(&n.node_type).or_default() += 1;
        }
        if counts.is_empty() {
            return Ok(());
        }
        let mut later = std::collections::HashMap::new();
        let mut native = Vec::new();
        for n in self.ordered() {
            if !super::is_table_step(n) {
                continue;
            }
            let step = self
                .table_instruction(n)
                .with_context(|| super::super::check::At(n.node_id.clone()))?;
            let mut deferred = self.table_only()
                || (counts[n.node_type.as_str()] > 1 && super::plugin(&n.node_type).is_none());
            deferred |= self.inputs(n).any(|(s, _, _)| {
                later.contains_key(&s.node_id) || crate::views::is_view(&s.node_type)
            });
            if deferred {
                later.insert(n.node_id.clone(), step);
            } else {
                native.push(step);
            }
        }
        self.options.table_steps = native;
        self.after = later;
        Ok(())
    }
}
