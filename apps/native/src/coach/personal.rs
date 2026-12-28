//! The personal route never brings its own files, terms, or result values.
//! Its only automatic graph save is the first one, into a blank workflow.
use super::{Bookmark, Track, plan, readout};
use crate::{
    Context, Form, Item, Op, Page, Studio, Value, Window, Workflow, Workspace, clip,
    corpus::Import as PreviewState, field, rows,
};
use anyhow::{Context as _, Result, ensure};
use plan::Step as Edit;

const TABLE: &str = "frequency_table";
const PROTECT: &str =
    "当前工作流已有其他内容。精灵会保留它，请按 Ctrl+N 新建空白项目，或按 F2 查找单项操作。";
const EXAMPLE: &str = "这是示例练习。请按 Ctrl+N 新建空白项目，在新项目中分析自己的资料。";
const MANUAL: &str = "工作流已保存过。请按提示手动完成这一项，核对修改后按 Ctrl+S 保存。";
const EMPTY: &str = "没有词通过筛选。请检查正文，把「过滤词项」的最小词长和最小词频都设为 1。需要数字时关闭「过滤纯数字」，应用修改后按 F5。";
const CHECK_FIELDS: &str =
    "没有可导入的行。点「带我去」，用原文件的列名填写正文列，核对必填列和表头行，再更新预览。";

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

fn example(s: &Studio) -> bool {
    s.teaching_project() || s.has_example_track()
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

pub(crate) fn can_start(s: &Studio) -> bool {
    !s.pid().is_empty()
        && !example(s)
        && bare_project(s)
        && !s.graph.dirty
        && s.ws.workflow() == Some(&s.graph.draft)
}

fn succeeded<'a>(ws: &'a Workspace, workflow: &str) -> Option<&'a Value> {
    let project = ws.current_project.as_ref()?;
    let run = project.latest()?;
    (project.active_workflow_id == workflow
        && run["status"] == "completed"
        && run["workflow_id"] == workflow
        && run["experiment_id"].is_null()
        && run["project_id"] == project.id
        && !field(run, "run_id").is_empty()
        && run["processed_document_count"] == ws.corpus.len()
        && !ws.corpus.is_empty())
    .then_some(run)
}

