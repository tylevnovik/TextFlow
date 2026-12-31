//! Local first-use introductions. The tour reads the last completed GPUI
//! prepaint, and never executes an action or writes to the project.
use super::{inspect::Targets, orb::Card, *};
use gpui_liquid_glass::{ActionButton, ButtonStyle};
use overview::tutorial::probe;
pub(super) mod browser;
mod fields;
mod pages;
mod sections;
mod source;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layer {
    Page,
    Editor,
    Choices,
    Finder,
    Files,
    Guide,
    Monitor,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Scene {
    pub layer: Layer,
    pub page: Page,
    pub id: &'static str,
}
// Preserve the existing preference keys. Fields and captions may coincide
// across unrelated dialogs, including user-named nodes.
fn editor_scene(page: Page, form: &Form) -> &'static str {
    if form.node_kind().is_some() {
        return "node-params";
    }
    match form.role() {
        FormRole::Mapping => "mapping",
        FormRole::ReaderOptions => "reader",
        FormRole::NewProject => "create",
        FormRole::QuickOptions => "quick-options",
        FormRole::QuickExport | FormRole::RunExport | FormRole::HistoryExport => "export",
        FormRole::CompareRuns => "compare-runs",
        FormRole::NewSheet if page == Page::Dictionary => "new-sheet",
        FormRole::AddEntry | FormRole::EditEntry if page == Page::Dictionary => "entry",
        FormRole::NodeLibrary if page == Page::Workflow => "add-node",
        FormRole::Connect { .. } if page == Page::Workflow => "connect",
        FormRole::Experiment if page == Page::Experiments => "experiment",
        FormRole::ExperimentValues if page == Page::Experiments => "experiment-values",
        FormRole::Review => "review",
        FormRole::ReviewTerms => "review-terms",
        FormRole::DocumentEditor => "document",
        _ => "editor",
    }
}

impl Scene {
    pub fn current(s: &Studio) -> Self {
        let page = s.page;
        let (layer, id) = if s.confirm.active() {
            (Layer::Confirm, "confirm")
        } else if s.monitor.panel.is_some() {
            (Layer::Monitor, "monitor")
        } else if let Some(browser) = &s.files {
            (Layer::Files, browser::scene(browser))
        } else if s.guide.is_some() {
            (Layer::Guide, "guide")
        } else if s.find.as_ref().is_some_and(|f| !f.in_orb()) {
            (Layer::Finder, "finder")
        } else if s.chooser_active() {
            (Layer::Choices, "choices")
        } else if let Some(e) = &s.editor {
            (Layer::Editor, editor_scene(page, &e.form))
        } else {
            (
                Layer::Page,
                match page {
                    Page::Projects => "projects",
                    Page::Overview => "overview",
                    Page::Corpus if s.import.active => "import",
                    Page::Corpus if s.ws.corpus.is_empty() => "corpus-empty",
                    Page::Corpus => "corpus",
                    Page::Dictionary => "dictionary",
                    Page::Workflow if s.graph.draft.nodes.is_empty() => "workflow-empty",
                    Page::Workflow => "workflow",
                    Page::Results if s.analysis.evidence.is_some() => "reading",
                    Page::Results if s.analysis.comparison.is_some() => "compare",
                    Page::Results if s.analysis.quick.is_some() => "quick",
                    Page::Results if s.project().and_then(Project::latest).is_none() => {
                        "results-empty"
                    }
                    Page::Results => "results",
                    Page::History if s.project().and_then(Project::latest).is_none() => {
                        "history-empty"
                    }
                    Page::History => "history",
                    Page::Reviews => "reviews",
                    Page::Experiments => "experiments",
                    Page::Models => "models",
                    Page::Settings => "settings",
                },
            )
        };
        Self { layer, page, id }
    }
    pub fn allows(self, subject: &Subject) -> bool {
        match self.layer {
            Layer::Editor | Layer::Choices => {
                matches!(subject, Subject::Field(_))
                    || matches!(subject, Subject::Control(key) if key.starts_with("form-") || key.starts_with("node-"))
            }
            Layer::Monitor => matches!(subject,Subject::Region(key) if key.starts_with("monitor-")),
            Layer::Page => !matches!(subject, Subject::Field(_)),
            Layer::Files => matches!(subject, Subject::Control(key) if key.starts_with("file-")),
            Layer::Finder => {
                matches!(subject, Subject::Control(key) if key.starts_with("find-result-") || key.starts_with("find-sheet-"))
            }
            Layer::Guide | Layer::Confirm => false,
        }
    }
    pub fn can_tour(self) -> bool {
        matches!(
            self.layer,
            Layer::Page | Layer::Editor | Layer::Monitor | Layer::Files
        )
    }
    fn automatic(self) -> bool {
        self.can_tour()
            && self.layer != Layer::Files
            && !matches!(self.id, "editor" | "quick-options")
    }
    pub fn label(self) -> &'static str {
        match self.id {
            "mapping" => "字段映射与正文",
            "reader" => "读取设置",
            "create" => "新建项目",
            "export" => "导出设置",
            "quick-options" => "快速统计设置",
            "compare-runs" => "两次运行",
            "node-params" => "节点参数",
            "new-sheet" => "新建词表",
            "entry" => "词条",
            "add-node" => "添加节点",
            "connect" => "连接端口",
            "experiment" => "实验变量",
            "experiment-values" => "实验取值",
            "review" => "复核建议",
            "review-terms" => "词项修改",
            "document" => "文档字段",
            "editor" => "当前窗口",
            "monitor" => "资源监控",
            "files" => "选择文件",
            "files-save" => "另存为",
            "files-folder" => "选择文件夹",
            "files-create" => "新建文件夹",
            "import" => "导入预览",
            "reading" => "原文语境",
            "compare" => "结果对照",
            "quick" => "临时统计",
            _ => self.page.label(),
        }
    }
}

