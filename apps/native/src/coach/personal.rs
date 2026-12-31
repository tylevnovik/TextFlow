//! Personal practice follows the same importer, graph editor and results as
//! ordinary work. Only the coach cursor and an optional reading acknowledgement
//! change here. The learner makes every edit and confirms every operation.
use super::{Bookmark, Stage, Track, plan, receipts::Formats};
use crate::{
    Context, Op, Page, Studio, Value, Window, Workflow, Workspace, clip,
    corpus::Import as PreviewState, field, rows,
};
use anyhow::{Result, ensure};
use plan::Step as Edit;

const TABLE: &str = "frequency_table";
const PROTECT: &str =
    "当前工作流与这条词频练习不一致。可以收起精灵继续自己的工作，或按 Ctrl+N 新建空白项目。";
const EMPTY: &str = "没有词通过筛选。请检查正文，把「过滤词项」的最小词长和最小词频都设为 1。需要数字时关闭「过滤纯数字」，应用修改后按 F5。";
const CHECK_FIELDS: &str = "没有可导入的行。点「字段映射与正文」，用原文件的列名填写正文列，核对必填列和表头行，再更新预览。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Preview,
    Map,
    Import,
    Graph(Edit),
    Save,
    Run,
    Inspect,
    Evidence,
    Export,
    Complete,
}
use Step::*;

pub(crate) const PATH: &[Step] = &[
    Preview,
    Map,
    Import,
    Graph(Edit::Sources),
    Graph(Edit::Prepare),
    Graph(Edit::Analyze),
    Graph(Edit::Wire),
    Graph(Edit::Arrange),
    Save,
    Run,
    Inspect,
    Evidence,
    Export,
    Complete,
];

/// Session-only. Do not put the selected paths, reader options, or excerpt
/// into lesson preferences. Reopening a preview always requires a new review.
#[derive(Default)]
pub(crate) struct Personal {
    project: String,
    workflow: String,
    reviewed: Option<Value>,
    run: String,
    revision: String,
    exported: String,
}

pub(super) fn example(s: &Studio) -> bool {
    s.teaching_project()
        || s.has_example_track()
        || s.short_project()
        // A copied exercise may have lost its local bookmark. The importer
        // checks the source digest and all expected records, never its name.
        || (0..super::COURSES.len()).any(|course| s.coach_imported(course))
}

fn blank(flow: &Workflow) -> bool {
    flow.native_profile()
        && !flow.workflow_id.is_empty()
        && flow.nodes.is_empty()
        && flow.edges.is_empty()
        && flow
            .meta
            .get("groups")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
}

fn bare_project(s: &Studio) -> bool {
    s.project()
        .is_some_and(|p| p.workflow_definitions.len() == 1 && p.run_history.is_empty())
        && s.ws.workflow().is_some_and(blank)
}

pub(super) fn can_start(s: &Studio) -> bool {
    !s.pid().is_empty()
        && !example(s)
        && bare_project(s)
        && !s.graph.dirty
        && !s.import.active
        && s.analysis.quick.is_none()
        && s.ws.workflow() == Some(&s.graph.draft)
}

pub(super) fn can_resume(s: &Studio) -> bool {
    s.coach.personal.bound(s)
}

fn succeeded<'a>(ws: &'a Workspace, workflow: &str) -> Option<&'a Value> {
    let project = ws.current_project.as_ref()?;
    let run = project.latest()?;
    (project.active_workflow_id == workflow
        && run["status"] == "completed"
        && run["target_scope"].is_null()
        && run["workflow_id"] == workflow
        && run["experiment_id"].is_null()
        && run["project_id"] == project.id
        && !field(run, "run_id").is_empty()
        && run["processed_document_count"] == ws.corpus.len()
        && !ws.corpus.is_empty())
    .then_some(run)
}

fn export_matches(receipt: &Value, run: &str, count: usize) -> bool {
    let mut formats = Formats::default();
    !field(receipt, "export_dir").is_empty()
        && rows(&receipt["missing_formats"]).is_empty()
        && formats.observe(receipt, run, 0)
        && formats.matches(run, 0, count as u64)
}

