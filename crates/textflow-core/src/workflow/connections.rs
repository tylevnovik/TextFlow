//! One connection contract for the editor, automatic wiring and saved plans.
//! Old shortcuts remain readable and repairable without changing their schema.
use super::{CatalogEntry, Compatibility, Edge, Node, Port, Position, Workflow};
use crate::model::Workspace;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionRoute {
    Direct,
    InsertTokenizer,
    ViaTokenizer(String),
}

impl Node {
    /// A router exposes just one family of payloads and its summary.
    pub fn port_enabled(&self, id: &str) -> bool {
        if self.node_type != "conditional_router" || id == "route_summary" {
            return true;
        }
        let table = matches!(
            self.config["source_kind"].as_str(),
            Some("table_field" | "comparison_result")
        );
        table == matches!(id, "matched_table" | "unmatched_table" | "table_in")
    }

    /// The first v2 editor exposed exactly one input on each of these
    /// operators. Do not treat a malformed or mixed modern node as legacy.
    pub(crate) fn early_analysis_input(&self) -> bool {
        matches!(self.inputs.as_slice(), [p] if matches!(
            (self.node_type.as_str(), p.port_id.as_str(), p.port_type.as_str()),
            ("institution_topic_analysis", "token_corpus_in", "FilteredTokenCorpus")
                | ("keyword_clustering", "keyword_table_in", "KeywordTable")
        ))
    }

    /// Check the producer port as well as the node kind. The editor may
    /// offer a tokenizer bridge, but a saved graph must have the real edge.
    pub(crate) fn check_early_link(
        &self,
        source: &Node,
        output: &str,
        input: &str,
        via_tokenizer: bool,
    ) -> Result<()> {
        let upstream = (source.node_type.as_str(), output);
        match (self.node_type.as_str(), input) {
            ("institution_topic_analysis", "token_corpus_in") => ensure!(
                self.early_analysis_input()
                    && (via_tokenizer
                        || matches!(
                            upstream,
                            ("tokenize" | "apply_dictionary_rules", "token_corpus")
                                | ("filter_terms", "filtered_token_corpus")
                        )),
                "旧版机构主题分析需要单一词项输入。请连接切词、套用词表或过滤词项的词项输出。若端口已变更，请在流程副本中重新添加机构主题分析并接入聚类。"
            ),
            ("keyword_clustering", "keyword_table_in") => ensure!(
                self.early_analysis_input() && upstream == ("keyword_extraction", "keyword_table"),
                "旧版关键词聚类需要关键词提取的关键词表。若端口已变更，请在流程副本中重新添加关键词聚类并接入特征词筛选。"
            ),
            _ => {}
        }
        Ok(())
    }
}

pub(crate) struct Registry {
    pub entries: Vec<CatalogEntry>,
    by_kind: HashMap<String, usize>,
    pub header: Value,
    pub compatibility: Compatibility,
}

impl Registry {
    pub(crate) fn get(&self, kind: &str) -> Option<&CatalogEntry> {
        self.entries.get(*self.by_kind.get(kind)?)
    }
}

pub(crate) fn registry() -> &'static Registry {
    static INDEX: LazyLock<Registry> = LazyLock::new(|| {
        // Self-contained even when called by the CLI without a workspace.
        let mut v: Value =
            serde_json::from_slice(crate::native_index::BUNDLED).expect("built-in catalog");
        crate::native_index::register_nodes(&mut v).expect("consistent built-in ids");
        let entries: Vec<CatalogEntry> = serde_json::from_value(v["node_definitions"].take())
            .expect("typed built-in definitions");
        v["node_definitions"] = serde_json::json!([]);
        Registry {
            by_kind: entries
                .iter()
                .enumerate()
                .map(|(i, d)| (d.kind.clone(), i))
                .collect(),
            entries,
            compatibility: serde_json::from_value(v["port_compatibility"].clone())
                .expect("built-in port types"),
            header: v,
        }
    });
    &INDEX
}