#[derive(Clone, Copy)]
struct Stop {
    id: &'static str,
    control: bool,
    title: &'static str,
    what: &'static str,
    how: &'static str,
}

impl Stop {
    const fn region(
        id: &'static str,
        title: &'static str,
        what: &'static str,
        how: &'static str,
    ) -> Self {
        Self {
            id,
            control: false,
            title,
            what,
            how,
        }
    }
    const fn control(
        id: &'static str,
        title: &'static str,
        what: &'static str,
        how: &'static str,
    ) -> Self {
        Self {
            id,
            control: true,
            title,
            what,
            how,
        }
    }
    fn subject(&self) -> Subject {
        if self.control {
            Subject::Control(self.id.into())
        } else {
            Subject::Region(self.id)
        }
    }
    fn all() -> impl Iterator<Item = &'static Self> {
        pages::PAGES.iter().chain(sections::SECTIONS)
    }
}

#[derive(Clone)]
struct StepCard {
    subject: Subject,
    title: String,
    what: String,
    how: String,
}
impl StepCard {
    fn from(stop: &Stop) -> Self {
        Self {
            subject: stop.subject(),
            title: stop.title.into(),
            what: stop.what.into(),
            how: stop.how.into(),
        }
    }
}

fn page_end(scene: Scene) -> &'static str {
    match scene.id {
        "history-empty" => "运行一次工作流后再来。这里将显示当时的参数、用时、产物和日志。",
        "results-empty" => "先在「工作流」连接输入和分析节点，再运行。生成的表格会在这里出现。",
        "workflow-empty" => "从输入开始添加节点。在空白处拖动画布，放大查看端口。",
        "projects" => "看上方的操作栏，从空白项目开始或从模板创建。",
        "corpus-empty" => "选择文件后先看样本。只有确认导入，文档才会写入项目。",
        "quick" => "临时统计仅供当前查看。需要保留结果时先导出，再返回语料库。",
        _ => "看当前页上方的操作栏。切换页面时，这里的按钮会跟着改变。",
    }
}

fn readable(t: &Targets, sub: &Subject) -> bool {
    t.bounds_of(sub, None)
        .is_some_and(|b| b.size.width >= px(14.) && b.size.height >= px(12.))
}

