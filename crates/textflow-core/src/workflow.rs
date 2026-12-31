//! Schema-preserving graph edits. Node and plugin extensions survive round trips.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
mod components;
pub use components::{
    Component, ComponentField, ComponentPackage, ComponentRelease, Fragment, LibraryLink,
    PublishedComponent, RECIPES, Recipe, Socket, VersionChange,
};
mod connections;
mod defaults;
pub(crate) mod documents;
pub use documents::DOCUMENT_NODES;
pub use textflow_compute::MetadataTable;
mod experiments;
pub use experiments::{
    Axis, ExperimentForecast, MAX_AXES, MAX_COMBINATIONS, expand_grid, experiment_stamp,
};
mod resume;
pub use resume::{Continuation, Resume, SavedInput};
mod targets;
mod tiers;
pub use targets::Target;
mod wiring;
pub use connections::ConnectionRoute;
pub(crate) use connections::registry;
pub use tiers::{ParameterState, Tier, institution_fit_control, parameter_state, parameter_tier};
pub use wiring::Wiring;
pub(crate) use wiring::key;
mod lineage;
mod quick_draft;
pub use lineage::{Direction, Lineage};
mod semantic;
pub use semantic::{Preset, SemanticEdit, SemanticTemplate};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Workflow {
    pub workflow_id: String,
    pub name: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    #[serde(flatten)]
    pub meta: Map<String, Value>,
}