impl Compatibility {
    /// True means an explicit tokenizer bridge is required. A saved edge
    /// cannot manufacture such a bridge at execution time.
    pub(crate) fn role<'a>(
        &self,
        source: &Node,
        output: &Port,
        target: &Node,
        input: &Port,
        peers: impl Iterator<Item = &'a Edge>,
    ) -> Result<bool> {
        let tokens = needs_tokens(output, input);
        fn expected<'p>(n: &Node, p: &'p Port, inlet: bool) -> Result<&'p Port> {
            let Some(d) = registry().get(&n.node_type) else {
                return Ok(p);
            };
            if inlet && n.early_analysis_input() {
                return Ok(p);
            }
            let list = if inlet { &d.inputs } else { &d.outputs };
            let canonical = list
                .iter()
                .find(|k| k.port_id == p.port_id && (k.port_type == p.port_type
                // Early exports used the id as the output type and "Corpus"
                // on tokenizers. Resolve only exact, catalog-backed aliases.
                || !inlet && p.port_type==p.port_id
                || inlet && n.node_type=="tokenize" && p.port_id=="corpus_in" && p.port_type=="Corpus"))
                .with_context(|| {
                    format!(
                        "「{}」的{}端口 {}（{}）与节点目录不符，请重新添加该步骤。",
                        n.label,
                        if inlet { "输入" } else { "输出" },
                        p.port_id,
                        p.port_type
                    )
                })?;
            Ok(canonical)
        }
        target.check_early_link(source, &output.port_id, &input.port_id, tokens)?;
        if input.port_type == "SemanticInput" && !tokens {
            ensure!(
                matches!(
                    output.port_type.as_str(),
                    "TokenCorpus" | "FilteredTokenCorpus"
                ),
                "请连接分词或过滤后的词项端口"
            );
        }
        let output = expected(source, output, false)?;
        let input = expected(target, input, true)?;
        let multiple = input.extra.get("allow_multiple") == Some(&Value::Bool(true));
        let tokens = needs_tokens(output, input);
        ensure!(
            tokens || self.can_link(output, input),
            "端口类型不兼容，请从上游输出连接到对应的数据输入"
        );
        for (node, port) in [(source, output), (target, input)] {
            // The summary table is available in both corpus and table modes.
            ensure!(
                node.port_enabled(&port.port_id),
                "该端口与条件路由的数据来源不符，请先在节点中切换语料或表格来源"
            );
        }
        if source.node_type == "keyword_extraction"
            && output.port_id == "keyword_table"
            && (target.node_type == "map_terms"
                || textflow_compute::frame::object::operation(&target.node_type)
                    .is_some_and(|op| op.role == "Figure"))
            && source
                .outputs
                .iter()
                .any(|p| p.port_id == "document_keyword_rows")
        {
            anyhow::bail!(
                "全部关键词含两种统计范围。请改接逐篇关键词或项目关键词，避免把逐篇分数与汇总分数相加。"
            )
        }
        if target.node_type == "matrix_stability" && input.port_id == "right_table_in" {
            ensure!(
                source.node_type == "matrix_clusters",
                "稳定性检验需要能重新拟合的向量分组。已有固定成员请使用原空间评价或比较两份分组。"
            );
        }
        if target.node_type == "select_partition" {
            ensure!(
                matches!(
                    (source.node_type.as_str(), output.port_id.as_str()),
                    ("split_corpus", "split_assignment_table")
                        | ("bucket_by_time", "time_bucket_table")
                ),
                "请接入分配文档到各组或按时间段分组的原始分配表，才能按原语料回选"
            );
        }
        if target.node_type == "edge_graph"
            && target.config["direction"] == "directed"
            && matches!(
                source.node_type.as_str(),
                "cooccurrence_analysis" | "build_network" | "main_path_analysis"
            )
        {
            anyhow::bail!("共现没有引证方向。请选无向关系，或接入带方向的原始边表。");
        }
        if source.node_type == "matrix_neighbors"
            && target.node_type == "edge_graph"
            && target.config["direction"] == "directed"
            && matches!(
                source.config["neighbor_mode"].as_str(),
                Some("mutual" | "union")
            )
        {
            anyhow::bail!(
                "互选或合并后的近邻对按编号排列，没有箭头方向。请按无向边建图，或改用逐个列出的近邻。"
            );
        }
        if source.node_type == "edge_graph"
            && source.config["direction"] == "directed"
            && target.node_type == "graph_partition"
        {
            anyhow::bail!("此分组方法需要无向网络。请先确认是否可以忽略边的方向。");
        }
        if source.node_type == "focus_terms" && input.port_id == "token_corpus_in" {
            ensure!(
                matches!(
                    target.node_type.as_str(),
                    "frequency_statistics"
                        | "term_document_analysis"
                        | "term_year_analysis"
                        | "cooccurrence_analysis"
                        | "group_compare"
                        | "keyness_analysis"
                ),
                "指定词项只支持词频、文档、年份、共现和分组比较"
            );
        }
        if target.node_type == "focus_terms" && input.port_id == "term_table_in" {
            ensure!(
                matches!(
                    source.node_type.as_str(),
                    "keyword_extraction" | "feature_term_selection" | "term_set"
                ),
                "请接关键词、特征词或提取词集合的结果"
            );
        }
        for edge in peers {
            if matches!(
                input.port_id.as_str(),
                "graph_node_table_in" | "graph_edge_table_in"
            ) && matches!(
                edge.to_port.as_str(),
                "graph_node_table_in" | "graph_edge_table_in"
            ) {
                ensure!(
                    edge.from_node == source.node_id,
                    "节点表与边表必须来自同一个建图节点。当前另一张表来自 {}。",
                    edge.from_node
                );
            }
            ensure!(
                target.node_type != "institution_topic_analysis" || edge.to_port == input.port_id,
                "机构主题分析只能选择一种输入，请先断开另一条聚类连线"
            );
            if edge.to_port != input.port_id {
                continue;
            }
            ensure!(
                edge.from_node != source.node_id || edge.from_port != output.port_id,
                "已存在这条连线"
            );
            ensure!(multiple, "此输入已有连线，请先断开");
        }
        Ok(tokens)
    }
}

