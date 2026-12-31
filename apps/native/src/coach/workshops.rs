//! Guided practice on the active project. The existing Task dispatcher owns
//! all actions and confirmations. This module only describes and observes them.
use super::{FormRole, Stage, tasks::Task};
use crate::{Op, Page, Studio, Value, clip, corpus::Scope, field, rows, workflow::Preset};
use textflow_core::{concordance::Target, result_key};

const BGE: &str = "bge-small-zh-v1.5";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Route {
    Quick,
    Corpus,
    Dictionary,
    Evidence,
    Experiment,
    Semantic,
    History,
    Settings,
}

pub(crate) const ROUTES: &[Route] = &[
    Route::Quick,
    Route::Corpus,
    Route::Dictionary,
    Route::Evidence,
    Route::Experiment,
    Route::Semantic,
    Route::History,
    Route::Settings,
];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Stop {
    pub(crate) task: Task,
}

#[derive(Default)]
pub(crate) struct Targets {
    request: Option<Task>,
    accepted: Option<Task>,
    quick: String,
    workflow: String,
    source: Option<Origin>,
}

impl Targets {
    pub(crate) fn reset(&mut self, route: Route) {
        self.request = None;
        self.accepted = None;
        match route {
            Route::Quick => self.quick.clear(),
            Route::Semantic => self.workflow.clear(),
            Route::Evidence => self.source = None,
            _ => {}
        }
    }
}

// Only opaque, engine-generated IDs go into the bookmark. Search terms and
// the user's selected text stay in memory and must be rechecked on reopen.
struct Origin {
    run: String,
    key: String,
    target: Target,
}

impl Origin {
    fn selected(&self, s: &Studio) -> bool {
        s.page == Page::Results
            && s.analysis.key == self.key
            && s.analysis.comparison.is_none()
            && s.analysis.quick.is_none()
            && s.project()
                .and_then(|p| p.latest())
                .is_some_and(|r| r["run_id"] == self.run)
            && s.evidence_target().as_ref() == Some(&self.target)
    }

    fn proposal(&self, task: &Value) -> bool {
        task["target_ref"]["run_id"] == self.run
            && task["target_ref"]["result_key"] == self.key
            && task["payload"]["source_term"] == self.target.term
            && matches!(
                field(task, "review_type"),
                "dictionary_patch" | "keyword_merge"
            )
    }
}

fn subject(s: &Studio) -> &str {
    s.coach.book.as_ref().map_or("", |b| b.subject.as_str())
}

fn primary(ids: &str) -> &str {
    ids.lines().next().unwrap_or_default()
}

fn member(ids: &str, id: &str) -> bool {
    !id.is_empty() && ids.lines().skip(1).any(|saved| saved == id)
}

impl Studio {
    #[cfg(feature = "capture")]
    pub(crate) fn workshop_ready(&self) -> Option<bool> {
        let stop = self.workshop_stop()?;
        Some(self.coach.witnessed || stop.ready(self, None))
    }

    pub(crate) fn workshop_navigation(&self) -> Option<Page> {
        if !self.coach.lesson() {
            return None;
        }
        let stop = self.workshop_stop()?;
        let page = stop.task.page();
        (self.page != page && !self.coach.witnessed && !stop.ready(self, None)).then_some(page)
    }

    fn workshop_stop(&self) -> Option<Stop> {
        let Stage::Workshop(route, index) = self.coach.active_stage()? else {
            return None;
        };
        (self.coach.project == self.pid()).then_some(route.steps()[index])
    }

    pub(crate) fn workshop_request(&mut self, op: Op, data: &Value) {
        self.coach.workshop.request = self
            .workshop_stop()
            .filter(|stop| {
                !self.coach.witnessed
                    && !stop.accepts(None)
                    && stop.accepts(Some(op))
                    && stop.blocked(self).is_none()
                    && stop.request_matches(
                        subject(self),
                        self.coach.workshop.source.as_ref(),
                        data,
                    )
            })
            .map(|stop| stop.task);
    }

    pub(crate) fn workshop_observe(&mut self, op: Op, data: &Value) {
        use Task::*;
        let request = self.coach.workshop.request.take();
        let previous = self.coach.workshop.accepted.take();
        let Some(stop) = self.workshop_stop() else {
            return;
        };
        // The append reply identifies the table, the subsequent load gives
        // us the generated entry ID in insertion order (before UI sorting).
        if op == Op::LoadTable
            && previous == Some(NewEntry)
            && stop.task == NewEntry
            && let Some(b) = &mut self.coach.book
            && data["id"] == primary(&b.subject)
            && let Some(entry) = rows(&data["entries"]).last()
            && !field(entry, "id").is_empty()
        {
            b.subject = format!("{}\n{}", primary(&b.subject), field(entry, "id"));
            return;
        }
        if request != Some(stop.task) || !stop.accepts(Some(op)) {
            return;
        }
        let Some(book) = &mut self.coach.book else {
            return;
        };
        let id = primary(&book.subject);
        match stop.task {
            SaveView => book.subject = field(data, "id").into(),
            NewSheet => book.subject = field(data, "table_id").into(),
            NewEntry if data["table_id"] != id => return,
            SubmitReview => book.subject = field(&data["task"], "review_id").into(),
            NewExperiment => book.subject = field(&data["experiment"], "experiment_id").into(),
            RunExperiment => {
                if data["experiment"]["experiment_id"] != id || rows(&data["runs"]).len() < 2 {
                    return;
                }
                let mut ids = id.to_owned();
                for run in rows(&data["runs"]) {
                    if run["status"] != "completed" || field(run, "run_id").is_empty() {
                        return;
                    }
                    ids.push('\n');
                    ids.push_str(field(run, "run_id"));
                }
                book.subject = ids;
            }
            PreviewArtifact if data["run_id"] != id => return,
            ExamplePlugin if data["manifest"]["id"] != "studio.term-share" => return,
            _ => {}
        }
        self.coach.workshop.accepted = Some(stop.task);
    }

