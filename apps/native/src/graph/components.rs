//! Canvas-only disclosure and selection. The underlying graph, lineage,
//! keyboard navigation and coach targets always use the original node ids.
use super::*;
use anyhow::{Context as _, ensure};
use std::collections::{HashMap, HashSet};
use workflow::{Component, Fragment, RECIPES};
mod library;

#[derive(Default)]
pub(super) struct Groups {
    entries: Vec<Component>,
    owner: HashMap<String, usize>,
    open: HashSet<String>,
    marked: HashSet<String>,
    pub(super) moving: Vec<(String, Position)>,
}
impl Groups {
    pub(super) fn refresh(&mut self, flow: &Workflow) {
        self.entries = flow.components();
        self.owner.clear();
        for (i, g) in self.entries.iter().enumerate() {
            for id in &g.nodes {
                self.owner.insert(id.clone(), i);
            }
        }
        self.open
            .retain(|id| self.entries.iter().any(|g| &g.id == id));
        self.marked.retain(|id| flow.node(id).is_some());
    }
    pub(super) fn has_folds(&self) -> bool {
        self.open.len() < self.entries.len()
    }
    pub(super) fn group(&self, id: &str) -> Option<&Component> {
        self.owner.get(id).map(|&i| &self.entries[i])
    }
    pub(super) fn folded(&self, id: &str) -> Option<&Component> {
        self.group(id).filter(|g| !self.open.contains(&g.id))
    }
    pub(super) fn representative<'a>(&'a self, id: &'a str) -> &'a str {
        self.folded(id).map_or(id, |g| &g.nodes[0])
    }
    pub(super) fn visible(&self, id: &str) -> bool {
        self.representative(id) == id
    }
    pub(super) fn selected(&self, id: &str, active: &str) -> bool {
        id == active || self.marked.contains(id)
    }
    pub(super) fn selection_count(&self) -> usize {
        self.marked.len()
    }
    pub(super) fn clear(&mut self) {
        self.marked.clear();
    }
}
impl Graph {
    pub(super) fn marked(&self) -> Vec<String> {
        let all = self.groups.folded(&self.selected);
        self.draft
            .nodes
            .iter()
            .filter(|n| {
                self.groups.selected(&n.node_id, &self.selected)
                    || all.is_some_and(|group| {
                        self.groups
                            .group(&n.node_id)
                            .is_some_and(|g| g.id == group.id)
                    })
            })
            .map(|n| n.node_id.clone())
            .collect()
    }

