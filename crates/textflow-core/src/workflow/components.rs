//! A component owns a set of real graph nodes, never an executable proxy.
//! Its boundary is derived from real sockets. Collapse is local to the editor.
//! Copies carry a pinned revision and independent configs, with no recursion.
mod library;
use super::{ConnectionRoute, Edge, Node, Position, Workflow};
use crate::model::Workspace;
use anyhow::{Context, Result, ensure};
pub use library::{
    ComponentField, ComponentPackage, ComponentRelease, LibraryLink, PublishedComponent,
    VersionChange,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Component {
    pub id: String,
    pub title: String,
    pub revision: u32,
    pub nodes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<ComponentField>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Socket {
    pub node: String,
    pub port: String,
    pub kind: String,
    pub label: String,
    pub input: bool,
    pub connections: usize,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Fragment {
    pub format: u32,
    pub title: String,
    pub revision: u32,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub sockets: Vec<Socket>,
}
#[derive(Clone, Copy)]
pub struct Recipe {
    pub key: &'static str,
    pub title: &'static str,
    /// Additional wires (producer, outlet, consumer, inlet) for multi-input steps.
    pub links: &'static [(usize, &'static str, usize, &'static str)],
    /// Each consumer follows its primary predecessor (used for layout).
    pub steps: &'static [(&'static str, usize, &'static str, &'static str)],
}
pub const RECIPES: &[Recipe] = &[
    Recipe {
        key: "frequencies",
        links: &[],
        title: "词频、词云与排行",
        steps: &[
            ("corpus_input", 0, "", ""),
            ("tokenize", 0, "corpus", "corpus_in"),
            ("frequency_statistics", 1, "token_corpus", "token_corpus_in"),
            ("map_terms", 2, "frequency_table", "table_in"),
            ("word_cloud", 3, "weighted_terms", "terms_in"),
            ("ranking_chart", 3, "weighted_terms", "terms_in"),
        ],
    },
    Recipe {
        key: "groups",
        links: &[(3, "term_space", 6, "left_table_in")],
        title: "文档聚类与评估",
        steps: &[
            ("corpus_input", 0, "", ""),
            ("tokenize", 0, "corpus", "corpus_in"),
            (
                "term_document_analysis",
                1,
                "token_corpus",
                "token_corpus_in",
            ),
            ("term_matrix", 2, "term_document_table", "table_in"),
            ("matrix_clusters", 3, "term_space", "table_in"),
            ("matrix_projection", 3, "term_space", "table_in"),
            ("matrix_evaluation", 4, "matrix_members", "right_table_in"),
            ("group_summary", 4, "matrix_members", "table_in"),
        ],
    },
    Recipe {
        key: "graph",
        links: &[(3, "graph_edge_table", 4, "graph_edge_table_in")],
        title: "共现网络与社区",
        steps: &[
            ("corpus_input", 0, "", ""),
            ("tokenize", 0, "corpus", "corpus_in"),
            (
                "cooccurrence_analysis",
                1,
                "token_corpus",
                "token_corpus_in",
            ),
            (
                "build_network",
                2,
                "cooccurrence_table",
                "cooccurrence_table_in",
            ),
            (
                "community_detection",
                3,
                "graph_node_table",
                "graph_node_table_in",
            ),
        ],
    },
    Recipe {
        key: "topic_timeline",
        title: "主题年度构成",
        links: &[],
        steps: &[
            ("corpus_input", 0, "", ""),
            ("tokenize", 0, "corpus", "corpus_in"),
            ("topic_modeling", 1, "token_corpus", "token_corpus_in"),
            ("aggregate_rows", 2, "document_topic_table", "table_in"),
            ("derive_column", 3, "grouped_rows", "table_in"),
            ("standardize_values", 4, "derived_rows", "table_in"),
            ("trend_chart", 5, "standardized_rows", "table_in"),
            ("trend_chart", 4, "derived_rows", "table_in"),
        ],
    },
    Recipe {
        key: "table",
        links: &[],
        title: "外部表格作图",
        steps: &[
            ("table_input", 0, "", ""),
            ("map_terms", 0, "source_rows", "table_in"),
            ("word_cloud", 1, "weighted_terms", "terms_in"),
            ("ranking_chart", 1, "weighted_terms", "terms_in"),
        ],
    },
    Recipe {
        key: "prepare",
        title: "清洗、规范化与分词",
        links: &[],
        steps: &[
            ("corpus_input", 0, "", ""),
            ("clean_text", 0, "corpus", "corpus_in"),
            ("normalize_text", 1, "clean_corpus", "corpus_in"),
            ("tokenize", 2, "normalized_corpus", "corpus_in"),
            ("filter_terms", 3, "token_corpus", "token_corpus_in"),
        ],
    },
    Recipe {
        key: "partition",
        title: "切分语料并分别统计词频",
        links: &[],
        steps: &[
            ("corpus_input", 0, "", ""),
            ("split_corpus", 0, "corpus", "corpus_in"),
            (
                "select_partition",
                1,
                "split_assignment_table",
                "assignment_in",
            ),
            ("tokenize", 2, "selected_corpus", "corpus_in"),
            ("frequency_statistics", 3, "token_corpus", "token_corpus_in"),
            (
                "select_partition",
                1,
                "split_assignment_table",
                "assignment_in",
            ),
            ("tokenize", 5, "selected_corpus", "corpus_in"),
            ("frequency_statistics", 6, "token_corpus", "token_corpus_in"),
        ],
    },
    Recipe {
        key: "rules",
        title: "词表规则与词频",
        links: &[
            (3, "dictionary_set", 4, "dictionary_set_in"),
            (3, "dictionary_set", 6, "dictionary_set_in"),
        ],
        steps: &[
            ("corpus_input", 0, "", ""),
            ("dictionary_input", 0, "", ""),
            (
                "select_dictionary_tables",
                1,
                "dictionary_set",
                "dictionary_set_in",
            ),
            (
                "overlay_dictionary_rules",
                2,
                "dictionary_set",
                "dictionary_set_in",
            ),
            ("normalize_text", 0, "corpus", "corpus_in"),
            ("tokenize", 4, "normalized_corpus", "corpus_in"),
            (
                "apply_dictionary_rules",
                5,
                "token_corpus",
                "token_corpus_in",
            ),
            ("frequency_statistics", 6, "token_corpus", "token_corpus_in"),
        ],
    },
    Recipe {
        key: "correlations",
        links: &[],
        title: "词频指标的秩相关",
        steps: &[
            ("corpus_input", 0, "", ""),
            ("tokenize", 0, "corpus", "corpus_in"),
            ("frequency_statistics", 1, "token_corpus", "token_corpus_in"),
            ("correlate_columns", 2, "frequency_table", "table_in"),
            ("heatmap_chart", 3, "correlation_table", "table_in"),
        ],
    },
];

impl Workflow {
    /// Malformed/overlapping metadata must never make a node disappear.
    pub fn components(&self) -> Vec<Component> {
        let Some(Value::Array(raw)) = self.meta.get("components") else {
            return vec![];
        };
        let known: HashSet<_> = self.nodes.iter().map(|n| n.node_id.as_str()).collect();
        let mut keys = HashSet::new();
        let mut members = HashSet::new();
        raw.iter()
            .filter_map(|item| {
                let group: Component = serde_json::from_value(item.clone()).ok()?;
                if group.id.is_empty()
                    || !keys.insert(group.id.clone())
                    || group.nodes.len() < 2
                    || group.revision == 0
                    || group.nodes.iter().collect::<HashSet<_>>().len() != group.nodes.len()
                    || group
                        .nodes
                        .iter()
                        .any(|id| !known.contains(id.as_str()) || members.contains(id))
                {
                    return None;
                }
                members.extend(group.nodes.iter().cloned());
                Some(group)
            })
            .collect()
    }
    fn store_components(&mut self, groups: Vec<Component>) {
        if groups.is_empty() {
            self.meta.remove("components");
        } else {
            self.meta.insert("components".into(), json!(groups));
        }
    }
    pub(super) fn forget_member(&mut self, id: &str) {
        if !self.meta.contains_key("components") {
            return;
        }
        let mut groups = self.components();
        for g in &mut groups {
            if g.nodes.iter().any(|m| m == id) {
                g.nodes.retain(|m| m != id);
                g.controls.retain(|p| p.node != id);
                g.library = None;
                g.revision = g.revision.saturating_add(1);
            }
        }
        groups.retain(|g| g.nodes.len() >= 2);
        self.store_components(groups);
    }
    pub fn ungroup(&mut self, id: &str) -> Result<()> {
        let mut groups = self.components();
        let i = groups
            .iter()
            .position(|g| g.id == id)
            .context("该组合已更改")?;
        groups.remove(i);
        self.store_components(groups);
        Ok(())
    }
    pub fn group(&mut self, title: &str, selected: &[String]) -> Result<Component> {
        let title = title.trim();
        ensure!(
            (1..=40).contains(&title.chars().count()),
            "请填写 1 至 40 个字的组合名称"
        );
        let mut groups = self.components();
        let wanted: HashSet<_> = selected.iter().map(String::as_str).collect();
        ensure!(wanted.len() >= 2, "请用 Ctrl 点选至少两个不同节点");
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| wanted.contains(n.node_id.as_str()))
            .map(|n| n.node_id.clone())
            .collect();
        ensure!(nodes.len() == wanted.len(), "选区含已删除节点");
        ensure!(
            !groups
                .iter()
                .flat_map(|g| &g.nodes)
                .any(|id| wanted.contains(id.as_str())),
            "节点已在组合中。请先解除原组合，避免重复归属。"
        );
        // A path that leaves the component and comes back would draw a cycle on
        // the collapsed canvas even if the expanded graph itself is acyclic.
        let mut frontier: Vec<_> = self
            .edges
            .iter()
            .filter(|e| {
                wanted.contains(e.from_node.as_str()) && !wanted.contains(e.to_node.as_str())
            })
            .map(|e| e.to_node.as_str())
            .collect();
        let mut visited = HashSet::new();
        while let Some(member) = frontier.pop() {
            ensure!(
                !wanted.contains(member),
                "选区跳过了中间步骤。请把沿途节点一起选中。"
            );
            if visited.insert(member) {
                frontier.extend(
                    self.edges
                        .iter()
                        .filter(|e| e.from_node == member)
                        .map(|e| e.to_node.as_str()),
                );
            }
        }
        let id = (1..)
            .map(|n| format!("component-{n}"))
            .find(|s| groups.iter().all(|g| &g.id != s))
            .unwrap();
        let group = Component {
            id,
            title: title.to_owned(),
            revision: 1,
            nodes,
            based_on: None,
            library: None,
            controls: vec![],
        };
        groups.push(group.clone());
        self.store_components(groups);
        Ok(group)
    }
    pub fn revise_component(&mut self, id: &str, title: &str) -> Result<Component> {
        let title = title.trim();
        ensure!(
            (1..=40).contains(&title.chars().count()),
            "请填写 1 至 40 个字的组合名称"
        );
        let mut groups = self.components();
        let item = groups
            .iter_mut()
            .find(|g| g.id == id)
            .context("此组合已解除")?;
        item.based_on = Some(crate::native::snapshot_digest(&serde_json::to_value(
            self.fragment(item)?,
        )?)?);
        item.revision = item.revision.checked_add(1).context("版本号已达上限")?;
        item.title = title.to_owned();
        let revision = item.clone();
        self.store_components(groups);
        Ok(revision)
    }

    pub fn fragment(&self, group: &Component) -> Result<Fragment> {
        let members: HashSet<_> = group.nodes.iter().map(String::as_str).collect();
        let mut edges = vec![];
        let mut inner = HashSet::new();
        let mut external = BTreeMap::new();
        for e in &self.edges {
            let a = members.contains(e.from_node.as_str());
            let b = members.contains(e.to_node.as_str());
            let from = (&e.from_node, &e.from_port, false);
            let to = (&e.to_node, &e.to_port, true);
            if a && b {
                inner.insert(from);
                inner.insert(to);
                edges.push(e.clone());
            } else if a || b {
                *external.entry(if a { from } else { to }).or_insert(0) += 1;
            }
        }
        let mut sockets = vec![];
        let mut nodes = vec![];
        for n in self
            .nodes
            .iter()
            .filter(|n| members.contains(n.node_id.as_str()))
        {
            for (ports, input) in [(&n.inputs, true), (&n.outputs, false)] {
                for port in ports {
                    let key = (&n.node_id, &port.port_id, input);
                    let connections = external.get(&key).copied().unwrap_or_default();
                    if connections == 0 && inner.contains(&key) {
                        continue;
                    }
                    sockets.push(Socket {
                        node: n.node_id.clone(),
                        port: port.port_id.clone(),
                        kind: port.port_type.clone(),
                        label: format!("{} · {}", n.label, port.label),
                        input,
                        connections,
                    });
                }
            }
            nodes.push(n.clone());
        }
        ensure!(members.len() == nodes.len(), "组合中有节点不存在");
        Ok(Fragment {
            format: 1,
            title: group.title.clone(),
            revision: group.revision,
            nodes,
            edges,
            sockets,
        })
    }

    /// Instantiate from a template or a fragment. No mutation is visible until
    /// every old id, port and plugin registration has been checked.
    pub fn insert_fragment(
        &self,
        ws: &Workspace,
        f: &Fragment,
        at: Position,
    ) -> Result<(Self, Component)> {
        let (next, group, _) = self.place_fragment(ws, f, at)?;
        Ok((next, group))
    }
    fn place_fragment(
        &self,
        ws: &Workspace,
        f: &Fragment,
        at: Position,
    ) -> Result<(Self, Component, BTreeMap<String, String>)> {
        ensure!(f.format == 1 && f.revision > 0, "不支持此组合版本");
        ensure!(
            (2..=600).contains(&f.nodes.len()) && f.edges.len() <= 8192,
            "组合应包含 2 至 600 个节点，最多 8192 条连线"
        );
        let min = |axis: fn(&Node) -> f32| f.nodes.iter().map(axis).fold(f32::INFINITY, f32::min);
        let (x, y) = (min(|n| n.position.x), min(|n| n.position.y));
        let mut next = self.clone();
        let mut shared = HashSet::new();
        let mut ids = HashMap::new();
        let mut selected = vec![];
        for n in &f.nodes {
            let def = ws
                .definition(&n.node_type)
                .with_context(|| format!("缺少「{}」的节点定义或已核准插件", n.label))?;
            let pos = Position {
                x: at.x + n.position.x - x,
                y: at.y + n.position.y - y,
            };
            ensure!(
                pos.x.is_finite() && pos.y.is_finite() && n.config.is_object(),
                "节点位置或配置无效"
            );
            let compatible = |actual: &[super::Port], expected: &[super::Port]| {
                actual.len() == expected.len()
                    && actual
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.port_id == b.port_id && a.port_type == b.port_type)
            };
            ensure!(
                compatible(&def.inputs, &n.inputs) && compatible(&def.outputs, &n.outputs),
                "「{}」的端口声明已变化，请更新组合",
                n.label
            );
            if matches!(n.node_type.as_str(), "corpus_input" | "dictionary_input") {
                ensure!(shared.insert(n.node_type.clone()), "组合中的输入重复");
                let mut roots = self
                    .nodes
                    .iter()
                    .filter(|r| r.node_type == n.node_type && !r.bypassed());
                if let Some(root) = roots.next() {
                    ensure!(
                        roots.next().is_none() && root.config == n.config && !n.bypassed(),
                        "「{}」与当前流程的数据范围或开关不同。请单独选择下游节点进行组合，再明确连接到所需输入。",
                        n.label
                    );
                    ensure!(
                        ids.insert(n.node_id.as_str(), root.node_id.clone())
                            .is_none(),
                        "组合内节点编号重复"
                    );
                    continue;
                }
            }
            let id = next.add(def, pos);
            ensure!(
                ids.insert(n.node_id.as_str(), id.clone()).is_none(),
                "组件内节点编号重复"
            );
            selected.push(id.clone());
            let new = next.node_mut(&id).unwrap();
            new.config = n.config.clone();
            new.label = n.label.clone();
            new.ui_state = n.ui_state.clone();
        }
        for id in &selected {
            crate::views::PanelSlot::remap(next.node_mut(id).context("缺少刚复制的节点")?, &ids)?;
        }
        for edge in &f.edges {
            let resolve = |id: &str| ids.get(id).cloned().context("组合内部连线引用了外部节点");
            next.connect(
                &resolve(&edge.from_node)?,
                &edge.from_port,
                &resolve(&edge.to_node)?,
                &edge.to_port,
                &ws.port_compatibility,
            )?;
        }
        ensure!(
            selected.len() >= 2,
            "已复用相同的语料或词典输入，剩余步骤不足两个。请单独复制所需节点。"
        );
        let mut group = next.group(&f.title, &selected)?;
        group.revision = f.revision;
        group.based_on = Some(crate::native::snapshot_digest(&serde_json::to_value(f)?)?);
        let mut groups = next.components();
        *groups.last_mut().unwrap() = group.clone();
        next.store_components(groups);
        Ok((
            next,
            group,
            ids.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        ))
    }
}

