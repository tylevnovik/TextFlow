//! Editor wiring rules are stricter than serialized port compatibility.
//! Old shortcuts remain readable and repairable without changing their schema.
use super::{Edge, Node, Port, Position, Workflow};
use crate::model::Workspace;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionRoute {
    Direct,
    InsertTokenizer,
    ViaTokenizer(String),
}

impl Node {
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
        if crate::views::is_view(&source.node_type) {
            ensure!(
                matches!(
                    target.node_type.as_str(),
                    "map_terms"
                        | "word_cloud"
                        | "ranking_chart"
                        | "save_png"
                        | "save_html_report"
                        | "save_csv"
                        | "save_xlsx"
                ),
                "请把数据表连到字段映射、图表或导出节点"
            );
        }
        let tokens = needs_tokens(output, input);
        target.check_early_link(source, &output.port_id, &input.port_id, tokens)?;
        ensure!(
            tokens || ws.port_compatibility.can_link(output, input),
            "端口类型不兼容，请从上游输出连接到对应的数据输入"
        );
        ensure!(
            !source.bypassed() && !target.bypassed(),
            "请先启用要连接的节点"
        );
        ensure!(
            !self.cyclic(&source.node_id, &target.node_id),
            "连接会形成循环，请改选下游节点"
        );
        for (node, port) in [(source, output), (target, input)] {
            // The summary table is available in both corpus and table modes.
            if node.node_type == "conditional_router" && port.port_id != "route_summary" {
                let table = matches!(
                    node.config["source_kind"].as_str(),
                    Some("table_field" | "comparison_result")
                );
                let table_port = matches!(
                    port.port_id.as_str(),
                    "matched_table" | "unmatched_table" | "table_in"
                );
                ensure!(
                    table == table_port,
                    "该端口与条件路由的数据来源不符，请先在节点中切换语料或表格来源"
                );
            }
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
                    "keyword_extraction" | "feature_term_selection"
                ),
                "候选词表需要关键词提取或特征词筛选的结果"
            );
        }
        for edge in self.edges.iter().filter(|e| e.to_node == target.node_id) {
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
            ensure!(
                input.extra.get("allow_multiple").is_some_and(|v| v == true),
                "此输入已有连线，请先断开"
            );
        }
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

    fn ports<'a>(&'a self, edge: &Edge) -> Result<(&'a Node, &'a Port, &'a Node, &'a Port)> {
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
