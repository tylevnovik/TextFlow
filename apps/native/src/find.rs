//! A transient index of navigable objects. It holds names, IDs and aliases,
//! never corpus text or dictionary rows. Searching does not change page filters.
use super::*;
#[cfg(feature = "capture")]
mod audit;
mod card;
mod intent;
mod orb;
use gpui_liquid_glass::{
    Autocomplete, ControlStyle, ListRow, SuggestionAction,
    gpui::{base::FocusTrapElement, component::input::InputEvent},
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Page(Page),
    Project(String),
    Node(String),
    Result(String),
    Dictionary(String, String),
    Action(Command),
    Coach(coach::Goal),
    Field(String),
    Resume,
    Course(coach::Track),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Coach,
    Guide,
    Monitor,
    Create,
    Import,
    Document,
    Inspect,
    Plan,
    Compare,
}
struct Entry {
    title: String,
    hint: String,
    group: String,
    page: Page,
    target: Target,
    needle: String,
    normalized: String,
}
impl Entry {
    fn new(
        target: Target,
        page: Page,
        group: &str,
        title: &str,
        hint: &str,
        aliases: &str,
    ) -> Self {
        Self {
            target,
            page,
            title: title.into(),
            hint: hint.into(),
            group: group.into(),
            needle: format!("{title} {group} {hint} {aliases}").to_lowercase(),
            normalized: title.to_lowercase(),
        }
    }

    // A prerequisite can change while the non-modal index is open. Do not
    // navigate using a different field or prerequisite than the one shown.
    fn matches_field(&self, form: &Form) -> bool {
        let Target::Field(key) = &self.target else {
            return false;
        };
        form.field_options().into_iter().any(|field| {
            field.key == key
                && field.title == self.title
                && field.group == self.group
                && field.hint == self.hint
        })
    }
}
fn index(s: &Studio) -> Vec<Entry> {
    let mut list = Vec::new();
    for (i, page) in Page::ALL.into_iter().enumerate() {
        if s.project().is_none() && !matches!(page, Page::Settings | Page::Models | Page::Projects)
        {
            continue;
        }
        let aliases = match page {
            Page::Projects => "workspace open 打开 最近",
            Page::Overview => "主页 首页 概况 overview",
            Page::Corpus => "corpus 文档 数据 语料",
            Page::Dictionary => "dictionary 规则 词典 词库",
            Page::Workflow => "workflow DAG 流程 编排 画布",
            Page::Results => "results 统计 输出 表格 图表 结果",
            Page::History => "history 日志 历史 产物",
            Page::Reviews => "reviews 人工 审核",
            Page::Experiments => "experiments 复算 参数 矩阵",
            Page::Models => {
                "models embedding BGE E5 下载 离线 模型 向量 本地 加速 ONNX DirectML 情感 实体"
            }
            Page::Settings => "settings 偏好 主题 颜色 快捷键 线程 引擎 外观 插件 wasm",
        };
        let hotkey = if i < 9 {
            format!("Ctrl + {}", i + 1)
        } else {
            String::new()
        };
        list.push(Entry::new(
            Target::Page(page),
            page,
            "页面",
            page.label(),
            &hotkey,
            aliases,
        ))
    }
    let mut command = |op, page, title: &str, hint: &str, aliases: &str| {
        list.push(Entry::new(
            Target::Action(op),
            page,
            "操作",
            title,
            hint,
            aliases,
        ))
    };
    command(
        Command::Coach,
        s.page,
        "操作精灵",
        "F2",
        "示例 练习 向导 带我去 帮我做 指引 教学 怎么用",
    );
    command(
        Command::Guide,
        s.page,
        "使用指南",
        "F1",
        "搜索帮助 说明 离线 文档 手册 help",
    );
    command(
        Command::Monitor,
        s.page,
        "资源监控",
        "Ctrl + Shift + M",
        "占用 内存 预估 预留 性能 RAM CPU memory",
    );
    command(
        Command::Create,
        Page::Projects,
        "新建项目",
        "Ctrl + N",
        "创建 new",
    );
    if let Some(pr) = s.project() {
        command(
            Command::Import,
            Page::Corpus,
            "导入语料",
            "Ctrl + I",
            "文件 Excel TXT CSV JSON XLS XLSX TSV JSONL import",
        );
        command(
            Command::Document,
            Page::Corpus,
            "新建文档",
            "录入正文",
            "文本 document",
        );
        command(
            Command::Inspect,
            Page::Workflow,
            "检查流程",
            "Ctrl + K",
            "输入 预览 编译 检查原生流程",
        );
        if !pr.run_history.is_empty() {
            command(
                Command::Plan,
                Page::History,
                "查看执行计划",
                "最近运行",
                "性能 时间 耗时 运行记录 融合 缓存 plan",
            );
        }
        if pr.run_history.len() > 1 {
            command(
                Command::Compare,
                Page::History,
                "对比运行记录",
                "选择两次运行",
                "差异 对照 compare",
            )
        }
        for key in s.result_choices() {
            let heading = if s.analysis.quick.is_some() {
                "快速统计"
            } else {
                "结果表"
            };
            list.push(Entry::new(
                Target::Result(key.into()),
                Page::Results,
                heading,
                &s.result_title(key),
                "分析结果",
                &format!(
                    "{} {}",
                    key,
                    pr.latest().map_or("", |r| field(
                        &r["execution_plan"]["analysis_outputs"][key],
                        "label"
                    ))
                ),
            ));
        }
        for node in &s.graph.draft.nodes {
            list.push(Entry::new(
                Target::Node(node.node_id.clone()),
                Page::Workflow,
                "流程节点",
                &node.label,
                if node.bypassed() {
                    "已跳过"
                } else {
                    "定位到画布"
                },
                &format!("{} {}", node.node_type, node.node_id),
            ))
        }
        for (kind, c) in &pr.dictionary_set.collections {
            for t in &c.tables {
                list.push(Entry::new(
                    Target::Dictionary(kind.clone(), t.id.clone()),
                    Page::Dictionary,
                    "词表",
                    &t.name,
                    dictionary::dictionary_label(kind),
                    &format!("{kind} {}", c.name),
                ))
            }
        }
    }
    for pr in &s.ws.recent_projects {
        list.push(Entry::new(
            Target::Project(pr.id.clone()),
            Page::Projects,
            "项目",
            &pr.name,
            if s.pid() == pr.id {
                "当前项目"
            } else {
                "打开项目"
            },
            "recent",
        ))
    }
    list
}