impl Personal {
    pub(crate) fn bind(s: &Studio) -> Self {
        if example(s) {
            return Self::default();
        }
        let workflow = s.graph.draft.workflow_id.clone();
        let mut state = Self {
            project: s.pid().to_owned(),
            workflow,
            ..Default::default()
        };
        if let Some(book) = s.remembered(Track::Personal) {
            state.restore(book, &s.ws);
        }
        state
    }
    fn restore(&mut self, book: &Bookmark, ws: &Workspace) {
        if book.track != Track::Personal {
            return;
        }
        if !book.workflow.is_empty() {
            self.workflow.clone_from(&book.workflow);
        }
        self.exported.clear();
        self.run.clone_from(&book.first);
        self.revision.clone_from(&book.revision);
        if !self.current(ws) {
            self.run.clear();
            self.revision.clear();
        } else if self.run == book.exported {
            self.exported.clone_from(&self.run);
        }
    }
    /// A run id and the project revision are enough to detect a changed
    /// document without retaining or hashing a copy of the user's corpus.
    fn current(&self, ws: &Workspace) -> bool {
        !self.run.is_empty()
            && !self.revision.is_empty()
            && ws
                .current_project
                .as_ref()
                .is_some_and(|p| p.id == self.project && p.updated_at == self.revision)
            && succeeded(ws, &self.workflow).is_some_and(|run| run["run_id"] == self.run)
    }
    pub(super) fn stamp(&self, book: &mut Bookmark, ws: &Workspace) {
        if book.track != Track::Personal {
            return;
        }
        if book.workflow.is_empty() {
            book.workflow.clone_from(&self.workflow);
        }
        if self.current(ws) {
            book.first.clone_from(&self.run);
            book.revision.clone_from(&self.revision);
            book.exported.clone_from(&self.exported);
        } else {
            book.first.clear();
            book.revision.clear();
            book.exported.clear();
        }
    }
    fn bound(&self, s: &Studio) -> bool {
        !self.project.is_empty()
            && self.project == s.pid()
            && !example(s)
            && s.project()
                .is_some_and(|p| p.workflow_definitions.len() == 1)
            && plan::example_graph(s, 0, &self.workflow).is_ok()
    }
    fn approved(&self, import: &PreviewState) -> bool {
        self.reviewed
            .as_ref()
            .is_some_and(|request| import.confirmation().as_ref().ok() == Some(request))
    }
    pub(crate) fn observe(&mut self, op: Op, v: &Value, ws: &Workspace) {
        if self.project.is_empty()
            || ws
                .current_project
                .as_ref()
                .is_none_or(|p| p.id != self.project)
        {
            return;
        }
        if matches!(op, Op::InspectSources | Op::ImportProjectFiles) {
            self.reviewed = None;
        }
        match op {
            Op::SaveProject
            | Op::ImportProjectFiles
            | Op::UpdateCorpusDocument
            | Op::DeleteCorpusDocument
            | Op::EditTable
            | Op::ImportDictionarySheet
            | Op::ResolveReviewTask
            | Op::RunExperimentMatrix => {
                self.run.clear();
                self.revision.clear();
                self.exported.clear();
            }
            Op::RunWorkflow => {
                self.run = succeeded(ws, &self.workflow)
                    .filter(|run| run["run_id"] == v["run_id"])
                    .map_or("", |run| field(run, "run_id"))
                    .into();
                self.revision = ws
                    .current_project
                    .as_ref()
                    .map_or("", |p| &p.updated_at)
                    .into();
                self.exported.clear();
            }
            Op::ExportProject
                if self.current(ws)
                    && ws
                        .current_project
                        .as_ref()
                        .and_then(|p| p.result_counts.get(TABLE))
                        .is_some_and(|&count| export_matches(v, &self.run, count)) =>
            {
                self.exported.clone_from(&self.run)
            }
            _ => {}
        }
    }
}

fn imported(s: &Studio) -> bool {
    !s.import.active && !s.ws.corpus.is_empty()
}

fn saved(s: &Studio) -> bool {
    !s.graph.dirty
        && s.ws.workflow() == Some(&s.graph.draft)
        && plan::status(s, 0, Edit::Wire).unwrap_or(false)
}

fn table_count(s: &Studio, personal: &Personal) -> Option<usize> {
    if !personal.current(&s.ws) || !saved(s) {
        return None;
    }
    let run = s.project()?.latest()?;
    let count = s
        .project()?
        .result_counts
        .get(TABLE)
        .copied()
        .unwrap_or_default();
    if count == 0
        || rows(&run["artifacts"]).iter().any(|a| {
            a["kind"] == "table"
                && a["result_key"] == TABLE
                && a["run_id"] == personal.run
                && a["row_count"] == count
        })
    {
        Some(count)
    } else {
        None
    }
}

fn frequency(row: &Value) -> Option<&Value> {
    let df = row["df"].as_u64()?;
    (!field(row, "term").trim().is_empty() && df > 0 && row["tf"].as_u64()? >= df).then_some(row)
}

fn first(tables: &Value) -> Option<&Value> {
    frequency(rows(&tables[TABLE]).first()?)
}

fn result(s: &Studio) -> Option<&Value> {
    if table_count(s, &s.coach.personal)? == 0 {
        return None;
    }
    first(&s.project()?.results)
}

fn on_table(s: &Studio) -> bool {
    s.page == Page::Results
        && s.analysis.quick.is_none()
        && s.analysis.comparison.is_none()
        && s.analysis.key == TABLE
}

