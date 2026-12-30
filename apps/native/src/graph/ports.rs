//! Socket placement is derived from the saved workflow, not from the catalog.
//! A pending connection is transient. All graph edits go through the same
//! validation and undo command as the menu, including optional adapters.
use super::*;
use std::collections::HashMap;
use workflow::Port;

/// The tangent at the middle of a symmetric cubic is proportional to
/// (gap - arm, dy). Only backward links need extra room to turn around.
pub(super) fn arm(gap: f32, zoom: f32) -> f32 {
    let min = if gap <= 0. { 34. * zoom } else { 0. };
    (gap.abs() * 0.48).clamp(min, 154. * zoom)
}

pub(super) fn side(node: &Node, output: bool) -> &[Port] {
    if output { &node.outputs } else { &node.inputs }
}
pub(super) fn offset(index: usize) -> f32 {
    65. + ROW * index as f32
}
pub(super) fn anchor(node: &Node, output: bool, id: &str) -> Option<f32> {
    side(node, output)
        .iter()
        .position(|p| p.port_id == id)
        .map(offset)
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub(super) struct Socket {
    pub node: String,
    pub id: String,
    pub output: bool,
}
impl Socket {
    pub fn new(node: &Node, port: &Port, output: bool) -> Self {
        Self {
            node: node.node_id.clone(),
            id: port.port_id.clone(),
            output,
        }
    }
    fn find<'a>(&self, g: &'a Workflow) -> Option<(&'a Node, &'a Port)> {
        let node = g.node(&self.node)?;
        let port = side(node, self.output)
            .iter()
            .find(|p| p.port_id == self.id)?;
        Some((node, port))
    }
    fn ordered<'a>(&'a self, other: &'a Self) -> Option<(&'a Self, &'a Self)> {
        match (self.output, other.output) {
            (true, false) => Some((self, other)),
            (false, true) => Some((other, self)),
            _ => None,
        }
    }
    pub fn name(&self, g: &Workflow) -> String {
        self.find(g)
            .map_or_else(|| self.id.clone(), |(_, p)| title(p).to_owned())
    }
}
pub(super) fn title(p: &Port) -> &str {
    if p.label.trim().is_empty() {
        &p.port_id
    } else {
        &p.label
    }
}

/// Only reviewed public type names can appear in the assistant. Keep the
/// actual wire type in the hover hint for plugin authors and older projects.
pub(super) fn type_label(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "TokenCorpus" => "切词结果",
        "FilteredTokenCorpus" => "用于分析的词项",
        "DictionarySet" => "词表集合",
        "AuditTable" => "规则审计表",
        "CorpusTable" => "语料表",
        "CleanCorpus" => "清洗后的语料",
        "NormalizedCorpus" => "标准化后的语料",
        "AnyTable" => "通用表格",
        "CooccurrenceTable" => "词对共现表",
        "GraphNodeTable" => "网络节点表",
        "GraphEdgeTable" => "网络边表",
        "GraphMetricTable" => "网络指标表",
        "DocumentClusterTable" => "文档聚类表",
        "CommunityTable" => "社区划分表",
        "FeatureTermTable" => "特征词表",
        "FrequencyTable" => "词频表",
        "KeywordTable" => "关键词表",
        "DocumentKeywords" => "逐篇关键词表",
        "ProjectKeywords" => "项目关键词表",
        "InstitutionKeywordTable" => "机构关键词表",
        "KeywordClusterTable" => "关键词聚类表",
        "InstitutionTopicTable" => "机构主题表",
        "LinkPredictionTable" => "链接预测表",
        "MainPathTable" => "主路径表",
        "MetadataAuditTable" => "元数据审计表",
        "ExportArtifact" => "已导出的文件",
        "AnyAnalysisResult" => "分析结果",
        "AnyRenderable" => "可绘图的结果",
        "TechnologyIndicatorTable" => "技术指标表",
        "TechnologyClassificationTable" => "技术分类表",
        "TermYearTable" => "词项年份表",
        "TermDocumentTable" => "词项文档表",
        "SemanticTable" => "语义分析结果表",
        "SemanticSearch" => "语义检索结果",
        "SemanticVectors" => "文本向量",
        _ => return None,
    })
}

pub(super) struct Wire {
    pub start: Socket,
    pub cursor: Point<Pixels>,
    /// Computed once per first click. Recheck on commit in case of a stale event.
    pub targets: HashMap<Socket, bool>,
}
impl Wire {
    fn begin(g: &Workflow, ws: &Workspace, start: Socket, cursor: Point<Pixels>) -> Option<Self> {
        let (node, port) = start.find(g)?;
        let mut targets = HashMap::new();
        for other in &g.nodes {
            for peer in side(other, !start.output) {
                let possible = if start.output {
                    commands::route(g, ws, node, port, other, peer)
                } else {
                    commands::route(g, ws, other, peer, node, port)
                };
                if let Some(adapter) = possible {
                    targets.insert(Socket::new(other, peer, !start.output), adapter);
                }
            }
        }
        Some(Self {
            start,
            cursor,
            targets,
        })
    }
    pub fn prompt(&self, g: &Workflow, compact: bool) -> String {
        let side = if self.start.output {
            "输入"
        } else {
            "输出"
        };
        let n = self.targets.len();
        let name = clip(&self.start.name(g), if compact { 6 } else { 12 });
        if n == 0 {
            format!("{name} · 暂无可接{side} · Esc 取消")
        } else if compact {
            format!("{name} → 选择{side} ({n}) · Esc 取消")
        } else {
            let extra = if self.targets.values().any(|adapter| *adapter) {
                " · 橙色需补切词"
            } else {
                ""
            };
            format!("已选「{name}」 · 点高亮{side}完成连接 ({n}){extra} · Esc 取消")
        }
    }
}

