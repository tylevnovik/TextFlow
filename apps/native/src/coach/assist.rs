use super::*;
use anyhow::{Context as _, Result, ensure};
use tasks::Task as Action;

const EXAMPLE_HINT: &str = "请回到操作精灵，按提示点击圈出的控件继续练习。";

/// The catalog is built from the same definitions as the graph editor, also
/// including compatible plug-ins. Re-resolve an entry before executing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Goal {
    Path(Track),
    Action(Action),
    Add(String),
    Parameter(String, String, Option<Prefill>),
}
impl Goal {
    pub(super) fn page(&self) -> Page {
        match self {
            Self::Path(track) => track.page(),
            Self::Action(a) => a.page(),
            _ => Page::Workflow,
        }
    }
    pub(super) fn title(&self, s: &Studio) -> String {
        match self {
            Self::Path(track) => track.title().into(),
            Self::Action(a) => a.title().into(),
            Self::Add(kind) => {
                format!("添加{}", s.ws.definition(kind).map_or("节点", |d| &d.title))
            }
            Self::Parameter(kind, id, _) => {
                s.ws.definition(kind)
                    .and_then(|d| {
                        d.parameter(id)
                            .map(|param| format!("{} · {}", d.title, param.label))
                    })
                    .unwrap_or_else(|| "定位节点参数".into())
            }
        }
    }
    pub(super) fn how(&self, s: &Studio) -> String {
        match self {
            Self::Path(track) => track.how().into(),
            Self::Action(a) => a.blocked(s).unwrap_or_else(|| a.how()).into(),
            Self::Add(kind) => {
                let Some(d) = s.ws.definition(kind) else {
                    return "当前项目没有这个节点。请重新搜索。".into();
                };
                let inputs = d
                    .inputs
                    .iter()
                    .map(|p| p.label.as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                let hint = if inputs.is_empty() {
                    "无需上游输入".into()
                } else {
                    format!("输入为{inputs}")
                };
                format!(
                    "{}{}。添加后可双击编辑，再连接上下游。",
                    d.description.trim_end_matches('。').to_string() + "。",
                    hint
                )
            }
            Self::Parameter(kind, id, requested) => {
                if let Some(binding) = graph::project_binding(kind, id) {
                    return if s.graph.draft.nodes.iter().any(|n| n.node_type == *kind) {
                        format!("打开「节点与连线」查看项目来源。{}", binding.hint)
                    } else {
                        "当前画布还没有这个节点。「添加并查看」会先在草稿中添加节点，再显示项目来源。按 Ctrl+Z 可撤销添加。".into()
                    };
                }
                if let Some(value) = requested {
                    let proposed = value.label();
                    return if s.graph.draft.nodes.iter().any(|n| n.node_type == *kind) {
                        format!(
                            "「带我去」只定位。「帮我填入」会在表单中预填 {proposed}。核对后点「应用修改」，或按 Esc 放弃。"
                        )
                    } else {
                        format!(
                            "将在草稿中添加节点，预填 {proposed}。核对后再应用。新增的节点可按 Ctrl+Z 撤销。"
                        )
                    };
                }
                if s.graph.draft.nodes.iter().all(|n| n.node_type != *kind) {
                    return "当前画布尚无此节点。点「添加并编辑」会先在草稿中添加节点，之后可用 Ctrl+Z 撤销。".into();
                }
                let Some(param) = s.ws.definition(kind).and_then(|d| d.parameter(id)) else {
                    return "请重新搜索当前工作流的参数。".into();
                };
                if param.description.is_empty() {
                    format!(
                        "选中对应节点，按 Enter 编辑「{}」，确认后点「应用修改」。",
                        param.label
                    )
                } else {
                    format!(
                        "{}。选中节点后可按 Enter 编辑。",
                        param.description.trim_end_matches('。')
                    )
                }
            }
        }
    }
    pub(super) fn action_label(&self, s: &Studio) -> &'static str {
        match self {
            Self::Path(Track::Personal)
                if !personal::can_start(s) && Action::NewProject.blocked(s).is_none() =>
            {
                "新建空白项目"
            }
            Self::Path(Track::Personal) if Action::NewProject.blocked(s).is_some() => "检查条件",
            Self::Path(_) => "开始练习",
            Self::Add(_) => "添加到画布",
            Self::Parameter(kind, key, _) if graph::project_binding(kind, key).is_some() => {
                if s.graph.draft.nodes.iter().any(|n| n.node_type == *kind) {
                    "查看来源"
                } else {
                    "添加并查看"
                }
            }
            Self::Parameter(kind, ..)
                if s.graph.draft.nodes.iter().all(|n| n.node_type != *kind) =>
            {
                "添加并编辑"
            }
            Self::Parameter(_, _, Some(_)) => "帮我填入",
            Self::Parameter(..) => "去编辑",
            Self::Action(a) if a.guide_topic().is_some() => "看指南",
            Self::Action(
                Action::DeleteProject
                | Action::DeleteEntry
                | Action::DeleteDocument
                | Action::DeleteView
                | Action::RemoveUserModel
                | Action::Discard
                | Action::ConfirmImport
                | Action::CancelImport
                | Action::RepairModel
                | Action::PluginToggle
                | Action::ToggleSheet
                | Action::ResetReserve,
            ) => "先确认",
            Self::Action(Action::Run) => "运行流程",
            Self::Action(Action::Save) => "保存流程",
            Self::Action(Action::InferenceBackend) => "去设置",
            Self::Action(_) => "帮我做",
        }
    }
    pub(super) fn perform(
        self,
        s: &mut Studio,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Result<()> {
        if let Self::Path(track) = self {
            if track == Track::Personal && !personal::can_start(s) {
                return Self::Action(Action::NewProject).perform(s, w, cx);
            } else {
                s.coach_choose_path(track, w, cx)
            }
            return Ok(());
        }
        if let Self::Action(action) = self {
            if let Some(reason) = action.blocked(s) {
                anyhow::bail!(reason)
            }
            action.perform(s, w, cx);
            cx.notify();
            return Ok(());
        }
        ensure!(s.project().is_some(), "请先创建或打开一个项目");
        ensure!(
            s.analysis.quick.is_none(),
            "请先导出需要的临时统计，再点「返回语料库」。"
        );
        s.coach_page(Page::Workflow, w, cx);
        match self {
            Self::Add(kind) => {
                plan::add(s, &kind)?;
                s.coach.goal = None;
                s.coach.showing = false;
                // This action removes its own button. Keep the canvas live for
                // Enter, Undo, and the next F2 without requiring a mouse click.
                w.focus(&s.focus, cx);
                s.orb_show(orb::Card::Reply(answers::Answer {
                    title: "已添加到草稿".into(),
                    body: "画布上选中了刚添加的节点。按 Enter 编辑参数，或按 Ctrl+Z 撤销。保存工作流后才会写入项目。".into(),
                    next:None
                }),w,cx);
                w.focus(&s.focus, cx);
            }
            Self::Parameter(kind, id, requested) => {
                let def = s.ws.definition(&kind).context("找不到匹配的节点")?;
                let param = def.parameter(&id).context("请重新选择有效的参数")?;
                if let Some(value) = &requested {
                    ensure!(
                        Prefill::resolve(&kind, param, value.value()).as_ref() == Some(value),
                        "参数选项已经变化。请重新查找，或手动选择。"
                    );
                    def.value(&id, value.value(), &param.default_value)?;
                }
                if !s.graph.draft.nodes.iter().any(|n| n.node_type == kind) {
                    plan::add(s, &kind)?;
                }
                s.coach_parameter(&kind, &id, w, cx)?;
                if let Some(value) = requested
                    && let Some(editor) = &mut s.editor
                {
                    editor.coach_prefill(&id, value, w, cx);
                }
            }
            Self::Path(_) | Self::Action(_) => unreachable!(),
        };
        cx.notify();
        Ok(())
    }
}

impl Studio {
    pub(crate) fn coach_select(&mut self, goal: Goal, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.cancel();
        self.coach.question = None;
        self.orb_follow();
        self.coach.goal = Some(goal);
        self.coach.welcome = false;
        self.coach.message.clear();
        self.coach.project = self.pid().to_owned();
        self.coach.showing = true;
        self.coach.orb.expanded = true;
        self.coach.orb.orientation.interrupt();
        w.focus(&self.focus, cx);
        cx.notify();
    }
    pub(crate) fn coach_question(
        &mut self,
        topic: super::language::Topic,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Offer a usable prerequisite (for example opening the import
        // form) when the requested command cannot run in the live page.
        let answer = answers::plain_help(self, topic);
        self.coach_select(answer.next.unwrap_or_else(|| topic.on(self)), w, cx);
        self.coach.question = Some(topic);
    }
    pub(super) fn coach_parameter(
        &mut self,
        kind: &str,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut matching = self
            .graph
            .draft
            .nodes
            .iter()
            .filter(|n| n.node_type == kind);
        let first = matching.next().context("请先在画布上添加这个节点")?;
        let node = if let Some(n) = self
            .graph
            .draft
            .node(&self.graph.selected)
            .filter(|n| n.node_type == kind)
        {
            n.node_id.clone()
        } else {
            if matching.next().is_some() {
                self.graph.reveal_node(&first.node_id);
                anyhow::bail!("有多个同类节点。请在左侧高亮行中选一个节点，再点「带我去」。");
            }
            first.node_id.clone()
        };
        self.graph.center(&node);
        self.edit_node(w, cx);
        if !self.coach_field(id, w, cx) {
            let title = self
                .ws
                .definition(kind)
                .and_then(|d| d.parameter(id))
                .map_or(id, |p| &p.label);
            self.coach.message =
                format!("「{title}」在当前配置中没有单独的输入框。请检查相关选项或参数表。");
        }
        Ok(())
    }
    fn coach_page(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if page != self.page {
            if page == Page::Models {
                self.open_models(w, cx)
            } else {
                self.go(page, w, cx)
            }
        }
        if page == Page::Workflow
            && self.graph.tree_hidden
            && !matches!(self.coach.goal, Some(Goal::Action(Action::NodeList)))
        {
            self.graph.tree_hidden = false;
            self.graph.reveal_selected();
        }
    }
    pub(crate) fn coach_locate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_can_act() {
            return;
        }
        if self.coach.active_course().is_some() {
            self.coach_problem(EXAMPLE_HINT.into(), cx);
            return;
        }
        w.focus(&self.focus, cx);
        self.coach.message.clear();
        if let Some(Goal::Action(action)) = self.coach.goal.as_ref()
            && action.guide_topic().is_some()
        {
            action.perform(self, w, cx);
            return;
        }
        let destination = self
            .coach
            .goal
            .as_ref()
            .map(Goal::page)
            .or_else(|| self.coach.active_stage().map(Stage::page));
        if self.analysis.quick.is_some() && destination != Some(Page::Results) {
            self.coach_problem("请先导出需要的临时统计，再点「返回语料库」。".into(), cx);
            return;
        }
        self.orb_follow();
        if let Some(goal) = self.coach.goal.clone() {
            self.coach_page(goal.page(), w, cx);
            if matches!(goal, Goal::Action(Action::SortResults)) {
                self.reveal_result_grid();
            }
            if goal.page() == Page::Settings {
                self.locate_setting(w, cx);
            } else if goal.page() == Page::Models {
                self.locate_model(w, cx);
            }
            if let Goal::Parameter(kind, id, _) = goal
                && self.graph.draft.nodes.iter().any(|n| n.node_type == kind)
                && let Err(e) = self.coach_parameter(&kind, &id, w, cx)
            {
                self.coach_problem(format!("{e:#}"), cx)
            }
        } else if let Some(stage) = self.coach.active_stage() {
            match stage {
                Stage::Personal(step) => {
                    if let Err(e) = step.locate(self, w, cx) {
                        self.coach_problem(format!("{e:#}"), cx);
                    }
                    return;
                }
                Stage::Workshop(..) => {
                    self.coach_page(stage.page(), w, cx);
                    match stage.page() {
                        Page::Settings => self.locate_setting(w, cx),
                        Page::Models => self.locate_model(w, cx),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }

    pub(super) fn coach_action(
        &mut self,
        stage: Stage,
        _course: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        match stage {
            Stage::Personal(step) => step.perform(self, w, cx),
            Stage::Workshop(route, index) => {
                let stop = route.steps().get(index).context("请重新选择练习步骤")?;
                if let Some(reason) = stop.blocked(self) {
                    anyhow::bail!(reason)
                }
                Goal::Action(stop.action(self)).perform(self, w, cx)
            }
            _ => anyhow::bail!(EXAMPLE_HINT),
        }
    }
}
