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
pub(super) const BRANCHES: [&str; 3] = ["merge_corpora", "bucket_by_time", "split_corpus"];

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
                (kind == "corpus_input" || kind == "merge_corpora" || CORPUS.contains(&kind))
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
    pub(super) fn table_instruction(&self, n: &Node) -> Result<TableStep> {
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
            if instruction.input_key(port).is_none() {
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
            let inputs = self.corpus_inputs(n)?;
            let step = json!({"step":kind,"config":n.config});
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
            if kind != "split_corpus" && kind != "bucket_by_time" {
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
        ensure!(
            self.has("tokenize") || !o.corpus_stages.is_empty() || o.corpus_graph.is_some(),
            "请连接分词、元数据处理或语料切分步骤"
        );
        Ok(())
    }
    pub(in crate::native::pipeline) fn bind_reviews(&mut self, m: &Value) {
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
        let owners = self.owners();
        let mut later = std::collections::HashMap::new();
        let mut native = Vec::new();
        let mut seen = HashSet::new();
        for n in self.ordered() {
            if !super::is_table_step(n) {
                seen.insert(n.node_id.as_str());
                continue;
            }
            let step = self
                .table_instruction(n)
                .with_context(|| super::super::check::At(n.node_id.clone()))?;
            let mut deferred = self.table_only()
                || (counts[n.node_type.as_str()] > 1 && super::plugin(&n.node_type).is_none());
            for (port, name) in [
                ("left_table_in", "左表"),
                ("right_table_in", "右表"),
                ("metric_table_in", "指标表"),
            ] {
                if !step.inputs.contains_key(port)
                    && let Some(table) = step.input_key(port)
                {
                    // A named input may only bind to a real publisher. Selecting
                    // an empty canonical table by accident used to hide bad joins.
                    let owner = owners.get(table).map(|&i| &self.graph.nodes[i]);
                    let unambiguous = self
                        .ordered()
                        .filter(|s| s.outputs.iter().any(|p| super::key(&p.port_id) == table))
                        .count()
                        <= 1;
                    let Some(owner) = owner.filter(|o| unambiguous && o.node_id != n.node_id)
                    else {
                        return Err(super::super::check::failure(
                            n,
                            format!(
                                "「{}」的{name}（{port}）指定了 {table}，没有唯一的上游来源，请连接对应的表。",
                                n.label
                            ),
                        ));
                    };
                    if super::is_table_step(owner) || crate::views::is_view(&owner.node_type) {
                        if !seen.contains(owner.node_id.as_str()) {
                            return Err(super::super::check::failure(
                                n,
                                format!(
                                    "「{}」的{name}（{port}）需要实际连线，不能读取尚未生成的 {table}。",
                                    n.label
                                ),
                            ));
                        }
                        deferred |= later.contains_key(&owner.node_id)
                            || crate::views::is_view(&owner.node_type);
                    }
                }
            }
            deferred |= self.inputs(n).any(|(s, _, _)| {
                later.contains_key(&s.node_id) || crate::views::is_view(&s.node_type)
            });
            if deferred {
                later.insert(n.node_id.clone(), step);
            } else {
                native.push(step);
            }
            seen.insert(n.node_id.as_str());
        }
        self.options.table_steps = native;
        self.after = later;
        Ok(())
    }
}