fn export_matches(receipt: &Value, run: &str) -> bool {
    let files = rows(&receipt["files"]);
    !run.is_empty()
        && receipt["run_id"] == run
        && !field(receipt, "export_dir").is_empty()
        && !files.is_empty()
        && files.iter().all(|file| !field(file, "path").is_empty())
        && rows(&receipt["missing_formats"]).is_empty()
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
            Op::ExportProject if self.current(ws) && export_matches(v, &self.run) => {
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

fn table_count(s: &Studio) -> Option<usize> {
    let personal = &s.coach.personal;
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

fn first(tables: &Value) -> Option<&Value> {
    let row = rows(&tables[TABLE]).first()?;
    let df = row["df"].as_u64()?;
    (!field(row, "term").trim().is_empty() && df > 0 && row["tf"].as_u64()? >= df).then_some(row)
}

fn result(s: &Studio) -> Option<&Value> {
    if table_count(s)? == 0 {
        return None;
    }
    first(&s.project()?.results)
}

fn selected(s: &Studio) -> bool {
    result(s).is_some() && readout::showing(s, TABLE, 0) && s.evidence_target().is_some()
}

fn evidence(s: &Studio) -> bool {
    let Some(reader) = &s.analysis.evidence else {
        return false;
    };
    let data = &reader.data;
    selected(s)
        && data.run_id.as_deref() == Some(s.coach.personal.run.as_str())
        && data.result_key == TABLE
        && s.evidence_target().as_ref() == Some(&data.target)
        && s.cell(0, "tf") == data.occurrences
        && s.cell(0, "df") == data.documents.len()
}

pub(crate) fn resume_index(s: &Studio, saved_index: usize) -> usize {
    let index = |step| {
        PATH.iter()
            .position(|&x| x == step)
            .expect("personal lesson step")
    };
    if !imported(s) {
        return if s.import.confirmation().is_ok() {
            index(Map)
        } else {
            index(Preview)
        };
    }
    // On workspace installation the live coach may still belong to the
    // previous project. Only consult the newly installed workspace and prefs.
    let state = Personal::bind(s);
    let saved_index = saved_index.clamp(index(Graph(Edit::Sources)), index(Complete));
    for (i, step) in PATH[..saved_index].iter().enumerate() {
        match step {
            Graph(edit) if !plan::status(s, 0, *edit).unwrap_or(false) => return i,
            Save if !saved(s) => return i,
            Run if !state.current(&s.ws)
                || s.project().is_none_or(|p| first(&p.results).is_none()) =>
            {
                return i;
            }
            Export if state.exported != state.run => return i,
            _ => {}
        }
    }
    saved_index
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

fn review(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Result<()> {
    let request = s.import.confirmation()?;
    let samples = rows(&s.import.preview["samples"]);
    ensure!(!no_importable_rows(samples), CHECK_FIELDS);
    let file = s.import.file.min(samples.len() - 1);
    let sample = &samples[file];
    let fields = textflow_core::ingest::field_list(&s.import.template).replace('\n', " → ");
    let examples = rows(&sample["examples"]);
    let example = examples.iter().find(|v| usable(v));
    // Put the text first so it is legible above the fixed footer on a
    // compact display. File aliases can differ from the template's names.
    let mut items = Vec::new();
    if let Some(row) = example {
        let mapped = &row["mapped"];
        let actual = rows(&row["text_sources"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" → ");
        items.push(Item::note(
            "导入后的正文节选",
            clip(field(mapped, "raw_text"), 150),
        ));
        items.push(Item::note(
            "正文来源",
            format!(
                "实际列名    {}\n模板设置    {}",
                clip(&actual, 100),
                clip(&fields, 100)
            ),
        ));
        let metadata = ["title", "year", "institution"].map(|k| {
            let text = crate::string(&mapped[k]);
            if text.trim().is_empty() {
                "未填写".to_owned()
            } else {
                clip(&text, 26)
            }
        });
        items.push(Item::note("标题 · 年份 · 机构", metadata.join(" · ")));
    }
    if examples.is_empty() || examples.iter().any(|row| !usable(row)) {
        items.push(Item::note(
            "请核对预览",
            "当前文件有缺失字段或没有数据行。正文为空或缺少必填列的记录会被跳过。",
        ));
    }
    let pid = s.pid().to_owned();
    let detail = if samples.len() > 1 {
        format!(
            "第 {} / {} 个文件。请逐个核对预览。要改列，关闭此窗后点「带我去」。此步只确认映射。",
            file + 1,
            samples.len()
        )
    } else {
        "请核对正文和实际列名。要改列，关闭此窗后点「带我去」。此步只确认映射。".into()
    };
    s.show(
        Form::new("核对正文与字段", items).detail(detail).commit(
            "保留当前映射",
            move |s, _, _, cx| {
                ensure!(
                    s.pid() == pid
                        && s.coach.personal.bound(s)
                        && s.import.confirmation()? == request,
                    "项目或预览已改变，请重新核对正文。"
                );
                s.coach.personal.reviewed = Some(request.clone());
                cx.notify();
                Ok(())
            },
        ),
        w,
        cx,
    );
    Ok(())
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
    pub(crate) fn action_label(self) -> &'static str {
        match self {
            Preview => "选择文件",
            Map => "核对映射",
            Import => "确认导入",
            Graph(Edit::Sources) => "添加输入",
            Graph(Edit::Prepare) => "添加处理节点",
            Graph(Edit::Analyze) => "添加分析节点",
            Graph(Edit::Wire) => "连接节点",
            Graph(Edit::Arrange) => "整理画布",
            Graph(Edit::Tune) => "检查条件",
            Save => "检查并保存",
            Run => "运行分析",
            Inspect => "选中首行",
            Evidence => "查看原文",
            Export => "选择格式",
            Complete => "完成",
        }
    }
    pub(crate) fn target(self) -> Option<&'static str> {
        Some(match self {
            Preview => "import",
            Map => "mapping",
            Import => "confirm-import",
            Graph(Edit::Sources | Edit::Prepare | Edit::Analyze) => "add-node",
            Graph(Edit::Wire) => "connect",
            Graph(Edit::Arrange) => "auto-arrange",
            Graph(Edit::Tune) => "edit-node",
            Save => "save-graph",
            Run => "run",
            Inspect => "row-details",
            Evidence => "read-evidence",
            Export => "export",
            Complete => return None,
        })
    }
    pub(crate) fn how(self, s: &Studio) -> String {
        if example(s) {
            return EXAMPLE.into();
        }
        if !s.coach.personal.bound(s) {
            return PROTECT.into();
        }
        if matches!(self, Preview | Map | Import) && imported(s) {
            return format!(
                "语料库已有 {} 篇文档，将分析整个项目。直接继续即可，无需再次导入。",
                s.ws.corpus.len()
            );
        }
        if s.import.active && s.import.confirmation().is_err() {
            return "预览未完成。请检查「读取设置」，也可点「返回语料库」后重新选择文件。".into();
        }
        if matches!(self, Map | Import) {
            if !s.import.active {
                return "当前没有可分析的文档。若导入时跳过了记录，点「查看原因」，再按 Ctrl+I 选文件并核对正文。".into();
            }
            if no_importable_rows(rows(&s.import.preview["samples"])) {
                return CHECK_FIELDS.into();
            }
        }
        match self {
            Preview => {
                "按 Ctrl+I 选本地文件，或把文件拖入语料库。只有一段文字时，点「新建文档」填写标题和正文再保存。".into()
            }
            Map => {
                "点「核对映射」看真实正文。若选错列，点「带我去」，每行填一个正文列名，更新预览后重新核对。".into()
            }
            Import if !s.coach.personal.approved(&s.import) => {
                "预览已改变。请先重新核对映射，再确认导入。".into()
            }
            Import => format!(
                "确认把 {} 个文件追加到当前项目。导入后请检查新增篇数和跳过的行，避免重复导入。",
                s.import.paths.len()
            ),
            Graph(edit) => {
                let mut hint = plan::next_hint(s, 0, edit).unwrap_or_else(|| edit.how(0));
                if edit == Edit::Sources {
                    hint.push_str("项目词表可以为空。");
                }
                if !bare_project(s) && !self.ready(s) {
                    hint.push_str(MANUAL);
                }
                hint
            }
            Save if !bare_project(s) && !saved(s) => MANUAL.into(),
            Save => "检查语料和词表两路是否接入「套用词表」，按 Ctrl+S 保存。原始文档会保留。".into(),
            Run if table_count(s) == Some(0) => EMPTY.into(),
            Run if !saved(s) => "请先检查工作流并按 Ctrl+S 保存修改，再按 F5 运行。".into(),
            Run => format!(
                "按 F5 处理项目中的 {} 篇文档。词频统计默认按总出现次数排序。",
                s.ws.corpus.len()
            ),
            Inspect | Evidence => {
                let Some(row) = result(s) else {
                    return "请检查正文和过滤条件，按 F5 重新运行词频分析。".into();
                };
                let term = field(row, "term");
                let label = if s.graph.draft.nodes.iter().any(|n| {
                    n.node_type == "frequency_statistics" && n.config["frequency_sort"] == "total"
                }) {
                    "总词频最高的词"
                } else {
                    "词频表首行"
                };
                let hint = if self == Evidence {
                    if evidence(s) {
                        "对照高亮上下文，检查各处含义是否相同。"
                    } else {
                        "按 Ctrl+E，逐篇看看这个词指什么。"
                    }
                } else if term.chars().all(char::is_numeric) {
                    "若是编号，请检查正文列，或开启「过滤纯数字」后重跑。"
                } else {
                    "篇数只统计含这个词的文档。"
                };
                format!(
                    "{label}「{}」共出现 {} 次，分布在 {} 篇文档中。{hint}",
                    clip(term, 16), row["tf"], row["df"]
                )
            }
            Export if s.analysis.evidence.is_some() => {
                "点左侧文档，核对高亮词的含义。要导出词频表，请点「选择格式」，或按 Esc 返回结果后点「导出结果」。".into()
            }
            Export => {
                "选 CSV 或 Excel 查看完整数据，再点「开始导出」。文件写入项目的 exports 目录，分享前请检查原文和个人信息。".into()
            }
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

    fn visit(self, s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Result<()> {
        ensure!(
            s.busy.is_none() && !s.practice_locked(),
            "请等当前操作完成后再开始。"
        );
        ensure!(s.analysis.quick.is_none(), "请先处理临时统计并返回语料库。");
        ensure!(!example(s), EXAMPLE);
        ensure!(s.coach.personal.bound(s), PROTECT);
        if !matches!(self, Preview | Map | Import) {
            ensure!(imported(s), "请先完成语料导入，或在语料库新建一篇文档。");
        }
        if s.page != self.page() {
            s.go(self.page(), w, cx);
        }
        Ok(())
    }

    pub(crate) fn locate(
        self,
        s: &mut Studio,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Result<()> {
        self.visit(s, w, cx)?;
        match self {
            Map | Import
                if s.import.active && (self == Map || !s.coach.personal.approved(&s.import)) =>
            {
                s.map_form(w, cx);
                s.coach_field("body", w, cx);
            }
            Run if table_count(s) == Some(0) => {
                s.coach_parameter("filter_terms", "min_token_length", w, cx)?
            }
            Inspect | Evidence if result(s).is_some() => readout::select(s, TABLE, 0, w, cx)?,
            Export if s.analysis.evidence.is_some() => s.close_evidence(w, cx),
            _ => {}
        }
        cx.notify();
        Ok(())
    }

    pub(crate) fn perform(
        self,
        s: &mut Studio,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Result<()> {
        self.visit(s, w, cx)?;
        if self.ready(s) {
            return Ok(());
        }
        match self {
            Preview | Map | Import if !s.import.active => s.pick_corpus(w, cx),
            Preview | Map | Import if s.import.stale => s.inspect(w, cx),
            Preview | Map | Import => {
                if let Some(i) = rows(&s.import.preview["samples"])
                    .iter()
                    .position(|v| v["error"].is_string())
                {
                    s.source_options_form(i, w, cx);
                } else if self == Import && s.coach.personal.approved(&s.import) {
                    s.confirm_import(w, cx);
                } else {
                    review(s, w, cx)?;
                }
            }
            Graph(edit) => {
                ensure!(bare_project(s), MANUAL);
                ensure!(edit != Edit::Tune, "请自行核对过滤条件。");
                plan::apply_personal(s, edit)?;
            }
            Save => {
                ensure!(bare_project(s), MANUAL);
                ensure!(
                    plan::status(s, 0, Edit::Wire)?,
                    "请先接好语料、词表和分析节点。"
                );
                if s.check_graph(false, w, cx) {
                    s.save_graph(w, cx);
                }
            }
            Run if table_count(s) == Some(0) => {
                s.coach_parameter("filter_terms", "min_token_length", w, cx)?
            }
            Run => {
                ensure!(saved(s), "请先检查工作流并手动保存修改。");
                s.run(w, cx);
            }
            Inspect | Evidence | Export => {
                result(s).context("请先按 F5 运行，并检查词频表是否有结果。")?;
                if self == Export {
                    if s.analysis.evidence.is_some() {
                        s.close_evidence(w, cx);
                    }
                    s.export_form(w, cx);
                } else {
                    readout::select(s, TABLE, 0, w, cx)?;
                    if self == Evidence {
                        ensure!(selected(s), "未找到逐篇分词记录，请重新运行工作流。");
                        s.open_evidence(w, cx);
                    }
                }
            }
            Complete => {}
        }
        cx.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn route_requires_two_distinct_decisions_before_the_first_graph_edit() {
        assert_eq!(&PATH[..4], &[Preview, Map, Import, Graph(Edit::Sources)]);
        assert_eq!(PATH.last(), Some(&Complete));
        assert!(!PATH.contains(&Graph(Edit::Tune)));
        for (i, step) in PATH.iter().enumerate() {
            assert!(!PATH[..i].contains(step));
            assert!(!step.title().is_empty() && !step.action_label().is_empty());
            assert_eq!(step.target().is_some(), *step != Complete);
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
        personal.reviewed = Some(draft.confirmation()?);
        assert!(personal.approved(&draft));
        draft.stale = true;
        assert!(!personal.approved(&draft));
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
                "results":{},"result_counts":{},"corpus_resources":[],"corpus_views":[],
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
        let mut receipt = json!({"run_id":"other","export_dir":"exports","files":[{"path":"frequency.csv"}],"missing_formats":[]});
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["run_id"] = "run".into();
        receipt["missing_formats"] = json!(["png"]);
        personal.observe(Op::ExportProject, &receipt, &ws);
        assert!(personal.exported.is_empty());
        receipt["missing_formats"] = json!([]);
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