    pub(crate) fn workshop_mark(&mut self, route: Route, index: usize) {
        use Task::*;
        let id = match route.steps()[index].task {
            Plan => self
                .project()
                .and_then(|p| p.run_history.get(self.history.index))
                .map(|run| field(run, "run_id").to_owned()),
            VerifyModel => {
                self.coach
                    .workshop
                    .workflow
                    .clone_from(&self.graph.draft.workflow_id);
                None
            }
            Semantic => added_semantic(self).map(str::to_owned),
            Evidence => {
                if let Some(reader) = &self.analysis.evidence {
                    let data = &reader.data;
                    self.coach.workshop.source = Some(Origin {
                        run: data.run_id.clone().unwrap_or_default(),
                        key: data.result_key.clone(),
                        target: data.target.clone(),
                    });
                }
                None
            }
            Quick => {
                if let Some(meta) = &self.analysis.quick {
                    self.coach.workshop.quick = field(meta, "input_sha256").to_owned();
                }
                None
            }
            _ => None,
        };
        if let Some(id) = id
            && let Some(book) = &mut self.coach.book
        {
            book.subject = id;
        }
    }
}

impl Route {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Quick => "快速统计一组文档",
            Self::Corpus => "保存并重用语料视图",
            Self::Dictionary => "补充项目停用词",
            Self::Evidence => "从词项追到原文并提交复核",
            Self::Experiment => "只改一个参数做对照",
            Self::Semantic => "校验模型并接入语义分析",
            Self::History => "查执行计划与历史产物",
            Self::Settings => "查看资源与插件权限",
        }
    }

    pub(crate) fn keywords(self) -> &'static str {
        match self {
            Self::Quick => "快速统计 快速分析 临时统计 试算 词频 词条 共现 清洗规则 参数 输入指纹",
            Self::Corpus => "语料库 保存视图 固定样本 语料范围 年份筛选 文档信息 全部字段 原文",
            Self::Dictionary => "词表中心 新建词表 词表增补 停用词 停用规则 添加词条 词典 去噪",
            Self::Evidence => "查语境 上下文 查原文 追溯 证据 全文 提交复核 复核队列 词条修订 KWIC",
            Self::Experiment => "对照实验 实验方案 参数实验 改参数 最小词频 基准 对比两次运行 差异",
            Self::Semantic => {
                "模型中心 离线模型 内置模型 校验模型 中文向量 BGE 语义分析 主题地图 检查工作流"
            }
            Self::History => "运行记录 历史结果 执行计划 缓存 复用 运行节点 产物预览 归档 中间表",
            Self::Settings => "设置 离线指南 资源监控 系统内存 预留 插件权限 随包示例 校验值 Wasm",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Quick => "选定范围，临时计算词频，核对篇数、启用规则数和统计参数。",
            Self::Corpus => "把一次筛选保存到项目，再按视图找到原文，工作流输入保持原样。",
            Self::Dictionary => "新建项目词表，保存一条停用规则，核对原词、备注与启用状态。",
            Self::Evidence => "从正式结果查语境，把有依据的修订建议放入队列，留待人工决定。",
            Self::Experiment => "保存方案，确认后分组运行，对比两组结果。最后一组成为当前结果。",
            Self::Semantic => "离线校验中文向量模型，确认后把语义任务接到草稿，预检资源需求。",
            Self::History => "沿运行记录找到处理节点，打开当时保存的数据，核对实际输出。",
            Self::Settings => "查离线指南和实时内存，检查随包插件的来源与权限，按 Esc 退出安装。",
        }
    }

    pub(crate) fn steps(self) -> &'static [Stop] {
        macro_rules! steps {
            ($($task:ident),+) => { &[$(Stop { task: Task::$task }),+] };
        }
        match self {
            Self::Quick => steps!(AllDocuments, Quick, QuickDetails),
            Self::Corpus => steps!(AllDocuments, SaveView, ChooseView, DocumentInfo),
            Self::Dictionary => steps!(Stopwords, NewSheet, NewEntry, EntryInfo),
            Self::Evidence => steps!(
                Evidence,
                EvidenceText,
                CloseEvidence,
                SubmitReview,
                ReviewInfo
            ),
            Self::Experiment => steps!(NewExperiment, RunExperiment, CompareRuns),
            Self::Semantic => steps!(RefreshModels, VerifyModel, Semantic, Check),
            Self::History => steps!(Plan, RunNodes, Artifacts, PreviewArtifact),
            Self::Settings => steps!(Guide, Monitor, ExamplePlugin),
        }
    }

    // Entry conditions only. For example, a semantic edit deliberately makes
    // the graph dirty. Each later task rechecks its own live prerequisites.
    pub(crate) fn blocked(self, s: &Studio) -> Option<&'static str> {
        if s.analysis.quick.is_some() {
            return Some("临时统计仍在显示，请按需导出，再点「返回语料库」。");
        }
        if s.project().is_none() {
            return Some("请先打开一个项目，或从首页完成一节练习。");
        }
        match self {
            Self::Quick | Self::Corpus => Task::AllDocuments.blocked(s),
            Self::Dictionary => Task::Stopwords.blocked(s),
            Self::Evidence if s.analysis.comparison.is_some() => {
                Some("请按 Esc 返回正式结果表，再从词项查语境。")
            }
            Self::Evidence => evidence_key(s)
                .is_none()
                .then_some("请先运行包含分词和词频、共现或关键词的流程，生成可查语境的结果。"),
            Self::Experiment => Task::NewExperiment.blocked(s).or_else(|| {
                if s.ws.corpus.is_empty() {
                    return Some("请先向项目添加文档，再运行对照实验。");
                }
                let flow = s.ws.workflow()?;
                let variable = flow.nodes.iter().filter(|n| !n.bypassed()).any(|n| {
                    s.ws.definition(&n.node_type).is_some_and(|def| {
                        def.params
                            .iter()
                            .any(|p| matches!(p.kind.as_str(), "number" | "boolean" | "enum"))
                    })
                });
                (!variable).then_some("请先保存带可调参数的流程，例如在分词后接入「过滤词项」。")
            }),
            Self::Semantic if s.graph.dirty => {
                Some("请先保存或撤销已有的流程修改，再练习添加语义任务。")
            }
            Self::Semantic => Task::Semantic.blocked(s).or_else(|| {
                (s.ws.corpus.is_empty() || s.graph.draft.semantic_inputs(Preset::Map).is_empty())
                    .then_some("请先添加文档，在工作流中接入语料输入节点。")
            }),
            Self::History => Task::Plan.blocked(s).or_else(|| {
                let runs = &s.project()?.run_history;
                runs.iter()
                    .all(|r| rows(&r["artifacts"]).is_empty())
                    .then_some("请先运行工作流并保留节点产物。")
            }),
            Self::Settings => None,
        }
    }

    // Restore prerequisites that disappeared with a window or a session.
    // A completed path stays complete, and a lost selection alone must never
    // send the user back to creating a second view, sheet or experiment.
    pub(crate) fn resume_index(self, s: &Studio, index: usize) -> usize {
        use Task::*;
        let Some(stop) = self.steps().get(index) else {
            return index;
        };
        let Some(project) = s.project() else {
            return index;
        };
        let rewind = match stop.task {
            QuickDetails if s.analysis.quick.is_none() => Quick,
            ChooseView | DocumentInfo if project.corpus_views.is_empty() => SaveView,
            DocumentInfo
                if !project
                    .corpus_views
                    .iter()
                    .any(|v| s.import.scope.view().is_some_and(|id| v["id"] == id)) =>
            {
                ChooseView
            }
            NewEntry | EntryInfo => {
                let mut editable = project
                    .dictionary_set
                    .collections
                    .get("stopwords")
                    .into_iter()
                    .flat_map(|c| &c.tables)
                    .filter(|t| t.editable && !t.built_in)
                    .peekable();
                if editable.peek().is_none() {
                    NewSheet
                } else if !editable.any(|t| t.entry_count > 0) {
                    NewEntry
                } else {
                    return index;
                }
            }
            EvidenceText if s.analysis.evidence.is_none() || s.coach.workshop.source.is_none() => {
                Evidence
            }
            CloseEvidence | SubmitReview
                if s.coach.workshop.source.is_none()
                    || s.analysis.evidence.is_none()
                        && (s.page != Page::Results || s.evidence_target().is_none()) =>
            {
                Evidence
            }
            ReviewInfo if project.review_tasks.is_empty() => Evidence,
            RunExperiment | CompareRuns if project.experiment_specs.is_empty() => NewExperiment,
            CompareRuns if project.run_history.len() < 2 => RunExperiment,
            Check if !has_semantics(s) => VerifyModel,
            Semantic
                if !s.models.verified(BGE)
                    || s.graph.draft.workflow_id != s.coach.workshop.workflow =>
            {
                VerifyModel
            }
            PreviewArtifact if s.page != Page::History || s.history.tab != 3 => Artifacts,
            _ => return index,
        };
        self.earlier(index, rewind)
    }

    fn earlier(self, index: usize, required: Task) -> usize {
        if index >= self.steps().len() {
            return index;
        }
        self.steps()[..index]
            .iter()
            .position(|s| s.task == required)
            .unwrap_or(index)
    }
}