impl Workflow {
    /// Duplicating here (unlike importing from another project) preserves
    /// incoming boundary edges. Do not feed old consumers a second result.
    pub fn duplicate_component(
        &self,
        ws: &Workspace,
        group: &Component,
        at: Position,
    ) -> Result<(Self, Component)> {
        let f = self.fragment(group)?;
        let (mut g, mut copy, ids) = self.place_fragment(ws, &f, at)?;
        copy.controls = group
            .controls
            .iter()
            .filter_map(|field| field.remap(&ids))
            .collect();
        copy.library = group.library.clone();
        if let Some(link) = &mut copy.library {
            for local in link.nodes.values_mut() {
                if let Some(new) = ids.get(local) {
                    local.clone_from(new);
                }
            }
        }
        g.replace_component(&copy)?;
        for edge in &self.edges {
            if let Some(id) = ids.get(&edge.to_node)
                && !group.nodes.contains(&edge.from_node)
            {
                g.connect(
                    &edge.from_node,
                    &edge.from_port,
                    id,
                    &edge.to_port,
                    &ws.port_compatibility,
                )?;
                if let Some(e) = g.edges.last_mut() {
                    e.extra
                        .insert("binding_reason".into(), json!("复制组合时沿用原输入"));
                }
            }
        }
        Ok((g, copy))
    }
    /// A timeline describes one fitted model. Combining unrelated topic IDs
    /// or silently fitting again would make cross-year comparisons misleading.
    pub fn timeline_source(&self, selected: &str) -> Result<Option<&Node>> {
        let mut sources = self
            .nodes
            .iter()
            .filter(|n| !n.bypassed() && n.node_type == "topic_modeling");
        if let Some(node) = sources.clone().find(|n| n.node_id == selected) {
            return Ok(Some(node));
        }
        let source = sources.next();
        ensure!(
            sources.next().is_none(),
            "有多个主题模型。请先在画布上选中要沿用的主题模型，再按 Ctrl+G 插入「主题年度构成」"
        );
        Ok(source)
    }