fn field_entries(form: &Form, page: Page) -> Vec<Entry> {
    form.field_options()
        .into_iter()
        .map(|f| {
            Entry::new(
                Target::Field(f.key.into()),
                page,
                f.group,
                &f.title,
                &f.hint,
                &format!("{} {}", page.label(), f.aliases),
            )
        })
        .collect()
}

fn matches(entries: &[Entry], text: &str) -> Vec<usize> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return (0..entries.len()).collect();
    }
    let words = text.split_whitespace().collect::<Vec<_>>();
    let mut items = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if !words.iter().all(|word| e.needle.contains(word)) {
                return None;
            }
            let score = if e.normalized == text {
                0
            } else if e.normalized.starts_with(&text) {
                1
            } else if e.normalized.contains(&text) {
                2
            } else {
                3
            };
            Some((score, i))
        })
        .collect::<Vec<_>>();
    items.sort_unstable();
    items.into_iter().map(|(_, i)| i).collect()
}

// The scroll handle consumes positions in the filtered list. Matching by
// title here could open a similarly named workflow node or a sibling table.
fn result_slot(entries: &[Entry], visible: &[usize], key: &str) -> Option<usize> {
    visible.iter().position(|&i| {
        entries
            .get(i)
            .is_some_and(|entry| matches!(&entry.target, Target::Result(id) if id == key))
    })
}

// Keep the original entry index in the anchor. Filtering can change the
// display slot and a project can contain several sheets with the same name.
fn sheet_index(entries: &[Entry], visible: &[usize], kind: &str, id: &str) -> Option<usize> {
    visible.iter().copied().find(|&i| {
        entries.get(i).is_some_and(
            |entry| matches!(&entry.target, Target::Dictionary(k, t) if k == kind && t == id),
        )
    })
}

fn sheet_anchor(i: usize) -> String {
    format!("find-sheet-{i}")
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    All,
    Current,
    Nodes,
    Parameters,
    Courses,
}