fn needs_tokens(output: &Port, input: &Port) -> bool {
    matches!(
        output.port_type.as_str(),
        "CorpusTable" | "ProjectCorpus" | "ScopedCorpus" | "CleanCorpus" | "NormalizedCorpus"
    ) && matches!(
        input.port_type.as_str(),
        "TokenCorpus" | "FilteredTokenCorpus" | "SemanticInput"
    )
}

impl Workflow {
    /// Resolve the exact same route for highlighting, the picker and commit.
    /// A partially constructed graph can still have unrelated missing inputs.
    pub fn connection_route(
        &self,
        ws: &Workspace,
        source: &Node,
        output: &Port,
        target: &Node,
        input: &Port,
    ) -> Result<ConnectionRoute> {
        ensure!(
            !source.bypassed() && !target.bypassed(),
            "请先启用要连接的节点"
        );
        ensure!(
            !self.cyclic(&source.node_id, &target.node_id),
            "连接会形成循环，请改选下游节点"
        );
        let tokens = ws.port_compatibility.role(
            source,
            output,
            target,
            input,
            self.edges.iter().filter(|e| e.to_node == target.node_id),
        )?;
        if !tokens {
            return Ok(ConnectionRoute::Direct);
        }
        let def = ws.definition("tokenize").context("节点目录缺少切词节点")?;
        let usable = |inputs: &[Port], outputs: &[Port]| {
            inputs
                .iter()
                .any(|p| p.port_id == "corpus_in" && ws.port_compatibility.can_link(output, p))
                && outputs.iter().any(|p| {
                    p.port_id == "token_corpus" && ws.port_compatibility.can_link(p, input)
                })
        };
        let mut same = Vec::new();
        let mut free = Vec::new();
        for n in self
            .nodes
            .iter()
            .filter(|n| n.node_type == "tokenize" && !n.bypassed())
        {
            if !usable(&n.inputs, &n.outputs)
                || self.cyclic(&source.node_id, &n.node_id)
                || self.cyclic(&n.node_id, &target.node_id)
            {
                continue;
            }
            let mut upstream = self
                .edges
                .iter()
                .filter(|e| e.to_node == n.node_id && e.to_port == "corpus_in");
            match upstream.next() {
                None => free.push(n),
                Some(e)
                    if e.from_node == source.node_id
                        && e.from_port == output.port_id
                        && upstream.next().is_none() =>
                {
                    same.push(n)
                }
                _ => {}
            }
        }
        let compatible = if same.is_empty() { free } else { same };
        match compatible.as_slice() {
            [n] => Ok(ConnectionRoute::ViaTokenizer(n.node_id.clone())),
            [] => {
                ensure!(
                    usable(&def.inputs, &def.outputs),
                    "这两个端口之间无法补入切词节点"
                );
                Ok(ConnectionRoute::InsertTokenizer)
            }
            _ => anyhow::bail!("有多个可用切词节点，请先选定其中一个，再分别连接语料和分析节点"),
        }
    }