    pub fn insert_recipe(
        &self,
        ws: &Workspace,
        recipe: &Recipe,
        at: Position,
    ) -> Result<(Self, Component)> {
        self.insert_recipe_from(ws, recipe, at, "")
    }

    pub fn insert_recipe_from(
        &self,
        ws: &Workspace,
        recipe: &Recipe,
        at: Position,
        selected: &str,
    ) -> Result<(Self, Component)> {
        let mut g = self.clone();
        let mut order = vec![];
        let mut created = Vec::new();
        let mut positions = BTreeMap::<usize, usize>::new();
        let text = recipe.steps[0].0 == "corpus_input";
        let has_tokens = recipe.steps.get(1).is_some_and(|s| s.0 == "tokenize")
            && self
                .nodes
                .iter()
                .any(|n| !n.bypassed() && n.node_type == "tokenize");
        let has_source = text
            && self
                .nodes
                .iter()
                .any(|n| !n.bypassed() && n.node_type == "corpus_input");
        // A recipe with independent roots must keep its own text path.
        // Reuse only the explicit project roots, with their current settings.
        let multiple_roots = recipe.steps.iter().skip(1).any(|s| s.2.is_empty());
        let topic = if recipe.key == "topic_timeline" {
            self.timeline_source(selected)?
        } else {
            None
        };
        let skip = if topic.is_some() {
            3
        } else if multiple_roots {
            0
        } else if has_tokens {
            2
        } else if has_source {
            1
        } else {
            0
        };
        let mut depths = vec![0usize; recipe.steps.len()];
        for (i, &(kind, predecessor, out, input)) in recipe.steps.iter().enumerate() {
            if i < skip {
                order.push(String::new());
                continue;
            }
            if multiple_roots
                && out.is_empty()
                && matches!(kind, "corpus_input" | "dictionary_input")
            {
                let mut roots = self
                    .nodes
                    .iter()
                    .filter(|n| !n.bypassed() && n.node_type == kind);
                if let Some(root) = roots.next() {
                    ensure!(roots.next().is_none(), "请先核对重复的项目语料或词表输入");
                    order.push(root.node_id.clone());
                    continue;
                }
            }
            let col = if i == skip || out.is_empty() {
                0
            } else {
                let mut depth = depths[predecessor];
                for &(src, _, dst, _) in recipe.links {
                    if dst == i && src < i {
                        depth = depth.max(depths[src]);
                    }
                }
                depth + 1
            };
            depths[i] = col;
            let row = positions.entry(col).or_insert(0);
            let pos = Position {
                x: at.x + col as f32 * 420.,
                y: at.y + *row as f32 * 300.,
            };
            *row += 1;
            let def = ws
                .definition(kind)
                .with_context(|| format!("缺少节点 {kind}"))?;
            let id = g.add_for_corpus(def, pos, &ws.corpus);
            if recipe.key == "correlations" {
                let cfg = &mut g.node_mut(&id).context("找不到相关分析步骤")?.config;
                if kind == "correlate_columns" {
                    cfg["numeric_columns"] = "tf,df,word_length,avg_per_doc".into();
                    cfg["correlation_method"] = "spearman".into();
                } else if kind == "heatmap_chart" {
                    crate::views::bind_correlation_heatmap(cfg);
                    cfg["view_title"] = "词频指标的秩相关".into();
                }
            }
            if recipe.key == "topic_timeline" {
                let node = g.node_mut(&id).unwrap();
                let cfg = &mut node.config;
                match kind {
                    "aggregate_rows" => {
                        cfg["group_by"] = "year,topic_id,topic_label".into();
                        cfg["value_field"] = "doc_id".into();
                        cfg["aggregation"] = "distinct".into();
                        cfg["new_field"] = "documents".into();
                        node.label = "各年各主题去重篇数".into();
                    }
                    "derive_column" => {
                        node.label = "合并主题编号和名称".into();
                        cfg["field"] = "topic_id".into();
                        cfg["other_field"] = "topic_label".into();
                        cfg["calculation"] = "concat".into();
                        cfg["concat_separator"] = " · ".into();
                        cfg["new_field"] = "topic".into();
                    }
                    "standardize_values" => {
                        cfg["group_by"] = "year".into();
                        cfg["value_field"] = "documents".into();
                        cfg["scale_method"] = "share".into();
                        cfg["new_field"] = "share".into();
                        node.label = "占当年入组篇数的比例".into();
                    }
                    "trend_chart" => {
                        let share = out == "standardized_rows";
                        cfg["series_field"] = "topic".into();
                        cfg["year_field"] = "year".into();
                        cfg["measure_field"] = if share { "share" } else { "documents" }.into();
                        cfg["gap_policy"] = "observed_zero".into();
                        cfg["plot_mode"] = "stacked".into();
                        cfg["x_caption"] = "年份".into();
                        cfg["y_caption"] = if share {
                            "占当年入组文档的比例"
                        } else {
                            "入组文档（篇）"
                        }
                        .into();
                        if share {
                            cfg["y_range"] = "0..1".into();
                        }
                        node.label = if share {
                            "各主题当年占比"
                        } else {
                            "各主题年度篇数"
                        }
                        .into();
                        cfg["view_title"] = node.label.clone().into();
                    }
                    _ => {}
                }
            }
            if recipe.key == "groups" && kind == "term_matrix" {
                g.node_mut(&id).unwrap().config["order_field"] = "document_order".into();
            }
            if recipe.key == "partition" && i >= 2 {
                let (name, title) = if i < 5 {
                    ("train", "训练集")
                } else {
                    ("test", "测试集")
                };
                let n = g.node_mut(&id).unwrap();
                n.label = format!("{title} · {}", n.label);
                if kind == "select_partition" {
                    n.config["labels_text"] = name.into();
                }
            }
            if i > skip && !out.is_empty() {
                let parent = &order[predecessor];
                g.connect(parent, out, &id, input, &ws.port_compatibility)?;
            }
            created.push(id.clone());
            order.push(id);
        }
        for &(from, out, to, input) in recipe.links {
            g.connect(&order[from], out, &order[to], input, &ws.port_compatibility)?;
        }
        if let Some(node) = topic {
            let (_, _, out, input) = recipe.steps[skip];
            g.connect(
                &node.node_id,
                out,
                &created[0],
                input,
                &ws.port_compatibility,
            )?;
        } else if skip > 0 {
            let addition: Vec<_> = g
                .wiring(ws)
                .automatic
                .into_iter()
                .filter(|e| e.to_node == created[0])
                .collect();
            if !addition.is_empty() {
                g = g.with_wires(ws, &addition)?;
            }
        }
        let group = g.group(recipe.title, &created)?;
        Ok((g, group))
    }