fn guide_entries(s: &Studio, section: Section) -> Vec<Entry> {
    use coach::{Goal, tasks::TASKS};
    let mut entries = Vec::new();
    if section == Section::All && s.coach.step_number() > 0 {
        entries.push(Entry::new(
            Target::Resume,
            s.page,
            "练习",
            if s.coach.completed() {
                "回看已完成练习"
            } else {
                "继续当前练习"
            },
            &format!("第 {} 步", s.coach.step_number()),
            "回到练习 恢复跟随 操作精灵",
        ));
    }
    if matches!(section, Section::All | Section::Current) {
        // Put commands useful on this page first, even with an empty query.
        for &op in TASKS.iter().filter(|a| a.page() == s.page).chain(
            TASKS
                .iter()
                .filter(|a| section == Section::All && a.page() != s.page),
        ) {
            entries.push(Entry::new(
                Target::Coach(Goal::Action(op)),
                op.page(),
                "操作",
                op.title(),
                op.page().label(),
                &format!("{} {}", op.aliases(), op.how()),
            ));
        }
    }
    if section == Section::Courses || section == Section::All {
        let at = entries
            .iter()
            .take_while(|entry| entry.page == s.page)
            .count()
            .min(4);
        let paths = s.coach_paths().into_iter().map(|(track, hint)| {
            Entry::new(
                Target::Course(track),
                track.page(),
                "跟着做",
                track.title(),
                &hint,
                &format!("练习 进阶 入门 课程 {} {}", track.how(), track.keywords()),
            )
        });
        entries.splice(at..at, paths);
    }
    if section == Section::All || section == Section::Nodes {
        for def in &s.ws.node_definitions {
            entries.push(Entry::new(
                Target::Coach(Goal::Add(def.kind.clone())),
                Page::Workflow,
                "加节点",
                &format!("添加{}", def.title),
                graph::category_title(&def.category),
                &format!(
                    "{} {} {} 节点 工作流",
                    def.kind, def.category, def.description
                ),
            ));
        }
    }
    if section == Section::All || section == Section::Parameters {
        for def in &s.ws.node_definitions {
            for param in &def.params {
                entries.push(Entry::new(
                    Target::Coach(Goal::Parameter(
                        def.kind.clone(),
                        param.param_id.clone(),
                        None,
                    )),
                    Page::Workflow,
                    if graph::project_binding(&def.kind, &param.param_id).is_some() {
                        "查来源"
                    } else {
                        "改参数"
                    },
                    &param.label,
                    &def.title,
                    &format!(
                        "{} {} {} 编辑 设置 修改 参数",
                        def.kind, param.param_id, param.description
                    ),
                ));
            }
        }
    }
    entries
}
fn guided_matches(entries: &[Entry], q: &str, coach: bool) -> Vec<usize> {
    if !coach {
        return matches(entries, q);
    }
    let query = q.trim().trim_end_matches(['？', '?', '。']).trim();
    let value = matches(entries, query);
    if !value.is_empty() {
        return intent::promote(entries, query, value);
    }
    let subject = intent::setting(query).map_or(query, |(name, _)| name);
    let simplified = [
        "请问",
        "请帮我",
        "帮我",
        "我要",
        "我想",
        "把",
        "将",
        "能不能",
        "如何",
        "怎么",
        "在哪里",
        "在哪",
        "请",
        "一下",
        "呢",
        "啊",
        "可以",
        "节点",
        "的",
    ]
    .into_iter()
    .fold(subject.to_string(), |s, word| s.replace(word, " "));
    if simplified.trim().is_empty() {
        return Vec::new();
    }
    intent::promote(entries, subject, matches(entries, &simplified))
}
pub struct Finder {
    coach: bool,
    form_title: Option<String>,
    opened_on: Page,
    workspace: std::sync::Weak<Workspace>,
    revision: u64,
    focus: FocusHandle,
    section: Section,
    pub(super) input: Entity<InputState>,
    query: String,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    active: usize,
    scroll: UniformListScrollHandle,
    previous: Option<FocusHandle>,
}

impl Finder {
    pub(super) fn sheet_target(&self, kind: &str, id: &str) -> Option<String> {
        if self.in_orb() {
            return None;
        }
        sheet_index(&self.entries, &self.visible, kind, id).map(sheet_anchor)
    }

    pub(super) fn reveal_sheet(&self, index: usize) {
        if !self.in_orb()
            && self
                .entries
                .get(index)
                .is_some_and(|entry| matches!(&entry.target, Target::Dictionary(..)))
            && let Some(slot) = self.visible.iter().position(|&i| i == index)
        {
            self.scroll
                .scroll_to_item_strict(slot, ScrollStrategy::Center);
        }
    }

