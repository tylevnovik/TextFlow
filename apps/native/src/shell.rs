use super::corpus::Import;
use super::graph::Graph;
use super::grid::Grid;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    Projects,
    #[default]
    Overview,
    Corpus,
    Dictionary,
    Workflow,
    Results,
    History,
    Reviews,
    Experiments,
    Models,
    Settings,
}
impl Page {
    pub const ALL: [Self; 11] = [
        Self::Projects,
        Self::Overview,
        Self::Corpus,
        Self::Dictionary,
        Self::Workflow,
        Self::Results,
        Self::History,
        Self::Reviews,
        Self::Experiments,
        Self::Models,
        Self::Settings,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Projects => "全部项目",
            Self::Overview => "项目概览",
            Self::Corpus => "语料库",
            Self::Dictionary => "词表中心",
            Self::Workflow => "工作流",
            Self::Results => "分析结果",
            Self::History => "运行记录",
            Self::Reviews => "复核队列",
            Self::Experiments => "对照实验",
            Self::Models => "模型中心",
            Self::Settings => "设置",
        }
    }
    pub fn glyph(self) -> Icon {
        match self {
            Self::Projects => Icon::Folders,
            Self::Overview => Icon::LayoutDashboard,
            Self::Corpus => Icon::Files,
            Self::Dictionary => Icon::BookOpen,
            Self::Workflow => Icon::Workflow,
            Self::Results => Icon::ChartNoAxesCombined,
            Self::History => Icon::FileClock,
            Self::Reviews => Icon::ClipboardCheck,
            Self::Experiments => Icon::FlaskConical,
            Self::Models => Icon::Cpu,
            Self::Settings => Icon::Settings,
        }
    }
}

#[derive(Clone)]
pub enum Confirm {
    Run,
    Submit(Op, Value),
    Discard,
    Exit,
    RemoveNode(String),
    RemoveSet(Vec<String>),
}

// Snapshot the approved execution policy before asynchronous draft saving.
// The old workflow's profile stays untouched when the user runs it once.
struct RunRequest {
    workflow_id: String,
    payload: Value,
}

impl RunRequest {
    fn workflow(flow: &Workflow, incremental: bool) -> Self {
        Self {
            workflow_id: flow.workflow_id.clone(),
            payload: run_payload(
                flow,
                json!({"run_mode": if incremental { "incremental" } else { "full" }}),
            ),
        }
    }
}

pub(super) fn run_payload(flow: &Workflow, mut data: Value) -> Value {
    if !flow.native_profile() {
        data["execution_mode"] = "rust".into();
    }
    data
}

pub struct Studio {
    pub ws: std::sync::Arc<Workspace>,
    pub workspace_dir: PathBuf,
    pub prefs: preferences::Preferences,
    pub page: Page,
    pub progress: Option<Progress>,
    pub busy: Option<Op>,
    pub control: engine::RunControl,
    pub(super) engine: Option<Engine>,
    pub error: Option<String>,
    pub focus: FocusHandle,
    pub(crate) modal_tooltip: AnyTooltip,
    pub notice: Notice,
    pub confirm: Dialog<Confirm>,
    pub editor: Option<Editor>,
    pub(crate) files: Option<files::Browser>,
    pub(crate) recent_folder: Option<PathBuf>,
    pub find: Option<find::Finder>,
    pub guide: Option<guide::Guide>,
    pub coach: coach::Coach,
    pub pending: Option<Editor>,
    pub rejected: Option<String>,
    pub scroll: ScrollHandle,
    pub aux: ScrollHandle,
    pub inspector: ScrollHandle,
    pub grid: Grid,
    pub search: Entity<InputState>,
    pub graph: Graph,
    pub import: Import,
    pub dict: dictionary::DictionaryState,
    pub analysis: results::Analysis,
    pub(crate) quick_session: results::QuickSession,
    pub history: research::History,
    pub models: models::Center,
    pub monitor: monitor::Monitor,
    pub export: Option<Value>,
    pub panel_width: f32,
    pub height: f32,
    pub compact: bool,
    pub query: String,
    pub ready: bool,
    run_after_save: Option<RunRequest>,
    pub node_progress: std::collections::HashMap<String, Value>,
    pub last_import: Option<Value>,
    pub last_action: Option<Op>,
}