    pub(super) fn ports<'a>(
        &'a self,
        edge: &Edge,
    ) -> Result<(&'a Node, &'a Port, &'a Node, &'a Port)> {
        let source = self.node(&edge.from_node).context("连线起点已更改")?;
        let target = self.node(&edge.to_node).context("连线终点已更改")?;
        let output = source
            .outputs
            .iter()
            .find(|p| p.port_id == edge.from_port)
            .context("找不到输出端口")?;
        let input = target
            .inputs
            .iter()
            .find(|p| p.port_id == edge.to_port)
            .context("找不到输入端口")?;
        Ok((source, output, target, input))
    }

    /// Recheck the route before committing a possibly stale dialog. Edit a
    /// copy so a failure on the second edge cannot leave half a path behind.
    pub fn connected(
        &self,
        ws: &Workspace,
        edge: &Edge,
        expected: &ConnectionRoute,
        position: Position,
    ) -> Result<Self> {
        let (source, output, target, input) = self.ports(edge)?;
        let route = self.connection_route(ws, source, output, target, input)?;
        ensure!(&route == expected, "可用切词路径已更改，请重新选择连接");
        let mut next = self.clone();
        let tag = match route {
            ConnectionRoute::Direct => {
                next.connect(
                    &edge.from_node,
                    &edge.from_port,
                    &edge.to_node,
                    &edge.to_port,
                    &ws.port_compatibility,
                )?;
                return Ok(next);
            }
            ConnectionRoute::InsertTokenizer => next.add_for_corpus(
                ws.definition("tokenize").context("切词节点不可用")?,
                position,
                &ws.corpus,
            ),
            ConnectionRoute::ViaTokenizer(id) => id,
        };
        if !next
            .edges
            .iter()
            .any(|e| e.to_node == tag && e.to_port == "corpus_in")
        {
            next.connect(
                &edge.from_node,
                &edge.from_port,
                &tag,
                "corpus_in",
                &ws.port_compatibility,
            )?;
        }
        next.connect(
            &tag,
            "token_corpus",
            &edge.to_node,
            &edge.to_port,
            &ws.port_compatibility,
        )?;
        Ok(next)
    }

    /// Repair one legacy raw-to-token edge in place. Keep the original edge
    /// ID and plugin fields on the leg that still feeds its consumer.
    pub fn tokenizer_repair(
        &self,
        ws: &Workspace,
        position: Position,
    ) -> Option<(Self, ConnectionRoute, String)> {
        for (index, edge) in self.edges.iter().enumerate() {
            let Ok((_, output, _, input)) = self.ports(edge) else {
                continue;
            };
            if !needs_tokens(output, input) {
                continue;
            }
            let mut candidate = self.clone();
            candidate.edges.remove(index);
            let (source, output, target, input) = candidate.ports(edge).ok()?;
            let Ok(route) = candidate.connection_route(ws, source, output, target, input) else {
                continue;
            };
            let mut repaired = candidate.connected(ws, edge, &route, position).ok()?;
            let mut terminal = repaired.edges.pop()?;
            // The intermediate edge may have reused the first free ID.
            if let Some(intermediate) = repaired
                .edges
                .iter_mut()
                .find(|e| e.edge_id == edge.edge_id)
            {
                intermediate.edge_id.clone_from(&terminal.edge_id);
            }
            terminal.edge_id.clone_from(&edge.edge_id);
            terminal.extra.clone_from(&edge.extra);
            repaired.edges.insert(index, terminal);
            return Some((repaired, route, edge.to_node.clone()));
        }
        // A beginner may have added all three nodes and stopped after only
        // the first wire. Offer completion only for a single unambiguous
        // consumer, without bypassing any intermediate preparation steps.
        let mut active = self.nodes.iter().filter(|n| !n.bypassed());
        let source = active.clone().find(|n| n.node_type == "corpus_input")?;
        let target = active
            .clone()
            .find(|n| n.inputs.iter().any(|p| p.port_id == "token_corpus_in"))?;
        if active.any(|n| {
            n.node_id != source.node_id && n.node_id != target.node_id && n.node_type != "tokenize"
        }) {
            return None;
        }
        let edge = Edge {
            from_node: source.node_id.clone(),
            from_port: "corpus".into(),
            to_node: target.node_id.clone(),
            to_port: "token_corpus_in".into(),
            ..Default::default()
        };
        let (source, output, target, input) = self.ports(&edge).ok()?;
        let route = self
            .connection_route(ws, source, output, target, input)
            .ok()?;
        let candidate = self.connected(ws, &edge, &route, position).ok()?;
        crate::inspect_workflow(&candidate).ok()?;
        Some((candidate, route, edge.to_node))
    }
}