impl Studio {
    pub(super) fn pick_socket(
        &mut self,
        socket: Socket,
        cursor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() || self.graph.saving || self.orb_picking() {
            return;
        }
        w.focus(&self.focus, cx);
        self.graph.release(true);
        cx.notify();
        if let Some(wire) = self.graph.wire.take() {
            if socket == wire.start {
                self.notice.clear();
                return;
            }
            if let Some((src, dst)) = wire.start.ordered(&socket) {
                self.connect_ports(&src.node, &src.id, &dst.node, &dst.id, w, cx);
                if !wire.targets.contains_key(&socket) && self.editor.is_none() {
                    // Leave the first endpoint selected after a misclick.
                    self.graph.wire = Some(wire);
                }
                return;
            }
        }
        let Some(wire) = Wire::begin(&self.graph.draft, &self.ws, socket, cursor) else {
            self.notice.attention("节点或端口已更新，请重新选择");
            return;
        };
        self.graph.selected.clone_from(&wire.start.node);
        self.orb_yield_to_workbench(w, cx);
        self.graph.reveal_selected();
        if wire.targets.is_empty() {
            let occupied = !wire.start.output
                && self
                    .graph
                    .draft
                    .edges
                    .iter()
                    .any(|e| e.to_node == wire.start.node && e.to_port == wire.start.id)
                && wire.start.find(&self.graph.draft).is_some_and(|(_, p)| {
                    p.extra.get("allow_multiple") != Some(&Value::Bool(true))
                });
            self.notice.attention(if occupied {
                "该输入已有连接。要更换来源，请先在「节点连接」里断开。"
            } else {
                "没有可接的端口。可添加其他节点，或检查类型、已占用的输入和循环连接。"
            });
        } else {
            self.notice.clear();
        }
        self.graph.wire = Some(wire);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Graph, Node, Port, ROW, SY, Socket, WIDTH, Workflow, anchor, card_height, node_height,
        offset,
    };
    fn branch() -> Node {
        Node {
            node_id: "branch".into(),
            inputs: ["input", "second"]
                .map(|id| Port {
                    port_id: id.into(),
                    ..Default::default()
                })
                .into(),
            outputs: ["matched", "unmatched", "report", "counts", "detail"]
                .map(|id| Port {
                    port_id: id.into(),
                    ..Default::default()
                })
                .into(),
            ..Default::default()
        }
    }
    #[test]
    fn forward_arrows_never_double_back_between_close_columns() {
        for z in [0.09, 0.53, 1., 1.85] {
            for gap in [5., 420. * super::SX - WIDTH, 200., 2200.] {
                let gap = gap * z;
                let arm = super::arm(gap, z);
                assert!(arm > 0. && arm * 2. <= gap);
                assert!(super::arm(-gap, z) >= 34. * z);
            }
        }
    }
    #[test]
    fn positions_follow_port_ids_even_after_a_reorder() {
        let mut n = branch();
        assert_eq!(anchor(&n, false, "second"), Some(offset(1)));
        assert_eq!(anchor(&n, true, "second"), None);
        n.outputs.swap(0, 3);
        assert_eq!(anchor(&n, true, "matched"), Some(offset(3)));
        for (i, p) in n.outputs.iter().enumerate() {
            assert_eq!(anchor(&n, true, &p.port_id), Some(offset(i)));
            assert!(offset(i) - ROW / 2. > 50. && offset(i) + ROW / 2. < node_height(&n));
        }
    }
    #[test]
    fn clicking_either_way_produces_the_same_directed_edge() {
        let n = branch();
        let a = Socket::new(&n, &n.outputs[1], true);
        let b = Socket::new(&n, &n.inputs[0], false);
        assert_eq!(a.ordered(&b), b.ordered(&a));
        assert_eq!(b.ordered(&a), Some((&a, &b)));
        assert_eq!(a.ordered(&a), None);
    }
    #[test]
    fn tall_nodes_are_framed_and_a_new_card_can_fit_below() {
        let flow = Workflow {
            nodes: vec![branch()],
            ..Default::default()
        };
        let mut g = Graph::default();
        g.load(Some(&flow), true);
        g.layout(632., 411.);
        let c = g.fit_workflow();
        let n = &flow.nodes[0];
        let (x, y) = c.project(n.position);
        assert!(y > 46. && y + node_height(n) * c.z < g.height - g.bottom_inset());
        assert!(x >= 0. && x + WIDTH * c.z < g.width);
        g.camera = c;
        let pos = g.new_location(card_height(1, 5));
        assert!((pos.y - n.position.y) * SY > node_height(n));
        assert!(!g.dirty && g.draft == flow);
    }
}