fn has_semantics(s: &Studio) -> bool {
    s.graph
        .draft
        .nodes
        .iter()
        .any(|n| !n.bypassed() && n.node_type.starts_with("semantic_"))
}

fn added_semantic(s: &Studio) -> Option<&str> {
    let saved = s.ws.workflow()?;
    s.graph
        .draft
        .nodes
        .iter()
        .rev()
        .find(|n| {
            !n.bypassed()
                && n.node_type.starts_with("semantic_")
                && saved.node(&n.node_id).is_none()
                && s.graph
                    .draft
                    .edges
                    .iter()
                    .any(|edge| edge.to_node == n.node_id)
        })
        .map(|node| node.node_id.as_str())
}

// Resolve the same branch as Studio::evidence_target. A second branch's
// kept-token table cannot supply evidence for the first branch.
fn traceable(run: &Value, key: &str, preview: &Value) -> bool {
    if !rows(preview)
        .iter()
        .any(|row| Target::for_row(key, row).is_some())
    {
        return false;
    }
    let route = run["execution_plan"]["analysis_outputs"][key]["route"]
        .as_u64()
        .unwrap_or(1);
    let needed = result_key("filtered_documents", route as usize);
    rows(&run["artifacts"])
        .iter()
        .any(|a| a["kind"] == "table" && a["result_key"] == needed)
}

fn evidence_key(s: &Studio) -> Option<&str> {
    let p = s.project()?;
    let run = p.latest()?;
    p.result_keys()
        .into_iter()
        .find(|&key| traceable(run, key, &p.results[key]))
}