fn visible_index(items: &textflow_core::table::Selection) -> Option<usize> {
    items
        .selected
        .filter(|&id| items.position(id).is_some())
        .or_else(|| items.visible.first().copied())
}

fn current_index(s: &Studio) -> Option<usize> {
    if !on_table(s) || s.grid.job.is_some() || s.analysis.loading.is_some() {
        return None;
    }
    let index = visible_index(&s.grid.items)?;
    frequency(s.record(index)?.as_ref())?;
    Some(index)
}

fn selected(s: &Studio) -> bool {
    result(s).is_some()
        && current_index(s).is_some_and(|id| s.grid.items.selected == Some(id))
        && s.evidence_target().is_some()
}

fn filtered_empty(s: &Studio) -> bool {
    on_table(s)
        && s.grid.job.is_none()
        && s.analysis.loading.is_none()
        && !s.query.is_empty()
        && s.grid.items.visible.is_empty()
}

fn evidence(s: &Studio) -> bool {
    let Some(reader) = &s.analysis.evidence else {
        return false;
    };
    let data = &reader.data;
    let Some(index) = current_index(s) else {
        return false;
    };
    selected(s)
        && data.run_id.as_deref() == Some(s.coach.personal.run.as_str())
        && data.result_key == TABLE
        && s.evidence_target().as_ref() == Some(&data.target)
        && s.cell(index, "tf") == data.occurrences
        && s.cell(index, "df") == data.documents.len()
}

fn index(step: Step) -> usize {
    PATH.iter()
        .position(|&x| x == step)
        .expect("personal lesson step")
}

fn import_step(state: &Personal, preview: &PreviewState, has_documents: bool) -> Option<Step> {
    if preview.active {
        Some(if state.approved(preview) { Import } else { Map })
    } else if has_documents {
        None
    } else {
        Some(Preview)
    }
}

fn result_step(previous: Step, same_run: bool, reading: bool, exported: bool) -> Step {
    if reading {
        Evidence
    } else if !same_run || !matches!(previous, Evidence | Export | Complete) {
        Inspect
    } else if exported {
        Complete
    } else {
        Export
    }
}

// A direct import, saving early, using ports instead of the menu and running
// with F5 are all valid. Re-evaluate after undo and preview cancellation too.
fn progress(s: &Studio, state: &Personal, previous: Step, same_run: bool, reading: bool) -> Step {
    if let Some(step) = import_step(state, &s.import, !s.ws.corpus.is_empty()) {
        return step;
    }
    for edit in [Edit::Sources, Edit::Prepare, Edit::Analyze, Edit::Wire] {
        if !plan::status(s, 0, edit).unwrap_or(false) {
            return Graph(edit);
        }
    }
    // Arrangement is optional. An already saved and usable workflow must not
    // send someone back to change the placement of their own nodes.
    if !saved(s) {
        return if previous == Save || plan::status(s, 0, Edit::Arrange).unwrap_or(false) {
            Save
        } else {
            Graph(Edit::Arrange)
        };
    }
    if table_count(s, state).is_none_or(|n| n == 0)
        || s.project().is_none_or(|p| first(&p.results).is_none())
    {
        return Run;
    }
    result_step(previous, same_run, reading, state.exported == state.run)
}

pub(crate) fn resume_index(s: &Studio, saved_index: usize) -> usize {
    // On project activation the live coach can still refer to another project.
    // Only consult the newly installed workspace and its own stored receipts.
    let state = Personal::bind(s);
    let previous = PATH.get(saved_index).copied().unwrap_or(Preview);
    index(progress(s, &state, previous, state.current(&s.ws), false))
}

impl Studio {
    pub(super) fn personal_update(&mut self, cx: &mut Context<Self>) {
        if !self.orb_guiding()
            || !self.coach_can_act()
            || self.analysis.quick.is_some()
            || self.grid.job.is_some()
            || self.analysis.loading.is_some()
            || !self.coach.lesson()
        {
            return;
        }
        let Some(book) = self
            .coach
            .book
            .as_ref()
            .filter(|b| b.track == Track::Personal)
        else {
            return;
        };
        let state = &self.coach.personal;
        if !state.bound(self) {
            return;
        }
        let next = progress(
            self,
            state,
            PATH[book.index],
            book.first == state.run,
            self.analysis.evidence.is_some() && evidence(self),
        );
        let next = index(next);
        let (run, exported) = if state.current(&self.ws) {
            (state.run.as_str(), state.exported.as_str())
        } else {
            ("", "")
        };
        if next == book.index && book.first == run && book.exported == exported {
            return;
        }
        if let Some(book) = self.coach.book.as_mut() {
            book.index = next;
            self.coach.personal.stamp(book, &self.ws);
        }
        self.coach.message.clear();
        self.coach_store(cx);
    }
    pub(super) fn personal_confirmation(&self) -> Option<&'static str> {
        (self.coach.active_stage() == Some(Stage::Personal(Map))
            && self.page == Page::Corpus
            && self.coach.personal.bound(self)
            && self.import.confirmation().is_ok()
            && self.import.blocked_file().is_none()
            && !no_importable_rows(rows(&self.import.preview["samples"])))
        .then_some("我已核对正文")
    }
}