    /// Keep the instance id and user labels. Port selection is conservative:
    /// an exact id is preferred, otherwise there must be one compatible socket.
    /// The original and its links survive any failure, including a stale picker.
    pub fn replace_node(&self, ws: &Workspace, id: &str, kind: &str) -> Result<Self> {
        let old = self.node(id).context("要替换的节点已删除")?;
        ensure!(
            old.node_type != kind && !old.bypassed(),
            "请启用节点并选择另一种类型"
        );
        let def = ws.definition(kind).context("新节点不可用")?;
        let mut g = self.clone();
        let new_id = g.add_for_corpus(def, old.position, &ws.corpus);
        let mut node = g.nodes.pop().unwrap();
        debug_assert_eq!(new_id, node.node_id);
        node.node_id = id.to_owned();
        if ws
            .definition(&old.node_type)
            .is_some_and(|d| d.title != old.label)
        {
            node.label = old.label.clone();
        }
        *g.node_mut(id).unwrap() = node;
        g.edges.retain(|e| e.from_node != id && e.to_node != id);
        let mut edges = self.edges.clone();
        for edge in &mut edges {
            if edge.to_node != id && edge.from_node != id {
                continue;
            }
            let source = g.node(&edge.from_node).context("来源已更改")?;
            let target = g.node(&edge.to_node).context("下游已更改")?;
            let mut candidates = vec![];
            for output in &source.outputs {
                if source.node_id != id && output.port_id != edge.from_port {
                    continue;
                }
                for input in &target.inputs {
                    if target.node_id != id && input.port_id != edge.to_port {
                        continue;
                    }
                    if matches!(
                        g.connection_route(ws, source, output, target, input),
                        Ok(ConnectionRoute::Direct)
                    ) {
                        candidates.push((output.port_id.clone(), input.port_id.clone()));
                    }
                }
            }
            let selected = candidates
                .iter()
                .find(|(a, b)| a == &edge.from_port && b == &edge.to_port)
                .or_else(|| {
                    if candidates.len() == 1 {
                        candidates.first()
                    } else {
                        None
                    }
                })
                .with_context(|| {
                    format!(
                        "「{}」到「{}」没有唯一的兼容端口。请先手动调整连线。",
                        source.label, target.label
                    )
                })?;
            (edge.from_port, edge.to_port) = selected.clone();
            edge.extra
                .insert("binding_reason".into(), json!("替换节点时核对并保留的连接"));
            g.edges.push(edge.clone());
        }
        g.edges = edges;
        // A valid workflow may not be broken by switching only one member.
        if crate::inspect_workflow(self).is_ok() {
            crate::inspect_workflow(&g).map_err(|issue| anyhow::anyhow!(issue.message))?;
        }
        Ok(g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{CatalogEntry, Compatibility};
    #[derive(Deserialize)]
    struct Catalog {
        node_definitions: Vec<CatalogEntry>,
        port_compatibility: Compatibility,
    }
    fn workspace() -> Result<Workspace> {
        let mut value: Value = serde_json::from_slice(crate::native_index::BUNDLED)?;
        crate::native_index::register_nodes(&mut value)?;
        let c: Catalog = serde_json::from_value(value)?;
        let ws = Workspace {
            node_definitions: c.node_definitions.into(),
            port_compatibility: c.port_compatibility,
            ..Default::default()
        };
        Ok(ws)
    }
    #[test]
    fn recipe_expansion_and_versioned_instances_keep_real_ids() -> Result<()> {
        let ws = workspace()?;
        for recipe in RECIPES {
            let (mut g, group) =
                Workflow::default().insert_recipe(&ws, recipe, Position::default())?;
            assert_eq!(group.nodes.len(), g.nodes.len());
            assert_eq!(g.components(), vec![group.clone()]);
            let f: Fragment = serde_json::from_value(serde_json::to_value(g.fragment(&group)?)?)?;
            if recipe.key != "table" {
                crate::inspect_workflow(&g).unwrap_or_else(|e| panic!("{} {e:?}", recipe.key));
            }
            let (derived, copy) = g.insert_fragment(&ws, &f, Position { x: 0., y: 300. })?;
            assert!(copy.nodes.iter().all(|n| !group.nodes.contains(n)));
            assert!(copy.based_on.is_some());
            assert_eq!(derived.edges.len(), g.edges.len() * 2);
            if recipe.key != "table" {
                assert_eq!(
                    derived
                        .nodes
                        .iter()
                        .filter(|n| n.node_type == "corpus_input")
                        .count(),
                    1
                );
                crate::inspect_workflow(&derived)
                    .unwrap_or_else(|e| panic!("duplicate {} {e:?}", recipe.key));
            }
            let updated = g.revise_component(&group.id, "定稿")?;
            assert_eq!(updated.revision, 2);
            assert_eq!(updated.based_on, copy.based_on);
            let (nodes, edges) = (g.nodes.clone(), g.edges.clone());
            g.ungroup(&group.id)?;
            assert_eq!((g.nodes, g.edges), (nodes, edges));
        }
        Ok(())
    }
    #[test]
    fn explicit_selection_cannot_create_a_folded_cycle_or_hide_failed_replacement() -> Result<()> {
        let ws = workspace()?;
        let (mut g, group) =
            Workflow::default().insert_recipe(&ws, &RECIPES[0], Position::default())?;
        let broken = g.replace_node(&ws, &group.nodes[1], "ranking_chart");
        assert!(broken.is_err());
        let id = &group.nodes[4];
        let replaced = g.replace_node(&ws, id, "ranking_chart")?;
        assert_eq!(replaced.node(id).unwrap().node_type, "ranking_chart");
        assert_eq!(replaced.edges.len(), g.edges.len());
        assert_eq!(g.node(id).unwrap().node_type, "word_cloud");
        g.ungroup(&group.id)?;
        assert!(
            g.group("跨步", &[group.nodes[0].clone(), group.nodes[2].clone()])
                .is_err()
        );
        let leaf = g.group("出图", &group.nodes[3..])?;
        let (both, copy) = g.duplicate_component(&ws, &leaf, Position::default())?;
        assert!(
            both.edges
                .iter()
                .any(|e| e.from_node == group.nodes[2] && e.to_node == copy.nodes[0])
        );
        assert!(crate::inspect_workflow(&both).is_ok());
        g.ungroup(&leaf.id)?;
        let batch = g.group("文本", &group.nodes[..2])?;
        g.remove(&batch.nodes[0]);
        assert!(g.components().is_empty());
        Ok(())
    }
}