fn experiment_pair(runs: &[Value]) -> bool {
    let [.., a, b] = runs else { return false };
    !field(a, "experiment_id").is_empty()
        && a["experiment_id"] == b["experiment_id"]
        && a["status"] == "completed"
        && b["status"] == "completed"
        && !field(a, "variant_label").is_empty()
        && !field(b, "variant_label").is_empty()
        && a["variant_label"] != b["variant_label"]
}

fn example(plugins: &[Value]) -> Option<&Value> {
    plugins.iter().find(|p| {
        p["manifest"]["id"] == "studio.term-share"
            && !p["path"].is_string()
            && !field(p, "sha256").is_empty()
    })
}

fn selected_id(s: &Studio, key: &str, id: &str) -> bool {
    !id.is_empty() && s.selected().is_some_and(|row| row[key] == id)
}

fn current_run(s: &Studio) -> Option<&Value> {
    s.project()?.run_history.get(s.history.index)
}

fn current_sheet(s: &Studio, id: &str) -> bool {
    !id.is_empty()
        && s.page == Page::Dictionary
        && s.dict.kind == "stopwords"
        && s.dict.table == id
        && s.edit_target().is_some_and(|sheet| sheet.id == id)
}

fn selected_entry(s: &Studio, ids: &str) -> bool {
    current_sheet(s, primary(ids))
        && s.dict.loaded["id"] == primary(ids)
        && s.selected()
            .is_some_and(|row| member(ids, field(&row, "id")))
}

impl Stop {
    pub(crate) fn action(self, s: &Studio) -> Task {
        if self.task == Task::ExamplePlugin && example(&s.ws.wasm_plugins).is_some() {
            Task::PluginInfo
        } else {
            self.task
        }
    }

    fn request_matches(self, ids: &str, origin: Option<&Origin>, data: &Value) -> bool {
        use Task::*;
        let id = primary(ids);
        match self.task {
            NewSheet => data["kind"] == "stopwords" && data["operation"] == "create",
            NewEntry => {
                !id.is_empty()
                    && data["kind"] == "stopwords"
                    && data["operation"] == "append"
                    && data["table_id"] == id
                    && rows(&data["entries"]).len() == 1
            }
            SubmitReview => origin.is_some_and(|src| src.proposal(&data["task"])),
            NewExperiment => {
                field(&data["experiment"], "experiment_id").is_empty()
                    && rows(&data["experiment"]["variant_matrix"]).len() >= 2
            }
            RunExperiment => !id.is_empty() && data["experiment_id"] == id,
            CompareRuns => {
                data["left_run_id"] != data["right_run_id"]
                    && member(ids, field(data, "left_run_id"))
                    && member(ids, field(data, "right_run_id"))
            }
            VerifyModel => data["model_id"] == BGE,
            _ => true,
        }
    }