#[cfg(test)]
mod contract_tests {
    use super::*;
    use serde_json::json;
    fn editor() -> Workspace {
        Workspace {
            node_definitions: std::borrow::Cow::Borrowed(&registry().entries),
            port_compatibility: serde_json::from_value(
                serde_json::from_str::<Value>(include_str!(
                    "../../../../resources/native-catalog.json"
                ))
                .unwrap()["port_compatibility"]
                    .take(),
            )
            .unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn audit_each_recorded_pair_in_both_router_modes() -> Result<()> {
        let ws = editor();
        let bytes = include_bytes!("../../../../docs/node-audit/connections.csv");
        let mut csv = csv::Reader::from_reader(&bytes[..]);
        let mut count = 0;
        let mut diffs = Vec::new();
        for record in csv.records() {
            let r = record?;
            let mut g = Workflow::default();
            let from = g.add(registry().get(&r[0]).unwrap(), Position::default());
            let to = g.add(registry().get(&r[2]).unwrap(), Position::default());
            let e = Edge {
                from_node: from,
                from_port: r[1].into(),
                to_node: to,
                to_port: r[3].into(),
                ..Default::default()
            };
            for i in [5, 6] {
                if i == 6 {
                    for n in g
                        .nodes
                        .iter_mut()
                        .filter(|n| n.node_type == "conditional_router")
                    {
                        n.config["source_kind"] = json!("table_field");
                    }
                }
                let (s, a, t, b) = g.ports(&e)?;
                let decision = g.connection_route(&ws, s, a, t, b);
                let role = registry()
                    .compatibility
                    .role(s, a, t, b, std::iter::empty());
                let actual = match decision {
                    Ok(ConnectionRoute::Direct) => {
                        assert!(!role?);
                        "Direct"
                    }
                    Ok(ConnectionRoute::InsertTokenizer) => {
                        assert!(role?);
                        "InsertTokenizer"
                    }
                    Ok(ConnectionRoute::ViaTokenizer(_)) => {
                        assert!(role?);
                        "ViaTokenizer"
                    }
                    Err(why) => {
                        assert!(!why.to_string().is_empty());
                        "—"
                    }
                };
                if r[i] != *actual {
                    diffs.push(format!(
                        "{}.{} -> {}.{} {} {} => {actual}",
                        &r[0], &r[1], &r[2], &r[3], i, &r[i]
                    ));
                }
            }
            count += 1;
        }
        assert_eq!(count, 1059);
        assert!(diffs.is_empty(), "{:?}", &diffs[..diffs.len().min(10)]);
        Ok(())
    }
    #[test]
    fn cross_network_binding_rejected_during_edit_and_saved_graph_check() -> Result<()> {
        let ws = editor();
        let mut g = Workflow::default();
        let mut add = |kind: &str| g.add(registry().get(kind).unwrap(), Position::default());
        let a = add("build_network");
        let b = add("build_network");
        let c = add("community_detection");
        g.connect(
            &a,
            "graph_node_table",
            &c,
            "graph_node_table_in",
            &ws.port_compatibility,
        )?;
        let e = Edge {
            edge_id: "mismatched".into(),
            from_node: b,
            from_port: "graph_edge_table".into(),
            to_node: c.clone(),
            to_port: "graph_edge_table_in".into(),
            ..Default::default()
        };
        let (s, out, d, input) = g.ports(&e)?;
        let why = g
            .connection_route(&ws, s, out, d, input)
            .unwrap_err()
            .to_string();
        assert!(why.contains("同一个建图节点"));
        g.edges.push(e);
        let issue = crate::inspect_workflow(&g).unwrap_err();
        assert_eq!(issue.node_id, Some(c));
        assert!(issue.message.contains(&why));
        Ok(())
    }
}