fn page_steps(scene: Scene, s: &Studio) -> Vec<StepCard> {
    let t = &s.coach.orb.targets;
    let practice = s.coach.active_course().is_some();
    let mut steps = Vec::new();
    if scene.layer == Layer::Page
        && scene.page != Page::Projects
        && !matches!(scene.id, "import" | "reading" | "compare")
    {
        let subject = Subject::Page(scene.page);
        if readable(t, &subject) {
            steps.push(StepCard {
                subject,
                title: scene.label().into(),
                what: match scene.id {
                    "import" => "现在是文件预览。先检查原始列和最终正文之间的关系。",
                    "reading" => "这里用原文核对统计结果，帮助判断这个词在文中究竟是什么意思。",
                    "compare" => "把两张表放在一起，找出哪些词新增、消失或数量变化。",
                    "quick" => "这里是用当前语料得到的临时统计。离开前可以把它导出。",
                    _ => inspect::page_hint(scene.page),
                }
                .into(),
                how: page_end(scene).into(),
            });
        }
    }
    if scene.id == "history-empty" && readable(t, &Subject::Page(Page::Workflow)) {
        steps.push(StepCard {
            subject: Subject::Page(Page::Workflow),
            title: "从这里生成第一条记录".into(),
            what: "保存只会记住流程怎么连接。运行之后，才会有耗时、日志和输出可查。".into(),
            how: "回到「工作流」检查输入和连线，按 F5 运行。再回这里，就能按时间找到那次运行。"
                .into(),
        });
    }
    for stop in Stop::all() {
        if stop.id == "navigation" && (scene.layer != Layer::Page || scene.page != Page::Projects) {
            continue;
        }
        if matches!(stop.id, "import" | "new-document") && scene.id != "corpus-empty" {
            continue;
        }
        if matches!(stop.id, "run" | "save-graph") && scene.id != "workflow" {
            continue;
        }
        if stop.id == "export" && scene.id != "results"
            || stop.id == "create" && scene.id != "projects"
        {
            continue;
        }
        if scene.id == "workflow-empty" && matches!(stop.id, "workflow-list" | "workflow-actions") {
            continue;
        }
        if !readable(t, &stop.subject()) {
            continue;
        }
        let mut item = StepCard::from(stop);
        if matches!(stop.id, "import-reading" | "import-fields") {
            source::explain(s, stop.id, &mut item);
        }
        // The page tour describes a control. Never suggest executing a
        // later course step just because its button happens to be visible.
        match stop.id {
            "projects-toolbar" => {
                if let Some(name) =
                    s.ws.recent_projects
                        .iter()
                        .map(|p| p.name.trim())
                        .find(|name| !name.is_empty())
                {
                    // Bundled names begin with e.g. “示例 01 - ”. The
                    // meaningful part is after that prefix, such as WoS.
                    let term = name.split_once(" - ").map_or(name, |(_, term)| term.trim());
                    let example = term
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric())
                        .take(8)
                        .collect::<String>();
                    let example = if example.is_empty() {
                        term.chars().take(4).collect::<String>()
                    } else {
                        example
                    };
                    item.how = format!("试着输入「{example}」。清空搜索可以恢复全部项目。");
                }
            }
            "import" => {
                item.how = if practice {
                    "点「选择文件」，在「示例数据」里选本课的 CSV，点「打开」查看预览。"
                } else {
                    "点「选择文件」，选中文件再点「打开」。可同时选择多个文件，逐个核对列名。"
                }
                .into()
            }
            "new-document" if practice => item.how =
                "本课用表格批量导入。点「返回练习」，再点「选择文件」，从「示例数据」里选择 CSV。"
                    .into(),
            "import-fields" if s.lesson_needs_mapping() => {
                item.how = if s
                    .coach
                    .active_course()
                    .is_some_and(|c| s.coach_suggestion_ready(c))
                {
                    "点「使用建议」更新预览，再看「正文来源」是否包含标题和摘要。"
                } else {
                    "在「字段映射与正文」选好标题和摘要，更新预览后看「正文来源」。"
                }
                .into()
            }
            "import-confirm-zone" if s.lesson_needs_mapping() => {
                item.title = "确认导入前先检查正文".into();
                item.what = "「选择正文列」只会调整预览。点「确认导入」才写入项目。".into();
                item.how =
                    "点「返回练习」，更新预览后检查「正文来源」，确认包含标题和摘要。".into();
            }
            "dictionary-empty" if practice => {
                item.how =
                    "新词表默认使用当前分类。点「返回练习」，按提示选择「短语保护」并填写表名。"
                        .into()
            }
            "run" if practice && s.graph.draft.edges.is_empty() => {
                item.what = "运行会执行连接好的步骤，留下参数和结果。现在还没有连线。".into();
                item.how = "先点「返回练习」，补齐节点和连线。检查通过后才需要按 F5。".into();
            }
            "save-graph" if practice && s.graph.draft.edges.is_empty() => {
                item.how = "可以先继续添加其余节点。连线后按 Ctrl+K 检查，再按 Ctrl+S 保存。".into()
            }
            "export"
                if practice
                    && !matches!(
                        s.coach.active_stage(),
                        Some(Stage::Export | Stage::Complete)
                    ) =>
            {
                item.how = "本课会在对比两次运行后导出。点「返回练习」，先选中一行查看原文。".into()
            }
            _ => {}
        }
        steps.push(item);
    }
    if steps.is_empty() && scene.layer == Layer::Page {
        steps.push(StepCard {
            subject: Subject::Page(scene.page),
            title: scene.label().into(),
            what: inspect::page_hint(scene.page).into(),
            how: page_end(scene).into(),
        });
    }
    steps
}