    pub(crate) fn blocked(self, s: &Studio) -> Option<&'static str> {
        use Task::*;
        let ids = subject(s);
        let id = primary(ids);
        let targets = &s.coach.workshop;
        let mismatch = match self.task {
            QuickDetails
                if s.analysis.quick.as_ref().is_none_or(|v| {
                    targets.quick.is_empty() || v["input_sha256"] != targets.quick
                }) =>
            {
                "本次临时统计已关闭或更换。请从练习进度返回「快速统计当前列表」。"
            }
            ChooseView
                if id.is_empty()
                    || s.project()
                        .is_none_or(|p| !p.corpus_views.iter().any(|v| v["id"] == id)) =>
            {
                "本次保存的视图已不在项目中。请从进度返回「保存当前语料视图」。"
            }
            DocumentInfo if s.import.scope.view() != Some(id) || id.is_empty() => {
                "请先在语料范围中切回本次保存的视图，再选一篇文档。"
            }
            NewSheet if s.page != Page::Dictionary || s.dict.kind != "stopwords" => {
                "请到词表中心切回「停用词」，再新建本次练习的项目表。"
            }
            NewEntry | EntryInfo if !current_sheet(s, id) || s.dict.loaded["id"] != id => {
                "请切回「停用词」，选中本次练习创建的项目表，等词条加载完成。"
            }
            EntryInfo if !selected_entry(s, ids) => {
                "请选中刚保存的那条停用词，再查看详情。若已删除，请从进度返回「添加词条」。"
            }
            Evidence if s.analysis.quick.is_some() || s.analysis.comparison.is_some() => {
                "请回到正式结果表，退出临时统计或对照，再选词查语境。"
            }
            EvidenceText | CloseEvidence | SubmitReview
                if targets.source.as_ref().is_none_or(|src| !src.selected(s)) =>
            {
                "请回到本次核对的结果行。需要改用另一词项时，从进度返回「查选中词项的语境」。"
            }
            ReviewInfo if s.page == Page::Reviews && !selected_id(s, "review_id", id) => {
                "请选择本次提交的那条复核建议，再查看完整记录。"
            }
            RunExperiment
                if s.page == Page::Experiments && !selected_id(s, "experiment_id", id) =>
            {
                "请选中本次创建的实验方案，再核对参数。需要更换方案时，请回到「新建对照实验」。"
            }
            CompareRuns if ids.lines().count() < 3 => {
                "请从进度返回「运行选中实验」，确认至少两组参数完成运行。"
            }
            Semantic
                if s.graph.draft.workflow_id != targets.workflow || !s.models.verified(BGE) =>
            {
                "工作流或模型状态已变化。请从进度返回「校验默认中文向量模型」。"
            }
            Check
                if s.graph
                    .draft
                    .node(id)
                    .is_none_or(|n| n.bypassed() || !n.node_type.starts_with("semantic_")) =>
            {
                "本次添加的语义节点已移除或停用。请恢复该节点或返回「添加语义分析」。"
            }
            Plan if s.page == Page::History
                && current_run(s).is_some_and(|r| rows(&r["artifacts"]).is_empty()) =>
            {
                "这次运行没有可预览的产物。请选择保存了产物的运行，再查看计划。"
            }
            RunNodes | Artifacts | PreviewArtifact
                if current_run(s).is_none_or(|r| id.is_empty() || r["run_id"] != id) =>
            {
                "请切回查看计划时的运行记录。要检查其他记录，请从进度返回「查看执行计划」。"
            }
            PreviewArtifact
                if s.page == Page::History
                    && s.history.tab == 3
                    && !selected_id(s, "run_id", id) =>
            {
                "请在本次运行的「产物」中选中一条归档记录。"
            }
            _ => return self.action(s).blocked(s),
        };
        Some(mismatch)
    }

    pub(crate) fn how(self, s: &Studio) -> String {
        use Task::*;
        if self.task == Evidence
            && s.analysis.comparison.is_none()
            && s.analysis.evidence.is_none()
            && s.analysis.quick.is_none()
            && (s.page != Page::Results || s.evidence_target().is_none())
            && let Some(key) = evidence_key(s)
        {
            return format!(
                "选「{}」的一行，按 Ctrl+E。若没有命中，换一个保留词再试。",
                clip(&s.result_title(key), 20)
            );
        }
        if let Some(reason) = self.blocked(s) {
            if let Some(project) = s.project() {
                let id = primary(subject(s));
                match self.task {
                    NewEntry | EntryInfo
                        if !current_sheet(s, id)
                            && let Some(sheet) = project
                                .dictionary_set
                                .collections
                                .get("stopwords")
                                .and_then(|c| c.tables.iter().find(|t| t.id == id)) =>
                    {
                        return format!(
                            "请切回「停用词」中的「{}」。这一步只使用本次练习创建的表。",
                            clip(&sheet.name, 20)
                        );
                    }
                    RunExperiment
                        if let Some(spec) = project
                            .experiment_specs
                            .iter()
                            .find(|item| item["experiment_id"] == id)
                            && s.page == Page::Experiments
                            && !selected_id(s, "experiment_id", id) =>
                    {
                        return format!(
                            "请先选中本次保存的「{}」，核对各组参数后再运行。",
                            clip(field(spec, "name"), 20)
                        );
                    }
                    RunNodes | Artifacts | PreviewArtifact
                        if current_run(s).is_none_or(|run| run["run_id"] != id)
                            && let Some(i) =
                                project.run_history.iter().position(|r| r["run_id"] == id) =>
                    {
                        return format!(
                            "本次查看的是第 {} 次运行。请在运行记录中切回它，再继续核对。",
                            i + 1
                        );
                    }
                    _ => {}
                }
            }
            return reason.into();
        }
        match self.task {
            AllDocuments => format!("项目有 {} 篇文档。把语料范围切到「全部语料」，清空搜索，下一步再选研究范围。", s.ws.corpus.len()),
            Quick => format!("当前列表有 {} 篇。可先按年份或搜索词缩小范围。点「快速统计」。要保留只出现一次的词，把「最低词频」设为 1，再点「开始统计」。", s.grid.items.visible.len()),
            QuickDetails if let Some(meta) = &s.analysis.quick => format!(
                "统计了 {} 篇，启用 {} 条规则。在「统计详情」里核对最低词频。两次统计的「输入指纹」不同，说明输入有变化。返回语料库前记得导出要保留的表。",
                meta["document_count"], meta["enabled_rules"]
            ),
            SaveView => format!("当前有 {} 篇。按年份或关键词筛选后点「保存为语料视图」，填名称，勾选使用当前筛选的文档，点「保存视图」。", s.grid.items.visible.len()),
            ChooseView if let Some(view) = s.project().and_then(|p| p.corpus_views.iter().find(|v| v["id"] == subject(s))) =>
                format!("点「语料范围」，选刚保存的「{}」。核对篇数。如果列表是空的，先检查年份和其他筛选条件。",clip(field(view,"name"),16)),
            DocumentInfo => format!("视图中有 {} 篇。选一篇点「全部字段」，核对年份、标题和原文是否符合研究范围。", s.grid.items.visible.len()),
            Stopwords => "在词表中心切到「停用词」。先想一个高频却无助于区分主题的词，下一步单独建表。".into(),
            NewSheet => "点「新建词表」，选「停用词」，起一个能说明用途的名称再创建。内置表保持原样。".into(),
            NewEntry if let Some(sheet) = s.edit_target() => format!("点「添加词条」，核对写入「{}」。填原词和理由再保存。若只想试填，先取消勾选「启用词条」。", clip(&sheet.name, 15)),
            EntryInfo => "选刚保存的词，点「词条详情」，核对原词、备注和启用状态。已启用的规则在下次应用词表时生效。".into(),
            Evidence if let Some(target) = s.evidence_target() => format!("已选「{}」。按 Ctrl+E，找一处能解释这个词在文中含义的用法。", clip(&target.label(), 18)),
            EvidenceText if let Some(reader) = &s.analysis.evidence => format!("命中 {} 篇文档。上下键换文档，按 Enter 看原文，记下文档编号和原始写法。", reader.data.documents.len()),
            SubmitReview => "在原结果行点「提交复核」。选「词条修订」，写明文档编号与依据，保留选中的原词，点「加入队列」。".into(),
            ReviewInfo => "打开刚提交建议的「完整记录」，核对原词和依据。建议仍待复核，无需点「应用修改」。".into(),
            NewExperiment if let Some(node) = s.graph.draft.nodes.iter().find(|n| n.node_type == "filter_terms" && !n.bypassed()) => {
                let test = if node.config["min_term_frequency"] == 3 { 1 } else { 3 };
                format!("点「新建实验」，命名，变量选「最小词频」。点「设置取值」，勾选基准，另填 {test}，再保存实验。")
            },
            RunExperiment if let Some(spec) = s.selected() => format!("已选「{}」共 {} 组。点「运行实验」核对方案，确认后才开始。每组都会归档，最后一组成为当前结果。", clip(field(&spec,"name"), 12), rows(&spec["variant_matrix"]).len()),
            CompareRuns if let Some(project) = s.project() => {
                let ids=subject(s);
                let mut positions=project.run_history.iter().enumerate().rev()
                    .filter_map(|(i,r)| member(ids,field(r,"run_id")).then_some(i+1));
                if let (Some(b),Some(a))=(positions.next(),positions.next()) {
                    format!("点「对比」，选本次实验的两组，例如第 {a}、{b} 次运行。先核对篇数，再看产物行数差。差值为对照减基准。")
                } else { self.task.how().into() }
            },
            VerifyModel => format!("在 BGE Small 中文 FP32 项点「校验」。本次检查{}，等待 SHA-256 校验通过。", if s.bundled_model(BGE) {"随包文件"} else {"用户库副本"}),
            Semantic => "点「语义分析」，可选「主题地图」。核对接入位置、向量模型和推理引擎，再点「添加到工作流」。".into(),
            Check => "按 Ctrl+K 核对文档数、模型和内存预估。可用 Ctrl+Z 撤销草稿修改，确认要保留时再保存或运行。".into(),
            Plan => "在运行记录中选择一次运行，点「计划」。找出处理路径，查看哪些计算复用了之前的结果。".into(),
            RunNodes => "保持同一次运行，点「节点」。找一个分析节点，记下名称、耗时和输出摘要。".into(),
            Artifacts => "点「产物」，按输出节点和类型找到对应记录。行数代表当时保存的总量。".into(),
            PreviewArtifact if let Some(n) = s.selected().and_then(|row| row["row_count"].as_u64()) => format!("所选产物记录了 {n} 行。双击该记录，核对归档字段和样例值，预览行数可能少于总数。"),
            Guide => "按 F1 打开离线指南，搜索「给系统留多少内存」，读完按 Esc 返回，再看本机情况。".into(),
            Monitor => "按 Ctrl+Shift+M 打开资源监控，比较系统可用内存和任务预估。保留现有设置，按 Esc 返回。".into(),
            ExamplePlugin if let Some(plugin) = example(&s.ws.wasm_plugins) => format!(
                "示例已安装。查看「{}」的详情，核对版本和校验值（{}），按 Esc 返回，无需更改开关。",
                clip(field(&plugin["manifest"],"name"),12),clip(field(plugin,"sha256"),12)),
            ExamplePlugin => "在设置中点「查看随包示例」，核对插件来源、权限和校验值。这里只检查，按 Esc 关闭确认框。".into(),
            _ => self.task.how().into(),
        }
    }

    // A command completing before this stop started is never evidence of a
    // new write, calculation or verification. In particular LoadTable is not
    // an edit, even when it brings an already populated sheet into view.
    fn accepts(self, event: Option<Op>) -> bool {
        use Task::*;
        let needed = match self.task {
            Quick => Op::QuickAnalyze,
            SaveView => Op::CreateCorpusView,
            NewSheet | NewEntry => Op::EditTable,
            Evidence => Op::Concordance,
            SubmitReview => Op::CreateReviewTask,
            NewExperiment => Op::SaveExperimentSpec,
            RunExperiment => Op::RunExperimentMatrix,
            CompareRuns => Op::CompareRuns,
            RefreshModels => Op::ListModels,
            VerifyModel => Op::VerifyModel,
            PreviewArtifact => Op::LoadArtifactPreview,
            ExamplePlugin => Op::InspectPlugin,
            _ => return true,
        };
        event == Some(needed)
    }

    pub(crate) fn ready(self, s: &Studio, event: Option<Op>) -> bool {
        use Task::*;
        if self.task == ExamplePlugin
            && let Some(plugin) = example(&s.ws.wasm_plugins)
        {
            return s.page == Page::Settings
                && s.editor.as_ref().is_some_and(|e| {
                    e.form.has_role(FormRole::PluginDetails)
                        && e.form
                            .fields
                            .iter()
                            .any(|f| f.value == field(plugin, "sha256"))
                });
        }
        if !self.accepts(event)
            || (!self.accepts(None) && s.coach.workshop.accepted != Some(self.task))
        {
            return false;
        }
        let ids = subject(s);
        let id = primary(ids);
        let dialog = |role| s.editor.as_ref().is_some_and(|e| e.form.has_role(role));
        let corpus = s.page == Page::Corpus && !s.import.active;
        let results = s.page == Page::Results
            && s.analysis.quick.is_none()
            && s.analysis.comparison.is_none();
        let history = |tab| s.page == Page::History && s.history.tab == tab;
        let same_run = || current_run(s).is_some_and(|r| !id.is_empty() && r["run_id"] == id);
        let source = || {
            s.coach
                .workshop
                .source
                .as_ref()
                .is_some_and(|src| src.selected(s))
        };
        match self.task {
            AllDocuments => {
                corpus
                    && s.import.scope == Scope::All
                    && s.query.is_empty()
                    && !s.ws.corpus.is_empty()
            }
            Quick => s.page == Page::Results && s.analysis.quick.is_some(),
            QuickDetails => self.blocked(s).is_none() && dialog(FormRole::QuickDetails),
            SaveView => {
                corpus
                    && !id.is_empty()
                    && s.project()
                        .is_some_and(|p| p.corpus_views.iter().any(|view| view["id"] == id))
            }
            ChooseView => {
                corpus
                    && !id.is_empty()
                    && s.import.scope.view() == Some(id)
                    && s.editor.is_none()
                    && s.grid.job.is_none()
                    && !s.grid.items.visible.is_empty()
            }
            DocumentInfo => {
                corpus
                    && !id.is_empty()
                    && s.import.scope.view() == Some(id)
                    && dialog(FormRole::DocumentDetails)
            }
            Stopwords => s.page == Page::Dictionary && s.dict.kind == "stopwords",
            NewSheet | NewEntry => {
                current_sheet(s, id)
                    && s.edit_target()
                        .is_some_and(|sheet| (sheet.entry_count == 0) == (self.task == NewSheet))
            }
            EntryInfo => selected_entry(s, ids) && dialog(FormRole::EntryDetails),
            Evidence => {
                results
                    && s.analysis.evidence.as_ref().is_some_and(|reader| {
                        let data = &reader.data;
                        !data.documents.is_empty()
                            && data.result_key == s.analysis.key
                            && s.evidence_target().as_ref() == Some(&data.target)
                            && data.run_id.as_deref().is_some_and(|id| {
                                s.project()
                                    .and_then(|p| p.latest())
                                    .is_some_and(|r| r["run_id"] == id)
                            })
                    })
            }
            EvidenceText => {
                source()
                    && s.analysis
                        .evidence
                        .as_ref()
                        .and_then(|view| view.data.documents.get(view.doc))
                        .is_some_and(|doc| {
                            doc.keyword_source.is_empty()
                                && s.editor
                                    .as_ref()
                                    .is_some_and(|e| e.form.displays_source(&doc.id, &doc.original))
                        })
            }
            CloseEvidence => source() && s.analysis.evidence.is_none(),
            SubmitReview => {
                s.page == Page::Reviews
                    && s.project().is_some_and(|p| {
                        p.review_tasks.last().is_some_and(|record| {
                            let source = &record["target_ref"];
                            record["status"] == "open"
                                && !id.is_empty()
                                && record["review_id"] == id
                                && !field(source, "result_key").is_empty()
                                && p.latest()
                                    .is_some_and(|run| run["run_id"] == source["run_id"])
                        })
                    })
            }
            ReviewInfo => {
                s.page == Page::Reviews
                    && selected_id(s, "review_id", id)
                    && dialog(FormRole::ReviewDetails)
            }
            NewExperiment => {
                s.page == Page::Experiments
                    && !id.is_empty()
                    && s.project().is_some_and(|p| {
                        p.experiment_specs.iter().any(|e| e["experiment_id"] == id)
                    })
            }
            RunExperiment => {
                results
                    && s.project().is_some_and(|p| {
                        experiment_pair(&p.run_history)
                            && p.latest().is_some_and(|r| {
                                r["experiment_id"] == id && member(ids, field(r, "run_id"))
                            })
                    })
            }
            CompareRuns => s.page == Page::History && dialog(FormRole::RunComparison),
            RefreshModels => s.page == Page::Models,
            VerifyModel => s.page == Page::Models && s.models.verified(BGE),
            Semantic => {
                s.page == Page::Workflow
                    && s.graph.dirty
                    && self.blocked(s).is_none()
                    && added_semantic(s).is_some()
            }
            Check => {
                s.page == Page::Workflow
                    && dialog(FormRole::WorkflowCheck { ready: true })
                    && self.blocked(s).is_none()
            }
            Plan => {
                history(5) && current_run(s).is_some_and(|run| !rows(&run["artifacts"]).is_empty())
            }
            RunNodes => history(1) && same_run(),
            Artifacts => history(3) && same_run(),
            PreviewArtifact => history(4) && same_run() && !s.history.artifact_id.is_empty(),
            Guide => s.guide.is_some(),
            Monitor => s.monitor.panel.is_some(),
            ExamplePlugin => s.page == Page::Settings && dialog(FormRole::InstallPlugin),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routes_are_distinct_bookmarkable_and_only_request_confirmed_actions() {
        let mut titles = std::collections::HashSet::new();
        for &route in ROUTES {
            assert!(titles.insert(route.title()));
            assert!(route.keywords().split_whitespace().count() >= 5);
            assert!(!route.description().is_empty());
            assert!((3..=5).contains(&route.steps().len()));
            let saved = serde_json::to_value(route).unwrap();
            assert_eq!(serde_json::from_value::<Route>(saved).unwrap(), route);
            for stop in route.steps() {
                assert!(!matches!(
                    stop.task,
                    Task::Run
                        | Task::Save
                        | Task::EndQuick
                        | Task::InstallPlugin
                        | Task::RemoveUserModel
                        | Task::AcceptReview
                        | Task::RejectReview
                        | Task::DeleteProject
                        | Task::DeleteDocument
                        | Task::DeleteEntry
                        | Task::DeleteView
                ));
            }
        }
    }

    #[test]
    fn form_open_or_later_refresh_cannot_count_as_a_successful_edit() {
        for (route, index, reply) in [
            (Route::Dictionary, 1, Op::EditTable),
            (Route::Dictionary, 2, Op::EditTable),
            (Route::Evidence, 3, Op::CreateReviewTask),
            (Route::Experiment, 1, Op::RunExperimentMatrix),
            (Route::Semantic, 1, Op::VerifyModel),
            (Route::Settings, 2, Op::InspectPlugin),
        ] {
            let step = route.steps()[index];
            assert!(step.accepts(Some(reply)));
            assert!(!step.accepts(None));
            assert!(!step.accepts(Some(Op::LoadTable)));
        }
    }

    #[test]
    fn lost_previews_rewind_only_to_an_earlier_prerequisite() {
        assert_eq!(Route::Quick.earlier(2, Task::Quick), 1);
        assert_eq!(Route::Corpus.earlier(3, Task::ChooseView), 2);
        assert_eq!(Route::History.earlier(3, Task::Artifacts), 2);
        assert_eq!(Route::Evidence.earlier(3, Task::Evidence), 0);
        for &route in ROUTES {
            let end = route.steps().len();
            let first = route.steps()[0].task;
            assert_eq!(route.earlier(end, first), end);
            assert_eq!(route.earlier(0, route.steps()[1].task), 0);
        }
    }

    #[test]
    fn evidence_requires_the_correct_token_route_and_a_real_target() {
        let run = json!({"execution_plan":{"analysis_outputs":{"frequency_table":{"route":2}}},
            "artifacts":[{"kind":"table","result_key":"filtered_documents"}]});
        let row = json!([{"term":"轨道交通"}]);
        assert!(!traceable(&run, "frequency_table", &row));
        let mut right = run;
        right["artifacts"][0]["result_key"] = json!(result_key("filtered_documents", 2));
        assert!(traceable(&right, "frequency_table", &row));
        assert!(traceable(
            &right,
            "frequency_table",
            &json!([{"term":""},{"term":"出行"}])
        ));
        assert!(!traceable(&right, "frequency_table", &json!([])));
        assert!(!traceable(&right, "frequency_table", &json!([{"term":""}])));
    }

    #[test]
    fn experiment_must_finish_two_different_variants_of_the_same_plan() {
        let a = json!({"experiment_id":"A","variant_label":"基准","status":"completed"});
        let mut b = a.clone();
        assert!(!experiment_pair(&[a.clone(), b.clone()]));
        b["variant_label"] = json!("最低词频 = 2");
        assert!(experiment_pair(&[a.clone(), b.clone()]));
        b["experiment_id"] = json!("B");
        assert!(!experiment_pair(&[a, b]));
    }

    #[test]
    fn dictionary_edits_require_the_created_stopword_sheet_and_single_append() {
        let create = Route::Dictionary.steps()[1];
        let append = Route::Dictionary.steps()[2];
        let mut data = json!({"kind":"stopwords","operation":"create"});
        assert!(create.request_matches("", None, &data));
        assert!(!append.request_matches("sheet", None, &data));
        data = json!({"kind":"stopwords","operation":"append","table_id":"sheet","entries":[{"source":"本文"}]});
        assert!(append.request_matches("sheet", None, &data));
        assert!(!append.request_matches("other", None, &data));
        for operation in ["remove", "update", "enable"] {
            data["operation"] = json!(operation);
            assert!(!append.request_matches("sheet", None, &data));
        }
        data["kind"] = json!("phrase_lexicon");
        data["operation"] = json!("append");
        assert!(!append.request_matches("sheet", None, &data));
        assert!(member("sheet\nentry-A", "entry-A"));
        assert!(!member("sheet\nentry-A", "entry-B"));
    }

    #[test]
    fn a_proposal_for_a_different_result_or_word_is_not_this_review() {
        let source = Origin {
            run: "run-A".into(),
            key: "frequency_table".into(),
            target: Target::for_row("frequency_table", &json!({"term":"交通"})).unwrap(),
        };
        let task = json!({"target_ref":{"run_id":"run-A","result_key":"frequency_table"},
                "review_type":"dictionary_patch","payload":{"source_term":"交通"}});
        assert!(source.proposal(&task));
        for (key, value) in [("run_id", "run-B"), ("result_key", "frequency_table__2")] {
            let mut wrong = task.clone();
            wrong["target_ref"][key] = json!(value);
            assert!(!source.proposal(&wrong));
        }
        let mut wrong = task;
        wrong["payload"]["source_term"] = json!("公共交通");
        assert!(!source.proposal(&wrong));
    }

    #[test]
    fn compare_only_two_distinct_runs_from_the_confirmed_matrix() {
        let execute = Route::Experiment.steps()[1];
        let compare = Route::Experiment.steps()[2];
        assert!(!execute.request_matches("plan-A", None, &json!({"experiment_id":"plan-B"})));
        let ids = "plan-A\nrun-1\nrun-2\nrun-3";
        for (left, right, valid) in [
            ("run-1", "run-3", true),
            ("run-2", "run-2", false),
            ("other", "run-1", false),
            ("plan-A", "run-1", false),
        ] {
            assert_eq!(
                compare.request_matches(
                    ids,
                    None,
                    &json!({"left_run_id":left,"right_run_id":right})
                ),
                valid
            );
        }
    }

    #[test]
    fn recognize_only_the_installed_example_never_an_installation_prompt() {
        let entries = json!([
            {"manifest":{"id":"other"},"sha256":"other"},
            {"manifest":{"id":"studio.term-share"},"path":"term-share.wasm","sha256":"preview"},
            {"manifest":{"id":"studio.term-share"},"sha256":"installed"},
        ]);
        let list = rows(&entries);
        assert!(example(&list[..2]).is_none());
        assert_eq!(example(list).unwrap()["sha256"], "installed");
    }
}