fn usable(row: &Value) -> bool {
    rows(&row["missing"]).is_empty() && !field(&row["mapped"], "raw_text").trim().is_empty()
}

// Only the first three records of each file are visible. The rest may
// contain valid text even when these happen to be empty.
fn no_importable_rows(samples: &[Value]) -> bool {
    !samples.is_empty()
        && samples.iter().all(|sample| {
            let examples = rows(&sample["examples"]);
            sample["count"] == examples.len() && !examples.iter().any(usable)
        })
}

fn preview_hint(import: &PreviewState) -> String {
    if import.stale {
        return "上次预览已失效。点「重新预览」，再看选中的列是否组成了预期正文。".into();
    }
    let samples = rows(&import.preview["samples"]);
    if let Some(i) = import.blocked_file() {
        let file = &samples[i];
        let repair = if file["error"].is_string() || file["count"] == 0 {
            "点「修正读取」，核对文件格式和表头行。"
        } else if file["plans"]["none"]["kept"]
            .as_u64()
            .is_some_and(|n| n > 0)
        {
            "内容重复。点「调整去重」，核对哪些行确实需要保留。"
        } else {
            "点「选择正文列」，选出要分析的文字，再更新预览。"
        };
        return format!("第 {} 份文件没有可导入的行。{repair}", i + 1);
    }
    if import.confirmation().is_err() {
        return "预览未完成。请检查「读取设置」，也可点「返回语料库」重新选文件。".into();
    }
    if no_importable_rows(samples) {
        return CHECK_FIELDS.into();
    }
    let file = import.file.min(samples.len() - 1);
    let example = rows(&samples[file]["examples"]).iter().find(|v| usable(v));
    let mut detail = if samples.len() > 1 {
        format!("第 {} / {} 份，请逐个核对正文。", file + 1, samples.len())
    } else {
        "核对「导入后」的正文。".to_string()
    };
    detail.push_str("要换列，点「字段映射与正文」。");
    if let Some(row) = example {
        let actual = rows(&row["text_sources"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" → ");
        let template = textflow_core::ingest::field_list(&import.template).replace('\n', " → ");
        // Collapse the title/body separator only in this short excerpt.
        // The original text stays visible in the importer's own preview.
        let excerpt = clip(field(&row["mapped"], "raw_text"), 80)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        detail.push_str(&format!("例「{}」。", clip(&excerpt, 23)));
        if !actual.is_empty() {
            detail.push_str(&format!("实际列 {}。", clip(&actual, 25)));
        }
        if !template.is_empty() && template != actual {
            detail.push_str(&format!("模板列 {}。", clip(&template, 25)));
        }
    } else {
        detail.push_str("前几行没有可用正文，请核对列名和保留数。");
    }
    detail
}

impl Step {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Preview => "选择自己的资料",
            Map => "核对正文与字段",
            Import => "确认导入",
            Graph(Edit::Sources) => "接入语料和词表",
            Graph(Edit::Prepare) => "清洗与分词",
            Graph(Edit::Analyze) => "添加词频统计",
            Graph(Edit::Wire) => "连接输入和输出",
            Graph(Edit::Arrange) => "整理工作流",
            Graph(Edit::Tune) => "检查过滤条件",
            Save => "验证并保存工作流",
            Run => "运行词频分析",
            Inspect => "读懂词频表",
            Evidence => "对照原文",
            Export => "选择导出格式",
            Complete => "已分析自己的资料",
        }
    }
    pub(crate) fn page(self) -> Page {
        match self {
            Preview | Map | Import => Page::Corpus,
            Graph(_) | Save | Run => Page::Workflow,
            Inspect | Evidence | Export | Complete => Page::Results,
        }
    }
    pub(super) fn available_label(self, s: &Studio) -> &'static str {
        s.personal_confirmation().unwrap_or("查看提示")
    }
    pub(super) fn sheet_hint(self, s: &Studio, scene: &str) -> Option<String> {
        if !s.coach.personal.bound(s) {
            return None;
        }
        if self == Export
            && s.editor
                .as_ref()
                .is_some_and(|e| e.form.has_role(super::FormRole::RunReceipt))
        {
            return Some(
                if s.coach.personal.exported == s.coach.personal.run {
                    "请核对文件名和保存位置，按 Esc 返回结果表。"
                } else {
                    "没有核实完整词频表。按 Esc 回到「词频统计」，选择 CSV 或 XLSX 再导出。"
                }
                .into(),
            );
        }
        match (scene, self) {
            ("add-node", Graph(edit @ (Edit::Sources | Edit::Prepare | Edit::Analyze)))
            | ("connect", Graph(edit @ Edit::Wire)) => plan::picker_hint(s, 0, edit),
            ("export", Export) => {
                let count = s.project()?.result_counts.get(TABLE)?;
                Some(format!(
                    "看「将包含和排除的表」，确认包含词频 {count} 行。选 CSV 或 XLSX，再点「开始导出」。分享前请核对个人信息。"
                ))
            }
            _ => None,
        }
    }
    pub(super) fn node_kind(self, s: &Studio) -> Option<&str> {
        match self {
            Graph(Edit::Wire) => {
                let link = plan::practice::next_link(s, 0).ok()??;
                let source = s.graph.draft.node(&link.from)?;
                (source.node_id != s.graph.selected).then_some(source.node_type.as_str())
            }
            Run if s
                .graph
                .draft
                .node(&s.graph.selected)
                .is_none_or(|node| node.node_type != "filter_terms") =>
            {
                Some("filter_terms")
            }
            _ => None,
        }
    }
    pub(super) fn target(self, s: &Studio) -> Option<&'static str> {
        if !s.coach.personal.bound(s) || s.analysis.quick.is_some() {
            return None;
        }
        Some(match self {
            Preview => "import",
            Map if s.import.stale || s.import.blocked_file().is_some() => "confirm-import",
            Map => "mapping",
            Import => "confirm-import",
            Graph(Edit::Sources | Edit::Prepare | Edit::Analyze | Edit::Wire)
                if s.graph.tree_hidden =>
            {
                "workflow-objects"
            }
            Graph(Edit::Sources | Edit::Prepare | Edit::Analyze) => "add-node",
            Graph(Edit::Wire) if self.node_kind(s).is_some() => "matching-nodes",
            Graph(Edit::Wire) => "connect",
            Graph(Edit::Arrange) => "auto-arrange",
            Graph(Edit::Tune) => "edit-node",
            Save => "save-graph",
            Run if table_count(s, &s.coach.personal) == Some(0) => {
                if s.graph.tree_hidden {
                    "workflow-objects"
                } else if self.node_kind(s).is_some() {
                    "matching-nodes"
                } else {
                    "edit-node"
                }
            }
            Run => "run",
            Inspect | Evidence | Export if s.analysis.evidence.is_some() => "back-results",
            Inspect | Evidence | Export if s.analysis.comparison.is_some() => return None,
            Inspect | Evidence | Export if !on_table(s) => "result-picker",
            Inspect | Evidence if filtered_empty(s) => "grid-search",
            Inspect | Evidence if !selected(s) => return None,
            Inspect | Evidence => "read-evidence",
            Export => "export",
            Complete => return None,
        })
    }
    pub(crate) fn how(self, s: &Studio) -> String {
        if example(s) {
            return s.personal_intro();
        }
        if !s.coach.personal.bound(s) {
            if s.page == Page::Workflow && s.graph.dirty {
                return "当前画布和词频练习的步骤不同。若刚刚加错节点或连线，按 Ctrl+Z 可撤销。也可以收起精灵，继续自己的流程。".into();
            }
            return PROTECT.into();
        }
        if s.analysis.quick.is_some() {
            return s.personal_intro();
        }
        // The card already identifies and highlights the destination page.
        // Do not name controls that cannot be seen until the user opens it.
        if self.page() != s.page {
            return match self {
                Preview | Map | Import => "在这里选择资料，核对哪些文字会参与分析。".into(),
                Graph(Edit::Sources) => format!(
                    "语料库有 {} 篇文档。接下来让流程读取这些文档和项目词表。",
                    s.ws.corpus.len()
                ),
                Graph(_) | Save | Run => "接着检查输入、处理与输出之间的连接。".into(),
                Inspect | Evidence => "选一个词，回原文核对它在不同文档中的含义。".into(),
                Export | Complete => "在这里查看并导出本次运行的词频表。".into(),
            };
        }
        if self == Graph(Edit::Wire)
            && !s.graph.tree_hidden
            && let Ok(Some(link)) = plan::practice::next_link(s, 0)
            && s.graph.selected != link.from
        {
            return format!(
                "先在左侧「流程节点」中选「{}」。下一条线将从这里接到「{}」。",
                clip(&link.source, 16),
                clip(&link.target, 16)
            );
        }
        match self {
            Preview => "点「选择文件」或按 Ctrl+I 预览本地文件，也可以直接拖进语料库。只有一段文字时，点「新建文档」填写正文再保存。".into(),
            Map => preview_hint(&s.import),
            Import => format!(
                "请看预览下方保留和跳过的篇数。点「确认导入」才会把这 {} 份文件的文档写入当前项目。想重新选文件，点「返回语料库」。",
                s.import.paths.len()
            ),
            Graph(Edit::Sources | Edit::Prepare | Edit::Analyze | Edit::Wire)
                if s.graph.tree_hidden =>
                "点「切换节点列表」，展开添加节点和连线工具。".into(),
            Graph(edit) => {
                let hint = plan::next_hint(s, 0, edit).unwrap_or_else(|| edit.how(0));
                match edit {
                    Edit::Sources => format!("语料库有 {} 篇文档，项目词表可以为空。{hint}", s.ws.corpus.len()),
                    Edit::Prepare => format!("把正文拆成可统计的词。{hint}"),
                    Edit::Analyze => format!("先数每个词，再保存成表。{hint}"),
                    _ => hint,
                }
            }
            Save => "检查语料和词表两路是否接入「套用词表」，按 Ctrl+S 保存。原始文档会保留。".into(),
            Run if table_count(s, &s.coach.personal) == Some(0) => EMPTY.into(),
            Run => format!(
                "按 F5 或点「运行流程」，处理项目中的 {} 篇文档。完成后看词频和包含该词的篇数。",
                s.ws.corpus.len()
            ),
            Inspect | Evidence | Export if s.analysis.comparison.is_some() =>
                "按 Esc 退出对照，在「分析结果」选择「词频统计」。".into(),
            Inspect | Evidence | Export if s.analysis.evidence.is_some() && !evidence(s) =>
                "按 Esc 回到结果表，选择本次运行的「词频统计」，选中一个词再查语境。".into(),
            Inspect | Evidence | Export if !on_table(s) =>
                "在「分析结果」的表格下拉框选「词频统计」。切换表格会清除当前筛选。".into(),
            Inspect | Evidence if filtered_empty(s) =>
                "当前筛选没有匹配的词。修改搜索词或清空搜索框，选中想核对的一行。".into(),
            Inspect | Evidence => {
                let Some(row) = current_index(s).and_then(|i| s.record(i)) else {
                    return "请等词频表加载完成，再点想了解的词。".into();
                };
                let term = field(row.as_ref(), "term");
                let label = if !selected(s) { "例如" } else if s.query.is_empty() { "当前词" } else { "筛选中的词" };
                let hint = if self == Evidence {
                    "查看高亮词前后的句子，核对是否同义。按 Esc 返回结果。"
                } else if !selected(s) {
                    "选中想看的词，再点「查语境」或按 Ctrl+E。"
                } else {
                    "同一篇中可能重复出现。点「查语境」或按 Ctrl+E，看看每次出现时的原文。"
                };
                format!(
                    "{label}「{}」共出现 {} 次，分布在 {} 篇文档中。{hint}",
                    clip(term, 16), row["tf"], row["df"]
                )
            }
            Export if s.export.as_ref().is_some_and(|r| r["run_id"] == s.coach.personal.run)
                && s.coach.personal.exported.is_empty() =>
                "上次导出没有核实完整词频表。点「导出结果」，核对「词频统计」，选择 CSV 或 XLSX 再试。".into(),
            Export => "点「导出结果」，核对「词频统计」，选 CSV 或 XLSX 再点「开始导出」。结果包含筛选外的词项，分享前请核对文件。".into(),
            Complete => "项目中已保留本次运行和导出。".into(),
        }
    }
    pub(crate) fn ready(self, s: &Studio) -> bool {
        if !s.coach.personal.bound(s) {
            return false;
        }
        match self {
            Preview => imported(s) || s.import.confirmation().is_ok(),
            Map => imported(s) || s.coach.personal.approved(&s.import),
            Import => imported(s),
            _ if !imported(s) => false,
            Graph(edit) => plan::status(s, 0, edit).unwrap_or(false),
            Save => saved(s),
            Run => result(s).is_some(),
            Inspect => s.analysis.evidence.is_none() && selected(s),
            Evidence => evidence(s),
            Export | Complete => {
                result(s).is_some() && s.coach.personal.exported == s.coach.personal.run
            }
        }
    }

    /// The only lesson-specific action is acknowledging a reading. The
    /// preview's ordinary confirmation is still required to write documents.
    pub(crate) fn perform(
        self,
        s: &mut Studio,
        _w: &mut Window,
        _cx: &mut Context<Studio>,
    ) -> Result<()> {
        ensure!(
            self == Map && s.personal_confirmation().is_some(),
            "预览已改变，请重新核对正文。"
        );
        s.coach.personal.reviewed = Some(s.import.confirmation()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selection_follows_visible_rows_and_sorting_without_falling_back_to_the_full_table() {
        let mut items = textflow_core::table::Selection::default();
        items.visible = vec![9, 2];
        items.selected = Some(0);
        assert_eq!(visible_index(&items), Some(9));
        items.select_at(1);
        assert_eq!(visible_index(&items), Some(2));
        items.visible.reverse();
        assert_eq!(visible_index(&items), Some(2));
        items.visible.clear();
        assert_eq!(visible_index(&items), None);
    }

    #[test]
    fn evidence_and_export_only_count_for_the_same_run() {
        assert_eq!(result_step(Inspect, true, false, false), Inspect);
        assert_eq!(result_step(Inspect, true, true, false), Evidence);
        assert_eq!(result_step(Evidence, true, false, false), Export);
        assert_eq!(result_step(Export, true, false, true), Complete);
        assert_eq!(result_step(Complete, false, false, false), Inspect);
        assert_eq!(result_step(Inspect, true, false, true), Inspect);
        assert_eq!(result_step(Evidence, true, false, true), Complete);
    }

    #[test]
    fn route_requires_two_distinct_decisions_before_the_first_graph_edit() {
        assert_eq!(&PATH[..4], &[Preview, Map, Import, Graph(Edit::Sources)]);
        assert_eq!(PATH.last(), Some(&Complete));
        assert!(!PATH.contains(&Graph(Edit::Tune)));
        for (i, step) in PATH.iter().enumerate() {
            assert!(!PATH[..i].contains(step));
            assert!(!step.title().is_empty());
            assert_eq!(index(*step), i);
        }
    }

    #[test]
    fn first_save_rejects_nonempty_and_legacy_workflows() -> Result<()> {
        let mut flow = Workflow {
            workflow_id: "mine".into(),
            ..Default::default()
        };
        assert!(!blank(&flow));
        flow.mark_native()?;
        assert!(blank(&flow));
        flow.nodes.push(Default::default());
        assert!(!blank(&flow));
        flow.nodes.clear();
        flow.edges.push(Default::default());
        assert!(!blank(&flow));
        flow.edges.clear();
        flow.meta.insert("groups".into(), json!([{"name":"notes"}]));
        assert!(!blank(&flow));
        Ok(())
    }

    #[test]
    fn approved_preview_is_bound_to_readers_and_mapping() -> Result<()> {
        let mut draft = PreviewState {
            active: true,
            paths: vec!["资料.csv".into()],
            template: json!({"text_build":{"fields":["内容"]}}),
            preview: json!({"samples":[{"reader":{"path":"资料.csv","sha256":"sha256:a"}}]}),
            ..Default::default()
        };
        let mut personal = Personal::default();
        assert!(!personal.approved(&draft));
        assert_eq!(import_step(&personal, &draft, false), Some(Map));
        personal.reviewed = Some(draft.confirmation()?);
        assert!(personal.approved(&draft));
        assert_eq!(import_step(&personal, &draft, false), Some(Import));
        draft.active = false;
        assert_eq!(import_step(&personal, &draft, false), Some(Preview));
        assert_eq!(import_step(&personal, &draft, true), None);
        draft.active = true;
        draft.stale = true;
        assert!(!personal.approved(&draft));
        assert_eq!(import_step(&personal, &draft, true), Some(Map));
        draft.stale = false;
        draft.template["text_build"]["fields"] = json!(["标题", "内容"]);
        assert!(!personal.approved(&draft));
        personal.reviewed = Some(draft.confirmation()?);
        draft.preview["samples"][0]["reader"]["sha256"] = "sha256:b".into();
        assert!(!personal.approved(&draft));
        draft.preview["samples"][0]["error"] = "读取失败".into();
        assert!(draft.confirmation().is_err());
        assert!(!personal.approved(&draft));
        Ok(())
    }

    #[test]
    fn preview_description_follows_current_file_and_real_column_names() {
        let mut draft = PreviewState {
            active: true,
            paths: vec!["甲.csv".into(), "乙.csv".into()],
            template: json!({"text_build":{"fields":["title", "abstract"]}}),
            preview: json!({"samples":[
                {"count": 1, "examples":[{"mapped":{"raw_text":"题名\n\n第一份正文"},
                "text_sources":["题名", "内容"]}]},
                {"count": 1, "examples":[{"mapped":{"raw_text":"第二份正文"},
                "text_sources":["标题", "摘要"]}]}
            ]}),
            ..Default::default()
        };
        let first = preview_hint(&draft);
        assert!(first.contains("第一份正文") && first.contains("题名 → 内容"));
        assert!(!first.contains('\n') && first.contains("字段映射与正文"));
        assert!(first.contains("title → abstract") && !first.contains("第二份正文"));
        draft.file = 1;
        let second = preview_hint(&draft);
        assert!(second.contains("第二份正文") && second.contains("标题 → 摘要"));
        assert!(second.contains("2 / 2") && !second.contains("第一份正文"));
        draft.stale = true;
        assert!(preview_hint(&draft).contains("重新预览"));
        draft.stale = false;
        draft.preview["samples"][1]["error"] = "读取失败".into();
        assert!(preview_hint(&draft).contains("修正读取"));
    }

    #[test]
    fn an_empty_excerpt_only_blocks_review_if_it_covers_every_record() {
        let mut a = json!({"count":2, "examples":[
            {"mapped":{"raw_text":"   "}},
            {"mapped":{"raw_text":"词项"},"missing":["编号"]}
        ]});
        assert!(no_importable_rows(std::slice::from_ref(&a)));
        a["count"] = 12.into();
        assert!(!no_importable_rows(std::slice::from_ref(&a)));
        a["count"] = 2.into();
        let b = json!({"count":1, "examples":[{"mapped":{"raw_text":"第二个文件"}}]});
        assert!(!no_importable_rows(&[a, b]));
    }

    #[test]
    fn first_term_uses_real_counts_including_numbers_and_single_characters() {
        assert!(first(&json!({"frequency_table":[]})).is_none());
        for term in ["2026", "车", "new term"] {
            let tables = json!({"frequency_table":[{"term":term,"tf":3,"df":2}]});
            assert_eq!(first(&tables).unwrap()["term"], term);
        }
        for (term, tf, df) in [("", 1, 1), (" ", 2, 1), ("a", 1, 2), ("a", 1, 0)] {
            assert!(first(&json!({"frequency_table":[{"term":term,"tf":tf,"df":df}]})).is_none());
        }
    }

    #[test]
    fn only_a_matching_successful_run_and_full_export_advance_the_route() -> Result<()> {
        let mut ws = Workspace {
            corpus: vec![json!({"doc_id":"d1","raw_text":"new term"})].into(),
            current_project: Some(serde_json::from_value(json!({
                "id":"p","name":"data","description":"","updated_at":"v1","source_files":[],
                "settings":{},"workflow_definitions":[],"active_workflow_id":"wf",
                "import_template":{},"dictionary_set":{"collections":{}},
                "run_history":[{"status":"completed","project_id":"p","workflow_id":"wf",
                    "processed_document_count":1,"run_id":"run"}],
                "results":{},"result_counts":{"frequency_table":1},"corpus_resources":[],"corpus_views":[],
                "ingestion_specs":[],"review_tasks":[],"experiment_specs":[],"artifact_records":[]
            }))?),
            ..Default::default()
        };
        let mut personal = Personal {
            project: "p".into(),
            workflow: "wf".into(),
            reviewed: Some(json!({})),
            ..Default::default()
        };
        personal.observe(Op::InspectSources, &Value::Null, &ws);
        assert!(personal.reviewed.is_none());
        assert!(succeeded(&ws, "other").is_none());
        personal.observe(Op::RunWorkflow, &json!({"run_id":"stale"}), &ws);
        assert!(personal.run.is_empty());
        personal.observe(Op::RunWorkflow, &json!({"run_id":"run"}), &ws);
        assert_eq!(personal.run, "run");
        let mut receipt = json!({"run_id":"other","export_dir":"exports",
            "files":[{"path":"frequency.csv","format":"csv"}],"missing_formats":[],
            "from_snapshot":true, "tables":[{"key":"frequency_table","rows":1}]});
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["run_id"] = "run".into();
        receipt["missing_formats"] = json!(["png"]);
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["missing_formats"] = json!([]);
        receipt["tables"][0]["key"] = "keyword_result".into();
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["tables"][0]["key"] = TABLE.into();
        receipt["tables"][0]["rows"] = 2.into();
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["tables"][0]["rows"] = 1.into();
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert_eq!(personal.exported, "run");
        let mut book = Bookmark {
            track: Track::Personal,
            ..Default::default()
        };
        personal.stamp(&mut book, &ws);
        assert_eq!(book.workflow, "wf");
        let mut reopened = Personal {
            project: "p".into(),
            workflow: "wf".into(),
            ..Default::default()
        };
        reopened.restore(&book, &ws);
        assert!(reopened.current(&ws));
        assert_eq!(reopened.exported, "run");
        ws.current_project.as_mut().unwrap().active_workflow_id = "copy".into();
        assert!(!reopened.current(&ws));
        ws.current_project.as_mut().unwrap().active_workflow_id = "wf".into();
        // A one-for-one edit cannot be detected by comparing row counts.
        ws.current_project.as_mut().unwrap().updated_at = "v2".into();
        assert!(!reopened.current(&ws));
        let mut changed = Personal {
            project: "p".into(),
            workflow: "wf".into(),
            ..Default::default()
        };
        changed.restore(&book, &ws);
        assert!(changed.run.is_empty() && changed.exported.is_empty());
        personal.stamp(&mut book, &ws);
        assert!(book.first.is_empty() && book.revision.is_empty() && book.exported.is_empty());
        personal.observe(Op::UpdateCorpusDocument, &Value::Null, &ws);
        assert!(personal.run.is_empty() && personal.exported.is_empty());
        Ok(())
    }
}