impl Workflow {
    pub fn has_table_source(&self) -> bool {
        self.nodes
            .iter()
            .any(|n| n.node_type == "table_input" && !n.bypassed())
    }
    /// Same canonical identity as the workflow recorded by a successful run.
    pub fn snapshot_hash(&self) -> Result<String> {
        crate::native::snapshot_digest(&serde_json::to_value(self)?)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Node {
    pub node_id: String,
    pub node_type: String,
    pub label: String,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    pub config: Value,
    pub position: Position,
    pub ui_state: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Edge {
    pub edge_id: String,
    pub from_node: String,
    pub from_port: String,
    pub to_node: String,
    pub to_port: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Port {
    pub port_id: String,
    pub port_type: String,
    pub label: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CatalogEntry {
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    #[serde(default)]
    pub params: Vec<Param>,
    pub graph: Value,
    pub runtime: Value,
    #[serde(default)]
    pub ui: Value,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Param {
    pub param_id: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub default_value: Value,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub options: Vec<Value>,
}

impl CatalogEntry {
    pub fn parameter(&self, key: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.param_id == key)
    }
    pub fn value(&self, key: &str, text: &str, original: &Value) -> Result<Value> {
        let param = self
            .parameter(key)
            .ok_or_else(|| anyhow::anyhow!("未找到参数 {key}"))?;
        if key == "feature_term_count"
            && matches!(
                self.kind.as_str(),
                "similarity_analysis" | "feature_term_selection"
            )
        {
            let s = text.trim();
            if s.eq_ignore_ascii_case("all") {
                return Ok(json!("all"));
            }
            let Some(n) = s.parse::<usize>().ok().filter(|&n| n > 0) else {
                anyhow::bail!("{}需要正整数，或选择不限制词数", param.label);
            };
            return Ok(if original.is_number() {
                json!(n)
            } else {
                json!(n.to_string())
            });
        }
        let typed = param.parse(text, original)?;
        if self.kind == "keyword_extraction" && key == "rank_window" {
            ensure!(typed.as_f64() != Some(1.), "词图窗口为 0（自动）或 2 到 64");
        }
        if let Some(n) = typed.as_f64()
            && let Some(ui) = crate::model::rows(&self.ui["layout"])
                .iter()
                .find(|item| item["config_key"] == key)
        {
            if let Some(min) = ui["min"].as_f64() {
                ensure!(n >= min, "{} 不可低于 {min}", param.label)
            }
            if let Some(max) = ui["max"].as_f64() {
                ensure!(n <= max, "{} 不可高于 {max}", param.label)
            }
            if ui["step"] == 1 {
                ensure!(n.fract() == 0., "{} 需要整数", param.label);
                // JSON differentiates 3 from 3.0. Canonicalize exact integer
                // inputs before deserializing native usize/i64 settings.
                if typed.is_f64() {
                    ensure!(
                        n.abs() <= 9_007_199_254_740_991.,
                        "{} 超出精确整数范围",
                        param.label
                    );
                    return Ok(json!(n as i64));
                }
            }
        }
        Ok(typed)
    }
}

impl Param {
    pub fn parse(&self, s: &str, original: &Value) -> Result<Value> {
        let input = s.trim();
        if input.is_empty() && self.default_value.is_null() {
            return Ok(Value::Null);
        }
        if original.is_array() {
            if input.starts_with('[') {
                let v: Value = serde_json::from_str(input)?;
                ensure!(v.is_array(), "请输入列表");
                return Ok(v);
            }
            return Ok(json!(crate::model::split_terms(s)));
        }
        match self.kind.as_str() {
            "number" => {
                let v: Value = serde_json::from_str(input)
                    .map_err(|_| anyhow::anyhow!("{} 需要数字", self.label))?;
                ensure!(v.is_number(), "{} 需要数字", self.label);
                Ok(v)
            }
            "boolean" => Ok(json!(input.parse::<bool>()?)),
            "enum" => self
                .options
                .iter()
                .find(|item| crate::model::string(&item["value"]) == s)
                .map(|item| item["value"].clone())
                .ok_or_else(|| anyhow::anyhow!("{} 选项无效", self.label)),
            _ if original.is_object() => {
                let v: Value = serde_json::from_str(input)?;
                ensure!(v.is_object(), "需要 JSON 对象");
                Ok(v)
            }
            _ => Ok(json!(s)),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct Compatibility {
    pub table_sources: Vec<String>,
    pub renderable_sources: Vec<String>,
    pub analysis_result_sources: Vec<String>,
    pub corpus_order: Vec<String>,
}

impl Compatibility {
    pub fn can_link(&self, source: &Port, target: &Port) -> bool {
        // Some older catalogs mark topic summaries as AnyTable, which
        // otherwise hides their native chart from the wiring menu.
        self.accepts(&source.port_type, &target.port_type)
            || (target.port_type == "AnyRenderable"
                && matches!(
                    source.port_id.as_str(),
                    "topic_summary_table"
                        | "document_group_summary"
                        | "institution_group_summary"
                        | "cooccurrence_table"
                        | "keyword_cluster_table"
                        | "technology_classification_table"
                ))
    }
    pub fn accepts(&self, source: &str, target: &str) -> bool {
        if target == "FigureInput" {
            return matches!(source, "Figure" | "TermFigure");
        }
        if matches!(
            source,
            "ViewRows"
                | "WeightedTerms"
                | "TermFigure"
                | "ReportLayout"
                | "DocumentKeywords"
                | "ProjectKeywords"
        ) || textflow_compute::frame::object::role(source)
        {
            return source == target
                || target == "AnyAnalysisResult"
                || target == "AnyTable"
                || (matches!(source, "TermFigure" | "Figure" | "ReportLayout")
                    && target == "AnyRenderable");
        }
        if target == "SemanticInput" {
            return matches!(source, "TokenCorpus" | "FilteredTokenCorpus");
        }
        if matches!(
            source,
            "SemanticTable" | "SemanticVectors" | "SemanticSearch"
        ) && matches!(target, "AnyTable" | "AnyRenderable" | "AnyAnalysisResult")
        {
            return true;
        }
        if source == target {
            return true;
        }
        let allowed = match target {
            "AnyTable" => &self.table_sources,
            "AnyRenderable" => &self.renderable_sources,
            "AnyAnalysisResult" => &self.analysis_result_sources,
            _ => {
                let index = |name: &str| self.corpus_order.iter().position(|k| k == name);
                return index(source)
                    .zip(index(target))
                    .is_some_and(|(s, t)| s <= t);
            }
        };
        allowed.iter().any(|t| t == source)
    }
}

impl Node {
    pub fn bypassed(&self) -> bool {
        self.ui_state["bypassed"] == true
    }
}

impl Workflow {
    pub fn is_text_step(&self, id: &str) -> bool {
        self.node(id).is_some_and(|n| {
            matches!(
                n.node_type.as_str(),
                "clean_text"
                    | "normalize_text"
                    | "tokenize"
                    | "apply_dictionary_rules"
                    | "filter_terms"
            )
        })
    }
    pub fn can_branch(&self, id: &str) -> bool {
        self.is_text_step(id)
            || self
                .node(id)
                .is_some_and(|n| !textflow_compute::analysis_outputs(&n.node_type).is_empty())
    }

    fn branch_members(&self, id: &str) -> HashSet<String> {
        let mut keep = HashSet::from([id.to_string()]);
        if self.is_text_step(id) {
            let mut pending = vec![id.to_owned()];
            while let Some(from) = pending.pop() {
                for e in self.edges.iter().filter(|e| e.from_node == from) {
                    if self.can_branch(&e.to_node) && keep.insert(e.to_node.clone()) {
                        pending.push(e.to_node.clone())
                    }
                }
            }
        }
        keep
    }
    pub fn branch_size(&self, id: &str) -> usize {
        self.branch_members(id).len()
    }

    /// A processing alternative keeps its downstream token chain and analysis.
    /// A single analytics alternative only copies the selected operator.
    /// Neither changes the original inputs to decisions, gates and reviews.
    pub fn branch_analysis(
        &self,
        id: &str,
        position: Position,
        outputs: bool,
        compat: &Compatibility,
    ) -> Result<(Self, String)> {
        ensure!(self.can_branch(id), "请先选中预处理或分析节点");
        let members = self.branch_members(id);
        let number = (2..)
            .find(|i| {
                members
                    .iter()
                    .all(|n| self.node(&format!("{n}--copy-{i:04}")).is_none())
            })
            .unwrap();
        let name = |id: &str| format!("{id}--copy-{number:04}");
        let mut candidate = self.clone();
        let min_y = self
            .nodes
            .iter()
            .filter(|n| members.contains(&n.node_id))
            .map(|n| n.position.y)
            .fold(f32::INFINITY, f32::min);
        let max_y = self
            .nodes
            .iter()
            .map(|n| n.position.y)
            .fold(f32::NEG_INFINITY, f32::max);
        for n in self.nodes.iter().filter(|n| members.contains(&n.node_id)) {
            let mut node = n.clone();
            node.node_id = name(&n.node_id);
            node.position = if members.len() > 1 {
                Position {
                    x: n.position.x,
                    y: (n.position.y - min_y) + max_y + 300.,
                }
            } else {
                position
            };
            node.ui_state = json!({"bypassed":n.node_id!=id&&n.bypassed(),"collapsed":false});
            // A collision on any descendant changes its internal ID. Keep a
            // separate, consecutive suffix for the label the user sees.
            node.label = (2..)
                .map(|i| format!("{} · {i}", n.label))
                .find(|label| candidate.nodes.iter().all(|t| t.label != *label))
                .unwrap();
            candidate.nodes.push(node);
        }
        for link in &self.edges {
            let from_copy = members.contains(&link.from_node);
            let to_copy = members.contains(&link.to_node);
            let export = outputs
                && from_copy
                && self.node(&link.to_node).is_some_and(|target| {
                    matches!(
                        target.node_type.as_str(),
                        "save_csv" | "save_xlsx" | "save_png" | "save_svg" | "save_html_report"
                    ) && target.inputs.iter().any(|port| {
                        port.port_id == link.to_port
                            && port.extra.get("allow_multiple") == Some(&Value::Bool(true))
                    })
                });
            if !to_copy && !export {
                continue;
            }
            let from = if from_copy {
                name(&link.from_node)
            } else {
                link.from_node.clone()
            };
            let to = if to_copy {
                name(&link.to_node)
            } else {
                link.to_node.clone()
            };
            candidate.connect(&from, &link.from_port, &to, &link.to_port, compat)?;
            candidate
                .edges
                .last_mut()
                .unwrap()
                .extra
                .clone_from(&link.extra);
        }
        Ok((candidate, name(id)))
    }

    pub fn native_profile(&self) -> bool {
        self.meta
            .get("meta")
            .is_some_and(|v| v["execution_profile"] == "rust-v1")
    }
    /// Mark a new workflow or an explicitly confirmed copy. Do not mutate
    /// the original workflow or rewrite the profile of historical requests.
    pub fn mark_native(&mut self) -> Result<()> {
        let custom = self.meta.entry("meta").or_insert_with(|| json!({}));
        let fields = custom.as_object_mut().context("流程扩展元数据格式异常")?;
        fields.insert("execution_profile".into(), json!("rust-v1"));
        Ok(())
    }
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.node_id == id)
    }
    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.node_id == id)
    }
    /// A corpus list may configure only a single live project source. Keep the
    /// original source profile and inactive predicates available for editing.
    pub fn corpus_scope_edit(&self, ids: Option<Vec<String>>) -> Result<(String, Value)> {
        let mut sources = self
            .nodes
            .iter()
            .filter(|n| n.node_type == "corpus_input" && !n.bypassed());
        let source = sources
            .next()
            .context("请先在工作流中添加并启用语料输入节点")?;
        ensure!(
            sources.next().is_none(),
            "有多个语料输入节点，请在工作流里指定对应节点的范围"
        );
        let mut config = source.config.clone();
        ensure!(config.is_object(), "语料输入配置异常，请检查节点");
        ensure!(
            matches!(
                config["resource_mode"].as_str(),
                Some("project_corpus" | "") | None
            ),
            "该节点使用外部来源，请在节点中选择项目语料"
        );
        if let Some(ids) = ids {
            ensure!(!ids.is_empty(), "没有可用文档，请先调整语料筛选条件");
            let mut unique = HashSet::with_capacity(ids.len());
            for id in &ids {
                ensure!(
                    !id.trim().is_empty() && unique.insert(id),
                    "语料中的文档编号为空或重复"
                );
            }
            config["mode"] = "selected_documents".into();
            config["selected_doc_ids"] = Value::Array(ids.into_iter().map(Value::String).collect());
        } else {
            config["mode"] = "all_documents".into();
            if !config["selected_doc_ids"].is_null() {
                config["selected_doc_ids"] = json!([]);
            }
        }
        Ok((source.node_id.clone(), config))
    }

    pub fn add(&mut self, d: &CatalogEntry, position: Position) -> String {
        self.insert_node(d, position, d.default_config())
    }

    pub fn add_for_corpus(
        &mut self,
        d: &CatalogEntry,
        position: Position,
        corpus: &crate::model::Corpus,
    ) -> String {
        self.insert_node(d, position, d.initial_config(corpus))
    }

    fn insert_node(&mut self, d: &CatalogEntry, position: Position, config: Value) -> String {
        let id = (1..)
            .map(|i| format!("node-{}-{i}", d.kind))
            .find(|id| self.node(id).is_none())
            .unwrap();
        let mut extra = Map::new();
        extra.insert("size".into(), d.graph["size"].clone());
        extra.insert(
            "runtime_meta".into(),
            json!({"step_id":d.runtime["step_id"],"node_impl_version":"2.0.0"}),
        );
        self.nodes.push(Node {
            node_id: id.clone(),
            node_type: d.kind.clone(),
            label: d.title.clone(),
            inputs: d.inputs.clone(),
            outputs: d.outputs.clone(),
            position,
            config,
            ui_state: json!({"bypassed":false,"collapsed":false}),
            extra,
        });
        id
    }

    pub fn remove(&mut self, id: &str) {
        self.forget_member(id);
        self.nodes.retain(|n| n.node_id != id);
        self.edges.retain(|e| e.from_node != id && e.to_node != id);
        if let Some(groups) = self.meta.get_mut("groups").and_then(Value::as_array_mut) {
            for group in groups {
                if let Some(nodes) = group.get_mut("node_ids").and_then(Value::as_array_mut) {
                    nodes.retain(|v| v != id);
                }
            }
        }
    }

    pub fn cyclic(&self, from: &str, to: &str) -> bool {
        let mut stack = vec![to];
        let mut visited = HashSet::new();
        while let Some(id) = stack.pop() {
            if id == from {
                return true;
            }
            if visited.insert(id) {
                stack.extend(
                    self.edges
                        .iter()
                        .filter(|e| e.from_node == id)
                        .map(|e| e.to_node.as_str()),
                );
            }
        }
        false
    }

    pub fn connect(
        &mut self,
        from: &str,
        out: &str,
        to: &str,
        input: &str,
        compat: &Compatibility,
    ) -> Result<()> {
        let Some(src) = self
            .node(from)
            .and_then(|n| n.outputs.iter().find(|p| p.port_id == out))
        else {
            bail!("找不到输出端口")
        };
        let Some(dst) = self
            .node(to)
            .and_then(|n| n.inputs.iter().find(|p| p.port_id == input))
        else {
            bail!("找不到输入端口")
        };
        ensure!(compat.can_link(src, dst), "端口类型不兼容");
        ensure!(!self.cyclic(from, to), "连接会形成循环");
        ensure!(
            !self.edges.iter().any(|e| e.from_node == from
                && e.from_port == out
                && e.to_node == to
                && e.to_port == input),
            "已存在这条连线"
        );
        if dst.extra.get("allow_multiple") != Some(&Value::Bool(true)) {
            ensure!(
                !self
                    .edges
                    .iter()
                    .any(|e| e.to_node == to && e.to_port == input),
                "此输入已有连线，请先断开"
            );
        }
        let id = (1..)
            .map(|i| format!("edge-{i}"))
            .find(|id| !self.edges.iter().any(|e| &e.edge_id == id))
            .unwrap();
        self.edges.push(Edge {
            edge_id: id,
            from_node: from.into(),
            from_port: out.into(),
            to_node: to.into(),
            to_port: input.into(),
            ..Default::default()
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_scope_is_explicit_reversible_and_targeted() -> Result<()> {
        let mut flow = Workflow::default();
        let source = Node {
            node_id: "in".into(),
            node_type: "corpus_input".into(),
            config: json!({"mode":"filtered_subset","source_values":["书"]}),
            ..Default::default()
        };
        assert!(flow.corpus_scope_edit(None).is_err());
        flow.nodes.push(source.clone());
        assert!(flow.corpus_scope_edit(Some(vec![])).is_err());
        assert!(
            flow.corpus_scope_edit(Some(vec!["a".into(), "a".into()]))
                .is_err()
        );
        let (id, fixed) = flow.corpus_scope_edit(Some(vec!["b".into(), "a".into()]))?;
        assert_eq!(fixed["selected_doc_ids"], json!(["b", "a"]));
        assert_eq!(fixed["mode"], "selected_documents");
        assert_eq!(flow.node(&id).unwrap(), &source);
        flow.node_mut(&id).unwrap().config = fixed;
        let (_, all) = flow.corpus_scope_edit(None)?;
        assert_eq!(all["mode"], "all_documents");
        assert_eq!(all["source_values"], json!(["书"]));
        let other = Node {
            node_id: "other".into(),
            ..source
        };
        flow.nodes.push(other);
        assert!(flow.corpus_scope_edit(None).is_err());
        flow.nodes[1].ui_state = json!({"bypassed":true});
        assert_eq!(flow.corpus_scope_edit(None)?.0, "in");
        Ok(())
    }
    fn pair() -> (Workflow, Compatibility) {
        let p = Port {
            port_id: "p".into(),
            port_type: "Rows".into(),
            ..Default::default()
        };
        let d = CatalogEntry {
            kind: "go".into(),
            inputs: vec![p.clone()],
            outputs: vec![p],
            ..Default::default()
        };
        let mut g = Workflow::default();
        for _ in 0..3 {
            g.add(&d, Position::default());
        }
        (g, Compatibility::default())
    }
    #[test]
    fn connect_without_overwriting_or_cycles() {
        let (mut g, c) = pair();
        let link = |g: &mut Workflow, a, b| g.connect(a, "p", b, "p", &c);
        link(&mut g, "node-go-1", "node-go-2").unwrap();
        assert!(link(&mut g, "node-go-3", "node-go-2").is_err());
        assert!(link(&mut g, "node-go-2", "node-go-1").is_err());
        assert!(link(&mut g, "node-go-1", "node-go-1").is_err());
        assert_eq!(g.edges.len(), 1);
        g.remove("node-go-1");
        assert!(g.edges.is_empty());
    }
    #[test]
    fn engine_profile_is_local_to_the_edited_copy() -> Result<()> {
        let (mut g, _) = pair();
        g.meta.insert("meta".into(), json!({"notes":"旧流程"}));
        let mut next = g.clone();
        next.mark_native()?;
        assert!(next.native_profile() && !g.native_profile());
        assert_eq!(next.meta["meta"]["notes"], "旧流程");
        let copy = next.clone();
        next.mark_native()?;
        assert_eq!(next, copy);
        Ok(())
    }
    #[test]
    fn preserve_plugin_extensions() {
        let (mut g, _) = pair();
        g.nodes[0].extra.insert("plugin".into(), json!({"v":true}));
        let value = serde_json::to_value(&g).unwrap();
        assert_eq!(serde_json::from_value::<Workflow>(value).unwrap(), g);
    }
    #[test]
    fn type_order_respects_catalog() {
        let c = Compatibility {
            corpus_order: vec!["source".into(), "clean".into()],
            table_sources: vec!["Counts".into()],
            ..Default::default()
        };
        assert!(c.accepts("source", "clean"));
        assert!(!c.accepts("clean", "source"));
        assert!(c.accepts("Counts", "AnyTable"));
        assert!(!c.accepts("Counts", "AnyRenderable"));
    }
}