pub(super) fn region_info(id: &str) -> Option<(String, String)> {
    if id == "workflow-tools" {
        return Some((
            "工作流工具".into(),
            "在这里找节点、看参数和管理连线。展开列表可以按名称快速定位画布里的节点。".into(),
        ));
    }
    let stop = Stop::all().find(|s| s.id == id && !s.control)?;
    Some((stop.title.into(), format!("{}{}", stop.what, stop.how)))
}

#[derive(Default)]
pub(super) struct Orientation {
    // A pending request first lets the ordinary controls advertise their current
    // clipped rectangles. Do not carry those rectangles across frames.
    pending: bool,
    measure: bool,
    side_width: Option<f32>,
    walk: Option<Walk>,
    resume: std::collections::BTreeMap<&'static str, usize>,
}
struct Walk {
    scene: Scene,
    items: Vec<StepCard>,
    at: usize,
}

impl Orientation {
    pub fn interrupt(&mut self) {
        self.side_width = None;
        if let Some(walk) = self.walk.take() {
            self.resume.insert(walk.scene.id, walk.at);
        }
        self.pending = false;
        self.measure = false;
    }
    pub fn target(&self) -> Option<Subject> {
        self.walk
            .as_ref()
            .and_then(|w| w.items.get(w.at))
            .map(|s| s.subject.clone())
    }
}