impl Studio {
    pub fn new(loaded: Option<Workspace>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("搜索"));
        cx.observe(&search, |this, input, cx| {
            let q = input.read(cx).value();
            if this.query != q.as_str() {
                this.query = q.to_string();
                this.rebuild_grid(cx);
                cx.notify();
            }
        })
        .detach();
        let prefs = preferences::load();
        let dir = engine::default_workspace().unwrap_or_default();
        let mut studio = Self {
            ws: Default::default(),
            workspace_dir: dir,
            prefs,
            page: Page::Overview,
            progress: None,
            busy: None,
            control: Default::default(),
            engine: None,
            error: None,
            focus,
            modal_tooltip: AnyTooltip {
                view: cx.new(|_| EmptyView).into(),
                mouse_position: Point::default(),
                check_visible_and_update: std::rc::Rc::new(|_, _, _| true),
            },
            notice: Notice::default(),
            confirm: Dialog::default(),
            editor: None,
            files: None,
            recent_folder: None,
            find: None,
            guide: None,
            coach: Default::default(),
            pending: None,
            rejected: None,
            scroll: ScrollHandle::new(),
            aux: ScrollHandle::new(),
            inspector: ScrollHandle::new(),
            grid: Grid::default(),
            search,
            graph: Graph::default(),
            import: Import::default(),
            dict: Default::default(),
            analysis: Default::default(),
            quick_session: Default::default(),
            history: Default::default(),
            models: Default::default(),
            monitor: monitor::Monitor::new(cx),
            export: None,
            panel_width: 940.,
            height: 760.,
            compact: false,
            query: String::new(),
            ready: false,
            run_after_save: None,
            node_progress: Default::default(),
            last_import: None,
            last_action: None,
        };
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| s.request_close(w, cx))
                .unwrap_or(true)
        });
        if let Some(ws) = loaded {
            studio.install(Box::new(ws), Op::LoadWorkspace, cx);
        } else {
            studio.send(Op::LoadWorkspace, json!({}), w, cx);
        }
        studio
    }

    pub(crate) fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.busy, Some(Op::InstallModel | Op::RemoveModel)) {
            self.notice
                .attention("正在更新模型文件，请等待结束后再关闭。");
            cx.notify();
            return false;
        }
        if self.busy.is_some_and(|op| {
            (op.refresh() && op != Op::LoadWorkspace)
                || matches!(
                    op,
                    Op::ExportProject | Op::ExportQuick | Op::ExportProjectBackup
                )
        }) {
            self.notice
                .attention("项目正在写入，请等待任务结束后再关闭。");
            cx.notify();
            return false;
        }
        if self.graph.dirty
            || self
                .editor
                .as_ref()
                .is_some_and(|e| matches!(e.form.intent, Intent::Edit(_)))
        {
            self.confirm.open(
                Question::new("关闭并放弃修改？", "尚未保存的编辑将丢失。", "放弃并退出")
                    .destructive()
                    .cancel_label("取消"),
                Confirm::Exit,
                w,
                cx,
            );
            cx.notify();
            return false;
        }
        true
    }

    pub fn project(&self) -> Option<&Project> {
        self.ws.current_project.as_ref()
    }
    pub(super) fn teaching_project(&self) -> bool {
        self.project()
            .and_then(overview::tutorial::project)
            .is_some()
    }
    pub fn pid(&self) -> &str {
        self.project().map_or("", |p| p.id.as_str())
    }
    pub fn copy(&mut self, value: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.notice.done("已复制到剪贴板");
        cx.notify()
    }
    fn install(&mut self, ws: Box<Workspace>, op: Op, cx: &mut Context<Self>) {
        let changed = ws.current_project.as_ref().map_or("", |p| p.id.as_str()) != self.pid();
        // A previous project's run receipt must not appear over a new blank
        // project. Keep errors and progress, as well as any new reply below.
        if changed
            && !self.pid().is_empty()
            && self.notice.dismissible()
            && self.notice.failure().is_none()
        {
            self.notice = Notice::default();
        }
        self.ws = ws.into();
        self.graph.index_latest(&self.ws);
        self.models.reset_inventory();
        self.ready = true;
        if changed {
            self.dict = Default::default();
            self.analysis = Default::default();
            self.quick_session = Default::default();
            self.history = Default::default();
            self.import = Default::default();
            self.export = None;
            self.last_import = None;
            self.node_progress.clear();
            self.grid = Grid::default();
        }
        if changed || !self.graph.dirty || op == Op::SaveProject && self.graph.saving {
            self.graph.load(self.ws.workflow(), changed);
        }
        self.update_monitor(changed, cx);
        if self.project().is_none() && !matches!(self.page, Page::Settings | Page::Models) {
            self.page = Page::Projects;
        }
        self.analysis.sync(&self.ws, op);
        self.dict.sync(&self.ws);
        self.history.sync(&self.ws, op);
        self.rebuild_grid(cx);
        self.coach_install(op, changed, cx);
    }

    fn progress(&mut self, p: Progress) {
        if let Some(detail) = p.detail.as_ref() {
            if let Some(resources) = detail.get("resources") {
                self.monitor.admission(resources);
            }
            for key in ["node_states", "node_state_delta"] {
                if let Some(map) = detail[key].as_object() {
                    self.node_progress
                        .extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
            }
        }
        self.progress = Some(p);
    }
    pub fn send(&mut self, op: Op, mut data: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.rejected = None;
        if self.busy.is_some() {
            self.rejected = Some("请等待当前任务完成".into());
            self.notice.attention("请等待当前任务完成");
            cx.notify();
            return;
        }
        if self.graph.dirty
            && matches!(
                op,
                Op::OpenProject
                    | Op::DuplicateProject
                    | Op::CreateProject
                    | Op::CreateProjectFromTemplate
                    | Op::DeleteProject
                    | Op::ImportProjectPackage
                    | Op::LoadWorkspace
                    | Op::RunExperimentMatrix
            )
        {
            self.rejected = Some("请先保存或撤销工作流修改".into());
            self.notice.attention("请先保存或撤销工作流修改");
            cx.notify();
            return;
        }
        if !matches!(op, Op::LoadWorkspace | Op::SaveProject)
            && !op.manages_models()
            && data.get("project_id").is_none()
            && !self.pid().is_empty()
        {
            data["project_id"] = json!(self.pid());
        }
        if matches!(
            op,
            Op::LoadQuickTable | Op::LoadResult | Op::LoadArtifactPayload
        ) {
            data["columnar"] = true.into();
        }
        if op == Op::CompareRuns {
            self.coach_compare_request(&mut data);
        }
        self.error = None;
        let control = if op.stoppable() {
            engine::RunControl::watched().with_memory_reserve_mib(self.prefs.reserve_mib)
        } else {
            engine::RunControl::default()
        };
        let result = (|| -> anyhow::Result<_> {
            if self.engine.is_none() {
                self.engine = Some(Engine::spawn(Config::detect()?)?)
            }
            self.workshop_request(op, &data);
            self.engine
                .as_ref()
                .unwrap()
                .submit_watched(op, data, control.clone())
        })();
        let rx = match result {
            Ok(rx) => rx,
            Err(e) => {
                self.rejected = Some(format!("{e:#}"));
                self.fail(format!("{e:#}"), cx);
                return;
            }
        };
        self.control = control;
        self.monitor.begin(op);
        self.busy = Some(op);
        if matches!(op, Op::RunWorkflow | Op::RunExperimentMatrix) {
            self.node_progress.clear();
        }
        self.progress(Progress {
            progress: 0.,
            message: if self.ready {
                "正在准备任务…"
            } else {
                "正在打开本地工作区…"
            }
            .into(),
            detail: None,
        });
        cx.spawn_in(w, async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                match event {
                    Event::Progress(p) => {
                        if this
                            .update(cx, |view, cx| {
                                view.progress(p);
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Event::Complete(result) => {
                        let _ = this.update_in(cx, |s, w, cx| {
                            let monitor_focus =
                                s.monitor.panel.as_ref().and_then(|_| w.focused(cx));
                            s.monitor.finish();
                            s.busy = None;
                            s.progress = None;
                            s.control = Default::default();
                            match result {
                                Ok(reply) => {
                                    s.pending = None;
                                    s.received(op, reply, w, cx)
                                }
                                Err(err) => {
                                    if op == Op::VerifyModel {
                                        s.models.failed_check();
                                    }
                                    if op == Op::ImportProjectFiles {
                                        s.import.stale = true;
                                    }
                                    if let Some(mut edit) =
                                        s.pending.take().filter(|_| !err.was_committed())
                                    {
                                        edit.error = Some(err.to_string());
                                        edit.focus(w, cx);
                                        s.editor = Some(edit);
                                    }
                                    s.fail(err.into_message(), cx)
                                }
                            }
                            // A reply can open a form or restore one after failure.
                            // Defer its focus until the monitor above it closes.
                            if let Some(focus) = monitor_focus
                                && !s.confirm.active()
                                && !focus.is_focused(w)
                                && let Some(panel) = &mut s.monitor.panel
                            {
                                panel.previous = w.focused(cx);
                                w.focus(&focus, cx);
                            }
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            let _ = this.update(cx, |s, cx| {
                s.fail("后台连接意外关闭，请重新加载。".into(), cx)
            });
        })
        .detach();
        cx.notify();
    }
    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.quick_session.pending = Value::Null;
        // Keep engine errors in the normal dismissible status panel. They
        // can come from a command unrelated to the current coach prompt.
        self.coach.cancel();
        self.monitor.finish();
        self.error = Some(message);
        self.control = Default::default();
        self.busy = None;
        self.progress = None;
        self.run_after_save = None;
        self.graph.saving = false;
        cx.notify();
    }
    fn received(&mut self, op: Op, reply: Reply, w: &mut Window, cx: &mut Context<Self>) {
        self.last_action = Some(op);
        if let Some(snapshot) = reply.workspace {
            self.install(snapshot, op, cx)
        }
        let v = reply.value;
        if v["stopped"] == true && op.stoppable() {
            self.quick_session.pending = Value::Null;
            self.coach.cancel();
            self.run_after_save = None;
            if op == Op::InspectSources && !self.import.active {
                self.import.discard();
            }
            self.node_progress.clear();
            if self.editor.is_none()
                && self.guide.is_none()
                && self.monitor.panel.is_none()
                && !self.confirm.active()
                && !self.search.focus_handle(cx).is_focused(w)
            {
                w.focus(&self.focus, cx);
            }
            self.notice.attention(field(&v, "message").to_string());
            return;
        }
        self.coach_observe(op, &v);
        if matches!(op, Op::ExportProject | Op::CompareRuns) {
            self.practice_store_receipt(cx);
        }
        match op {
            Op::LoadWorkspace => {}
            op if op.manages_models() => self.model_reply(op, v),
            Op::InspectPlugin => self.plugin_info(v, w, cx),
            Op::InstallPlugin => self.notice.done("插件已启用，可在工作流中添加"),
            Op::SetPluginEnabled => self.notice.done(if v["enabled"] == true {
                "插件已启用"
            } else {
                "插件已停用，使用该插件的流程需重新启用后运行"
            }),
            Op::ListReviewTasks if v["classification_view"].is_string() => {
                self.review_reply(v, w, cx)
            }
            Op::CreateReviewTask if v["classification_queue"] == true => {
                self.review_queue_reply(&v, w, cx)
            }
            Op::CreateReviewTask | Op::ResolveReviewTask
                if textflow_core::semantic::classification_column(field(
                    &v["task"],
                    "review_type",
                ))
                .is_some() =>
            {
                self.notice
                    .done("人工核定已单独保存。可在复核队列查看记录或导出复核表。");
            }
            Op::CreateReviewTask => {
                self.history.open_only = false;
                self.go(Page::Reviews, w, cx);
                self.grid.items.selected = self.grid.items.visible.last().copied();
                self.grid.scroll.scroll_to_item(
                    self.grid.items.visible.len().saturating_sub(1),
                    ScrollStrategy::Nearest,
                );
                self.notice.done("已加入复核队列");
            }
            Op::ResolveReviewTask => {
                self.dict.loaded = Default::default();
                self.notice
                    .done(if v["task"]["resolution"]["decision"] == "reject" {
                        "已记录，未采纳建议"
                    } else {
                        "已应用修改并保存记录"
                    });
            }
            Op::SaveExperimentSpec => {
                self.go(Page::Experiments, w, cx);
                if let Some(index) = self
                    .data()
                    .iter()
                    .position(|e| e["experiment_id"] == v["experiment"]["experiment_id"])
                {
                    self.grid.items.selected = Some(index);
                    self.grid
                        .scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                }
                self.notice.done("已保存实验方案");
            }
            Op::OpenProject
            | Op::CreateProject
            | Op::CreateProjectFromTemplate
            | Op::DuplicateProject
            | Op::ImportProjectPackage => {
                if self.ws.corpus.is_empty() {
                    self.go(Page::Corpus, w, cx)
                } else {
                    self.go(Page::Overview, w, cx)
                }
                if v["migration"].is_object() {
                    self.migration_report(&v["migration"], w, cx);
                }
            }
            Op::DeleteProject => self.go(Page::Projects, w, cx),
            Op::ListComponentVersions | Op::LoadComponentVersion | Op::SaveComponentVersion => {
                if let Err(err) = self.component_reply(op, v, w, cx) {
                    self.notice.attention(format!("{err:#}"));
                }
            }
            Op::ListProjectTemplates => self.template_form(v, w, cx),
            Op::ListImportTemplates => self.import_template_form(v, w, cx),
            Op::ListRunAttempts => self.attempts_detail(&v, w, cx),
            Op::ProfileArtifact => self.profile_detail(v, w, cx),
            Op::PreviewPanel => {
                if let Some(image) = reply.panel {
                    self.show_panel(v, *image, w, cx)
                }
            }
            Op::TraceEvidence => self.trace_detail(v, w, cx),
            Op::PinEvidence => {
                self.notice.done(format!(
                    "已固定 {} 行，可在「数据表输入」中复用",
                    v["source"]["row_count"]
                ));
            }
            Op::InspectTableSource => self.table_source_preview(v, w, cx),
            Op::StoreTableSource => self.table_source_ready(v),
            Op::InspectSources => {
                self.import.stale = false;
                self.import.file = self
                    .import
                    .file
                    .min(rows(&v["samples"]).len().saturating_sub(1));
                self.import.preview = v;
                if !self.import.active
                    && let Some(i) = self.import.blocked_file()
                {
                    self.import.select_file(i);
                }
                reset(&self.aux);
                self.import.active = true;
                self.go(Page::Corpus, w, cx);
            }
            Op::ImportProjectFiles => {
                if v["imported_documents"] == 0 {
                    self.notice
                        .attention("没有记录入库，请在预览里检查正文列和去重方式。");
                } else {
                    self.import = Default::default();
                    // The corpus already displays the counts and a link to
                    // skipped or renamed rows. A toast covers the first text
                    // the user needs to verify on a short display.
                    self.last_import = Some(v);
                }
                self.go(Page::Corpus, w, cx);
            }
            Op::DeleteCorpusView => {
                self.import.scope = corpus::Scope::All;
                self.clear_query(w, cx);
                self.notice.done("视图已移除");
            }
            Op::QuickAnalyze => self.show_quick(v, w, cx),
            Op::CompareCounts => {
                if let Some(table) = reply.packed {
                    self.show_counts(v, table, w, cx)
                }
            }
            Op::Concordance => {
                if let Some(data) = reply.concordance {
                    self.receive_evidence(data, w, cx);
                }
            }
            Op::LoadQuickTable | Op::LoadResult => {
                let mut res = v;
                if res["key"] == self.analysis.key
                    && (op == Op::LoadQuickTable) == self.analysis.quick.is_some()
                {
                    self.analysis.full = Some(match reply.packed {
                        Some(table) => results::Complete::from_packed(table),
                        None => res["rows"].take().into(),
                    });
                    self.rebuild_grid(cx);
                    self.notice.done("已加载完整结果表");
                }
            }
            Op::LoadTable => {
                self.dict.loaded = v.into();
                self.rebuild_grid(cx);
            }
            Op::EditTable | Op::ImportDictionarySheet => {
                if let Some(id) = v["table_id"].as_str() {
                    self.dict.table = id.to_owned();
                }
                self.notice.done("词表已更新");
                self.dict.loaded = Default::default();
                if self.page == Page::Dictionary {
                    self.load_sheet(w, cx)
                }
            }
            Op::RunWorkflow | Op::RunExperimentMatrix => {
                self.dict.loaded = Default::default();
                if v["status"] == "partial" {
                    self.notice.attention(
                        "部分完成。可用结果已保存，请在运行详情核对失败步骤和待确认报告。",
                    );
                } else if v["targeted"] == true {
                    self.notice.done("局部运行完成，未运行其他分支或导出文件");
                } else {
                    self.notice.done("运行完成，结果已保存");
                }
                if op == Op::RunWorkflow {
                    if v["targeted"] == true {
                        if let Some(key) = self.project().and_then(|pr| {
                            let r = pr.latest()?;
                            rows(&r["target_scope"]["outputs"])
                                .iter()
                                .filter_map(|target| target["result_key"].as_str())
                                .find(|&key| pr.result_counts.contains_key(key))
                                .map(str::to_owned)
                        }) {
                            self.analysis.key = key;
                            self.analysis.chart = true;
                        }
                    } else {
                        self.focus_classifier_output();
                    }
                }
                self.go(Page::Results, w, cx);
            }
            Op::ExportQuick | Op::ExportProject | Op::ExportConcordance | Op::ExportCounts => {
                self.export = Some(v);
                self.export_detail(w, cx)
            }
            Op::SaveProject => {
                if let Some(request) = self.run_after_save.take() {
                    if request.workflow_id == self.graph.draft.workflow_id {
                        self.send(Op::RunWorkflow, request.payload, w, cx);
                    } else {
                        self.notice
                            .attention("保存后工作流已切换，请核对当前流程后再运行。");
                    }
                } else {
                    self.notice.done("已保存");
                }
            }
            Op::LoadArtifactPreview | Op::LoadArtifactPayload => {
                if let Some(table) = reply.packed {
                    self.history.more = false;
                    self.history.artifact = results::Complete::from_packed(table);
                    self.history.tab = 4;
                    self.go(Page::History, w, cx);
                } else {
                    self.artifact_detail(v, op, w, cx)
                }
            }
            Op::CompareRuns => self.compare_detail(v, w, cx),
            Op::ExportProjectBackup | Op::ExportDictionarySheet => self.show(
                Form::new("导出完成", vec![Item::note("保存位置", field(&v, "path"))]),
                w,
                cx,
            ),
            _ => {
                self.notice.done("已保存");
            }
        }
        if self.busy.is_none()
            && self.page == Page::Dictionary
            && op != Op::LoadTable
            && self.dict.loaded["id"] != self.dict.table
            && !self.dict.table.is_empty()
        {
            self.load_sheet(w, cx)
        }
        self.coach_witness(Some(op));
        self.coach_settle(w, cx);
    }

    pub fn run(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("请等待当前任务完成");
            cx.notify();
            return;
        }
        if self.ws.corpus.is_empty() && !self.graph.draft.has_table_source() {
            self.go(Page::Corpus, w, cx);
            self.notice.attention("请先添加文档或导入语料");
            return;
        }
        if self.run_memory_available(w, cx) {
            self.check_graph(false, w, cx);
        }
    }

    // Check before queuing an inspection and again when it finishes. A new
    // sample or a changed reserve can make the intervening budget stale.
    pub(crate) fn run_memory_available(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.live_budget().is_ok_and(|b| b.usable_bytes != Some(0)) {
            return true;
        }
        self.cancel_inspection(cx);
        self.open_monitor(w, cx);
        false
    }

    pub(crate) fn run_checked(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Avoid auto-saving a dirty workflow when there is no room to start.
        // The worker repeats this check independently at execution time.
        if !self.run_memory_available(w, cx) {
            return;
        }
        if let Some(reason) = self.prefs.run_warning(&self.graph.draft) {
            self.ask(
                Question::new(
                    "使用新版算法运行？",
                    reason,
                    if self.graph.dirty {
                        "保存修改并运行"
                    } else {
                        "本次运行"
                    },
                ),
                Confirm::Run,
                w,
                cx,
            );
        } else {
            self.start_workflow(w, cx);
        }
    }

    fn start_workflow(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let request = RunRequest::workflow(&self.graph.draft, self.graph.incremental);
        self.start_request(request, w, cx)
    }

    pub(crate) fn start_continuation(
        &mut self,
        choice: &workflow::Resume,
        stamp: &str,
        canvas: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut request = RunRequest::workflow(&self.graph.draft, self.graph.incremental);
        request.payload["resume"] = json!(choice);
        request.payload["resume_stamp"] = stamp.into();
        request.payload["canvas_hash"] = canvas.into();
        self.start_request(request, w, cx)
    }

    pub(crate) fn start_targets(
        &mut self,
        targets: &[workflow::Target],
        hash: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut request = RunRequest::workflow(&self.graph.draft, self.graph.incremental);
        request.payload["targets"] = json!(targets);
        request.payload["canvas_hash"] = hash.into();
        self.start_request(request, w, cx)
    }

    fn start_request(&mut self, request: RunRequest, w: &mut Window, cx: &mut Context<Self>) {
        if self.graph.dirty {
            self.run_after_save = Some(request);
            self.save_graph(w, cx)
        } else {
            self.send(Op::RunWorkflow, request.payload, w, cx)
        }
    }

    pub fn go(&mut self, page: Page, w: &mut Window, cx: &mut Context<Studio>) {
        let dest = if self.project().is_none()
            && !matches!(page, Page::Projects | Page::Models | Page::Settings)
        {
            Page::Projects
        } else {
            page
        };
        self.analysis.loading = None;
        self.analysis.evidence = None;
        self.analysis.comparison = None;
        let restore = self
            .analysis
            .quick
            .as_ref()
            .filter(|_| dest == Page::Corpus)
            .map(|m| {
                (
                    field(m, "return_query").to_owned(),
                    serde_json::from_value(m["return_sort"].clone()).unwrap_or_default(),
                )
            });
        if dest != Page::Results && self.analysis.quick.is_some() {
            self.quick_session.indices = Vec::new();
            self.analysis.sync(&self.ws, Op::LoadWorkspace);
            if let Some(engine) = &self.engine {
                let _ = engine.submit(Op::ClearQuick, json!({}));
            }
        }
        if dest != self.page {
            if self.page == Page::Workflow {
                self.graph.cancel_gesture();
            }
            if dest != Page::Projects || !self.reference_navigation() {
                self.coach_leave_courses(cx);
            }
        }
        if self.page != dest {
            self.graph.checking = None;
        }
        self.page = dest;
        for h in [&self.scroll, &self.aux, &self.inspector] {
            reset(h)
        }
        self.grid.reset();
        if let Some((query, sort)) = restore {
            self.grid.items.sort = sort;
            self.query = query.clone();
            self.search
                .update(cx, |input, cx| input.set_value(query, w, cx));
            self.rebuild_grid(cx);
        } else {
            self.clear_query(w, cx);
        }
        if let Some(panel) = &mut self.monitor.panel {
            // The opener may have disappeared with the old page.
            panel.previous = None;
        } else {
            w.focus(&self.focus, cx);
        }
        if dest == Page::Results {
            self.prefetch_result(w, cx);
        }
        if dest == Page::Dictionary
            && self.busy.is_none()
            && self.dict.loaded["id"] != self.dict.table
        {
            self.load_sheet(w, cx);
        }
        cx.notify()
    }
    pub fn clear_query(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", w, cx));
        self.rebuild_grid(cx)
    }
    pub fn ask(
        &mut self,
        question: Question,
        action: Confirm,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm
            .open(question.cancel_label("取消"), action, w, cx);
        cx.notify()
    }
    fn answer(&mut self, yes: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self.confirm.answer(yes, w, cx) {
            if matches!(
                action,
                Confirm::Run | Confirm::Submit(Op::RunExperimentMatrix, _)
            ) && self.prefs.acknowledge_upgrade()
            {
                self.save_preferences(cx);
            }
            match action {
                Confirm::Run => self.start_workflow(w, cx),
                Confirm::Submit(op, v) => self.send(op, v, w, cx),
                Confirm::Discard => self.graph.load(self.ws.workflow(), true),
                Confirm::Exit => w.remove_window(),
                Confirm::RemoveNode(id) => self.graph.remove(&id),
                Confirm::RemoveSet(ids) => self.graph.remove_set(&ids),
            }
        }
        cx.notify()
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.orb_keys_owned(w, cx) && (!self.orb_on_page() || self.orb_input_focused(w, cx)) {
            return;
        }
        if self.confirm.active() {
            if let Some(yes) = self.confirm.key(e, w, cx) {
                self.answer(yes, w, cx)
            }
            return;
        }
        if self.files.is_some()
            || self.find.is_some()
            || self.guide.is_some()
            || self.monitor.panel.is_some()
            || self.orb_input_focused(w, cx)
        {
            return;
        }
        let k = e.keystroke.key.as_str();
        let ctrl = e.keystroke.modifiers.control || e.keystroke.modifiers.platform;
        if self.page == Page::Workflow && (ctrl || k == "f5") {
            self.graph.cancel_drag();
        }
        if self.editor.is_some() {
            if k == "escape" {
                self.dismiss(w, cx)
            } else if k == "enter" && ctrl && !e.is_held {
                self.commit_form(w, cx)
            }
            return;
        }
        if k == "escape" && self.graph.checking.is_some() {
            self.cancel_inspection(cx);
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if ctrl && k == "p" && !e.is_held {
            self.open_finder(w, cx);
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.analysis.evidence.is_some() && self.page == Page::Results {
            if self.evidence_key(k, ctrl, w, cx) {
                cx.stop_propagation();
                w.prevent_default();
                return;
            }
            if !ctrl {
                return;
            }
        }
        if ctrl && !e.is_held {
            match k {
                n if matches!(n.parse::<usize>(), Ok(1..=9)) => {
                    self.go(Page::ALL[n.parse::<usize>().unwrap() - 1], w, cx)
                }
                "b" => self.collapse(cx),
                "d" if self.page == Page::Results && self.can_compare_counts() => {
                    self.compare_counts(w, cx)
                }
                "u" if e.keystroke.modifiers.shift && self.can_profile() => {
                    self.request_profile(w, cx)
                }
                "e" if e.keystroke.modifiers.shift && self.can_trace() => self.request_trace(w, cx),
                "e" if self.page == Page::Results => self.open_evidence(w, cx),
                "c" if self.page == Page::Results && self.focus.is_focused(w) => {
                    self.copy_result(e.keystroke.modifiers.shift, cx)
                }
                "n" => self.new_project("", w, cx),
                "i" if self.project().is_some() => self.pick_corpus(w, cx),
                "v" if self.accepts_files() && self.focus.is_focused(w) => {
                    let Some(content) = cx
                        .read_from_clipboard()
                        .and_then(gpui_liquid_glass::DropContent::from_clipboard)
                    else {
                        return;
                    };
                    self.dropped_files(&content, w, cx);
                }
                "s" if self.graph.dirty => self.save_graph(w, cx),
                "f5" if self.page == Page::Workflow => self.resume_selected(w, cx),
                "g" if self.page == Page::Workflow => self.component_manager(w, cx),
                "d" if self.page == Page::Workflow => self.branch_node(w, cx),
                "k" if self.page == Page::Workflow => {
                    self.check_graph(true, w, cx);
                }
                "z" | "y" if self.page == Page::Workflow && self.busy.is_none() => {
                    self.workflow_history(k == "y" || e.keystroke.modifiers.shift);
                    cx.notify()
                }
                "f" if !(self.page == Page::History && self.history.tab == 5)
                    && !(self.page == Page::Corpus
                        && (self.ws.corpus.is_empty() || self.import.active))
                    && matches!(
                        self.page,
                        Page::Corpus
                            | Page::Results
                            | Page::Dictionary
                            | Page::History
                            | Page::Experiments
                            | Page::Reviews
                    ) =>
                {
                    self.search.update(cx, |s, cx| s.focus(w, cx))
                }
                _ => return,
            }
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.search.focus_handle(cx).is_focused(w) {
            if k == "escape" {
                self.clear_query(w, cx);
                w.focus(&self.focus, cx);
                cx.notify()
            }
            return;
        }
        if k == "escape" && self.page == Page::Results && self.analysis.comparison.is_some() {
            self.exit_counts(w, cx);
            return;
        }
        // Only use Escape for the coach after focused controls, overlays,
        // searches, evidence and comparisons have had the key first.
        if self.practice_key(e, w, cx) {
            return;
        }
        if k == "f5" && !e.is_held && self.page == Page::Models {
            self.send(Op::ListModels, json!({}), w, cx);
            return;
        }
        if k == "f5" && !e.is_held && self.project().is_some() {
            if self.page == Page::Workflow && e.keystroke.modifiers.shift {
                self.run_to_selection(w, cx);
            } else {
                self.run(w, cx);
            }
            return;
        }
        if self.page == Page::History && self.history.tab == 5 {
            return;
        }
        if self.page == Page::Workflow {
            self.graph_key(k, w, cx)
        } else if matches!(
            self.page,
            Page::Corpus
                | Page::Dictionary
                | Page::Results
                | Page::Reviews
                | Page::History
                | Page::Experiments
        ) {
            self.grid_key(k, w, cx);
            self.practice_row_key(k, w, cx);
        }
    }
    fn collapse(&mut self, cx: &mut Context<Self>) {
        self.prefs.compact = !self.prefs.compact;
        self.save_preferences(cx)
    }
}
impl Studio {
    fn rail(&self, nav: f32, p: Palette, cx: &Context<Self>) -> Div {
        let compact = self.compact;
        let roomy = self.height > 716. && !compact;
        let mut rail = Tabs::new(
            "destinations",
            col()
                .w_full()
                .gap(px(if self.height < 620. { 1. } else { 4. })),
        )
        .vertical();
        for (i, page) in Page::ALL.into_iter().take(9).enumerate() {
            if matches!(i, 1 | 5) {
                if roomy {
                    rail.heading(
                        bold(
                            if i == 1 {
                                "工作台"
                            } else {
                                "分析与复核"
                            },
                            11.5,
                            muted(p),
                        )
                        .pl(px(12.))
                        .pt(px(12.))
                        .pb(px(4.)),
                    );
                } else if self.height > 618. {
                    rail.heading(div().bg(tint(p.muted, 33)).h(px(1.)).mx(px(8.)).my(px(4.)));
                }
            }
            let active = self.page == page;
            let fg = if active { p.blue } else { ink(p) };
            let label = page.label();
            rail.item(
                active,
                row()
                    .id(("page", i))
                    .aria_label(label)
                    .w_full()
                    .map(|d| self.orb_mark(d, coach::Subject::Page(page)))
                    .h(px(if self.height < 540. {
                        30.
                    } else if self.height < 620. {
                        34.
                    } else {
                        38.
                    }))
                    .gap(px(11.))
                    .when(compact, |d| d.justify_center())
                    .when(!compact, |d| d.px(px(12.)))
                    .child(icon(page.glyph(), 17.5, fg))
                    .when(!compact, |d| {
                        d.child(text(label, 14., fg).font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        }))
                        .child(gap())
                        .when(page == Page::Workflow && self.graph.dirty, |d| {
                            d.child(dot(p.amber))
                        })
                        .when(page == Page::Reviews && self.open_reviews() > 0, |d| {
                            d.child(badge(count(self.open_reviews()), teal(p)))
                        })
                    })
                    .tooltip(move |w, cx| {
                        Tooltip::new(format!("{label}  ·  Ctrl + {}", i + 1)).build(w, cx)
                    }),
                cx.listener(move |this, _, w, cx| this.go(page, w, cx)),
            );
        }
        sidebar(p)
            .h_full()
            .w(px(nav))
            .p(px(if compact { 8. } else { 12. }))
            .gap(px(if self.height < 620. {
                4.
            } else if self.height < 736. {
                6.
            } else {
                11.
            }))
            .child(
                row()
                    .h(px(if roomy { 58. } else { 40. }))
                    .gap(px(10.))
                    .flex_shrink_0()
                    .justify_center()
                    .child(brand_mark(if compact { 31. } else { 36. }))
                    .when(!compact, |d| {
                        d.pl(px(6.))
                            .child(
                                col()
                                    .child(bold("TextFlow", 21., ink(p)).line_height(px(23.)))
                                    .child(bold("S T U D I O", 9.5, muted(p)).line_height(px(14.))),
                            )
                            .child(gap())
                    }),
            )
            .child(rail)
            .child(gap())
            .child(div().mx(px(4.)).h(px(1.)).bg(tint(p.muted, 42)))
            .child(self.orb_mark(
                self.monitor_nav(p, cx).relative(),
                coach::Subject::Control("resource-open".into()),
            ))
            .child(self.orb_mark(
                self.model_nav(p, cx).relative(),
                coach::Subject::Page(Page::Models),
            ))
            .child(
                row()
                    .flex_shrink_0()
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("guide-open", &_bounds, _cx)
                    })
                    .child(
                        tap("guide-open")
                            .guided(self, p)
                            .aria_label("使用指南")
                            .w_full()
                            .h(px(33.))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(px(12.))
                            .gap(px(10.))
                            .hover(move |s| s.bg(tint(p.muted, 19)))
                            .child(icon(Icon::BookOpenText, 17., ink(p)))
                            .when(!compact, |d| {
                                d.px(px(12.))
                                    .child(text("使用指南", 14., ink(p)))
                                    .child(gap())
                                    .child(tiny("F1", p))
                            })
                            .tooltip(|w, cx| Tooltip::new("使用指南  ·  F1").build(w, cx))
                            .on_click(cx.listener(|s, _, w, cx| s.open_guide(w, cx))),
                    ),
            )
            .child(
                tap("settings-page")
                    .h(px(35.))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(px(12.))
                    .gap(px(10.))
                    .aria_label("设置")
                    .hover(move |s| s.bg(tint(p.muted, 19)))
                    .when(self.page == Page::Settings, |d| d.bg(tint(p.blue, 26)))
                    .map(|d| self.orb_mark(d, coach::Subject::Page(Page::Settings)))
                    .child(icon(Icon::Settings, 17., ink(p)))
                    .when(!compact, |d| {
                        d.px(px(12.))
                            .child(text("设置", 14., ink(p)))
                            .child(gap())
                            .child(tiny(format!("v{}", env!("CARGO_PKG_VERSION")), p))
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.go(Page::Settings, w, cx))),
            )
    }
    fn bar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let page = self.page;
        let has_project = self.project().is_some();
        let wide = self.panel_width >= 795.;
        let mut bar = row()
            .h(px(64.))
            .px(px(if wide { 21. } else { 14. }))
            .gap(px(9.))
            .flex_shrink_0()
            .child(
                tool(
                    "toggle-rail",
                    if self.compact {
                        Icon::PanelLeftOpen
                    } else {
                        Icon::PanelLeftClose
                    },
                    "侧栏  ·  Ctrl + B",
                    false,
                    cx,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, _, cx| s.collapse(cx))),
            )
            .child(page_title(page.label(), p));
        if has_project
            && !matches!(
                page,
                Page::Projects | Page::Models | Page::Settings | Page::Overview
            )
            && self.panel_width >= 987.
        {
            let name = clip(
                &self.project().unwrap().name,
                if self.panel_width > 1040. { 21 } else { 13 },
            );
            bar = bar.child(icon(Icon::ChevronRight, 13., p.faint)).child(
                link("project-shortcut", name, p)
                    .on_click(cx.listener(|this, _, w, cx| this.go(Page::Overview, w, cx))),
            );
        }
        bar = bar.child(
            if page == Page::Corpus && (self.import.active || !self.ws.corpus.is_empty()) {
                self.launcher_gap()
            } else {
                gap()
            },
        );
        if let Some(progress) = &self.progress {
            return bar
                .child(
                    mini("progress-monitor", Icon::Activity, "查看资源监控", p)
                        .on_click(cx.listener(|s, _, w, cx| s.open_monitor(w, cx))),
                )
                .child(
                    text(
                        if self.control.is_stopping() {
                            "正在停止，等待当前步骤结束…".into()
                        } else {
                            clip(&progress.message, if wide { 34 } else { 16 })
                        },
                        13.,
                        ink(p),
                    )
                    .truncate(),
                )
                .child(bold(
                    format!("{:.0}%", 100. * progress.progress.clamp(0., 1.)),
                    13.,
                    brand(p),
                ))
                .when(self.control.is_running(), |d| {
                    d.child(
                        row()
                            .flex_shrink_0()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("stop-run", &_bounds, _cx)
                            })
                            .child(link("stop-run", "停止", p).on_click(cx.listener(
                                |s, _, w, cx| {
                                    // The pressed control is removed on the next frame.
                                    // Keep the window's shortcut target alive when it goes.
                                    w.focus(&s.focus, cx);
                                    if !s.control.request_stop() {
                                        s.notice.attention("已进入保存阶段，请稍候")
                                    }
                                    cx.notify()
                                },
                            ))),
                    )
                });
        }
        if !self.ready {
            return bar;
        }
        let finder = tool(
            "find-all",
            Icon::TextSearch,
            "全局查找  ·  Ctrl + P",
            false,
            cx,
        )
        .guided(self, p)
        .on_click(cx.listener(|s, _, w, cx| s.open_finder(w, cx)));
        #[cfg(feature = "capture")]
        let finder = row()
            .flex_shrink_0()
            .on_children_prepainted(|bounds, _, cx| {
                gpui_liquid_glass::capture::record("find-all", &bounds, cx)
            })
            .child(finder);
        bar = bar.child(finder);
        let run = || {
            let checking = self.graph.checking.is_some();
            button(
                "run",
                if checking { Icon::X } else { Icon::Play },
                if checking {
                    "取消检查"
                } else if self.graph.dirty {
                    "保存并运行"
                } else {
                    "运行流程"
                },
                true,
                cx,
            )
            .guided(self, p)
            .on_click(cx.listener(move |s, _, w, cx| {
                if checking {
                    s.cancel_inspection(cx);
                } else {
                    s.run(w, cx);
                }
            }))
        };
        let import = |primary| {
            button("import", Icon::FileUp, "导入语料", primary, cx)
                .guided(self, p)
                .on_click(cx.listener(|s, _, w, cx| s.pick_corpus(w, cx)))
        };
        match page {
            Page::Projects => bar
                .child(
                    button("import-package", Icon::FolderInput, "导入项目包", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.pick_package(w, cx))),
                )
                .child(
                    button("create", Icon::Plus, "新建项目", true, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.new_project("", w, cx))),
                ),
            Page::Overview if has_project => bar
                .child(
                    tool("edit-project", Icon::Pencil, "编辑项目", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.edit_project(w, cx))),
                )
                .child(import(self.ws.corpus.is_empty()))
                .when(!self.ws.corpus.is_empty(), |d| d.child(run())),
            Page::Corpus if self.import.active => bar.child(
                row()
                    .flex_shrink_0()
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("back-corpus", &_bounds, _cx)
                    })
                    .child(
                        button("back-corpus", Icon::ArrowLeft, "返回语料库", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.import.discard();
                                s.go(Page::Corpus, w, cx)
                            })),
                    ),
            ),
            Page::Corpus if self.ws.corpus.is_empty() => bar.when(
                self.project().is_some_and(|pr| {
                    !pr.source_files.is_empty() || !pr.corpus_resources.is_empty()
                }),
                |d| {
                    d.child(
                        tool(
                            "show-resources",
                            Icon::Database,
                            "语料资源与来源文件",
                            false,
                            cx,
                        )
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.sources(w, cx))),
                    )
                },
            ),
            Page::Corpus => bar
                .when(!self.grid.items.visible.is_empty(), |bar| {
                    bar.child(
                        row()
                            .flex_shrink_0()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("quick", &_bounds, _cx)
                            })
                            .child(
                                button("quick", Icon::ChartNoAxesCombined, "快速统计", false, cx)
                                    .guided(self, p)
                                    .on_click(cx.listener(|s, _, w, cx| s.quick_form(w, cx))),
                            ),
                    )
                })
                .child(
                    button("new-document", Icon::Plus, "新建文档", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.edit_document(None, w, cx))),
                )
                .child(import(true)),
            Page::Dictionary => bar
                .child(
                    button("new-sheet", Icon::Plus, "新建词表", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.new_sheet(w, cx))),
                )
                .child(
                    button("add-entry", Icon::BookOpen, "添加词条", true, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.edit_entry(None, w, cx))),
                ),
            Page::Workflow => bar
                .when(self.graph.dirty, |d| {
                    d.child(
                        tool("discard", Icon::Undo2, "撤销所有未保存修改", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.ask(
                                    Question::new(
                                        "放弃未保存的修改？",
                                        "恢复到上次保存的流程。",
                                        "放弃修改",
                                    )
                                    .destructive(),
                                    Confirm::Discard,
                                    w,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        button("save-graph", Icon::Save, "保存", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.save_graph(w, cx))),
                    )
                })
                .child(run()),
            Page::Results if self.analysis.evidence.is_some() => bar
                .child(
                    button(
                        "back-results",
                        Icon::ArrowLeft,
                        if self.analysis.comparison.is_some() {
                            "返回对照"
                        } else {
                            "返回结果"
                        },
                        false,
                        cx,
                    )
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.close_evidence(w, cx))),
                )
                .child(
                    button("copy-evidence", Icon::Copy, "复制语境", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, _, cx| s.copy_evidence(cx))),
                )
                .child(
                    button("export-evidence", Icon::Download, "导出语境", true, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.export_evidence(w, cx))),
                ),
            Page::Results if self.analysis.comparison.is_some() => bar
                .child(
                    button("back-counts", Icon::ArrowLeft, "返回结果", false, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.exit_counts(w, cx))),
                )
                .child(
                    row()
                        .on_children_prepainted(|_bounds, _, _cx| {
                            #[cfg(feature = "capture")]
                            gpui_liquid_glass::capture::record("export-counts", &_bounds, _cx)
                        })
                        .child(
                            button("export-counts", Icon::Download, "导出对照", true, cx)
                                .guided(self, p)
                                .on_click(cx.listener(|s, _, w, cx| s.export_counts(w, cx))),
                        ),
                ),
            Page::Results if self.analysis.quick.is_some() => bar.child(
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("quick-actions", &_bounds, _cx)
                    })
                    .child(
                        button("end-quick", Icon::ArrowLeft, "返回语料库", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.back_to_corpus(w, cx))),
                    )
                    .child(
                        button("export-quick", Icon::Download, "导出统计", true, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.export_quick(w, cx))),
                    ),
            ),
            Page::Results if self.project().and_then(Project::latest).is_some() => bar
                .when(self.can_compare_counts(), |d| {
                    d.child(
                        row()
                            .on_children_prepainted(|_bounds, _, _cx| {
                                #[cfg(feature = "capture")]
                                gpui_liquid_glass::capture::record("compare-counts", &_bounds, _cx)
                            })
                            .child(
                                button("compare-counts", Icon::GitCompare, "对照", false, cx)
                                    .guided(self, p)
                                    .on_click(cx.listener(|s, _, w, cx| s.compare_counts(w, cx))),
                            ),
                    )
                })
                .when(self.export.is_some(), |d| {
                    d.child(
                        tool("recent-export", Icon::FolderOpen, "最近导出", false, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.export_detail(w, cx))),
                    )
                })
                .child(
                    button("export", Icon::Download, "导出结果", true, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.export_form(w, cx))),
                ),
            Page::Reviews => bar.child(
                button("new-review", Icon::Plus, "新建复核", true, cx)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.new_review(w, cx))),
            ),
            Page::Experiments => {
                if self.graph.checking.is_some() {
                    bar.child(
                        button("cancel-experiment-check", Icon::X, "取消检查", false, cx)
                            .on_click(cx.listener(|s, _, _, cx| s.cancel_inspection(cx))),
                    )
                } else {
                    bar.child(
                        button(
                            "grid-experiment",
                            Icon::TableProperties,
                            "组合实验",
                            false,
                            cx,
                        )
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.grid_experiment(None, w, cx))),
                    )
                    .child(
                        button("new-experiment", Icon::Plus, "新建实验", true, cx)
                            .guided(self, p)
                            .on_click(cx.listener(|s, _, w, cx| s.new_experiment(w, cx))),
                    )
                }
            }
            Page::Models => bar.child(self.model_commands(p, cx)),
            Page::Settings => bar.child(tiny("TextFlow Studio", p)),
            _ => bar.child(run()),
        }
    }

    fn document(&self, p: Palette, cx: &Context<Self>) -> Div {
        if !self.ready {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(17.))
                .p(px(24.))
                .child(brand_mark(54.))
                .child(bold("TextFlow Studio", 24., ink(p)))
                .child(text(
                    if self.error.is_some() {
                        "工作区暂时不可用"
                    } else {
                        "正在准备项目与节点目录…"
                    },
                    14.,
                    muted(p),
                ))
                .when(self.error.is_some(), |d| {
                    d.child(button("retry", Icon::RefreshCw, "重试", true, cx).on_click(
                        cx.listener(|s, _, w, cx| s.send(Op::LoadWorkspace, json!({}), w, cx)),
                    ))
                });
        }
        match self.page {
            Page::Projects => self.projects(p, cx),
            Page::Overview => self.overview(p, cx),
            Page::Corpus if self.import.active => self.import_page(p, cx),
            Page::Corpus => self.corpus(p, cx),
            Page::Dictionary => self.dictionaries(p, cx),
            Page::Workflow => self.workflow(p, cx),
            Page::Results => self.results(p, cx),
            Page::History => self.runs(p, cx),
            Page::Reviews => self.reviews(p, cx),
            Page::Experiments => self.experiments(p, cx),
            Page::Models => self.model_page(p, cx),
            Page::Settings => self.preferences(p, cx),
        }
    }
}

