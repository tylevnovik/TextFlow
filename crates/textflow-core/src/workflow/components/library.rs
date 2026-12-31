//! A local copy is always executable on its own. Only an explicit action can
//! publish another version or apply it. Ports are checked on every insertion.
use super::*;
use crate::model::{field, string};
use crate::workflow::{CatalogEntry, Param, ParameterState, parameter_state};
use anyhow::bail;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct ComponentField {
    pub node: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentRelease {
    pub family: String,
    pub version: u32,
    pub fingerprint: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryLink {
    pub release: ComponentRelease,
    /// Stable paths from the shared definition to actual canvas node IDs.
    pub nodes: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentPackage {
    pub fragment: Fragment,
    pub controls: Vec<ComponentField>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PublishedComponent {
    pub release: ComponentRelease,
    pub created: String,
    pub package: ComponentPackage,
}

pub struct VersionChange {
    pub graph: Workflow,
    pub group: Component,
    pub differences: Vec<[String; 2]>,
}

impl ComponentField {
    pub(super) fn remap(&self, ids: &BTreeMap<String, String>) -> Option<Self> {
        Some(Self {
            node: ids.get(&self.node)?.clone(),
            key: self.key.clone(),
        })
    }
    fn eligible(n: &Node, p: &Param) -> bool {
        !n.bypassed()
            && !matches!(n.node_type.as_str(), "corpus_input" | "dictionary_input")
            && matches!(p.kind.as_str(), "boolean" | "enum" | "number")
            && !n.config[&p.param_id].is_array()
    }
    pub fn active(&self, graph: &Workflow, n: &Node, def: &CatalogEntry) -> bool {
        let grouped = def.kind == "institution_topic_analysis"
            && graph
                .edges
                .iter()
                .any(|e| e.to_node == n.node_id && e.to_port == "document_cluster_table_in");
        let args = def
            .params
            .iter()
            .map(|p| {
                (
                    p.param_id.as_str(),
                    string(n.config.get(&p.param_id).unwrap_or(&p.default_value)),
                )
            })
            .collect::<HashMap<_, _>>();
        parameter_state(&def.kind, &self.key, |k| {
            if grouped && k == "institution_topic_basis" {
                return "document_members";
            }
            args.get(k).map(String::as_str).unwrap_or("")
        }) == ParameterState::Shown
    }
    pub fn resolve<'a, 'b>(
        &self,
        g: &'a Workflow,
        ws: &'b Workspace,
    ) -> Result<(&'a Node, &'b CatalogEntry, &'b Param)> {
        let n = g.node(&self.node).context("组合中的参数所属节点已不存在")?;
        let d = ws
            .definition(&n.node_type)
            .context("找不到组合所需的节点定义")?;
        let p = d.parameter(&self.key).context("此版本缺少组合参数")?;
        ensure!(
            Self::eligible(n, p),
            "「{} · {}」已停用或不支持在组合中单独调整",
            n.label,
            p.label
        );
        Ok((n, d, p))
    }
}

impl ComponentPackage {
    pub fn digest(&self) -> Result<String> {
        crate::native::snapshot_digest(&serde_json::to_value(self)?)
    }
    pub(crate) fn check(&self) -> Result<()> {
        let f = &self.fragment;
        ensure!(
            f.format == 1
                && (2..=600).contains(&f.nodes.len())
                && f.edges.len() <= 8192
                && (1..=40).contains(&f.title.trim().chars().count()),
            "组合的版本、名称或规模无效"
        );
        let mut ids = HashSet::new();
        for n in &f.nodes {
            ensure!(
                !n.node_id.is_empty() && ids.insert(n.node_id.as_str()) && n.config.is_object(),
                "组合内节点不完整或重复"
            );
            // Library copies cannot grant another project access to a stored
            // table, a review snapshot, a selected corpus or a past run.
            if n.node_type == "table_input" {
                ensure!(
                    field(&n.config, "artifact_id").is_empty()
                        && field(&n.config, "table_text").trim().is_empty()
                        && field(&n.config, "history_rows").is_empty(),
                    "「{}」含项目数据或粘贴表。请把数据表输入留在组合外，插入后再接线。",
                    n.label
                );
            }
            if n.node_type == "corpus_input" {
                ensure!(
                    matches!(field(&n.config, "mode"), "" | "all_documents")
                        && n.config["selected_doc_ids"]
                            .as_array()
                            .is_none_or(Vec::is_empty),
                    "请把已选文档或语料视图留在组合外"
                );
            }
            ensure!(
                field(&n.config, "review_set").is_empty(),
                "复核版本只属于当前项目。请把应用复核留在组合外。"
            );
        }
        ensure!(
            f.edges
                .iter()
                .all(|e| ids.contains(e.from_node.as_str()) && ids.contains(e.to_node.as_str()))
                && f.sockets.iter().all(|s| ids.contains(s.node.as_str())),
            "组合的节点与端口不一致"
        );
        let mut seen = HashSet::new();
        ensure!(
            self.controls.len() <= 24
                && self
                    .controls
                    .iter()
                    .all(|p| ids.contains(p.node.as_str()) && !p.key.is_empty() && seen.insert(p)),
            "请选至多 24 个不重复的组合参数"
        );
        Ok(())
    }
}
impl PublishedComponent {
    pub fn check(&self) -> Result<()> {
        self.package.check()?;
        ensure!(
            self.release.version > 0
                && self.release.version == self.package.fragment.revision
                && self.package.digest()? == self.release.fingerprint,
            "组合版本或内容校验不通过，保留画布上的原节点"
        );
        Ok(())
    }
}

impl Workflow {
    pub(super) fn replace_component(&mut self, group: &Component) -> Result<()> {
        let mut groups = self.components();
        let current = groups
            .iter_mut()
            .find(|g| g.id == group.id)
            .context("该组合已更改")?;
        ensure!(current.nodes == group.nodes, "组合成员已变化");
        *current = group.clone();
        self.store_components(groups);
        Ok(())
    }

    pub fn component_fields(&self, ws: &Workspace, group: &Component) -> Vec<ComponentField> {
        let mut fields = Vec::new();
        for id in &group.nodes {
            let Some(n) = self.node(id) else { continue };
            let Some(def) = ws.definition(&n.node_type) else {
                continue;
            };
            for p in &def.params {
                if ComponentField::eligible(n, p) {
                    fields.push(ComponentField {
                        node: id.clone(),
                        key: p.param_id.clone(),
                    });
                }
            }
        }
        fields
    }

    fn validate_controls(&self, ws: &Workspace, group: &Component) -> Result<()> {
        let mut seen = HashSet::new();
        ensure!(
            group.controls.len() <= 24,
            "一个组合可公开至多 24 个常调参数"
        );
        for p in &group.controls {
            ensure!(
                group.nodes.contains(&p.node) && seen.insert(p),
                "发现重复或不属于本组合的参数"
            );
            p.resolve(self, ws)?;
        }
        Ok(())
    }

    pub fn change_controls(
        &self,
        ws: &Workspace,
        group: &Component,
        controls: Vec<ComponentField>,
    ) -> Result<(Self, Component)> {
        let mut group = group.clone();
        group.controls = controls;
        self.validate_controls(ws, &group)?;
        let mut next = self.clone();
        next.replace_component(&group)?;
        Ok((next, group))
    }

    /// Receiving only public scalar settings prevents a stale form from
    /// writing to arbitrary keys or bypassing the catalog's type checks.
    pub fn adjust_component(
        &self,
        ws: &Workspace,
        group: &Component,
        values: &[String],
    ) -> Result<Self> {
        self.validate_controls(ws, group)?;
        ensure!(group.controls.len() == values.len(), "组合的常调参数已变化");
        let mut next = self.clone();
        let mut changes = vec![];
        for (p, s) in group.controls.iter().zip(values) {
            let (n, def, param) = p.resolve(self, ws)?;
            let v = n.config.get(&p.key).unwrap_or(&param.default_value);
            if string(v) == *s {
                continue;
            }
            let parsed = def
                .value(&p.key, s, v)
                .with_context(|| format!("请检查「{} · {}」", n.label, param.label))?;
            next.node_mut(&p.node).context("找不到参数所属节点")?.config[&p.key] = parsed;
            changes.push(p);
        }
        for p in changes {
            let (n, def, param) = p.resolve(&next, ws)?;
            ensure!(
                p.active(&next, n, def),
                "「{} · {}」在当前选项下不生效。请核对本节点的前置设置。",
                n.label,
                param.label
            );
        }
        Ok(next)
    }
}

impl Workflow {
    /// Reconstruct the logical node IDs of the saved definition. Reused
    /// corpus roots belong to the interface, never to the local selection.
    pub fn component_package(
        &self,
        ws: &Workspace,
        group: &Component,
        title: &str,
        advance: bool,
    ) -> Result<(ComponentPackage, BTreeMap<String, String>)> {
        let mut full = group.clone();
        let map = if advance {
            let pin = group.library.as_ref().context("尚未保存过此组合")?;
            ensure!(
                group
                    .nodes
                    .iter()
                    .all(|id| pin.nodes.values().any(|actual| actual == id)),
                "组合成员变化，请另存为新组合"
            );
            for id in pin.nodes.values().filter(|id| !group.nodes.contains(id)) {
                let n = self.node(id).context("共享输入已移除，请另存为新组合")?;
                ensure!(
                    matches!(n.node_type.as_str(), "corpus_input" | "dictionary_input"),
                    "组合的共享输入已更换"
                );
                full.nodes.push(id.clone());
            }
            pin.nodes.clone()
        } else {
            group.nodes.iter().map(|k| (k.clone(), k.clone())).collect()
        };
        let reverse = map
            .iter()
            .map(|(a, b)| (b.as_str(), a.clone()))
            .collect::<HashMap<_, _>>();
        ensure!(
            map.len() == reverse.len() && map.len() == full.nodes.len(),
            "组合路径不唯一"
        );
        let get = |id: &str| reverse.get(id).cloned().context("组合路径不完整");
        self.validate_controls(ws, group)?;
        let mut fragment = self.fragment(&full)?;
        fragment.title = title.trim().to_owned();
        fragment.revision = if advance {
            group
                .library
                .as_ref()
                .context("缺少版本信息")?
                .release
                .version
                .checked_add(1)
                .context("组合版本过多")?
        } else {
            1
        };
        for n in &mut fragment.nodes {
            n.node_id = get(&n.node_id)?;
            crate::views::PanelSlot::remap(n, &reverse)?;
        }
        for (i, e) in fragment.edges.iter_mut().enumerate() {
            e.from_node = get(&e.from_node)?;
            e.to_node = get(&e.to_node)?;
            e.edge_id = format!("internal-{}", i + 1);
            // A reason may refer to a particular project or external input.
            e.extra.remove("binding_reason");
        }
        for s in &mut fragment.sockets {
            s.node = get(&s.node)?;
            s.connections = 0;
        }
        let mut controls = group.controls.clone();
        for p in &mut controls {
            p.node = get(&p.node)?;
        }
        let pack = ComponentPackage { fragment, controls };
        pack.check()?;
        // Resolve actual installed ports, including registered Wasm nodes.
        Self::default().place_fragment(ws, &pack.fragment, Position::default())?;
        Ok((pack, map))
    }

    fn attach(
        &mut self,
        ws: &Workspace,
        mut group: Component,
        published: &PublishedComponent,
        map: BTreeMap<String, String>,
    ) -> Result<Component> {
        published.check()?;
        group.title = published.package.fragment.title.clone();
        group.revision = published.release.version;
        group.based_on = Some(published.release.fingerprint.clone());
        group.controls = published
            .package
            .controls
            .iter()
            .map(|p| p.remap(&map).context("常调参数引用了组合外面的节点"))
            .collect::<Result<_>>()?;
        self.validate_controls(ws, &group)?;
        group.library = Some(LibraryLink {
            release: published.release.clone(),
            nodes: map,
        });
        self.replace_component(&group)?;
        Ok(group)
    }

    /// Recheck the draft after the background save. Editing or navigating
    /// in between must never pin a different set of nodes.
    pub fn mark_published(
        &self,
        ws: &Workspace,
        group: &Component,
        published: &PublishedComponent,
    ) -> Result<(Self, Component)> {
        let (package, paths) = self.component_package(
            ws,
            group,
            &published.package.fragment.title,
            published.release.version > 1,
        )?;
        ensure!(
            package.digest()? == published.release.fingerprint,
            "组合已保存，但画布有变动。请在组合库中核对版本。"
        );
        let mut graph = self.clone();
        let focus = graph.attach(ws, group.clone(), published, paths)?;
        Ok((graph, focus))
    }

    pub fn insert_published(
        &self,
        ws: &Workspace,
        published: &PublishedComponent,
        at: Position,
    ) -> Result<(Self, Component)> {
        published.check()?;
        let (mut g, group, map) = self.place_fragment(ws, &published.package.fragment, at)?;
        let focus = g.attach(ws, group, published, map)?;
        Ok((g, focus))
    }

    /// Refuse ambiguous structural replacements. The user may explicitly
    /// add them as separate groups and reconnect as needed. For matching
    /// topology retain every real canvas ID, position, external edge and
    /// per-node UI state, including all shared inputs.
    pub fn switch_component(
        &self,
        ws: &Workspace,
        group: &Component,
        published: &PublishedComponent,
        keep_controls: bool,
    ) -> Result<VersionChange> {
        let link = group.library.as_ref().context("此组合尚未关联组合库")?;
        ensure!(
            link.release.family == published.release.family,
            "请选择同一组合的版本"
        );
        published.check()?;
        let selected = &published.package.fragment;
        let (here, map) = self.component_package(ws, group, &group.title, true)?;
        let wires = |f: &Fragment| {
            let mut edges = f
                .edges
                .iter()
                .map(|e| (&e.from_node, &e.from_port, &e.to_node, &e.to_port))
                .map(|(a, b, c, d)| (a.clone(), b.clone(), c.clone(), d.clone()))
                .collect::<Vec<_>>();
            edges.sort();
            edges
        };
        ensure!(
            wires(&here.fragment) == wires(selected) && selected.nodes.len() == map.len(),
            "内部连线或步骤已变化，请将该版本作为新组合插入后重新接线"
        );
        Self::default().place_fragment(ws, selected, Position::default())?;
        let mapping = map
            .iter()
            .map(|(a, b)| (a.as_str(), b.clone()))
            .collect::<HashMap<_, _>>();
        let mut graph = self.clone();
        let mut differences = Vec::new();
        if group.title != selected.title {
            differences.push([
                "组合名称".into(),
                format!("{} → {}", group.title, selected.title),
            ]);
        }
        if here.controls != published.package.controls {
            differences.push([
                "常调参数".into(),
                format!(
                    "已调整参数清单 · {} → {} 项",
                    here.controls.len(),
                    published.package.controls.len()
                ),
            ]);
        }
        for source in &selected.nodes {
            let id = map
                .get(&source.node_id)
                .context("组合的节点路径已变化，请作为新组合插入")?;
            let local = graph.node_mut(id).context("画布上的组合已更改")?;
            ensure!(
                source.node_type == local.node_type && source.bypassed() == local.bypassed(),
                "节点类型或启用状态变化，请作为新组合插入"
            );
            let mut proposed = source.clone();
            crate::views::PanelSlot::remap(&mut proposed, &mapping)?;
            if !group.nodes.contains(id) {
                ensure!(
                    local.config == proposed.config,
                    "新版本的共享输入范围不同，请先核对语料与词典"
                );
                continue;
            }
            if keep_controls {
                for param in group.controls.iter().filter(|p| &p.node == id) {
                    if let Some(value) = local.config.get(&param.key) {
                        proposed.config[&param.key] = value.clone();
                    }
                }
            }
            let def = ws
                .definition(&local.node_type)
                .context("此版本需要尚未安装的节点")?;
            if local.label != proposed.label {
                differences.push([local.label.clone(), format!("名称改为 {}", proposed.label)]);
                local.label.clone_from(&proposed.label);
            }
            let Some(old) = local.config.as_object() else {
                bail!("画布上的节点设置无效")
            };
            let new = proposed
                .config
                .as_object()
                .context("组合版本中的节点设置无效")?;
            for key in old
                .keys()
                .chain(new.keys())
                .collect::<std::collections::BTreeSet<_>>()
            {
                let (a, b) = (old.get(key), new.get(key));
                if a == b {
                    continue;
                }
                let param = def.parameter(key);
                let label = param.map_or(key.as_str(), |p| &p.label);
                let describe = |v: Option<&Value>| -> String {
                    let Some(v) = v else {
                        return "目录默认".into();
                    };
                    if let Some(p) = param {
                        if let Some(opt) = p.options.iter().find(|item| item["value"] == *v) {
                            return string(&opt["label"]);
                        }
                        if let Some(b) = v.as_bool() {
                            return if b { "开启" } else { "关闭" }.to_owned();
                        }
                        if v.is_number() {
                            return string(v);
                        }
                    }
                    let digest = crate::native::snapshot_digest(v).unwrap_or_default();
                    format!("设置 {}", digest.get(7..15).unwrap_or("已改"))
                };
                differences.push([
                    format!("{} · {label}", local.label),
                    format!("{} → {}", describe(a), describe(b)),
                ]);
            }
            local.config = proposed.config;
        }
        let group = graph.attach(ws, group.clone(), published, map)?;
        Ok(VersionChange {
            graph,
            group,
            differences,
        })
    }
}