impl Studio {
    /// Read the previous completed layout before the hit map is reset.
    /// Only the width hint survives. Highlight and placement always use live bounds.
    pub(super) fn measure_intro_column(&mut self, viewport: Size<Pixels>) {
        let width = self.coach.orb.orientation.target().and_then(|subject| {
            if !matches!(subject, Subject::Region("workflow-canvas" | "corpus-table")) {
                return None;
            }
            placement::beside(viewport, self.coach.orb.targets.bounds_of(&subject, None)?)
        });
        self.coach.orb.orientation.side_width = width;
    }
    pub(super) fn intro_column(&self) -> Option<f32> {
        self.coach
            .orb
            .orientation
            .side_width
            .filter(|_| self.orb_touring())
    }
    pub(crate) fn orb_touring(&self) -> bool {
        let o = &self.coach.orb.orientation;
        self.coach.orb.expanded
            && !self.orb_in_index()
            && !self.coach.orb.settings
            && (o.pending || o.walk.is_some())
    }
    fn form_steps(&self, scene: Scene) -> Vec<StepCard> {
        let Some(e) = self.editor.as_ref() else {
            return Vec::new();
        };
        let mut items = Vec::new();
        let mut example = false;
        let tune = self.coach_tune_text();
        for (i, f) in e.form.fields.iter().enumerate() {
            let key = e.form.orb_key(i);
            let subject = Subject::Field(key.clone());
            if !readable(&self.coach.orb.targets, &subject) {
                continue;
            }
            let Some((title, detail)) = e.orb_explain(&key) else {
                continue;
            };
            let tip = e.form.orb_node_tip(&key);
            let (what, how) = if let Some((_, _, advice)) =
                tune.as_ref().filter(|(field, _, _)| *field == key)
            {
                // The editor already explains what this parameter is. In a
                // lesson link the change to the comparison, without duplicating
                // the definition or touching the draft.
                (
                    "本轮只改这一项，之后就能对照两次运行的结果。".into(),
                    advice.clone(),
                )
            } else if let Some((meaning, example)) = tip
                .or_else(|| fields::explain(scene.id, &key, self.coach.active_course().is_some()))
            {
                (meaning.into(), example.into())
            } else {
                match (scene.id, key.as_str()) {
                    ("new-sheet","kind")=>(
                        "类型决定一张词表怎样处理词语。短语保护能让一个词组在分词时保持完整。".into(),
                        if self.coach.active_course().is_some() {"本课请选「短语保护」。如果显示的是「停用词」，先展开列表切换。"} else {"需要保留专名时用「短语保护」，想排除常见词时选「停用词」。"}.into(),
                    ),
                    ("new-sheet","name")=>(
                        "名字用来在同类词表里找到这张表。创建时不会自动添加词条。".into(),
                        self.coach.active_course().map_or_else(||"取一个能说明用途的名字，点「创建」。".into(), |c|format!("本课填「{}」。确认类型后点「创建」。",lexicon::table_name(c))),
                    ),
                    ("entry","source") if self.dict.kind=="phrase_lexicon"=>(
                        "这里填写要完整保留的词组。分词后，可以到词频表核对它有没有被拆开。".into(),
                        self.coach.active_course().map_or_else(||"输入一个完整词组，不用加引号。".into(),|c|format!("本课填「{}」，不加引号。",lexicon::phrase(c))),
                    ),
                    ("entry","notes")=>("备注记录这条规则的来源或用途，不参与匹配。".into(),"可以留空，或记下为什么要保留这个词。".into()),
                    ("entry","enabled")=>(
                        "开关决定这一条规则是否参与处理。关掉后条目依然保存在词表里。".into(),
                        "保持启用并点「保存词条」。回到词表，检查刚才的词是否出现。".into()),
                    ("add-node","kind")=>(
                        "这里能搜节点名称和用途。点左边的名称，右边会显示处理前后的例子。".into(),
                        if self.graph.draft.nodes.is_empty() {"在「常用」里选「选择项目语料」，再点「添加到画布」。这个节点决定要读哪些文档。"} else {"按要做的工作选一个步骤，添加后再连接它的输入和输出。"}.into()),
                    ("add-node","label")=>(
                        "名字显示在画布和节点列表里。遇到两个同类节点，可以给它们取不同的名字。".into(),
                        "点右边的铅笔改名，留空就用原名。添加后也能在画布上双击节点改名。".into()),
                    ("connect","pair")=>(
                        "箭头左边是上游的输出，右边是下游接收数据的位置。这里只列出类型相符的空闲输入。".into(),
                        "选一对端口并点「连接」。回到画布，检查两步之间有没有出现连线。".into()),
                    ("document","title")=>("标题用来在语料库中识别这篇文档。相同标题的文档仍然可以分别保存。".into(),"填写一句能概括内容的话，再看下面的正文。".into()),
                    ("document","raw_text")=>("这里是参与分析的文字。单独填写的标题不会自动拼进手写正文。".into(),"先粘贴一小段，检查换行和标点。保存后可以在语料库重新查看。".into()),
                    ("document","year")=>("年份用于比较词语在不同时间的出现情况。".into(),"有明确日期时填年份，例如 2025。没有可靠日期可以留空。".into()),
                    ("document",_)=>continue,
                    ("create", "name") => (
                        "项目名用来在列表里找回这项工作。每个项目分别保存文档、词表和运行记录。"
                            .into(),
                        "填一个容易辨认的名称。创建后会先进入语料库。".into(),
                    ),
                    ("create", "description") => (
                        "下次打开项目时，概览会显示这段备注。".into(),
                        "可写材料来源或研究问题，也可以留空。".into(),
                    ),
                    ("create", "starter") => (
                        "勾选后，项目会带上基础流程和词表。".into(),
                        "想从空画布开始，就保持未勾选。".into(),
                    ),
                    ("mapping", "body") => (
                        "正文列决定分析哪些文字。每行填一个列名，按从上到下的顺序拼接。".into(),
                        self.coach_mapping_hint(&key).unwrap_or_else(|| {
                            "填好后更新预览，再与首条原文对照，确认开头和结尾都完整。".into()
                        }),
                    ),
                    ("mapping", "delimiter") => (
                        "多列拼在一起时，分隔符决定相邻两列之间放什么。".into(),
                        "例如填入 \\n 可以让标题与摘要分行。更新预览后检查它们有没有粘在一起。"
                            .into(),
                    ),
                    ("mapping", "skip_empty") => (
                        "有些记录缺少某一列的内容。这个开关决定拼接时怎样处理空值。".into(),
                        "开启后跳过空字段。选一条有缺失的样本核对正文。".into(),
                    ),
                    ("mapping", k) if k.starts_with("source-") && !example => {
                        example = true;
                        ("标题、作者和年份等描述文档的信息叫元数据。把它们和正文一起保存，就能按作者或年份查找原文。".into(),self.coach_mapping_hint(&key).unwrap_or_else(||"从列表里选出存放这项信息的列。只选作标题，不加入正文列，就不会把标题算进正文。".into()))
                    }
                    ("mapping", _) => continue,
                    ("compare-runs", "left_run_id") => (
                        "基准是变化量的起点，适合选修改规则以前的运行。".into(),
                        if self.coach.active_course().is_some() {
                            "本课用第一次运行作基准。先核对运行时间。"
                        } else {
                            "先核对运行时间和项目，留意当时使用的规则。"
                        }
                        .into(),
                    ),
                    ("compare-runs", "right_run_id") => (
                        "对照用来和基准比较。变化量等于对照值减去基准值，负数表示减少。".into(),
                        "选修改后那次运行，点「对比」后先核对两次处理的文档数。".into(),
                    ),
                    (_, _) if key.starts_with('@') && f.label.is_empty() => continue,
                    (_, _) => {
                        let how = if f.required {
                            "这是必填项。确认前请核对值和单位。"
                        } else if matches!(e.form.intent, Intent::Edit(_)) {
                            "编辑后需要确认才会应用。按 Esc 可放弃本次填写。"
                        } else {
                            "可在这里核对内容，按 Esc 回到刚才的页面。"
                        };
                        (detail, how.to_string())
                    }
                }
            };
            items.push(StepCard {
                subject,
                title,
                what,
                how,
            });
            if items.len() >= 5 {
                break;
            }
        }
        items
    }