    pub(super) fn mark(&mut self, id: &str) {
        self.cancel_gesture();
        if self.groups.marked.is_empty() && !self.selected.is_empty() && id != self.selected {
            self.groups.marked.insert(self.selected.clone());
        }
        if !self.groups.marked.remove(id) {
            self.groups.marked.insert(id.to_owned());
            self.selected = id.to_owned();
        } else if self.selected == id
            && let Some(other) = self
                .draft
                .nodes
                .iter()
                .find(|n| self.groups.marked.contains(&n.node_id))
        {
            self.selected = other.node_id.clone();
        }
        if self.groups.marked.len() < 2 {
            self.groups.clear();
        }
    }
    pub(super) fn click_card(&mut self, id: &str, e: &MouseDownEvent) {
        if !self.groups.marked.contains(id) {
            self.groups.clear();
        }
        self.selected = id.to_owned();
        self.reveal_selected();
        let Some(node) = self.draft.node(id) else {
            return;
        };
        self.groups.moving = self
            .marked()
            .into_iter()
            .filter(|other| other != id)
            .filter_map(|other| self.draft.node(&other).map(|n| (other, n.position)))
            .collect();
        self.drag = Some(Drag::Node {
            start: e.position,
            original: node.position,
            id: id.to_owned(),
        });
    }
    pub(super) fn expand_member(&mut self, id: &str) {
        let Some(group) = self.groups.folded(id) else {
            return;
        };
        self.groups.open.insert(group.id.clone());
        self.refresh_projection();
    }
    pub(super) fn toggle_group(&mut self) {
        self.cancel_gesture();
        let Some(group) = self.groups.group(&self.selected).cloned() else {
            return;
        };
        if self.groups.open.remove(&group.id) {
            self.focus_group(&group);
        } else {
            let target = self.selected.clone();
            self.center(&target);
            // Fit this branch when possible, keeping the selected step on
            // screen at a readable scale on narrow windows.
            let (mut left, mut top, mut right, mut bottom) =
                (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for n in self.draft.nodes.iter().filter(|n| {
                self.groups
                    .group(&n.node_id)
                    .is_some_and(|g| g.id == group.id)
            }) {
                let x = self.axis.map(n.position.x) * SX;
                let y = self.visual_y(n) * SY;
                left = left.min(x);
                top = top.min(y);
                right = right.max(x + WIDTH);
                bottom = bottom.max(y + node_height(n));
            }
            let w = (self.width - 32.).max(80.);
            let h = (self.height - self.bottom_inset() - 72.).max(60.);
            // The overview label reaches its 10 px floor at 10 / 22.
            // This still fits a four-column branch in a compact window.
            let z = (w / (right - left))
                .min(h / (bottom - top))
                .clamp(10. / 22., 1.);
            if let Some(n) = self.draft.node(&target) {
                let align = |start: f32, end: f32, selected: f32, limit: f32| {
                    let middle = (start + end) * 0.5;
                    let overflow = ((end - start - limit / z) * 0.5).max(0.);
                    selected.clamp(middle - overflow, middle + overflow)
                };
                self.camera = Camera {
                    x: self.width * 0.5
                        - z * align(
                            left,
                            right,
                            self.axis.map(n.position.x) * SX + WIDTH * 0.5,
                            w,
                        ),
                    y: self.center_y()
                        - z * align(top, bottom, self.visual_y(n) * SY + node_height(n) * 0.5, h),
                    z,
                };
            }
        }
    }
    pub(super) fn focus_group(&mut self, group: &Component) {
        self.groups.open.remove(&group.id);
        self.groups.clear();
        self.selected = group.nodes[0].clone();
        self.refresh_projection();
        self.reveal_selected();
        if let Some(node) = self.draft.node(&self.selected) {
            let z = self.camera.z.clamp(0.84, 1.12);
            // When a new component reuses an existing source, retain the
            // connection in the viewport if both ends stay readable.
            let lead = self.selected.as_str();
            let mut neighbors = HashSet::from([lead]);
            for e in &self.draft.edges {
                let from = self.groups.representative(&e.from_node);
                let to = self.groups.representative(&e.to_node);
                if from == lead {
                    neighbors.insert(to);
                }
                if to == lead {
                    neighbors.insert(from);
                }
            }
            if neighbors.len() > 1 {
                let top = 46.;
                let mut overview = self.fit_region(
                    self.width,
                    (self.height - top - self.bottom_inset()).max(60.),
                    8.,
                    z,
                    |id| neighbors.contains(id),
                );
                if overview.z >= labels::COMPACT_ZOOM {
                    overview.y += top;
                    self.camera = overview;
                    return;
                }
            }
            self.camera = Camera {
                x: self.width * 0.5 - z * (self.axis.map(node.position.x) * SX + WIDTH * 0.5),
                y: self.center_y() - z * (self.visual_y(node) * SY + HEIGHT * 0.5),
                z,
            };
        }
    }
    fn adopt(&mut self, mut flow: Workflow, component: Option<Component>) {
        self.start_edit();
        flow.meta.insert("source".into(), json!("manual"));
        self.draft = flow;
        self.traced_from = None;
        self.groups.clear();
        if let Some(group) = component {
            self.focus_group(&group);
        } else {
            self.refresh_projection();
            let id = self.selected.clone();
            self.center(&id);
        }
    }
    pub(crate) fn remove_set(&mut self, ids: &[String]) {
        let mut next = self.draft.clone();
        for id in ids {
            next.remove(id);
        }
        if next == self.draft {
            return;
        }
        self.selected = next
            .nodes
            .first()
            .map(|n| n.node_id.clone())
            .unwrap_or_default();
        self.adopt(next, None);
    }
}
impl Studio {
    pub(crate) fn component_manager(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let g = &self.graph;
        let original = g.draft.clone();
        let group = g.groups.group(&g.selected).cloned();
        let selected = g.marked();
        let folded = g.groups.folded(&g.selected).is_some();
        let active = g.draft.node(&g.selected);
        let mut options: Vec<(String, String)> = RECIPES
            .iter()
            .map(|r| (r.key.into(), format!("插入 · {}", r.title)))
            .collect();
        let mut initial = RECIPES[0].key;
        if group.is_some() {
            initial = "toggle";
            options.splice(
                0..0,
                [
                    (
                        "toggle".into(),
                        if folded {
                            "展开真实节点"
                        } else {
                            "折叠组合"
                        }
                        .into(),
                    ),
                    ("duplicate".into(), "复制组合，沿用相同输入".into()),
                    ("revise".into(), "命名并标记新版本".into()),
                    ("copy".into(), "复制组合到剪贴板".into()),
                    ("ungroup".into(), "解除组合，保留全部节点".into()),
                ],
            );
        } else if selected.len() > 1 {
            initial = "group";
            options.insert(0, ("group".into(), "组合选定节点".into()));
        }
        if active.is_some() && selected.len() == 1 {
            options.push(("replace".into(), "替换节点并核对连接".into()));
        }
        if let Some(part) = group.as_ref() {
            if !part.controls.is_empty() {
                options.insert(1, ("tune".into(), "调整组合参数".into()));
            }
            options.push(("controls".into(), "选择常调参数".into()));
            options.push(("publish".into(), "保存到本机组合库…".into()));
            if part.library.is_some() {
                options.push(("switch".into(), "核对或切换保存的版本…".into()));
            }
        }
        options.push(("library".into(), "从本机组合库插入…".into()));
        options.push(("paste".into(), "粘贴组合".into()));
        let mut fields = vec![Item::pick("action", "操作", initial, options).required()];
        if let Some(gr) = &group
            && let Ok(f) = original.fragment(gr)
        {
            let labels = f
                .nodes
                .iter()
                .map(|n| n.label.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            fields.push(Item::note(
                &gr.library.as_ref().map_or_else(
                    || format!("{} · 版本 {}", gr.title, gr.revision),
                    |pin| format!("{} · 取自组合库第 {} 版", gr.title, pin.release.version),
                ),
                labels,
            ));
            let ports = f
                .sockets
                .iter()
                .map(|p| {
                    [
                        p.label.clone(),
                        format!(
                            "{} · {} 条外部连线",
                            if p.input { "输入" } else { "输出" },
                            p.connections
                        ),
                    ]
                })
                .collect::<Vec<_>>();
            if !ports.is_empty() {
                fields.push(Item::paired_note("组合边界", ports));
            }
        }
        fields.push(
            Item::line(
                "name",
                "组合名称",
                group.as_ref().map_or("", |g| g.title.as_str()),
            )
            .required()
            .hint("输入一个能概括这几步用途的名称。"),
        );
        fields.push(
            Item::line("fragment", "组合内容", "")
                .multi(148.)
                .required()
                .hint("粘贴从其他流程复制的组合。导入后只生成草稿，请核对数据、参数和输出。"),
        );
        fields.push(
            Item::note(
                "复制范围",
                "包含节点参数、粘贴的表格和内部连线。跨项目前注意隐私，并重新选择项目相关的输入。",
            )
            .keyed("copy_scope"),
        );
        if let Some(n) = active {
            let items = self
                .ws
                .node_definitions
                .iter()
                .filter(|d| d.kind != n.node_type && !matches!(d.kind.as_str(), "note" | "group"))
                .map(|d| (d.kind.clone(), d.title.clone()))
                .collect();
            fields.push(
                Item::pick("replacement", &format!("替换「{}」", n.label), "", items)
                    .required()
                    .expandable()
                    .hint("新节点使用自己的默认值。所有原连线都需要找到兼容端口。"),
            );
        }
        for recipe in RECIPES {
            let names = recipe
                .steps
                .iter()
                .filter_map(|(kind, ..)| self.ws.definition(kind).map(|n| n.title.as_str()))
                .collect::<Vec<_>>();
            fields.push(
                Item::note(
                    &format!("{} · 展开后可逐项修改", recipe.title),
                    if recipe.key=="rules"{
                        format!("{}。\n插入两份可以比较不同规则。共用项目语料和词表总开关，每份单独选表、追加临时规则和分词。",names.join(" · "))
                    }else if recipe.key=="topic_timeline"{
                        let source=match original.timeline_source(&g.selected) {
                            Ok(Some(n))=>format!("沿用「{}」的文档主题表，无需另建模型。",n.label),
                            Ok(None)=>"用全部入组文档拟合一个模型，保持各年主题编号一致。".into(),
                            Err(e)=>e.to_string()
                        };
                        format!("{source}\n按年份和主题统计去重篇数，另画各主题占当年入组文档的比例。整年无记录时保留缺口。")
                    }else{names.join(" · ")},
                )
                .keyed(recipe.key),
            );
        }
        let id = g.selected.clone();
        let form=Form::new("常用流程与组合",fields).guide_on_request("先选要做的事。插入后是一张折叠卡片，双击能看到真正的数据流。Ctrl+Z 可撤回画布修改。")
            .detail("新组合默认折叠。双击展开，空格键切换折叠。按住 Ctrl 点选多个节点后按 Ctrl+G 可组合。")
            .show_fields_when(|items,key|{
                let action=items[0].value.as_str();
                match key{
                    "name"=>matches!(action,"group"|"revise"),
                    "fragment"=>action=="paste",
                    "replacement"=>action=="replace",
                    "copy_scope"=>action=="copy",
                    k if RECIPES.iter().any(|r|r.key==k)=>k==action,
                    _=>true,
                }
            })
            .commit("应用",move|s,v,w,cx|{
                coach::editable(s)?;
                ensure!(s.graph.draft==original,"工作流已变化，请重新选择");
                let group=||group.as_ref().context("请先选中一个组合");
                let at=s.graph.insertion_position();
                let (next,focus)=match field(&v,"action"){
                    "controls"=>return s.choose_component_fields(group()?.clone(),w,cx),
                    "tune"=>return s.tune_component(group()?.clone(),w,cx),
                    "publish"=>return s.publish_component(group()?.clone(),w,cx),
                    "library"=>return s.browse_components(None,w,cx),
                    "switch"=>return s.browse_components(Some(group()?),w,cx),
                    "group"=>{
                        let mut g=original.clone();
                        let part=g.group(field(&v,"name"),&selected)?;
                        (g,Some(part))
                    }
                    "revise"=>{
                        let mut g=original.clone();
                        let part=g.revise_component(&group()?.id,field(&v,"name"))?;
                        (g,Some(part))
                    }
                    "duplicate"=>{
                        let (g,c)=original.duplicate_component(&s.ws,group()?,at)?;
                        (g,Some(c))
                    }
                    "toggle"=>{s.graph.toggle_group();cx.notify();return Ok(());}
                    "ungroup"=>{let mut g=original.clone();g.ungroup(&group()?.id)?;(g,None)}
                    "replace"=>(original.replace_node(&s.ws,&id,field(&v,"replacement"))?,None),
                    "copy"=>{
                        let text=serde_json::to_string(&original.fragment(group()?)?)?;
                        ensure!(text.len()<=2<<20,"组合包含较多内嵌数据，超过 2 MiB。请先将表格改为项目数据源。");
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        s.notice.done("已复制节点、参数和内部连线，可在其他流程选择粘贴组合");
                        return Ok(());
                    }
                    "paste"=>{
                        let f:Fragment={
                            let text=field(&v,"fragment");
                            ensure!(text.len()<=2<<20,"组合内容超过 2 MiB");
                            serde_json::from_str(text).context("请粘贴完整的 TextFlow 组合")?
                        };
                        let (g,c)=original.insert_fragment(&s.ws,&f,at)?;
                        (g,Some(c))
                    }
                    key=>{
                        let recipe=RECIPES.iter().find(|r|r.key==key).context("请选择常用流程")?;
                        let (g,c)=original.insert_recipe_from(&s.ws,recipe,at,&id)?;
                        (g,Some(c))
                    }
                };
                let msg=focus.as_ref().map(|c|format!("{} · {} 个节点。双击展开，Ctrl+K 检查输入",c.title,c.nodes.len()));
                s.graph.adopt(next,focus);
                s.notice.done(msg.unwrap_or_else(||"已更新工作流。Ctrl+Z 可整组撤销".into()));
                cx.notify();
                Ok(())
            });
        self.show(form, w, cx);
    }
}