impl Render for Studio {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coach_witness(None);
        let p = Palette::get(cx);
        let size = w.viewport_size();
        let width = f32::from(size.width);
        self.height = f32::from(size.height);
        self.compact = width < 951. || self.prefs.compact;
        let nav = if self.compact {
            59.
        } else if self.prefs.nav_width > 0. {
            self.prefs.nav_width.clamp(168., 250.)
        } else {
            193.
        };
        let edge = if width < 900. || self.height < 620. {
            9.
        } else {
            14.
        };
        self.panel_width = width - nav - 3. * edge;
        self.graph
            .layout(self.panel_width, self.height - 2. * edge - 65.);
        self.orb_prepare(w, cx);
        // Keep frequent workflow commands reachable while the receipt is
        // visible, including at the smallest supported window width.
        let placement = if self.page == Page::Workflow {
            Placement::Workspace {
                sidebar: nav + 2. * edge + self.graph.tree_width(),
            }
        } else {
            Placement::Bottom
        };
        let notice = self
            .notice
            .layer(placement, w, cx, |s| &mut s.notice)
            .map(|d| self.orb_mark(d, coach::Subject::Feedback))
            .filter(|_| {
                self.editor.is_none() && self.guide.is_none() && self.monitor.panel.is_none()
            });
        let confirm = self.confirm.layer(w, cx, Self::answer);
        let editor = self.editor.as_ref().map(|e| e.render(w, p, self, cx));
        let bar = self.bar(p, cx);
        #[cfg(feature = "capture")]
        let bar = bar.on_children_prepainted(|bounds, _, cx| {
            gpui_liquid_glass::capture::record("page-bar", &bounds, cx)
        });
        let document = self.document(p, cx);
        let document = if self.has_file_drop_zone() {
            // Keep the same two-pixel border, child IDs and scroll position
            // while a dialog or a background task temporarily blocks drops.
            let enabled = self.accepts_files() && confirm.is_none();
            gpui_liquid_glass::drop_zone(
                "corpus-drop",
                "拖放语料文件，预览后确认导入",
                p,
                cx.listener(Self::dropped_files),
            )
            .can_drop(move |_, _, _| enabled)
            .guided(self, p)
            .w_full()
            .flex_1()
            .min_h_0()
            .child(document)
            .into_any_element()
        } else {
            document.into_any_element()
        };
        let body = workbench_panel(p)
            .h_full()
            .flex_1()
            .child(bar)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(1.))
                    .flex_shrink_0()
                    .bg(rgb(line(p)))
                    .when_some(self.progress.as_ref(), |d, progress| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .bottom_0()
                                .h(px(2.5))
                                .w(relative(progress.progress.clamp(0.02, 1.)))
                                .bg(rgb(brand(p))),
                        )
                    }),
            )
            .when_some(self.error.as_ref(), |d, error| {
                d.child(
                    row()
                        .px(px(16.))
                        .py(px(5.))
                        .w_full()
                        .flex_shrink_0()
                        .gap(px(8.))
                        .bg(tint(p.minus, 22))
                        .child(icon(Icon::CircleAlert, 16., p.minus))
                        .child(text(error.clone(), 13., p.minus).flex_1().truncate())
                        .child(link("error-info", "详情", p).on_click(cx.listener(
                            |s, _, w, cx| {
                                s.show(
                                    Form::new(
                                        "操作未完成",
                                        vec![Item::note(
                                            "引擎信息",
                                            s.error.clone().unwrap_or_default(),
                                        )],
                                    ),
                                    w,
                                    cx,
                                )
                            },
                        )))
                        .child(
                            mini("error-close", Icon::X, "收起", p).on_click(cx.listener(
                                |s, _, _, cx| {
                                    s.error = None;
                                    cx.notify()
                                },
                            )),
                        ),
                )
            })
            .child(document);
        // GPUI 0.3 resolves tooltip requests in reverse prepaint order, after
        // overlays. A pending hover on the opener can outlive its click.
        // An empty fallback immediately before each modal masks older requests
        // while letting controls in the topmost modal show their own tips.
        let orb = self.orb_layer(p, w, cx);
        let add_modal = |parent: Div, layer: Div| {
            let fallback = self.modal_tooltip.clone();
            parent
                .child(
                    canvas(
                        move |_, w, _| {
                            w.set_tooltip(fallback);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute(),
                )
                .child(layer)
        };
        studio_typography(row(), cx)
            .relative()
            .size_full()
            .bg(p.base())
            .text_size(px(14.))
            .text_color(rgb(ink(p)))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::overlay_key))
            .on_key_down(cx.listener(Self::key))
            .when(p.glass, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui_liquid_glass::surfaces::Scene::Alpine.background(p))
                        .child(div().size_full().bg(tint(
                            if p.dark { 0x0f1b30 } else { 0xe7f3ff },
                            if p.dark { 152 } else { 162 },
                        ))),
                )
            })
            .child(
                row()
                    .size_full()
                    .p(px(edge))
                    .gap(px(edge))
                    .child(self.orb_region(self.rail(nav, p, cx), "navigation"))
                    .child(body),
            )
            .when_some(editor, add_modal)
            .children(notice)
            .when_some(
                self.find
                    .as_ref()
                    .filter(|find| !find.in_orb())
                    .map(|find| find.render(w, p, cx)),
                add_modal,
            )
            .when_some(
                self.guide
                    .as_ref()
                    .map(|guide| guide.render(w, p, self, cx)),
                add_modal,
            )
            .when_some(self.file_layer(w, p, cx), add_modal)
            .when_some(self.monitor_view(w, p, cx), add_modal)
            .when_some(confirm, add_modal)
            // A picker can defer a second overlay of its own. Queue the assistant
            // last in that round too. Only the actual card and ball occlude input.
            .when_some(orb, |root, layer| {
                let priority = gpui_liquid_glass::gpui::base::TOP_PRIORITY + 2;
                root.child(
                    deferred(deferred(layer).with_priority(priority)).with_priority(priority),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{RunRequest, Workflow, json, run_payload};

    #[test]
    fn a_confirmed_legacy_run_preserves_the_stored_profile_and_run_mode() {
        let flow = Workflow {
            workflow_id: "old".into(),
            ..Default::default()
        };
        let mut copied = flow.clone();
        copied.mark_native().unwrap();
        let request = RunRequest::workflow(&flow, true);
        assert_eq!(request.workflow_id, flow.workflow_id);
        assert_eq!(
            request.payload,
            json!({"execution_mode":"rust","run_mode":"incremental"})
        );
        assert_eq!(
            run_payload(&flow, json!({"experiment_id":"A"})),
            json!({"experiment_id":"A","execution_mode":"rust"})
        );
        assert!(!flow.native_profile());
        assert_eq!(
            RunRequest::workflow(&copied, false).payload,
            json!({"run_mode":"full"})
        );
        assert_eq!(
            run_payload(&copied, json!({"experiment_id":"B"})),
            json!({"experiment_id":"B"})
        );
    }
}