    pub(crate) fn in_orb(&self) -> bool {
        self.coach || self.form_title.is_some()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn coach_candidates(&self) -> (usize, Option<coach::Goal>) {
        let top = self
            .visible
            .first()
            .and_then(|&i| match &self.entries[i].target {
                Target::Coach(goal) => Some(goal.clone()),
                _ => None,
            });
        (self.visible.len(), top)
    }

    fn ticket(&self) -> (u64, u64) {
        (self.input.entity_id().as_u64(), self.revision)
    }

    fn refresh(&mut self, suggestion: Option<coach::Goal>) {
        self.revision = self.revision.wrapping_add(1);
        self.visible = guided_matches(&self.entries, &self.query, self.in_orb());
        if self.coach
            && let Some(suggested) = suggestion
            && !self
                .visible
                .first()
                .is_some_and(|&i| self.entries[i].normalized == self.query.trim().to_lowercase())
        {
            let target = Target::Coach(suggested);
            if let Some(index) = self.entries.iter().position(|e| e.target == target) {
                self.visible.retain(|&i| i != index);
                self.visible.insert(0, index);
            }
        }
        self.active = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    // Unlike Ctrl+P, the assistant leaves the page interactive. A click
    // queued before a project, sheet or modal change must not reach it.
    fn current(&self, s: &Studio) -> bool {
        if !self.in_orb() {
            return true;
        }
        s.index_available()
            && self.opened_on == s.page
            && self
                .workspace
                .upgrade()
                .is_some_and(|ws| std::sync::Arc::ptr_eq(&ws, &s.ws))
            && match (&self.form_title, &s.editor) {
                (Some(title), Some(editor)) => {
                    *title == editor.form.title && editor.form.searchable()
                }
                (None, None) => self.coach,
                _ => false,
            }
    }
}

impl Studio {
    fn index_available(&self) -> bool {
        self.ready
            && self.busy.is_none()
            && self.guide.is_none()
            && !self.confirm.active()
            && self.monitor.panel.is_none()
            && !self.chooser_active()
    }

    pub(super) fn find_fields(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() || !self.index_available() {
            return;
        }
        let Some(editor) = self.editor.as_ref().filter(|e| e.form.searchable()) else {
            return;
        };
        let entries = field_entries(&editor.form, self.page);
        let title = editor.form.title.clone();
        self.begin_find(entries, false, Some(title), w, cx);
    }

    pub(super) fn open_finder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.find_mode(false, w, cx)
    }
    /// Reveal an existing result entry in the regular finder without changing
    /// the query, keyboard selection or focus. Only a user action opens it.
    pub(crate) fn reveal_find_result(&self, key: &str) -> bool {
        let Some(f) = self.find.as_ref().filter(|f| !f.in_orb()) else {
            return false;
        };
        let Some(slot) = result_slot(&f.entries, &f.visible, key) else {
            return false;
        };
        f.scroll.scroll_to_item_strict(slot, ScrollStrategy::Center);
        true
    }
    pub(crate) fn coach_index(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.find_mode(true, w, cx)
    }
    pub(crate) fn more_lessons(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach_index(w, cx);
        self.filter_tasks(Section::Courses, w, cx);
    }
    fn filter_tasks(&mut self, section: Section, w: &mut Window, cx: &mut Context<Self>) {
        if !self
            .find
            .as_ref()
            .is_some_and(|f| f.coach && f.current(self))
        {
            return;
        }
        let entries = guide_entries(self, section);
        let suggestion = self
            .find
            .as_ref()
            .and_then(|f| coach::language::topic(&f.query))
            .map(|topic| topic.on(self));
        if let Some(f) = self.find.as_mut() {
            f.section = section;
            f.entries = entries;
            f.refresh(suggestion);
            f.input.update(cx, |v, cx| v.focus(w, cx));
            cx.notify();
        }
    }
    fn find_mode(&mut self, coach: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ready
            || self.busy.is_some()
            || self.editor.is_some()
            || self.confirm.active()
            || self.find.is_some()
            || self.guide.is_some()
            || (coach && !self.index_available())
        {
            return;
        }
        let entries = if coach {
            guide_entries(self, Section::All)
        } else {
            index(self)
        };
        self.begin_find(entries, coach, None, w, cx);
    }
    fn begin_find(
        &mut self,
        entries: Vec<Entry>,
        coach: bool,
        form_title: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = if form_title.is_some() {
            "搜索字段、分组或用途"
        } else if coach {
            "搜索操作、节点、参数或练习"
        } else {
            "查找页面、操作、结果、词表或节点"
        };
        let input = cx.new(|cx| InputState::new(w, cx).placeholder(placeholder));
        let visible = matches(&entries, "");
        let previous = w.focused(cx);
        cx.observe(&input, |s, input, cx| {
            let suggestion =
                coach::language::topic(input.read(cx).value().as_str()).map(|topic| topic.on(s));
            let Some(f) = s.find.as_mut().filter(|f| f.input == input) else {
                return;
            };
            let value = input.read(cx).value();
            if value.as_str() != f.query {
                f.query = value.to_string();
                f.refresh(suggestion);
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&input, w, |s, input, event, w, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false
                }
            ) && let Some(f) = s.find.as_ref().filter(|f| &f.input == input)
                && (!f.in_orb() || input.focus_handle(cx).is_focused(w))
            {
                s.find_pick(f.active, w, cx);
            }
        })
        .detach();
        let finder = Finder {
            coach,
            form_title,
            opened_on: self.page,
            workspace: std::sync::Arc::downgrade(&self.ws),
            revision: 0,
            focus: cx.focus_handle(),
            section: Section::All,
            query: String::new(),
            input: input.clone(),
            entries,
            visible,
            active: 0,
            scroll: Default::default(),
            previous,
        };
        let in_orb = finder.in_orb();
        self.find = Some(finder);
        if in_orb {
            self.orb_enter_index(w, cx);
        }
        input.update(cx, |v, cx| v.focus(w, cx));
        cx.notify();
    }
    pub(crate) fn close_finder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.find.take() else { return };
        if f.current(self)
            && (!f.in_orb() || f.input.focus_handle(cx).is_focused(w) || w.focused(cx).is_none())
        {
            w.focus(f.previous.as_ref().unwrap_or(&self.focus), cx);
        }
        cx.notify();
    }
    pub(super) fn finder_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_mut() else { return };
        let k = e.keystroke.key.as_str();
        let ctrl = e.keystroke.modifiers.control || e.keystroke.modifiers.platform;
        if k == "enter" && ctrl && f.form_title.is_some() {
            // This shortcut belongs to the form below the field finder.
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if f.in_orb() && !matches!(k, "escape" | "f2") && !f.input.focus_handle(cx).is_focused(w) {
            return;
        }
        let action = if k == "p" && ctrl || k == "f2" && f.in_orb() {
            Some(SuggestionAction::Dismiss)
        } else if k == "tab" {
            Autocomplete::key(
                if e.keystroke.modifiers.shift {
                    "up"
                } else {
                    "down"
                },
                f.active,
                f.visible.len(),
            )
            .or(Some(SuggestionAction::Highlight(0)))
        } else {
            Autocomplete::key(k, f.active, f.visible.len())
        };
        match action {
            Some(SuggestionAction::Dismiss) => {
                if !e.is_held {
                    self.close_finder(w, cx);
                }
            }
            Some(SuggestionAction::Highlight(i)) => {
                f.active = i;
                f.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
                cx.notify();
            }
            // The input's own Enter event commits a candidate after IME composition.
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
    }
    fn find_pick(&mut self, at: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .find
            .as_ref()
            .filter(|f| f.current(self))
            .and_then(|f| f.visible.get(at).and_then(|&i| f.entries.get(i)))
        else {
            return;
        };
        if let Some(editor) = &self.editor
            && !entry.matches_field(&editor.form)
        {
            return;
        }
        let mut target = entry.target.clone();
        let question = self
            .find
            .as_ref()
            .filter(|f| f.coach && entry.normalized != f.query.trim().to_lowercase())
            .and_then(|f| coach::language::topic(&f.query))
            .filter(|t| target == Target::Coach(t.on(self)));
        if let Target::Coach(coach::Goal::Parameter(kind, key, requested)) = &mut target
            && let Some(f) = &self.find
            && let Some((_, value)) = intent::setting(&f.query)
            && let Some(param) = self.ws.definition(kind).and_then(|d| d.parameter(key))
        {
            *requested = coach::Prefill::resolve(kind, param, value);
        }
        if matches!(target, Target::Field(_)) {
            self.close_finder(w, cx);
        } else {
            self.find = None;
            w.focus(&self.focus, cx);
            cx.notify();
        }
        match target {
            Target::Field(key) => {
                self.coach_field(&key, w, cx);
            }
            Target::Coach(goal @ coach::Goal::Action(coach::tasks::Task::InferenceBackend)) => {
                self.coach_select(goal, w, cx);
                self.coach_locate(w, cx);
            }
            Target::Coach(goal) => {
                if let Some(topic) = question {
                    self.coach_question(topic, w, cx)
                } else {
                    self.coach_select(goal, w, cx)
                }
            }
            Target::Resume => self.coach_resume(w, cx),
            Target::Course(track) => self.coach_choose_path(track, w, cx),
            Target::Page(page) => self.go(page, w, cx),
            Target::Project(id) if id == self.pid() => self.go(Page::Overview, w, cx),
            Target::Project(id) => self.send(Op::OpenProject, json!({"project_id":id}), w, cx),
            Target::Node(id) => {
                self.go(Page::Workflow, w, cx);
                self.graph.center(&id);
            }
            Target::Result(key) => self.choose_result(key, w, cx),
            Target::Dictionary(kind, table) => self.switch_dictionary(kind, table, w, cx),
            Target::Action(action) => match action {
                Command::Coach => self.coach_index(w, cx),
                Command::Guide => self.open_guide(w, cx),
                Command::Monitor => self.open_monitor(w, cx),
                Command::Create => self.new_project("", w, cx),
                Command::Import => self.pick_corpus(w, cx),
                Command::Document => self.edit_document(None, w, cx),
                Command::Inspect => {
                    self.go(Page::Workflow, w, cx);
                    self.check_graph(true, w, cx);
                }
                Command::Plan => {
                    self.go(Page::History, w, cx);
                    self.history.index = self
                        .project()
                        .map_or(0, |p| p.run_history.len().saturating_sub(1));
                    self.run_tab(5, w, cx);
                }
                Command::Compare => {
                    self.go(Page::History, w, cx);
                    self.compare_form(w, cx)
                }
            },
        }
    }
}
impl Finder {
    fn result_list(&self, p: Palette, cx: &Context<Studio>, row_height: f32, slots: usize) -> Div {
        let n = self.visible.len();
        let ticket = self.ticket();
        let embedded = self.in_orb();
        let fields = self.form_title.is_some();
        let detailed = fields || matches!(self.section, Section::Courses | Section::Parameters);
        if n == 0 {
            let hint = if fields {
                "换个字段名，或清空搜索查看全部字段。"
            } else if embedded && self.section != Section::All {
                "切到「全部」或清空搜索再试。"
            } else if embedded {
                coach::language::hint(self.opened_on)
            } else {
                "可以试试“词频”“机构”或“导入”。"
            };
            if embedded {
                return col()
                    .w_full()
                    .h(px(94.))
                    .justify_center()
                    .items_center()
                    .gap(px(6.))
                    .child(bold("没有匹配项", 14., p.ink))
                    .child(tiny(hint, p));
            }
            return col()
                .h(px(184.))
                .child(blank(Icon::TextSearch, "没有匹配项", hint, p));
        }
        let list = uniform_list(
            "find-objects",
            n,
            cx.processor(move |s, range: Range<usize>, _, cx| {
                range
                    .filter_map(|pos| {
                        let f = s.find.as_ref().filter(|f| f.ticket() == ticket)?;
                        let i = *f.visible.get(pos)?;
                        let item = f.entries.get(i)?;
                        let selected = pos == f.active;
                        let color = match item.page {
                            Page::Dictionary | Page::Corpus => teal(p),
                            Page::Workflow | Page::History => {
                                if p.dark {
                                    0xb7a4ff
                                } else {
                                    0x7655c9
                                }
                            }
                            _ => brand(p),
                        };
                        let glyph = match &item.target {
                            Target::Field(_) => Icon::TextSearch,
                            Target::Course(_) | Target::Resume => Icon::GraduationCap,
                            _ => item.page.glyph(),
                        };
                        let group = if item.hint.is_empty() {
                            item.group.clone()
                        } else {
                            format!("{}  ·  {}", item.group, item.hint)
                        };
                        let long = match &item.target {
                            Target::Course(track) => track.how(),
                            _ => item.hint.as_str(),
                        };
                        let label = format!("{}，{}，{}", item.group, item.title, long);
                        let mut line = ListRow::new(("quick-find", i), item.title.clone())
                            .checked(selected)
                            .on_select(cx.listener(move |s, _, w, cx| {
                                if s.find.as_ref().is_some_and(|f| {
                                    f.ticket() == ticket && f.visible.get(pos) == Some(&i)
                                }) {
                                    s.find_pick(pos, w, cx);
                                }
                            }));
                        line = if !embedded {
                            line.icon(glyph, color).detail(group)
                        } else if detailed {
                            let note = match &item.target {
                                Target::Course(_) => format!("{} · {long}", item.hint),
                                _ => group,
                            };
                            line.icon(glyph, color).subtitle(clip(&note, 13))
                        } else {
                            let detail = match &item.target {
                                Target::Coach(
                                    coach::Goal::Action(_) | coach::Goal::Parameter(..),
                                ) => &item.hint,
                                _ => &item.group,
                            };
                            line.detail(clip(detail, 4))
                        };
                        let outer = row().w_full().h(px(row_height)).px(px(if embedded {
                            0.
                        } else {
                            10.
                        }));
                        let anchor = match &item.target {
                            Target::Result(key) => Some(format!("find-result-{key}")),
                            Target::Dictionary(..) => Some(sheet_anchor(i)),
                            _ => None,
                        };
                        #[cfg(feature = "capture")]
                        let outer = {
                            let control_id = match &item.target {
                                Target::Field(key) => Some(format!("find-field-{key}")),
                                _ => anchor.clone(),
                            };
                            outer.on_children_prepainted(move |bounds, w, cx| {
                                // The sought result may not be in the virtual list yet.
                                // Let the capture driver scroll via any visible ordinary row.
                                if !embedded && let Some(b) = bounds.first() {
                                    gpui_liquid_glass::capture::record(
                                        &format!("plain-find-row-{pos}"),
                                        &[*b, w.content_mask().bounds],
                                        cx,
                                    );
                                }
                                if let Some(id) = &control_id {
                                    gpui_liquid_glass::capture::record(id, &bounds, cx);
                                }
                                if embedded {
                                    gpui_liquid_glass::capture::record(
                                        &format!("orb-index-row-{pos}"),
                                        &bounds,
                                        cx,
                                    );
                                }
                            })
                        };
                        Some(
                            outer.child(
                                div()
                                    .id(("find-list-row", i))
                                    .w_full()
                                    .rounded(p.radius(9., 19.))
                                    .when(selected, |d| {
                                        d.bg(tint(p.blue, if p.dark { 52 } else { 23 }))
                                    })
                                    .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx))
                                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                                    .child(line)
                                    .when_some(anchor, |row, id| {
                                        s.orb_mark(
                                            row.relative(),
                                            coach::Subject::Control(id.into()),
                                        )
                                    }),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        col()
            .relative()
            .h(px((n.min(slots) as f32) * row_height))
            .child(list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }

    pub fn render(&self, w: &Window, p: Palette, cx: &Context<Studio>) -> Div {
        if self.in_orb() {
            return self.orb_body(w, p, cx);
        }
        let width = 610f32.min(f32::from(w.viewport_size().width) - 58.);
        let slots =
            (((f32::from(w.viewport_size().height) - 188.) / 52.).floor() as usize).clamp(2, 9);
        let n = self.visible.len();
        let body = self.result_list(p, cx, 52., slots);
        let header = row().p(px(15.)).gap(px(9.));
        #[cfg(feature = "capture")]
        let header = header.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("find-header", &bounds, cx)
        });
        let panel = col()
            .id("find-sheet")
            .role(Role::Dialog)
            .aria_label("全局查找")
            .w(px(width))
            .glass_surface(p, Glass::Frosted, p.radius(13., 26.), rgb(p.sheet))
            .when(!p.glass, |d| d.border_1().border_color(p.stroke()))
            .shadow(p.floating_shadow(true))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                header
                    .child(
                        div().flex_1().child(
                            search_field(p, &self.input)
                                .cleanable(false)
                                .aria_label("查找项目与操作")
                                .h(px(40.))
                                .text_size(px(15.)),
                        ),
                    )
                    .child(
                        mini("close-find", Icon::X, "关闭查找  ·  Esc", p)
                            .on_click(cx.listener(|s, _, w, cx| s.close_finder(w, cx))),
                    ),
            )
            .child(body)
            .child(
                row()
                    .px(px(20.))
                    .h(px(46.))
                    .gap(px(12.))
                    .child(tiny(format!("{n} 项"), p))
                    .child(gap())
                    .child(tiny("↑ ↓ 选择      Enter 打开      Esc 关闭", p)),
            )
            .tab_group()
            .focus_trap("find-sheet", &self.focus);
        col()
            .absolute()
            .inset_0()
            .occlude()
            .items_center()
            .pt(px((f32::from(w.viewport_size().height) * 0.12).min(135.)))
            .bg(tint(0x071629, if p.dark { 136 } else { 72 }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.close_finder(w, cx);
                    cx.stop_propagation()
                }),
            )
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Entry, Form, Item, Page, Target, field_entries, guided_matches, matches, result_slot,
        sheet_anchor, sheet_index,
    };

    #[test]
    fn sheet_anchors_use_kind_and_id_even_after_search_reorders_rows() {
        let sheet = |kind: &str, id: &str| {
            Entry::new(
                Target::Dictionary(kind.into(), id.into()),
                Page::Dictionary,
                "词表",
                "项目词表",
                kind,
                "",
            )
        };
        let entries = [
            sheet("stopwords", "a"),
            sheet("phrase_lexicon", "b"),
            sheet("phrase_lexicon", "a"),
        ];
        let visible = matches(&entries, "phrase_lexicon");
        assert_eq!(visible, [1, 2]);
        let find = |kind, id| sheet_index(&entries, &visible, kind, id).map(sheet_anchor);
        assert_eq!(find("phrase_lexicon", "a").as_deref(), Some("find-sheet-2"));
        assert_eq!(find("phrase_lexicon", "b").as_deref(), Some("find-sheet-1"));
        assert_eq!(find("stopwords", "a"), None);
        assert_eq!(find("phrase_lexicon", "missing"), None);
    }

    #[test]
    fn result_anchors_follow_the_filtered_slot_and_distinguish_matching_names() {
        let row = |target, name| Entry::new(target, Page::Results, "结果表", name, "", "");
        let entries = [
            row(Target::Node("node".into()), "词频统计"),
            row(Target::Result("keyword_result".into()), "关键词提取"),
            row(Target::Result("frequency_table__2".into()), "词频统计"),
            row(Target::Result("frequency_table".into()), "词频统计"),
        ];
        let locate = |query, key| result_slot(&entries, &matches(&entries, query), key);
        assert_eq!(locate("", "frequency_table"), Some(3));
        assert_eq!(locate("词频", "frequency_table"), Some(2));
        assert_eq!(locate("词频", "frequency_table__2"), Some(1));
        assert_eq!(locate("词频", "keyword_result"), None);
        assert_eq!(locate("关键词", "keyword_result"), Some(0));
        assert_eq!(locate("", "node"), None);
    }

    #[test]
    fn a_stale_field_cannot_jump_to_a_changed_prerequisite_or_a_different_label() {
        let mut form = Form::new(
            "导入",
            vec![
                Item::flag("show", "显示设置", false),
                Item::line("value", "名称", ""),
            ],
        )
        .show_fields_when(|items, key| key != "value" || items[0].value == "true");
        let entries = field_entries(&form, Page::Corpus);
        assert!(entries[1].matches_field(&form));
        form.fields[0].value = "true".into();
        assert!(!entries[1].matches_field(&form));
        let current = field_entries(&form, Page::Corpus);
        form.fields[1].value = "编辑中".into();
        assert!(current[1].matches_field(&form));
        form.fields[1].label = "位置".into();
        assert!(!current[1].matches_field(&form));
    }

    #[test]
    fn field_search_scopes_duplicate_mapping_labels_without_indexing_drafts() {
        let form = Form::new(
            "正文映射",
            vec![
                Item::note("预览", "测试原文"),
                Item::line("body", "拼接正文", "尚未保存的内容").hint("可按顺序组合多列"),
                Item::pick("source-0", "标题", "", vec![]),
                Item::flag("required-0", "此列必填", false),
                Item::pick("source-1", "年份", "", vec![]),
                Item::flag("required-1", "此列必填", false),
            ],
        );
        let items = field_entries(&form, Page::Corpus);
        assert_eq!(items.len(), 5);
        assert_eq!(matches(&items, "必填"), [2, 4]);
        assert_eq!(matches(&items, "年份 必填"), [4]);
        assert_eq!(items[4].target, Target::Field("required-1".into()));
        assert_eq!(matches(&items, "组合多列"), [0]);
        assert_eq!(guided_matches(&items, "拼接正文在哪？", true), [0]);
        assert!(matches(&items, "尚未保存的内容").is_empty());
        assert!(matches(&items, "测试原文").is_empty());
    }

    #[test]
    fn field_search_includes_both_node_tabs_and_guided_dependencies() {
        let form = Form::new(
            "分词",
            vec![
                Item::line("_label", "节点名称", ""),
                Item::flag("_enabled", "执行此节点", true),
                Item::flag("keep_original_order", "保留词序", false),
                Item::flag("enable_ngrams", "生成 n-gram", false),
                Item::line("ngram_max", "最多词数", "3"),
            ],
        )
        .node("tokenize", false, 5, vec![]);
        let items = field_entries(&form, Page::Workflow);
        assert_eq!(matches(&items, "节点与连线 名称"), [0]);
        assert_eq!(matches(&items, "词序与组合词 最多词数"), [4]);
        assert_eq!(matches(&items, "参数设置 ngram_max"), [4]);
        assert_eq!(items[4].target, Target::Field("ngram_max".into()));
        assert!(items[4].hint.contains("生成 n-gram"));
        assert_eq!(form.fields[3].value, "false");
    }
    #[test]
    fn object_search_prioritizes_names_and_combines_words() {
        let row = |group, name, alias| {
            Entry::new(
                Target::Page(Page::Corpus),
                Page::Corpus,
                group,
                name,
                "",
                alias,
            )
        };
        let entries = [
            row("节点", "查看词频", "document"),
            row("结果", "词频统计", "frequency_table"),
            row("页面", "词频", ""),
        ];
        assert_eq!(matches(&entries, "词频"), [2, 1, 0]);
        assert_eq!(matches(&entries, "  结果   词频  "), [1]);
        assert_eq!(matches(&entries, "FrequenCY_"), [1]);
        assert_eq!(matches(&entries, " "), [0, 1, 2]);
        assert!(matches(&entries, "未找到").is_empty());
    }
}
