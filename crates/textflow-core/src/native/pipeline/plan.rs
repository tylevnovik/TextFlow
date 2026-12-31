//! Lower the saved, port-connected graph to a shared text pipeline, independent
//! projections and output sinks. Only nodes reading the same producer port
//! may be fused. Fail before execution on an unimplemented or ambiguous branch.
mod analysis;
mod branches;
pub(super) mod dictionary;
#[cfg(test)]
mod parameter_tests;
mod paths;
mod schedule;
mod semantics;
use crate::{
    model::field,
    workflow::{Node, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use textflow_compute::{Options, VectorBranches};

pub(crate) const CORPUS: [&str; 4] = [
    "normalize_metadata",
    "deduplicate_documents",
    "sample_corpus",
    "filter_by_metadata",
];
pub(crate) const COUNTS: [&str; 4] = [
    "frequency_statistics",
    "term_document_analysis",
    "term_year_analysis",
    "cooccurrence_analysis",
];
pub(crate) const VECTORS: [&str; 7] = [
    "topic_modeling",
    "similarity_analysis",
    "feature_term_selection",
    "keyword_extraction",
    "keyword_clustering",
    "document_clustering",
    "institution_topic_analysis",
];
pub(crate) const SINKS: [&str; 5] = [
    "save_csv",
    "save_xlsx",
    "save_png",
    "save_svg",
    "save_html_report",
];
pub(crate) const RESOURCES: [&str; 3] = [
    "dictionary_input",
    "overlay_dictionary_rules",
    "select_dictionary_tables",
];
const COMPARISON: [&str; 2] = ["group_compare", "keyness_analysis"];

pub(super) fn plugin(k: &str) -> Option<&str> {
    k.strip_prefix("wasm_")
        .filter(|hash| textflow_compute::wasm::valid_digest(hash))
}
pub(super) fn extended(k: &str) -> bool {
    analysis::EXTRA.contains(&k)
        || crate::semantic::NODES.iter().any(|&(id, _)| k == id)
        || plugin(k).is_some()
        || branches::TABLES.contains(&k)
        || COMPARISON.contains(&k)
        || matches!(k, "focus_terms" | "cluster_evaluation")
}
fn supported(k: &str) -> bool {
    crate::views::is_view(k)
        || matches!(
            k,
            "corpus_input"
                | "dictionary_input"
                | "clean_text"
                | "normalize_text"
                | "tokenize"
                | "apply_dictionary_rules"
                | "filter_terms"
                | "institution_keyword_analysis"
                | "focus_terms"
                | "note"
                | "group"
        )
        || RESOURCES.contains(&k)
        || branches::BRANCHES.contains(&k)
        || CORPUS.contains(&k)
        || COUNTS.contains(&k)
        || VECTORS.contains(&k)
        || extended(k)
        || SINKS.contains(&k)
}

pub(crate) use crate::workflow::key;

#[derive(Debug)]
pub struct Plan {
    pub graph: Workflow,
    pub(super) partial: Option<Box<super::recovery::Partial>>,
    pub(super) target: Option<Box<super::target::Scope>>,
    pub(super) selection: super::input::Selection,
    pub batches: Vec<Vec<usize>>,
    slots: HashMap<String, schedule::Slot>,
    streams: paths::Streams,
    pub(super) dictionaries: dictionary::Routing,
    indices: HashMap<String, usize>,
    kinds: HashMap<String, usize>,
    inputs: Vec<Vec<usize>>,
    pub options: Options,
    pub(super) history_runs: HashMap<String, String>,
    pub(super) sources: HashMap<String, crate::native::table_source::Description>,
    pub(super) history_headers: HashMap<String, crate::views::Schema>,
    pub(super) review_sets:
        HashMap<String, std::result::Result<textflow_compute::frame::Frame, String>>,
    pub(super) access: Option<(std::path::PathBuf, String)>,
    /// A table that consumes derived or external rows executes after the text passes.
    /// Keep the exact node id (including second and later joins) beside each binding.
    pub(super) after: HashMap<String, textflow_compute::TableStep>,
    pub(super) prerequisites: super::views::Inputs,
}

pub(super) fn is_table_step(n: &Node) -> bool {
    paths::table(n)
}
impl Plan {
    pub fn compile(graph: Workflow) -> Result<Self> {
        let n = graph.nodes.len();
        let mut indices = HashMap::new();
        let mut kinds = HashMap::new();
        let mut separate_passes = false;
        let mut engine = None;
        let mut multiple_inputs = false;
        let mut active = vec![false; n];
        let mut inputs = vec![vec![]; n];
        let mut outgoing = vec![vec![]; n];
        for (i, node) in graph.nodes.iter().enumerate() {
            ensure!(
                !node.node_id.is_empty() && indices.insert(node.node_id.clone(), i).is_none(),
                "节点编号缺失或重复"
            );
            if node.bypassed() || matches!(node.node_type.as_str(), "note" | "group") {
                continue;
            }
            if !supported(&node.node_type) {
                let advice = if graph
                    .nodes
                    .iter()
                    .any(|n| !n.bypassed() && plugin(&n.node_type).is_some())
                {
                    "当前流程含 Wasm 表格插件，请替换不支持的节点或拆分为两个流程"
                } else {
                    "请替换或移除该节点，旧版插件可改用受支持的 Wasm 插件"
                };
                return Err(super::check::failure(
                    node,
                    format!("原生引擎暂不支持「{}」，{advice}", node.label),
                ));
            }
            active[i] = true;
            if let Some(b) = semantics::requested_backend(node)? {
                separate_passes |= engine.is_some_and(|previous| previous != b);
                engine = Some(b);
            }
            let previous = kinds.insert(node.node_type.clone(), i);
            if previous.is_some() && paths::PREP.contains(&node.node_type.as_str()) {
                multiple_inputs = true;
                continue;
            }
            if previous.is_some() && !textflow_compute::analysis_outputs(&node.node_type).is_empty()
            {
                separate_passes = true;
                continue;
            }
            ensure!(
                previous.is_none()
                    || crate::views::is_view(&node.node_type)
                    || RESOURCES[1..].contains(&node.node_type.as_str())
                    || paths::table(node)
                    || plugin(&node.node_type).is_some()
                    || SINKS.contains(&node.node_type.as_str())
                    || matches!(
                        node.node_type.as_str(),
                        "sample_corpus"
                            | "deduplicate_documents"
                            | "filter_by_metadata"
                            | "merge_corpora"
                            | "select_partition"
                            | "select_documents"
                            | "document_metadata"
                            | "split_corpus"
                            | "bucket_by_time"
                    ),
                "流程有多个「{}」分支，请合并重复节点或拆成独立流程",
                node.label
            );
        }
        let mut ids = HashSet::new();
        for (j, e) in graph.edges.iter().enumerate() {
            ensure!(ids.insert(e.edge_id.as_str()), "连线编号重复");
            let from = *indices.get(&e.from_node).context("连线起点不存在")?;
            let to = *indices.get(&e.to_node).context("连线终点不存在")?;
            let a = &graph.nodes[from];
            let b = &graph.nodes[to];
            ensure!(
                a.outputs.iter().any(|q| q.port_id == e.from_port)
                    && b.inputs.iter().any(|q| q.port_id == e.to_port),
                "「{}」到「{}」之间的端口不存在",
                a.label,
                b.label
            );
            if active[to] {
                b.check_early_link(a, &e.from_port, &e.to_port, false)
                    .context(super::check::At(b.node_id.clone()))?;
            }
            inputs[to].push(j);
            outgoing[from].push(to);
        }
        let mut need: Vec<usize> = inputs.iter().map(Vec::len).collect();
        let mut ready: Vec<_> = (0..n).filter(|&i| need[i] == 0).collect();
        let mut batches = vec![];
        let mut visited = 0;
        while !ready.is_empty() {
            visited += ready.len();
            let mut next = vec![];
            for &i in &ready {
                for &to in &outgoing[i] {
                    need[to] -= 1;
                    if need[to] == 0 {
                        next.push(to);
                    }
                }
            }
            ready.retain(|&i| active[i]);
            if !ready.is_empty() {
                batches.push(ready);
            }
            next.sort_unstable();
            ready = next;
        }
        ensure!(visited == n, "计算图存在环路，请检查连线");
        let rules = &crate::workflow::registry().compatibility;
        for (to, incoming) in inputs.iter().enumerate().filter(|(i, _)| active[*i]) {
            let b = &graph.nodes[to];
            for (i, &j) in incoming.iter().enumerate() {
                let e = &graph.edges[j];
                let a = &graph.nodes[indices[&e.from_node]];
                if a.bypassed() {
                    continue;
                }
                let output = a.outputs.iter().find(|p| p.port_id == e.from_port).unwrap();
                let input = b.inputs.iter().find(|p| p.port_id == e.to_port).unwrap();
                let via = rules
                    .role(
                        a,
                        output,
                        b,
                        input,
                        incoming[..i].iter().map(|&k| &graph.edges[k]),
                    )
                    .with_context(|| {
                        format!(
                            "「{}」的输入「{}」与「{}」的输出「{}」不匹配",
                            b.label, input.label, a.label, output.label
                        )
                    })
                    .context(super::check::At(b.node_id.clone()))?;
                if via {
                    return Err(super::check::failure(
                        b,
                        format!(
                            "「{}」的「{}」需要词项。请插入切词节点，再接到这个端口。",
                            b.label, input.label
                        ),
                    ));
                }
            }
        }
        let selection = if kinds.contains_key("table_input") && !kinds.contains_key("corpus_input")
        {
            super::input::Selection::All
        } else {
            let source = &graph.nodes[*kinds
                .get("corpus_input")
                .context("请添加语料输入节点或数据表输入节点")?];
            super::input::Selection::compile(&source.config)
                .context(super::check::At(source.node_id.clone()))?
        };
        let dictionaries = dictionary::Routing::resolve(&graph, None)?;
        let mut plan = Self {
            graph,
            dictionaries,
            target: None,
            partial: None,
            selection,
            indices,
            kinds,
            slots: HashMap::new(),
            streams: Default::default(),
            batches,
            inputs,
            options: Options::default(),
            access: None,
            review_sets: HashMap::new(),
            history_runs: HashMap::new(),
            sources: HashMap::new(),
            history_headers: HashMap::new(),
            after: HashMap::new(),
            prerequisites: Default::default(),
        };
        super::views::validate(&plan)?;
        plan.prerequisites = super::views::prerequisites(&plan)?;
        if plan.table_only() {
            plan.validate_outputs()?;
            plan.bind_tables()?;
            return Ok(plan);
        }
        // Sampling a token stream both before and after a filter creates two
        // paths even if each processing operator appears only once.
        if multiple_inputs || plan.endpoints().len() > 1 {
            plan.compile_routes()?;
        } else if separate_passes {
            plan.compile_passes()?;
        } else {
            plan.validate()?;
            plan.options = plan.configure()?;
        }
        plan.bind_tables()?;
        textflow_compute::validate_options(&plan.options)?;
        Ok(plan)
    }

    pub fn table_only(&self) -> bool {
        !self.has("corpus_input") && self.has("table_input")
    }
    pub(super) fn post(&self, n: &Node) -> bool {
        crate::views::is_view(&n.node_type) || self.after.contains_key(&n.node_id)
    }
    pub fn node(&self, kind: &str) -> Option<&Node> {
        self.kinds.get(kind).map(|&i| &self.graph.nodes[i])
    }
    pub fn has(&self, kind: &str) -> bool {
        self.kinds.contains_key(kind)
    }
    pub fn config(&self, kind: &str) -> &Value {
        self.node(kind).map_or(&Value::Null, |n| &n.config)
    }
    pub fn ordered(&self) -> impl Iterator<Item = &Node> {
        self.batches.iter().flatten().map(|&i| &self.graph.nodes[i])
    }
    pub(super) fn wires(
        &self,
        node: &Node,
    ) -> impl Iterator<Item = (&Node, &crate::workflow::Edge)> {
        self.inputs[self.indices[&node.node_id]].iter().map(|&idx| {
            let link = &self.graph.edges[idx];
            (&self.graph.nodes[self.indices[&link.from_node]], link)
        })
    }
    pub fn inputs(&self, node: &Node) -> impl Iterator<Item = (&Node, &str, &str)> {
        self.wires(node)
            .map(|(parent, e)| (parent, e.from_port.as_str(), e.to_port.as_str()))
    }
    pub fn producer(&self, kind: &str, port: &str) -> Option<(&Node, &str)> {
        self.producer_of(self.node(kind)?, port)
    }
    pub fn producer_of<'a>(
        &'a self,
        mut node: &'a Node,
        port: &str,
    ) -> Option<(&'a Node, &'a str)> {
        let mut input = port;
        loop {
            let (source, output, _) = self.inputs(node).find(|v| v.2 == input)?;
            if !source.bypassed() {
                return Some((source, output));
            }
            if RESOURCES[1..].contains(&source.node_type.as_str()) {
                node = source;
                input = "dictionary_set_in";
                continue;
            }
            if !CORPUS.contains(&source.node_type.as_str())
                && !matches!(
                    source.node_type.as_str(),
                    "clean_text" | "normalize_text" | "apply_dictionary_rules" | "filter_terms"
                )
            {
                return None;
            }
            node = source;
            input =
                if node.node_type == "apply_dictionary_rules" || node.node_type == "filter_terms" {
                    "token_corpus_in"
                } else {
                    "corpus_in"
                };
        }
    }
    pub fn owners(&self) -> HashMap<String, usize> {
        let mut keys = HashMap::new();
        for node in self.ordered() {
            for port in &node.outputs {
                keys.insert(
                    self.result_key(node, &port.port_id),
                    self.indices[&node.node_id],
                );
            }
        }
        if let Some(n) = self
            .node("filter_terms")
            .or_else(|| self.node("apply_dictionary_rules"))
            .or_else(|| self.node("tokenize"))
        {
            keys.insert("filtered_documents".into(), self.indices[&n.node_id]);
            keys.entry("audit_table".into())
                .or_insert(self.indices[&n.node_id]);
        }
        self.own_streams(&mut keys);
        keys
    }
    pub fn output_keys(&self, node: &Node) -> HashSet<String> {
        self.inputs(node)
            .filter(|(n, _, _)| !n.bypassed())
            .map(|(n, port, _)| self.result_key(n, port))
            .collect()
    }
    pub fn is_focused(&self, kind: &str) -> bool {
        COUNTS.contains(&kind)
            && self
                .producer(kind, "token_corpus_in")
                .is_some_and(|(n, _)| n.node_type == "focus_terms")
    }
    pub fn groups(&self) -> Vec<Vec<&Node>> {
        let mut groups = Vec::<((String, String, usize), Vec<&Node>)>::new();
        for node in self
            .ordered()
            .filter(|node| COUNTS.contains(&node.node_type.as_str()))
        {
            if let Some((source, port)) = self.producer_of(node, "token_corpus_in") {
                let id = (source.node_id.clone(), port.to_owned(), self.pass(node));
                if let Some((_, nodes)) = groups.iter_mut().find(|(key, _)| *key == id) {
                    nodes.push(node);
                } else {
                    groups.push((id, vec![node]));
                }
            }
        }
        groups.into_iter().map(|(_, v)| v).collect()
    }

    fn require(&self, kind: &str, port: &str, parents: &[&str]) -> Result<()> {
        let Some(node) = self.node(kind) else {
            return Ok(());
        };
        let sources = self.inputs(node).filter(|v| v.2 == port).count();
        if sources != 1 {
            let name = node
                .inputs
                .iter()
                .find(|p| p.port_id == port)
                .map(|p| p.label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("数据");
            let resolution = if sources == 0 {
                "请选中上游节点，点击连线按钮，再选择此节点的输入端口。"
            } else {
                "请断开多余的连线。"
            };
            return Err(super::check::failure(
                node,
                format!(
                    "「{}」的「{name}」需要一个输入，当前有 {sources} 条连线。{resolution}",
                    node.label
                ),
            ));
        }
        let (source, _) = self
            .producer(kind, port)
            .with_context(|| format!("「{}」缺少可用的上游节点，请检查跳过状态", node.label))?;
        ensure!(
            parents.contains(&source.node_type.as_str()),
            "「{}」到「{}」连接了独立分支，请检查输入来源或拆成独立流程",
            source.label,
            node.label
        );
        Ok(())
    }
    fn validate_outputs(&self) -> Result<()> {
        for node in self
            .ordered()
            .filter(|n| SINKS.contains(&n.node_type.as_str()))
        {
            let keys = self.output_keys(node);
            if keys.is_empty() && super::outputs::enabled(node) {
                return Err(super::check::failure(
                    node,
                    format!(
                        "「{}」还没有输入。请选择要导出的分析节点，点击连线，再连接到这个输出。",
                        node.label
                    ),
                ));
            }
            super::outputs::validate_sink(
                node,
                crate::export::ImageInputs::read(keys.iter().map(String::as_str)),
            )
            .context(super::check::At(node.node_id.clone()))?;
        }

        Ok(())
    }
    fn validate(&self) -> Result<()> {
        for (kind, key, value) in [
            ("corpus_input", "resource_mode", "project_corpus"),
            ("dictionary_input", "resource_mode", "project_dictionary"),
            ("dictionary_input", "resource_id", "project:dictionary_set"),
        ] {
            if let Some(n) = self.node(kind)
                && !n.config[key].is_null()
                && n.config[key] != ""
                && n.config[key] != value
            {
                return Err(super::check::failure(
                    n,
                    format!("「{}」只支持当前项目资源，请将 {key} 设为 {value}", n.label),
                ));
            }
        }
        if let Some(n) = self.node("frequency_statistics")
            && !n.config["top_n"].is_null()
            && !n.config["top_n"].as_u64().is_some_and(|v| v > 0)
        {
            return Err(super::check::failure(n, "高频词数量必须为正整数".into()));
        }
        if !self.has("tokenize") {
            ensure!(
                self.ordered().all(|n| {
                    let kind = n.node_type.as_str();
                    matches!(kind, "corpus_input" | "clean_text" | "normalize_text")
                        || crate::views::is_view(kind)
                        || CORPUS.contains(&kind)
                        || branches::BRANCHES.contains(&kind)
                        || branches::TABLES.contains(&kind)
                        || plugin(kind).is_some()
                        || RESOURCES.contains(&kind)
                        || SINKS.contains(&kind)
                }),
                "文本分析需要分词节点，请先连接分词或仅保留元数据分支"
            );
        }
        let mut last = "";
        for kind in ["clean_text", "normalize_text", "tokenize"] {
            if self.has(kind) {
                if !last.is_empty() {
                    self.require(kind, "corpus_in", &[last])?;
                }
                last = kind;
            }
        }
        for kind in ["apply_dictionary_rules", "filter_terms"] {
            if self.has(kind) {
                self.require(kind, "token_corpus_in", &[last])?;
                last = kind;
            }
        }
        let mut dict = "dictionary_input";
        let mut visited = HashSet::new();
        for n in self
            .ordered()
            .filter(|n| RESOURCES[1..].contains(&n.node_type.as_str()))
        {
            if !visited.insert(n.node_type.as_str()) {
                return Err(super::check::failure(
                    n,
                    "同一条分词路径存在多套词表。请将不同选表或临时规则接到各自的分词步骤。".into(),
                ));
            }
            self.require(&n.node_type, "dictionary_set_in", &[dict])?;
            dict = &n.node_type;
        }
        for stage in ["normalize_text", "tokenize"] {
            if self
                .node(stage)
                .is_some_and(|n| self.inputs(n).any(|(_, _, p)| p == "dictionary_set_in"))
            {
                self.require(stage, "dictionary_set_in", &[dict])?;
            }
        }
        self.require("apply_dictionary_rules", "dictionary_set_in", &[dict])?;
        self.require("focus_terms", "token_corpus_in", &[last])?;
        self.require(
            "focus_terms",
            "term_table_in",
            &["keyword_extraction", "feature_term_selection", "term_set"],
        )?;
        for kind in COUNTS.into_iter().chain(COMPARISON) {
            self.require(kind, "token_corpus_in", &[last, "focus_terms"])?;
        }
        for kind in [
            "keyword_extraction",
            "feature_term_selection",
            "document_clustering",
            "similarity_analysis",
            "topic_modeling",
        ]
        .into_iter()
        .chain(crate::semantic_nodes::INPUTS.iter().copied())
        {
            self.require(kind, "token_corpus_in", &[last])?;
        }
        // The first v2 editor used two different input ports. Preserve the
        // saved graph and validate its original producer instead of fabricating
        // new nodes and edges on import. Modern port checks remain strict.
        if self
            .node("keyword_clustering")
            .is_some_and(Node::early_analysis_input)
        {
            self.require(
                "keyword_clustering",
                "keyword_table_in",
                &["keyword_extraction"],
            )?;
        } else {
            self.require(
                "keyword_clustering",
                "feature_term_table_in",
                &["feature_term_selection"],
            )?;
        }
        self.require(
            "cluster_evaluation",
            "document_cluster_table_in",
            &["document_clustering"],
        )?;
        self.require(
            "institution_keyword_analysis",
            "keyword_table_in",
            &["keyword_extraction"],
        )?;
        if self
            .node("institution_topic_analysis")
            .is_some_and(Node::early_analysis_input)
        {
            self.require("institution_topic_analysis", "token_corpus_in", &[last])?;
        } else if let Some(n) = self.node("institution_topic_analysis")
            && self
                .inputs(n)
                .any(|(_, _, p)| p == "document_cluster_table_in")
        {
            if self
                .inputs(n)
                .any(|(_, _, p)| p == "keyword_cluster_table_in")
            {
                return Err(super::check::failure(
                    n,
                    "机构主题分析只保留一种输入。请断开文档聚类或关键词聚类中的一条连线。".into(),
                ));
            }
            self.require(
                "institution_topic_analysis",
                "document_cluster_table_in",
                &["document_clustering"],
            )?;
        } else {
            self.require(
                "institution_topic_analysis",
                "keyword_cluster_table_in",
                &["keyword_clustering"],
            )?;
        }
        self.validate_outputs()?;
        ensure!(
            self.config("tokenize")
                .get("tokenizer_backend")
                .is_none_or(|v| matches!(
                    v.as_str(),
                    Some("default" | "jieba_exact" | "character")
                )),
            "分词器无效，请选择词典与新词识别、仅词典或逐字切分"
        );
        Ok(())
    }
    fn tuning(&self) -> Result<textflow_compute::AnalysisTuning> {
        use crate::workflow::{ParameterState, parameter_state, registry};
        let documents = self
            .producer("institution_topic_analysis", "document_cluster_table_in")
            .is_some();
        let early = self
            .node("institution_topic_analysis")
            .is_some_and(Node::early_analysis_input);
        textflow_compute::AnalysisTuning::from_active_nodes(
            |kind| self.config(kind),
            |kind, key| {
                let get =
                    |k: &str| {
                        if kind == "institution_topic_analysis" && k == "institution_topic_basis" {
                            if documents {
                                return "document_members";
                            }
                            if early {
                                return "refit";
                            }
                        }
                        match self.config(kind).get(k).or_else(|| {
                            registry().get(kind)?.parameter(k).map(|p| &p.default_value)
                        }) {
                            Some(Value::Bool(true)) => "true",
                            Some(Value::Bool(false)) => "false",
                            Some(Value::String(s)) => s.as_str(),
                            _ => "",
                        }
                    };
                parameter_state(kind, key, get) == ParameterState::Shown
            },
        )
    }

    fn configure(&self) -> Result<Options> {
        fn limit(v: &Value) -> Result<Option<usize>> {
            if v.is_null() || v == "all" {
                return Ok(None);
            }
            let size = if let Some(s) = v.as_str() {
                s.parse()?
            } else {
                serde_json::from_value(v.clone())?
            };
            ensure!(size > 0, "特征词数量必须为正数");
            Ok(Some(size))
        }
        let mut base = serde_json::to_value(Options::default())?;
        // Old graph snapshots had substring protection and an ASCII word
        // stream. New nodes explicitly store their profile in the catalog.
        if self.has("tokenize") && self.config("tokenize").get("phrase_matching").is_none() {
            base["phrase_matching"] = "legacy".into();
        }
        // Project parameters never get to turn an unrelated operator on.
        for (kind, names) in [
            (
                "clean_text",
                &[
                    "strip_html",
                    "strip_urls",
                    "strip_email",
                    "strip_phone",
                    "strip_control_chars",
                    "lowercase_english",
                    "full_half_width_normalize",
                    "remove_emoji",
                    "normalize_punctuation",
                    "normalize_whitespace",
                    "remove_special_chars",
                ][..],
            ),
            (
                "normalize_text",
                &[
                    "convert_traditional_to_simplified",
                    "normalize_numbers",
                    "normalize_time_expr",
                    "normalization_order",
                    "apply_regex_rules",
                ],
            ),
            (
                "tokenize",
                &[
                    "use_custom_lexicon",
                    "use_phrase_lexicon",
                    "preserve_domain_phrases",
                    "phrase_matching",
                    "protect_negations",
                    "english_lemma",
                    "lemma_exceptions_text",
                    "language_mode",
                    "tokenizer_backend",
                    "preserve_english_case",
                    "keep_original_order",
                    "split_hyphenated_terms",
                    "split_slash_terms",
                    "normalize_camel_case",
                    "min_token_length_before_filter",
                    "enable_ngrams",
                    "ngram_min",
                    "ngram_max",
                ],
            ),
            (
                "apply_dictionary_rules",
                &[
                    "conflict_resolution",
                    "check_rewritten_stopwords",
                    "apply_standard_terms",
                    "apply_synonym_map",
                    "apply_near_synonym_map",
                    "apply_stopwords",
                    "apply_exclusion_terms",
                ],
            ),
            (
                "filter_terms",
                &[
                    "min_token_length",
                    "max_token_length",
                    "min_term_frequency",
                    "min_document_frequency",
                    "filter_numeric_tokens",
                    "filter_by_pos",
                    "keep_single_char_important_terms",
                ],
            ),
            (
                "cooccurrence_analysis",
                &["cooccurrence_window", "min_cooccurrence"],
            ),
            (
                "keyword_extraction",
                &["keyword_method", "top_k_per_doc", "top_k_project"],
            ),
            (
                "similarity_analysis",
                &["similarity_method", "min_similarity", "similarity_top_k"],
            ),
        ] {
            for &name in names {
                if let Some(v) = self.config(kind).get(name) {
                    base[name] = v.clone();
                } else if !self.has(kind) && base[name].is_boolean() {
                    base[name] = false.into();
                }
            }
        }
        for name in [
            "use_custom_lexicon",
            "use_phrase_lexicon",
            "apply_regex_rules",
            "apply_standard_terms",
            "apply_synonym_map",
            "apply_near_synonym_map",
            "apply_stopwords",
            "apply_exclusion_terms",
        ] {
            if self.config("dictionary_input")[name] == false {
                base[name] = false.into();
            }
        }
        if base["keyword_method"] == "engine" {
            base["keyword_method"] = "tfidf".into();
        }
        let mut o: Options = serde_json::from_value(base).context("流程参数格式错误")?;
        self.compile_branches(&mut o)?;
        o.first_match =
            field(self.config("normalize_text"), "regex_rule_priority") == "first_match";
        if !self.has("filter_terms") {
            o.min_token_length = 1;
            o.min_term_frequency = 1;
        }
        o.tuning = self.tuning()?;
        o.frequency = self.has("frequency_statistics");
        o.term_document = self.has("term_document_analysis");
        o.term_year = self.has("term_year_analysis");
        o.cooccurrence = self.has("cooccurrence_analysis");
        o.similarity = self.has("similarity_analysis");
        o.keywords = self.has("keyword_extraction");
        o.feature_terms = self.has("feature_term_selection");
        o.feature_term_count = limit(&self.config("feature_term_selection")["feature_term_count"])?;
        o.document_clusters = self.has("document_clustering");
        o.cluster_evaluation = self.has("cluster_evaluation");
        for (kind, target) in COMPARISON
            .into_iter()
            .zip([&mut o.group_compare, &mut o.keyness])
        {
            if let Some((parent, _)) = self.producer(kind, "token_corpus_in") {
                let mut spec: textflow_compute::Comparison =
                    serde_json::from_value(self.config(kind).clone())?;
                spec.focused = parent.node_type == "focus_terms";
                *target = Some(spec);
            }
        }
        o.keyword_clusters = self.has("keyword_clustering");
        o.institution_topics = self.has("institution_topic_analysis");
        o.institution_keywords = self.has("institution_keyword_analysis");
        if self.has("topic_modeling") {
            let mut model = self.config("topic_modeling").clone();
            if let Some(map) = model.as_object_mut() {
                for &key in textflow_compute::AnalysisTuning::parameters("topic_modeling") {
                    map.remove(key);
                }
            }
            o.topic_model = Some(serde_json::from_value(model)?);
        }
        if o.institution_topics
            && self
                .producer("institution_topic_analysis", "document_cluster_table_in")
                .is_none()
        {
            let n = self
                .node("institution_topic_analysis")
                .expect("checked above");
            match n.config["institution_topic_basis"].as_str() {
                Some("keyword_members") if !n.early_analysis_input() => o.institution_keyword_members=true,
                basis if n.early_analysis_input() || basis==Some("refit") => {
                    o.institution_topic_k=Some(serde_json::from_value(n.config.get("topic_model_k").cloned().unwrap_or(json!(4)))?);
                }
                _ => return Err(super::check::failure(n,
                    "请在机构主题分析的“怎样使用词簇”中选择沿用现有词簇，或仅用这些词重新拟合主题。两种方法的主题编号和计数含义不同。".into())),
            }
        }
        if let Some(k) = self.config("document_clustering").get("document_cluster_k") {
            o.cluster_k = serde_json::from_value(k.clone())?;
        }
        let mut axes = VectorBranches {
            keyword_cluster_k: 4,
            institution_topic_from_tokens: self
                .node("institution_topic_analysis")
                .is_some_and(Node::early_analysis_input),
            similarity_feature_count: limit(
                &self.config("similarity_analysis")["feature_term_count"],
            )?,
        };
        if let Some(k) = self.config("keyword_clustering").get("keyword_cluster_k") {
            axes.keyword_cluster_k = serde_json::from_value(k.clone())?;
        }
        if let Some((upstream, port)) = self.producer("focus_terms", "term_table_in") {
            let mut focus: textflow_compute::Focus =
                serde_json::from_value(self.config("focus_terms").clone())?;
            focus.term_set = None;
            focus.from = match upstream.node_type.as_str() {
                "term_set" => {
                    focus.term_set = Some(textflow_compute::TermSelection {
                        source_node: upstream.node_id.clone(),
                        case_sensitive: upstream.config["case_sensitive"] != false,
                        terms: None,
                    });
                    textflow_compute::Candidates::TermSet
                }
                "keyword_extraction" => match port {
                    "document_keyword_rows" => textflow_compute::Candidates::DocumentKeywords,
                    "project_keyword_rows" => textflow_compute::Candidates::ProjectKeywords,
                    _ => textflow_compute::Candidates::Keywords,
                },
                _ => textflow_compute::Candidates::FeatureTerms,
            };
            focus.consumers = COUNTS
                .into_iter()
                .filter(|k| self.is_focused(k))
                .map(|kind| serde_json::from_value(json!(kind)))
                .collect::<serde_json::Result<_>>()?;
            o.focus = Some(focus);
        }
        self.compile_analysis(&mut o)?;
        o.semantic = self.compile_semantic()?;
        o.branches = Some(axes);
        o.audit = true;
        o.preview_stages = true;
        o.include_tokens = self.has("tokenize");
        Ok(o)
    }

    pub fn batches_json(&self) -> Value {
        Value::Array(
            self.batches
                .iter()
                .map(|batch| {
                    Value::Array(
                        batch
                            .iter()
                            .map(|&i| json!(self.graph.nodes[i].node_id))
                            .collect(),
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::Edge;
    pub(super) fn graph() -> Workflow {
        let mut graph = Workflow::default();
        for k in [
            "corpus_input",
            "tokenize",
            "filter_terms",
            "frequency_statistics",
            "term_document_analysis",
            "term_year_analysis",
            "cooccurrence_analysis",
        ] {
            let mut node = Node {
                node_id: k.into(),
                node_type: k.into(),
                label: k.into(),
                config: json!({}),
                ..Node::default()
            };
            let prev = match k {
                "tokenize" => "corpus_input",
                "filter_terms" => "tokenize",
                "corpus_input" => "",
                _ => "filter_terms",
            };
            let input = if k == "tokenize" {
                "corpus_in"
            } else {
                "token_corpus_in"
            };
            let definition = crate::workflow::registry().get(k).unwrap();
            node.inputs = definition.inputs.clone();
            node.outputs = definition.outputs.clone();
            if !prev.is_empty() {
                graph.edges.push(Edge {
                    edge_id: k.into(),
                    from_node: prev.into(),
                    from_port: match prev {
                        "corpus_input" => "corpus",
                        "tokenize" => "token_corpus",
                        _ => "filtered_token_corpus",
                    }
                    .into(),
                    to_node: k.into(),
                    to_port: input.into(),
                    ..Edge::default()
                });
            }
            graph.nodes.push(node);
        }
        graph.nodes.reverse();
        graph
    }
    #[test]
    fn check_the_selected_experiment_graph_before_compilation() -> Result<()> {
        use super::super::validate;
        let mut legacy = graph();
        legacy.workflow_id = "old".into();
        let mut active = legacy.clone();
        active.workflow_id = "active".into();
        active.mark_native()?;
        let project = json!({"active_workflow_id":"active","workflow_definitions":[legacy,active]});
        let experiment = json!({"workflow_id":"old"});
        let auto = json!({"execution_mode":"auto"});
        validate(&project, &Value::Null, &auto, false)?;
        for p in [json!({}), auto] {
            let error = validate(&project, &experiment, &p, false).unwrap_err();
            assert!(error.to_string().contains("旧流程"));
        }
        validate(
            &project,
            &experiment,
            &json!({"execution_mode":"rust"}),
            false,
        )?;
        assert!(project["workflow_definitions"][0]["meta"]["execution_profile"].is_null());
        Ok(())
    }

    #[test]
    fn old_tokenizers_keep_substrings_but_explicit_profiles_reach_the_engine() -> Result<()> {
        use textflow_compute::PhraseMatching;
        let mut workflow = graph();
        workflow.node_mut("tokenize").unwrap().config = json!({});
        assert_eq!(
            Plan::compile(workflow.clone())?.options.phrase_matching,
            PhraseMatching::Legacy
        );
        workflow.node_mut("tokenize").unwrap().config = json!({
            "phrase_matching":"word","protect_negations":true,
            "english_lemma":true, "lemma_exceptions_text":"Windows"
        });
        let plan = Plan::compile(workflow)?;
        assert_eq!(plan.options.phrase_matching, PhraseMatching::Word);
        assert!(plan.options.protect_negations && plan.options.english_lemma);
        assert_eq!(plan.options.lemma_exceptions_text, "Windows");
        Ok(())
    }

    #[test]
    fn an_unavailable_tokenizer_cannot_silently_turn_into_the_default() {
        for backend in [json!("unsupported"), json!(false), Value::Null] {
            let mut graph = graph();
            graph.node_mut("tokenize").unwrap().config = json!({"tokenizer_backend":backend});
            let error = Plan::compile(graph).expect_err("unsupported tokenizer");
            assert!(error.to_string().contains("分词器"));
        }
    }

    #[test]
    fn keyword_methods_map_engine_defaults_and_validate_known_methods() -> Result<()> {
        use textflow_compute::KeywordMethod;
        let mut g = graph();
        let node = g.node_mut("frequency_statistics").unwrap();
        node.node_type = "keyword_extraction".into();
        for (wire, expected) in [
            ("engine", KeywordMethod::Tfidf),
            ("tfidf", KeywordMethod::Tfidf),
            ("yake", KeywordMethod::Yake),
            ("auto", KeywordMethod::Auto),
            ("textrank", KeywordMethod::TextRank),
            ("positionrank", KeywordMethod::PositionRank),
            ("topicrank", KeywordMethod::TopicRank),
            ("multipartiterank", KeywordMethod::MultipartiteRank),
            ("rake", KeywordMethod::Rake),
            ("c_value", KeywordMethod::CValue),
            ("nc_value", KeywordMethod::NcValue),
        ] {
            g.node_mut("frequency_statistics").unwrap().config = json!({"keyword_method":wire});
            let o = Plan::compile(g.clone())?.options;
            assert!(o.keywords);
            assert_eq!(o.keyword_method, expected);
        }
        g.node_mut("frequency_statistics").unwrap().config = json!({"keyword_method":"unknown"});
        assert!(Plan::compile(g).is_err());
        Ok(())
    }
    #[test]
    fn similarity_metric_survives_graph_compilation() -> Result<()> {
        use textflow_compute::SimilarityMethod;
        let mut g = graph();
        g.node_mut("frequency_statistics").unwrap().node_type = "similarity_analysis".into();
        assert_eq!(
            Plan::compile(g.clone())?.options.similarity_method,
            SimilarityMethod::Cosine
        );
        for (wire, expected) in [
            ("cosine", SimilarityMethod::Cosine),
            ("jaccard", SimilarityMethod::Jaccard),
            ("dice", SimilarityMethod::Dice),
        ] {
            g.node_mut("frequency_statistics").unwrap().config = json!({
                "similarity_method":wire, "min_similarity":0.55, "similarity_top_k":7
            });
            let options = Plan::compile(g.clone())?.options;
            assert!(options.similarity);
            assert_eq!(options.similarity_method, expected);
            assert_eq!(options.min_similarity, 0.55);
            assert_eq!(options.similarity_top_k, 7);
        }
        g.node_mut("frequency_statistics").unwrap().config =
            json!({"similarity_method":"unsupported"});
        assert!(Plan::compile(g).is_err());
        Ok(())
    }

    #[test]
    fn filters_can_branch_and_analyses_cannot_mix_streams() -> Result<()> {
        let (mut g, filter) = graph().branch_analysis(
            "filter_terms",
            Default::default(),
            false,
            &Default::default(),
        )?;
        g.node_mut(&filter).unwrap().config = json!({"min_term_frequency":5});
        let plan = Plan::compile(g.clone())?;
        assert_eq!(plan.pass_routes(), vec![1, 2]);
        assert_eq!(plan.options.text_routes[0].options.min_term_frequency, 5);
        assert_eq!(plan.groups().len(), 2);
        let original = serde_json::to_value(plan.options)?;
        g.nodes.reverse();
        g.edges.reverse();
        assert_eq!(
            serde_json::to_value(Plan::compile(g.clone())?.options)?,
            original
        );
        let mut clash = g
            .edges
            .iter()
            .find(|e| e.to_node == "frequency_statistics")
            .unwrap()
            .clone();
        clash.from_node = filter;
        clash.edge_id = "mix-streams".into();
        g.edges.push(clash);
        let issue = crate::inspect_workflow(&g).unwrap_err();
        assert_eq!(issue.node_id.as_deref(), Some("frequency_statistics"));
        Ok(())
    }

    #[test]
    fn analytics_can_also_read_the_tokens_before_a_filter() -> Result<()> {
        let mut g = graph();
        g.node_mut("filter_terms").unwrap().config = json!({"min_term_frequency":9});
        let e = g
            .edges
            .iter_mut()
            .find(|e| e.to_node == "frequency_statistics")
            .unwrap();
        e.from_node = "tokenize".into();
        e.from_port = "token_corpus".into();
        let plan = Plan::compile(g)?;
        assert_eq!(plan.route_names().len(), 2);
        assert_eq!(
            plan.stream_of(plan.node("frequency_statistics").unwrap()),
            2
        );
        assert_eq!(plan.options.min_term_frequency, 9);
        assert!(!plan.options.frequency);
        assert!(plan.options.text_routes[0].options.frequency);
        assert_eq!(plan.options.text_routes[0].options.min_term_frequency, 1);
        Ok(())
    }

    #[test]
    fn topological_order_does_not_depend_on_canvas_order() -> Result<()> {
        let mut g = graph();
        let plan = Plan::compile(g.clone())?;
        assert_eq!(plan.batches_json()[0][0], "corpus_input");
        assert_eq!(plan.groups()[0].len(), 4);
        assert!(!plan.options.strip_urls);
        g.node_mut("term_year_analysis").unwrap().ui_state = json!({"bypassed":true});
        g.node_mut("filter_terms").unwrap().config = json!({"min_token_length":3});
        let plan = Plan::compile(g.clone())?;
        assert_eq!(plan.groups()[0].len(), 3);
        assert_eq!(plan.options.min_token_length, 3);
        assert!(!plan.options.term_year);
        g.node_mut("filter_terms").unwrap().ui_state = json!({"bypassed":true});
        assert_eq!(Plan::compile(g)?.options.min_token_length, 1);
        Ok(())
    }
    #[test]
    fn preview_matches_the_planner_and_identifies_the_missing_port() {
        let mut g = graph();
        let valid = crate::inspect_workflow(&g).unwrap();
        assert_eq!(valid.fused.len(), 1);
        assert_eq!(valid.fused[0].len(), 4);
        let edge = g.edges.pop().unwrap();
        let issue = crate::inspect_workflow(&g).unwrap_err();
        assert_eq!(issue.node_id.as_deref(), Some(edge.to_node.as_str()));
        assert!(issue.message.contains("连线"));
    }
    #[test]
    fn reject_cycles_disconnected_and_ambiguous_inputs() {
        let mut g = graph();
        g.edges[0].from_node = "filter_terms".into();
        g.edges[0].from_port = "filtered_token_corpus".into();
        assert!(Plan::compile(g).unwrap_err().to_string().contains("环路"));
        let mut g = graph();
        g.edges.pop();
        assert!(Plan::compile(g).is_err());
        let mut g = graph();
        // Reading the stream before the filter is now a valid projection.
        // Feeding both of them into one single-input port is still ambiguous.
        let mut another = g.edges[4].clone();
        another.from_node = "tokenize".into();
        another.from_port = "token_corpus".into();
        another.edge_id = "unfiltered-too".into();
        g.edges.push(another);
        assert!(Plan::compile(g).is_err());
    }
}

#[cfg(test)]
mod tuning_tests;