    pub(super) fn orb_orient(
        &mut self,
        scene: Scene,
        changed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if changed {
            self.coach.orb.orientation.interrupt();
            if self.coach.orb.expanded
                && scene.automatic()
                && !self.prefs.manual_introductions
                && !(self.coach.welcome && scene.id == "projects")
                && !self.short_context()
                && !self.short_active()
                && !self.reference_active()
                && !matches!(self.coach.active_stage(), Some(Stage::Personal(_)))
                && !self.prefs.introductions.contains(scene.id)
                && self.editor.as_ref().and_then(Editor::coach_index).is_none()
                && !self.coach.orb.settings
                && !self.orb_in_index()
                && !matches!(self.coach.orb.card, Some(Card::Pick | Card::Describe(_)))
            {
                self.queue_intro(w, cx);
            }
            return;
        }
        if !self.coach.orb.orientation.pending || !self.coach.orb.expanded || self.orb_in_index() {
            return;
        }
        if std::mem::take(&mut self.coach.orb.orientation.measure) {
            cx.notify();
            return;
        }
        self.coach.orb.orientation.pending = false;
        let items = match scene.layer {
            Layer::Editor => self.form_steps(scene),
            Layer::Files => browser::steps(self),
            _ => page_steps(scene, self),
        };
        if items.is_empty() {
            return;
        }
        let at = self
            .coach
            .orb
            .orientation
            .resume
            .get(scene.id)
            .copied()
            .unwrap_or(0)
            .min(items.len() - 1);
        self.coach.orb.orientation.walk = Some(Walk { scene, items, at });
    }
    fn queue_intro(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.orb.orientation.pending = true;
        let view = cx.weak_entity();
        w.on_next_frame(move |_, cx| {
            let _ = view.update(cx, |_, cx| cx.notify());
        });
    }
    pub(super) fn start_intro(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let scene = Scene::current(self);
        if !scene.can_tour() {
            return;
        }
        self.coach.orb.orientation.interrupt();
        self.coach.orb.orientation.resume.remove(scene.id);
        self.coach.orb.settings = false;
        self.coach.orb.menu = false;
        self.coach.orb.expanded = true;
        self.coach.orb.explicitly_opened = true;
        self.queue_intro(w, cx);
        self.coach.orb.orientation.measure = true;
        // Repaint once to let fields register before reading the new targets.
        self.coach.orb.scope = Some(scene);
        cx.notify();
    }
    fn end_intro(&mut self, manual: bool, w: &mut Window, cx: &mut Context<Self>) {
        let o = &mut self.coach.orb.orientation;
        if let Some(walk) = o.walk.take() {
            self.prefs.introductions.insert(walk.scene.id.to_string());
            o.resume.remove(walk.scene.id);
        }
        // The last step's button now disappears. Return keys to the live
        // form/workbench, not a detached button in the floating card.
        if let Some(files) = &self.files {
            files.restore_focus(self.coach.orb.previous.as_ref(), w, cx);
        } else if let Some(editor) = &self.editor {
            editor.focus(w, cx);
        } else if let Some(panel) = &self.monitor.panel {
            w.focus(&panel.input.focus_handle(cx), cx);
        } else {
            w.focus(&self.focus, cx);
        }
        self.prefs.manual_introductions |= manual;
        o.pending = false;
        // Turning automatic introductions off should give the workspace
        // back, unless the user deliberately opened help or is in a lesson.
        if manual && !self.coach.orb.explicitly_opened && !self.coach.visible() {
            self.orb_yield_to_workbench(w, cx);
        }
        self.save_preferences(cx);
        reset(&self.coach.orb.scroll);
        cx.notify();
    }
    fn tour_search_missed(&self) -> bool {
        self.page == Page::Projects
            && self
                .coach
                .orb
                .orientation
                .walk
                .as_ref()
                .and_then(|walk| walk.items.get(walk.at))
                .is_some_and(|current| current.subject == Subject::Region("projects-toolbar"))
            && self.project_search_missed()
    }
    fn walk_by(&mut self, forward: bool, w: &mut Window, cx: &mut Context<Self>) {
        // Wait for the project list to be painted again before finding
        // readable controls, otherwise the next stop silently disappears.
        if forward && self.tour_search_missed() {
            self.clear_query(w, cx);
            cx.notify();
            return;
        }
        let Some(walk) = &mut self.coach.orb.orientation.walk else {
            return;
        };
        let t = &self.coach.orb.targets;
        let next = if forward {
            (walk.at + 1..walk.items.len()).find(|&i| readable(t, &walk.items[i].subject))
        } else {
            (0..walk.at)
                .rev()
                .find(|&i| readable(t, &walk.items[i].subject))
        };
        if let Some(i) = next {
            walk.at = i;
            reset(&self.coach.orb.scroll);
            cx.notify();
        } else if forward {
            self.end_intro(false, w, cx);
        }
    }
    pub(super) fn intro_body(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let walk = self.coach.orb.orientation.walk.as_ref()?;
        let item = walk.items.get(walk.at)?;
        let slim = self.intro_column().is_some_and(|width| width < 270.);
        let first = walk.at == 0;
        let last = walk.at + 1 >= walk.items.len();
        let end = if walk.scene.layer == Layer::Files {
            "回到窗口"
        } else if walk.scene.layer == Layer::Editor {
            "回到表单"
        } else if self.coach.welcome {
            "选练习"
        } else if self.coach.lesson() {
            "返回练习"
        } else if self.coach.visible() {
            "继续操作"
        } else {
            "知道了"
        };
        let nav = row()
            .w_full()
            .justify_between()
            .gap(px(6.))
            .child(probe(
                "tour-skip",
                link("tour-skip", if slim { "跳过" } else { "跳过介绍" }, p)
                    .on_click(cx.listener(|s, _, w, cx| s.end_intro(false, w, cx))),
            ))
            .when(first && !self.prefs.manual_introductions, |row| {
                row.child(probe(
                    "tour-stop",
                    link("tour-stop", "关闭自动介绍", p)
                        .on_click(cx.listener(|s, _, w, cx| s.end_intro(true, w, cx))),
                ))
            })
            .child(gap())
            .when(!first, |row| {
                row.child(probe(
                    "tour-back",
                    ActionButton::new(
                        "tour-back",
                        "上一步",
                        cx.listener(|s, _, w, cx| s.walk_by(false, w, cx)),
                    )
                    .small()
                    .style(ButtonStyle::Glass),
                ))
            })
            .child(probe(
                "tour-next",
                ActionButton::new(
                    "tour-next",
                    if self.tour_search_missed() {
                        "清空搜索"
                    } else if last {
                        end
                    } else {
                        "下一步"
                    },
                    cx.listener(|s, _, w, cx| s.walk_by(true, w, cx)),
                )
                .small()
                .style(ButtonStyle::Glass)
                .when(!slim, |button| {
                    button.icon(if last { Icon::Check } else { Icon::ArrowRight })
                }),
            ));
        let mut progress = row().w_full().gap(px(4.)).flex_shrink_0();
        for i in 0..walk.items.len() {
            progress = progress.child(
                div()
                    .flex_1()
                    .h(px(3.))
                    .rounded_full()
                    .bg(tint(p.blue, if i <= walk.at { 218 } else { 35 })),
            );
        }
        let body = col()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .child(progress)
            .child(self.orb_copy(
                item.title.clone(),
                format!("{}\n{}", item.what, item.how),
                false,
                p,
            ))
            .child(nav);
        Some(body)
    }
    pub(super) fn intro_name(&self) -> Option<String> {
        let walk = self.coach.orb.orientation.walk.as_ref()?;
        Some(format!(
            "{}{}   {} / {}",
            if walk.scene.layer == Layer::Files {
                ""
            } else {
                "认识"
            },
            walk.scene.label(),
            walk.at + 1,
            walk.items.len()
        ))
    }
    #[cfg(feature = "capture")]
    pub(crate) fn orb_tour_snapshot(&self) -> Option<(String, usize, usize, Subject, String)> {
        let w = self.coach.orb.orientation.walk.as_ref()?;
        let item = w.items.get(w.at)?;
        Some((
            w.scene.id.to_string(),
            w.at + 1,
            w.items.len(),
            item.subject.clone(),
            format!("{}。{}{}", item.title, item.what, item.how),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Form, FormRole, Item, Layer, Page, Scene, Stop, Studio, Subject, editor_scene, region_info,
    };

    #[test]
    fn only_a_real_blank_project_form_can_start_the_creation_scene() {
        let mut blank = Studio::new_project_form("", "", "");
        let mut template = Studio::new_project_form("example", "", "");
        template.title.clone_from(&blank.title);
        let mimic = Form::new("新建项目", blank.fields.clone());
        blank.title = "创建空白工作区项目".into();
        blank.confirm = "继续";
        assert_eq!(editor_scene(Page::Projects, &blank), "create");
        assert_eq!(editor_scene(Page::Projects, &template), "editor");
        assert_eq!(editor_scene(Page::Projects, &mimic), "editor");
        assert_eq!(editor_scene(Page::Corpus, &blank), "create");
    }

    #[test]
    fn stable_scene_names_do_not_come_from_captions_or_matching_field_names() {
        let unrelated = || {
            Form::new(
                "读取设置",
                vec![
                    Item::line("body", "正文", ""),
                    Item::flag("skip_empty", "忽略空值", false),
                ],
            )
        };
        assert_eq!(editor_scene(Page::Corpus, &unrelated()), "editor");
        for (role, name) in [
            (FormRole::Mapping, "mapping"),
            (FormRole::ReaderOptions, "reader"),
            (FormRole::QuickOptions, "quick-options"),
            (FormRole::CompareRuns, "compare-runs"),
            (FormRole::QuickExport, "export"),
            (FormRole::HistoryExport, "export"),
        ] {
            let form = unrelated().with_role(role);
            assert_eq!(editor_scene(Page::Corpus, &form), name);
        }
        let form = unrelated().with_role(FormRole::Connect {
            source: "node-2".into(),
        });
        assert_eq!(editor_scene(Page::Workflow, &form), "connect");
        assert_eq!(editor_scene(Page::Corpus, &form), "editor");
        let node = unrelated().node("plugin", false, 2, vec![]);
        assert_eq!(editor_scene(Page::Workflow, &node), "node-params");
    }
    #[test]
    fn each_stop_names_a_control_and_explains_both_its_role_and_use() {
        let mut ids = std::collections::BTreeSet::new();
        for s in Stop::all() {
            assert!(ids.insert(s.id), "duplicate stop {}", s.id);
            assert!(
                !s.title.is_empty() && s.what.chars().count() >= 12 && s.how.chars().count() >= 12,
                "{}",
                s.id
            );
            if !s.control {
                assert!(region_info(s.id).is_some());
            }
        }
        assert!(ids.len() >= 55);
    }
    #[test]
    fn a_dialog_never_explains_underlying_controls() {
        for layer in [
            Layer::Confirm,
            Layer::Finder,
            Layer::Files,
            Layer::Guide,
            Layer::Choices,
            Layer::Monitor,
            Layer::Editor,
        ] {
            let s = Scene {
                page: Page::Workflow,
                layer,
                id: "test",
            };
            assert!(!s.allows(&Subject::Control("run".into())));
            assert_eq!(
                s.allows(&Subject::Control("file-address".into())),
                layer == Layer::Files
            );
            if layer == Layer::Files {
                assert!(s.can_tour() && !s.automatic());
            }
            assert!(!s.allows(&Subject::Node("draft".into())));
            assert!(!s.allows(&Subject::Region("workflow-canvas")));
            assert_eq!(
                s.allows(&Subject::Field("name".into())),
                matches!(layer, Layer::Editor | Layer::Choices)
            );
            assert_eq!(
                s.allows(&Subject::Region("monitor-reserve")),
                layer == Layer::Monitor
            );
        }
    }
}
