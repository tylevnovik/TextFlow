//! Resolve one target at a time from live page, form, file browser and data.
//! All instructions belong to the orb, including values to type.
use super::*;
use crate::{files, forms::Intent};

impl Prompt {
    fn describe(
        mut self,
        action: PracticeOp,
        target: Option<Subject>,
        title: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        self.action = action;
        self.target = target;
        self.title = title.into();
        self.why = why.into();
        self
    }
    fn control(
        self,
        id: impl Into<String>,
        title: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        self.describe(
            PracticeOp::Control,
            Some(Subject::Control(id.into().into())),
            title,
            why,
        )
    }
    fn button(self, id: &str, label: &str, why: impl Into<String>) -> Self {
        self.control(id, format!("点「{label}」"), why)
    }
    fn navigation(self, page: Page, why: impl Into<String>) -> Self {
        self.describe(
            PracticeOp::Control,
            Some(Subject::Page(page)),
            format!("打开「{}」", page.label()),
            why,
        )
    }
    fn receipt(mut self, action: PracticeOp) -> Self {
        self.action = action;
        self
    }
    fn field(
        mut self,
        e: &Editor,
        key: &str,
        wanted: &str,
        label: impl Into<String>,
        why: impl Into<String>,
    ) -> Result<Self> {
        let id = e
            .guide_target(key, wanted)
            .with_context(|| format!("请核对「{}」中的选项。", e.form.title))?;
        self.field = Some((key.into(), wanted.into()));
        let label = if id == "node-settings" {
            "点「参数设置」".into()
        } else if id == "node-details" {
            "点「节点与连线」".into()
        } else if id == "node-tier-advanced" {
            "点「高级」展开更多参数".into()
        } else if id == "node-tier-expert" {
            "点「专家」查看算法参数".into()
        } else {
            label.into()
        };
        Ok(self.control(id, label, why))
    }
    fn wait(self, title: &str) -> Self {
        self.describe(
            PracticeOp::Waiting,
            None,
            title,
            "完成后会标出下一处要点的位置。",
        )
    }
    fn with_progress(mut self, s: &Studio) -> Self {
        if let Stage::Graph(step) = self.stage
            && let Some((current, total)) = path::progress(s, self.course, step)
        {
            self.title = numbered(&self.title, step, current, total);
        }
        self
    }
}

fn numbered(title: &str, step: Step, current: usize, total: usize) -> String {
    let unit = if step == Step::Wire { "条" } else { "个" };
    format!("{title} · 第 {current} {unit}，共 {total} {unit}")
}

fn why_node(kind: &str, c: usize) -> Result<String> {
    Ok(match kind {
        "corpus_input" => "把 18 条材料送进流程。每条都包含法规标题和条文摘录。".into(),
        "dictionary_input" => format!(
            "读入「{}」，给后面的规则提供「{}」这个词。",
            lexicon::table_name(c),
            lexicon::phrase(c)
        ),
        "clean_text" => "清理网址、网页标签和多余空格，让统计只关注正文。".into(),
        "normalize_text" => "切词前可统一数字、日期等写法。".into(),
        "tokenize" => format!("把句子拆成词，保留完整的「{}」。", lexicon::phrase(c)),
        "apply_dictionary_rules" => format!(
            "切词时已保留「{}」。这里可按词表合并同义词、去掉停用词。",
            lexicon::phrase(c)
        ),
        "filter_terms" => "按词长和出现次数筛选要统计的词。".into(),
        "frequency_statistics" => "分别统计每个词出现几次、分布在多少条材料里。".into(),
        "cooccurrence_analysis" => "数一数有多少个窗口同时出现「动力电池」和「综合利用」。".into(),
        "keyword_extraction" => "从每条材料中选出排名靠前的词。".into(),
        "institution_keyword_analysis" => {
            "按发布机关和公布年，汇总提取出「海绵城市」的材料条数。".into()
        }
        "save_csv" => "把统计表另存成 CSV，方便用表格软件打开。".into(),
        _ => graph::catalog::entry(kind)
            .context("节点库中没有这一步要用的节点。")?
            .summary
            .into(),
    })
}

// Use node kinds to explain the operation, but keep the actual canvas names
// in the displayed arrow, including names the user changed before resuming.
fn why_link(from: &str, to: &str, course: usize) -> String {
    match (from, to) {
        ("corpus_input", "clean_text") => "从这里开始，箭头表示正文交给哪一步处理。".into(),
        ("clean_text", "normalize_text") => {
            "清洗会统一全角「Ａ」和半角「A」，接着可以处理数字和日期。".into()
        }
        ("normalize_text", "tokenize") => format!(
            "先处理完整的句子，再把「{}」作为一个词切出来。",
            lexicon::phrase(course)
        ),
        ("tokenize", "apply_dictionary_rules") => "先把句子切成词，才能逐个查词表。".into(),
        ("dictionary_input", "apply_dictionary_rules") => format!(
            "这条线送入「{}」，另一条输入负责送入切好的词。",
            lexicon::table_name(course)
        ),
        ("apply_dictionary_rules", "filter_terms") => {
            "有同义词时，先合并再按总次数筛选，免得分开算时都被滤掉。".into()
        }
        ("filter_terms", "frequency_statistics") => {
            "一条材料中同一个词出现两次，词频加 2，文档频次只加 1。".into()
        }
        ("filter_terms", "cooccurrence_analysis") => {
            "把相邻几个词当作窗口，数一数「动力电池」和「综合利用」同在几个窗口里。".into()
        }
        ("filter_terms", "keyword_extraction") => "从筛选后的词里，为每条材料提取关键词。".into(),
        ("keyword_extraction", "institution_keyword_analysis") => {
            "「机构」是发布机关。按机关和年份汇总每条材料的关键词。".into()
        }
        ("frequency_statistics", "save_csv") => {
            "把每个词的出现次数和涉及的材料条数保存到表格。".into()
        }
        ("cooccurrence_analysis", "save_csv") => "每行保存一对词和它们的共现次数。".into(),
        ("institution_keyword_analysis", "save_csv") => {
            "每行保存一个发布机关、公布年、关键词和相应的材料条数。".into()
        }
        _ => String::new(),
    }
}

fn row_title(course: usize, row: &Value) -> String {
    let word = |key| field(row, key).trim();
    let label = match course {
        0 => word("term").to_owned(),
        1 if !word("term_a").is_empty() && !word("term_b").is_empty() => {
            return format!("点「{}」和「{}」这一行", word("term_a"), word("term_b"));
        }
        2 => word("keyword").to_owned(),
        _ => String::new(),
    };
    if label.is_empty() {
        "点表里选中的一行".to_owned()
    } else {
        format!("点表里的「{label}」")
    }
}

fn tune_check(course: usize) -> String {
    let Some((_, _, _, label, value)) = path::trial(course) else {
        return String::new();
    };
    let effect = match course {
        0 => format!(
            "出现少于 {value} 次的词会被排除。重新运行后，分别比较「轨道交通」的次数和占比。"
        ),
        1 => format!(
            "只统计过滤后相邻的 {value} 个词。重新运行后，检查中间还隔着词的情况是否已排除。"
        ),
        2 => {
            format!("每条只留前 {value} 名。重新运行后，核对 R01 的关键词里是否还有「海绵城市」。")
        }
        _ => String::new(),
    };
    format!("核对「{label}」是 {value}。{effect}")
}

impl Studio {
    pub(super) fn next_prompt(&self, cx: &App) -> Option<Prompt> {
        let course = self.coach.creating.or_else(|| self.coach.active_course())?;
        let stage = if self.coach.creating.is_some() {
            Stage::Preview
        } else {
            self.coach.active_stage()?
        };
        let p = Prompt {
            course,
            stage,
            project: self.pid().into(),
            action: PracticeOp::Waiting,
            target: None,
            title: String::new(),
            why: String::new(),
            field: None,
        };
        if self.busy.is_some()
            || self.coach.pending.is_some()
            || (self.page == Page::Results && self.grid.job.is_some())
        {
            let label = if self.coach.creating.is_some() {
                "正在创建空项目"
            } else {
                match stage {
                    Stage::Run | Stage::Rerun => "正在运行流程",
                    Stage::Export => "正在导出文件",
                    Stage::Compare => "正在对比结果",
                    Stage::Preview | Stage::Map => "正在读取预览",
                    Stage::Import => "正在导入语料",
                    Stage::Table | Stage::Phrase => "正在读取词表",
                    _ => "正在准备下一步",
                }
            };
            return Some(p.wait(label));
        }
        let next = if self.coach.creating.is_some() {
            self.project_prompt(p.clone(), cx)
        } else {
            self.practice_next(p.clone(), self.coach.book.as_ref()?, cx)
        };
        Some(next.unwrap_or_else(|err| {
            p.describe(PracticeOp::Problem, None, "请先核对", format!("{err:#}"))
        }))
    }

    fn project_prompt(&self, p: Prompt, cx: &App) -> Result<Prompt> {
        let name = COURSES[p.course].name;
        ensure!(
            self.files.is_none() && self.find.is_none(),
            "请先处理当前窗口，再继续新建项目。"
        );
        if self.editor.is_none() && self.page != Page::Projects {
            return Ok(p.navigation(
                Page::Projects,
                "先到项目列表，给这批文档建一个空项目。当前项目会保留。",
            ));
        }
        let Some(e) = &self.editor else {
            return Ok(p.button(
                "create",
                "新建项目",
                "项目里会保存原文、处理步骤和每次分析的结果。",
            ));
        };
        ensure!(
            e.form.has_role(FormRole::NewProject),
            "当前打开的是「{}」。关掉这个窗口后，可继续新建练习项目。",
            e.form.title
        );
        let value = e
            .guide_value("name", cx)
            .context("请先打开新建项目窗口。")?;
        if value.trim().is_empty() {
            return p.field(
                e,
                "name",
                "",
                "输入项目名称",
                format!("名字自己取，比如「{name}」。下面的备注可以留空。"),
            );
        }
        if e.guide_value("starter", cx).as_deref() == Some("true") {
            return p.field(
                e,
                "starter",
                "false",
                "取消勾选基础工作流",
                "稍后会从空白画布开始，一个个添加节点。",
            );
        }
        let mut p = p.button(
            "form-commit",
            "创建项目",
            "名称可以接着输入。下面的选项留空，稍后自己添加词表和流程。",
        );
        p.field = Some(("name".into(), String::new()));
        Ok(p)
    }

    fn file_prompt(&self, p: Prompt, browser: &files::Browser) -> Result<Prompt> {
        ensure!(
            browser.kind() == files::Kind::Corpus && !browser.creating_folder(),
            "请先处理当前文件窗口。回到语料库后，点「选择文件」预览 CSV。"
        );
        if browser.reading() {
            return Ok(p.wait("正在读取文件"));
        }
        let directory = files::examples().context("没有找到随软件提供的示例数据目录。")?;
        let name = import::file_name(p.course).context("没有找到本课的文件名。")?;
        let path = directory.join(name);
        if !browser.at(&directory) {
            let index = browser
                .place_index(&directory)
                .context("文件选择器没有列出示例数据目录。")?;
            return Ok(p.button(
                &format!("file-place-{index}"),
                "示例数据",
                format!("这次用随软件提供的 {name}。自己的文件也可以从左边的常用位置找到。"),
            ));
        }
        if let Some(problem) = browser.problem() {
            return Ok(p.button("file-refresh", "刷新", problem));
        }
        if !browser.picked(&path) {
            let Some(index) = browser.file_index(&path) else {
                return Ok(p.button(
                    "file-refresh",
                    "刷新",
                    format!("列表中没看到 {name}。清除筛选后刷新，或检查示例数据目录。"),
                ));
            };
            let source = COURSES[p.course].source;
            return Ok(p.control(
                format!("file-entry-{index}"),
                format!("选中 {name}"),
                source,
            ));
        }
        Ok(p.button(
            "file-accept",
            "打开",
            format!("先预览 {name}。「标题」标明法规和条号，「摘要」存放原文摘录。"),
        ))
    }

    fn mapping_prompt(&self, p: Prompt, e: &Editor, cx: &App) -> Result<Prompt> {
        ensure!(
            self.coach_preview_ready(p.course),
            "当前文件与练习不符。请先核对文件名和读取设置。"
        );
        if e.form.has_role(FormRole::PickBody) && self.coach_suggestion_ready(p.course) {
            if e.guide_value("column", cx).as_deref() != Some("suggestion") {
                return p.field(
                    e,
                    "column",
                    "suggestion",
                    "正文来源选「建议 · 标题 + 摘要」",
                    "两列一起统计，会把重复出现的法规名也算进去。",
                );
            }
            return Ok(p.button(
                "form-commit",
                e.form.confirm,
                "核对正文里是否先出现法规标题，再出现条文。",
            ));
        }
        ensure!(
            e.form.has_role(FormRole::Mapping),
            "当前打开的是「{}」。回到预览后可以再选正文列。",
            e.form.title
        );
        for (key, wanted) in import::mapping_fields(&self.import.template) {
            let Some(value) = e.guide_value(&key, cx) else {
                anyhow::bail!("映射表单已改变。请先返回预览，再核对文件和列名。")
            };
            if import::matches_field(&key, &value, &wanted) {
                continue;
            }
            let (label, why) = match key.as_str() {
                "body" => (
                    "「正文列与拼接顺序」填两行".to_string(),
                    "选中原内容，第一行输入「标题」，按回车，第二行输入「摘要」。两列都会参加分析。",
                ),
                "delimiter" => (
                    "把「字段分隔符」改为 \\n".into(),
                    "输入反斜杠和字母 n，让标题和摘要分行。",
                ),
                "skip_empty" => ("勾选「跳过空字段」".into(), "缺少摘要时就只用标题。"),
                _ => {
                    let item = e
                        .form
                        .fields
                        .iter()
                        .find(|it| it.key == key)
                        .context("找不到该列")?;
                    let open = e
                        .guide_target(&key, &wanted)
                        .is_some_and(|id| id.starts_with("form-option-"));
                    let label = if open {
                        format!("选「{wanted}」")
                    } else {
                        format!("展开「{}」", item.label)
                    };
                    let why = match wanted.as_str() {
                        "编号" => "查原文时可以用编号找回这条材料。",
                        "标题" => "用法规名和条号标识这条材料。",
                        "摘要" => "「摘要」列存的是条文摘录。分析时它会接在标题后面。",
                        "年份" => "这里记录法规公布的年份，按年分组时要用。",
                        "机构" => "这里记录法规的发布机关，供分组统计。",
                        _ => "给这个字段选择对应的文件列。",
                    };
                    (label, why)
                }
            };
            return p.field(e, &key, &wanted, label, why);
        }
        Ok(p.button(
            "form-commit",
            e.form.confirm,
            "用现在的列名再读一遍文件，检查标题和摘要有没有合到一起。",
        ))
    }

    fn edit_prompt(&self, p: Prompt, b: &Bookmark, e: &Editor, cx: &App) -> Result<Prompt> {
        use Stage::*;
        let c = p.course;
        let step = p.stage;
        if step == Export && e.form.has_role(FormRole::RunReceipt) {
            let run = latest(self);
            if b.ready(self)
                && let Some(note) = self.export.as_ref().and_then(|r| b.formats.receipt(r, c))
            {
                return Ok(p
                    .control("form-x", "核对文件后点「关闭」", note)
                    .receipt(PracticeOp::Finish));
            }
            let note = b.formats.missing(run, c);
            return Ok(p.button(
                "form-x",
                "关闭",
                if note.is_empty() {
                    "这份回执和最新运行的行数不符，请重新核对目标表。".to_string()
                } else {
                    note
                },
            ));
        }
        if matches!(step, Graph(Step::Tune) | Compare | Export)
            && let Some(error) = &e.error
        {
            anyhow::bail!("还没有提交。{error} 按窗口提示修正后重试，或按 Esc 取消。");
        }
        if matches!(e.form.intent, Intent::Read) {
            let (action, why) = match step {
                Save if e.form.has_role(FormRole::WorkflowCheck { ready: true }) => (
                    PracticeOp::Checked,
                    "检查通过了。节点的输入和连线都已接好，接下来保存工作流。".to_string(),
                ),
                Compare if e.form.has_role(FormRole::RunComparison) && b.ready(self) => (
                    PracticeOp::Finish,
                    readout::difference(self, c)
                        .unwrap_or_else(|| "看变化量这一列，正数是增加，负数是减少。".into()),
                ),
                Compare if e.form.has_role(FormRole::RunComparison) => (
                    PracticeOp::Control,
                    "这两次运行与练习不符。关闭后重新选第一次为基准，最新一次为对照。".into(),
                ),
                _ => anyhow::bail!("请先核对「{}」的内容。", e.form.title),
            };
            let title = if step == Compare && action == PracticeOp::Finish {
                format!("读完对比再点「{}」", e.form.confirm)
            } else {
                format!("点「{}」", e.form.confirm)
            };
            return Ok(p.control("form-commit", title, why).receipt(action));
        }
        let text = |key| e.guide_value(key, cx).unwrap_or_default();
        let why = match step {
            Map | Import if self.page == Page::Corpus => return self.mapping_prompt(p, e, cx),
            Table => {
                ensure!(
                    self.page == Page::Dictionary
                        && e.form.has_role(FormRole::NewSheet)
                        && !self.practice_table_exists(c),
                    "请先处理「{}」，回到词表中心后继续。",
                    e.form.title
                );
                let name = lexicon::table_name(c);
                if text("kind") != "phrase_lexicon" {
                    let key = "phrase_lexicon";
                    let open = e
                        .guide_target("kind", key)
                        .is_some_and(|id| id.starts_with("form-option-"));
                    return p.field(
                        e,
                        "kind",
                        key,
                        if open {
                            "选「短语保护」"
                        } else {
                            "展开「词表类型」"
                        },
                        format!(
                            "选这个类型，分词时就能把「{}」作为一个词。",
                            lexicon::phrase(c)
                        ),
                    );
                }
                if text("name") != name {
                    return p.field(
                        e,
                        "name",
                        name,
                        format!("名称填「{name}」"),
                        "给这张词表起个好认的名字，稍后就把要保留的词加进去。",
                    );
                }
                format!("建好「{name}」就能往里加词了。")
            }
            Phrase => {
                let term = lexicon::phrase(c);
                ensure!(
                    self.page == Page::Dictionary
                        && self.practice_sheet_selected(c)
                        && match e.form.role() {
                            FormRole::AddEntry =>
                                matches!(self.practice_phrase(c), lexicon::Phrase::Absent),
                            FormRole::EditEntry => {
                                matches!(
                                    self.practice_phrase(c),
                                    lexicon::Phrase::Disabled(_) | lexicon::Phrase::Conflict
                                ) && self.selected().is_some_and(|entry| entry["source"] == term)
                                    && text("source") == term
                            }
                            _ => false,
                        },
                    "请先处理当前窗口。回到「{}」后再核对「{term}」。",
                    lexicon::table_name(c)
                );
                if text("source") != term {
                    return p.field(
                        e,
                        "source",
                        term,
                        format!("输入「{term}」"),
                        "「统计用词」可留空，分词会保留整条短语。",
                    );
                }
                let target = text("target");
                ensure!(
                    target.is_empty() || target == term,
                    "「统计用词」里填了别的词，会改变统计结果。要保留「{term}」，可清空这一栏，或按 Esc 取消编辑。"
                );
                if text("enabled") != "true" {
                    return p.field(
                        e,
                        "enabled",
                        "true",
                        "勾选「启用词条」",
                        "勾选后，这条规则才会参加分析。",
                    );
                }
                format!("保存后，分词时会把「{term}」作为一个完整的词。")
            }
            Graph(s @ (Step::Sources | Step::Prepare | Step::Analyze)) => {
                ensure!(
                    self.page == Page::Workflow && e.form.has_role(FormRole::NodeLibrary),
                    "请先处理「{}」，回到工作流后继续添加节点。",
                    e.form.title
                );
                let kind = path::next_node(self, c, s)?.context("这组节点已经全部加好了。")?;
                let entry = graph::catalog::entry(kind).context("找不到节点说明。")?;
                if e.node_library_selected() != Some(kind) {
                    let target = e
                        .node_library_target(kind)
                        .context("请检查节点库里是否有这个节点。")?;
                    if target.starts_with("node-group-") {
                        let group = e.library_group_name(kind).unwrap_or("对应分类");
                        return Ok(p
                            .button(
                                &target,
                                group,
                                format!("「{}」在这个分类里。{}", entry.title, why_node(kind, c)?),
                            )
                            .with_progress(self));
                    }
                    return Ok(p
                        .control(target, format!("点「{}」", entry.title), why_node(kind, c)?)
                        .with_progress(self));
                }
                let label = text("label");
                let canvas = if label.trim().is_empty() {
                    self.ws
                        .definition(kind)
                        .context("节点库中找不到这个节点。")?
                        .title
                        .as_str()
                } else {
                    &label
                };
                if entry.title == canvas {
                    format!("已选中「{canvas}」。{}", why_node(kind, c)?)
                } else {
                    format!(
                        "「{}」在画布上叫「{canvas}」。{}",
                        entry.title,
                        why_node(kind, c)?
                    )
                }
            }
            Graph(Step::Wire) => {
                let edge = path::next_link(self, c)?.context("连线已完成。")?;
                ensure!(
                    self.page == Page::Workflow
                        && matches!(e.form.role(), FormRole::Connect { source } if *source == edge.from),
                    "当前窗口没有从「{}」连向「{}」。回到画布可继续点两端的圆点。",
                    edge.source,
                    edge.target
                );
                let wanted = path::pair_value(self, c)?;
                if text("pair") != wanted {
                    let open = e
                        .guide_target("pair", &wanted)
                        .is_some_and(|id| id.starts_with("form-option-"));
                    let title = if open {
                        format!("选择通往「{}」的那一行", edge.target)
                    } else {
                        "展开可连接的输入".into()
                    };
                    return Ok(p
                        .field(
                            e,
                            "pair",
                            &wanted,
                            title,
                            format!("把「{}」的输出交给「{}」。", edge.source, edge.target),
                        )?
                        .with_progress(self));
                }
                format!(
                    "这条线会把「{}」的结果送进「{}」。",
                    edge.source, edge.target
                )
            }
            Graph(Step::Tune) => {
                let (kind, key, node, label, trial) = path::trial(c).context("找不到参数。")?;
                ensure!(
                    e.form.edits_node(kind),
                    "要调整的是「{node}」的「{label}」。处理完当前窗口后，回到工作流打开这个节点的参数。"
                );
                let wanted = trial.to_string();
                if text(key) != wanted {
                    return p.field(
                        e,
                        key,
                        &wanted,
                        format!("把「{label}」改成 {trial}"),
                        "选中原来的数字，输入新值。其他参数保持不变。",
                    );
                }
                tune_check(c)
            }
            Compare => {
                ensure!(
                    e.form.has_role(FormRole::CompareRuns),
                    "请先处理当前窗口，再点「对比」。"
                );
                for (key, wanted, label) in [
                    ("left_run_id", b.first.as_str(), "基准"),
                    ("right_run_id", latest(self), "对照"),
                ] {
                    if text(key) != wanted {
                        let (i, run) = self
                            .project()
                            .and_then(|pr| {
                                pr.run_history
                                    .iter()
                                    .enumerate()
                                    .find(|(_, r)| r["run_id"] == wanted)
                            })
                            .context("找不到要对比的运行，请先核对运行记录。")?;
                        let name = crate::research::run_name(run, i);
                        return p.field(
                            e,
                            key,
                            wanted,
                            format!("调整「{label}」"),
                            format!("基准选第一次，对照选最新一次。这里选「{name}」。"),
                        );
                    }
                }
                match c {
                    0 => "基准在左，对照在右。比较词种数，再核对「轨道交通」的次数和占比。".into(),
                    1 => {
                        "「产物记录数」显示词对总数。单看「动力电池」和「综合利用」这一对，要读共现次数。"
                            .into()
                    }
                    _ => "看「机构与关键词」的行数。「关键词榜」只比较项目排名，不能代替机构统计。"
                        .into(),
                }
            }
            Export => {
                let topic = COURSES[c].topic;
                ensure!(
                    e.form.has_role(FormRole::RunExport)
                        && self.page == Page::Results
                        && self.analysis.key == readout::key(c),
                    "请先处理当前窗口。要单独保存「{topic}」，在「分析结果」打开这张表后再点「导出结果」。"
                );
                if text("scope") != "current" {
                    let open = e
                        .guide_target("scope", "current")
                        .is_some_and(|id| id.starts_with("form-option-"));
                    return p.field(
                        e,
                        "scope",
                        "current",
                        if open {
                            "选「仅当前表」"
                        } else {
                            "展开「导出范围」"
                        },
                        format!(
                            "选「仅当前表」就能单独带走「{topic}」。其他表仍保存在运行记录中。"
                        ),
                    );
                }
                match (text("csv") == "true", text("xlsx") == "true") {
                    (true, true) => {
                        return p.field(
                            e,
                            "xlsx",
                            "false",
                            "只要 CSV，可取消「Excel 工作簿」",
                            "两种格式都会保存完整数据。也可只留 Excel，或按需保留多种格式。",
                        );
                    }
                    (false, false) => {
                        return p.field(
                            e,
                            "csv",
                            "true",
                            "勾选「独立数据表」",
                            "用 CSV 或 Excel 保存全部行。图片和网页适合展示，可按需另选。",
                        );
                    }
                    _ => format!(
                        "核对下方的「{topic}」。流程节点已在 runs 留档，这次另存一份到 exports。"
                    ),
                }
            }
            _ => anyhow::bail!("请核对「{}」里的信息。", e.form.title),
        };
        Ok(p.button("form-commit", e.form.confirm, why)
            .receipt(if matches!(step, Compare | Export) {
                PracticeOp::Control
            } else {
                PracticeOp::Finish
            })
            .with_progress(self))
    }
    fn practice_next(&self, p: Prompt, b: &Bookmark, cx: &App) -> Result<Prompt> {
        use Stage::*;
        let c = p.course;
        let course = COURSES.get(c).context("找不到这套练习。")?;
        let step = p.stage;
        let phrase = lexicon::phrase(c);
        ensure!(
            matches!(step, Run | Rerun | Compare | Export) || self.coach.message.is_empty(),
            "{}",
            self.coach.message
        );
        if self.analysis.quick.is_some() {
            if self.editor.is_some() || self.files.is_some() {
                return Ok(p.wait("处理好当前窗口后，可回到临时统计。"));
            }
            if self.page != Page::Results {
                return Ok(p.navigation(Page::Results, "先查看临时统计。需要保留时可以导出。"));
            }
            if self.analysis.evidence.is_some() {
                return Ok(p.button(
                    "back-results",
                    "返回结果",
                    "先回到临时统计。需要保留时可以导出。",
                ));
            }
            return Ok(p.button(
                "end-quick",
                "返回语料库",
                "需要保留临时统计时先点「导出统计」。返回后仍可继续原来的练习。",
            ));
        }
        ensure!(
            self.ws.corpus.is_empty() || self.lesson_source_matches(c),
            "这份资料与当前练习文件不同。原项目和记录已保留。点「收起引导」继续使用，或在「选择练习」里另建项目。"
        );
        plan::example_graph(self, c, &b.workflow)?;
        if matches!(step, Preview | Map | Import) && !self.ws.corpus.is_empty() {
            if self.coach_imported(c) {
                return Ok(p.wait("已核对现有资料"));
            }
            if let Some(issue) = self.coach_repair_issue(c) {
                return Ok(p.describe(PracticeOp::RepairMapping, None, "补齐已导入的字段", issue));
            }
            anyhow::bail!(
                "已有文档或分析记录与练习不符。项目已保留，不会重复导入。可点「收起引导」继续处理当前资料。"
            );
        }
        if !matches!(step, Preview | Map | Import) {
            ensure!(
                !self.import.active && self.coach_imported(c),
                "项目中的文档或预览已改变。可点「收起引导」继续处理当前资料。"
            );
        }
        if matches!(step, Compare | Export) {
            ensure!(
                b.matches_run(self, true),
                "当前结果与练习记录不同。到「运行记录」核对两次运行使用的资料、词表和参数。"
            );
        }
        if let Some(browser) = &self.files {
            ensure!(
                step == Preview,
                "请先处理当前文件选择。按 Esc 可以取消并继续练习。"
            );
            return self.file_prompt(p, browser);
        }
        if let Some(e) = self.editor.as_ref() {
            return self.edit_prompt(p, b, e, cx);
        }
        if self.page == Page::Results && matches!(step, Inspect | Evidence | Export) {
            if self.analysis.evidence.is_some() {
                if step == Export
                    && c == 1
                    && readout::has_evidence(self, c)
                    && let Some(reader) = &self.analysis.evidence
                    && reader.data.window == Some(2)
                {
                    let data = &reader.data;
                    return Ok(p.button(
                        "back-results",
                        "返回结果",
                        format!(
                            "窗口宽度为 2，只算过滤后相邻的词。{} 条材料里还有 {} 个命中窗口。",
                            data.documents.len(),
                            data.occurrences
                        ),
                    ));
                }
                return Ok(p.button(
                    "back-results",
                    if self.analysis.comparison.is_some() {
                        "返回对照"
                    } else {
                        "返回结果"
                    },
                    format!("回到「{}」核对目标表。按 Esc 也能退出语境。", course.topic),
                ));
            }
            if self.analysis.comparison.is_some() {
                return Ok(p.button("back-counts", "返回结果", "回到这次运行生成的表。"));
            }
        }
        let expected = step.page();
        if self.page != expected {
            let why = match step {
                Table | Phrase => format!(
                    "已导入 {} 条。接下来保护「{phrase}」，让分词时保留完整写法。",
                    self.ws.corpus.len()
                ),
                Graph(Step::Tune) => {
                    let note =
                        readout::current_evidence(self, c).unwrap_or_else(|| course.change.into());
                    if readout::next_hit(self, c) {
                        return Ok(p.control("occurrence-after", "点「下一处命中」或按 →", note));
                    }
                    note
                }
                Graph(_) | Save | Run | Rerun => {
                    "这里用节点表示每一步处理。先添加节点，再连线，最后运行。".into()
                }
                Compare => "两次结果都已保存。去对比一下改动前后的数字。".into(),
                Export => format!(
                    "核对第二次运行的「{}」，再把这张表另存为文件。",
                    course.topic
                ),
                Inspect | Evidence => format!("{}打开「{}」查证。", course.question, course.topic),
                _ => format!("{} 先把这批文档放进语料库。", course.question),
            };
            return Ok(p.navigation(expected, why));
        }
        Ok(match step {
            Preview | Map | Import if !self.import.active => p.button(
                "import",
                "选择文件",
                format!(
                    "从「示例数据」打开 {}，先看哪些列可以用来分析。也可按 Ctrl+I。",
                    import::file_name(c).context("找不到这份示例。")?,
                ),
            ),
            Preview | Map | Import if self.import.stale => p.button(
                "confirm-import",
                "重新预览",
                "上次预览已失效。重新读取后再检查文件和正文。",
            ),
            Preview | Map | Import if !self.coach_preview_ready(c) => {
                let name = import::file_name(c).context("找不到这份示例。")?;
                p.button(
                    "back-corpus",
                    "返回语料库",
                    format!(
                        "当前预览与 {name} 不符。要继续练习，可以取消预览，再单独选择这份文件。"
                    ),
                )
            }
            Preview | Map | Import if self.coach_map_ready(c) => p.button(
                "confirm-import",
                "确认导入",
                import::first_row_note(c).context("找不到第一条原文。")?,
            ),
            Preview | Map | Import if self.coach_suggestion_ready(c) => p.button(
                "import-suggest",
                "使用建议",
                format!("预览会按「标题 + 摘要」拼出正文。法规名里的「{phrase}」也会计入统计。"),
            ),
            Preview | Map | Import => p.button(
                "mapping",
                "字段映射与正文",
                "正文依次选「标题」「摘要」。公布年和发布机关单独保存，供分组统计。",
            ),
            Table | Phrase if self.practice_table_exists(c) && !self.practice_sheet_selected(c) => {
                let sheet = self.lesson_sheet(c).context("找不到这张词表。")?;
                if let Some(id) = self.guide_sheet_target("phrase_lexicon", &sheet.id) {
                    let title = if id == "find-all" {
                        "打开查找".into()
                    } else if id == "dict-enable" {
                        "启用这张词表".into()
                    } else {
                        format!("点「{}」", sheet.name)
                    };
                    p.control(
                        id,
                        title,
                        format!("「{}」已经建好了，继续用这张表。", sheet.name),
                    )
                } else {
                    p.wait("正在读取词表")
                }
            }
            Table => p.button(
                "new-sheet",
                "新建词表",
                format!("短语表用来保存不想拆开的词。先建一张，再把「{phrase}」加进去。"),
            ),
            Phrase => match self.practice_phrase(c) {
                lexicon::Phrase::Disabled(entry) => {
                    let target = self
                        .guide_entry_target(entry)
                        .context("请核对这张词表的筛选条件。")?;
                    let title = match target.as_str() {
                        "edit-entry" => "点「编辑词条」".into(),
                        "dict-clear-query" => "点「显示全部」".into(),
                        _ => format!("点「{phrase}」这一行"),
                    };
                    p.control(
                        target,
                        title,
                        format!("「{phrase}」已存在。编辑这条记录，重新启用就可以了。"),
                    )
                }
                lexicon::Phrase::Conflict => anyhow::bail!(
                    "词表里已有把「{phrase}」改成别的词的规则。可在「编辑词条」里核对「统计用词」。"
                ),
                lexicon::Phrase::Unloaded | lexicon::Phrase::Active => p.wait("正在读取词条"),
                lexicon::Phrase::Absent => p.button(
                    "add-entry",
                    "添加词条",
                    format!("把「{phrase}」加进短语表，让它在统计时算一个词。"),
                ),
            },
            Graph(s @ (Step::Sources | Step::Prepare | Step::Analyze)) => {
                if self.graph.tree_hidden {
                    return Ok(p.button(
                        "workflow-objects",
                        "切换节点列表",
                        "展开列表，就能看到「＋」添加节点。",
                    ));
                }
                let kind = path::next_node(self, c, s)?.context("这组节点已经齐了。")?;
                let entry = graph::catalog::entry(kind).context("找不到节点说明。")?;
                let name = &self.ws.definition(kind).context("找不到节点名称。")?.title;
                let hint = if entry.title == name {
                    format!("添加「{name}」。")
                } else {
                    format!("选「{}」，画布上叫「{name}」。", entry.title)
                };
                p.control(
                    "add-node",
                    "点「＋」添加节点",
                    format!("{hint}{}", why_node(kind, c)?),
                )
                .with_progress(self)
            }
            Graph(Step::Wire) => {
                let edge = path::next_link(self, c)?.context("这组连线已经接好了。")?;
                let flow = &self.graph.draft;
                let explanation = flow
                    .node(&edge.from)
                    .zip(flow.node(&edge.to))
                    .map(|(a, b)| why_link(&a.node_type, &b.node_type, c))
                    .unwrap_or_default();
                let route = format!("{} → {}", edge.source, edge.target);
                match edge.port_step(&self.graph)? {
                    path::PortStep::Reveal { output } => {
                        let (id, label) = if output {
                            (&edge.from, &edge.source)
                        } else {
                            (&edge.to, &edge.target)
                        };
                        self.node_prompt(
                            p,
                            id,
                            label,
                            format!("{route}。点列表中的节点，把端口移到画面中央。"),
                        )
                    }
                    path::PortStep::Click {
                        output,
                        caption,
                        started,
                    } => {
                        let (node, port, side) = if output {
                            (edge.from, edge.output, "右侧输出")
                        } else {
                            (edge.to, edge.input, "左侧输入")
                        };
                        let why = if started {
                            format!("{route}。{explanation}")
                        } else {
                            format!("{route}。先点输出圆点，再点下游的输入圆点。按 Esc 可取消。")
                        };
                        p.describe(
                            PracticeOp::Control,
                            Some(Subject::Port(node, output, port)),
                            format!("点{side}「{caption}」"),
                            why,
                        )
                    }
                }
                .with_progress(self)
            }
            Graph(Step::Arrange) => p
                .button(
                    "auto-arrange",
                    "按依赖整理节点",
                    "连线已经接好。沿箭头看看正文和词表在哪里合到一起。",
                )
                .receipt(PracticeOp::Finish),
            Save if !self.coach.practice.checked => p.button(
                "check-workflow",
                "检查工作流",
                "先查一遍有没有漏接的线、缺少的输入或填错的参数。",
            ),
            Save => p
                .button(
                    "save-graph",
                    "保存",
                    "保存这套步骤和参数，下次打开项目还能接着用。",
                )
                .receipt(PracticeOp::Finish),
            Run | Rerun => {
                b.check_parameters(self, step == Rerun)?;
                p.button(
                    "run",
                    if self.graph.dirty {
                        "保存并运行"
                    } else {
                        "运行流程"
                    },
                    if step == Run {
                        format!(
                            "{}用当前参数处理 18 条材料，生成「{}」。",
                            course.question, course.topic
                        )
                    } else {
                        format!("{}这次用新参数，首轮结果会保留。", course.change)
                    },
                )
            }
            Inspect => return self.result_prompt(p, false),
            Evidence if c != 2 && (!readout::has_result(self, c) || self.find.is_some()) => {
                return self.result_prompt(p, false);
            }
            Evidence
                if c == 2
                    && self.analysis.key == readout::key(c)
                    && !readout::has_result(self, c)
                    && self.find.is_none() =>
            {
                return self.result_prompt(p, false);
            }
            Evidence
                if c == 2
                    && (!self.coach.practice.read_document
                        || !readout::selected_keyword(self)
                        || self.find.is_some()) =>
            {
                return self.result_prompt(p, true);
            }
            Evidence => {
                let why = match c {
                    0 => format!(
                        "{}请分别核对法规名称和正文中出现的位置。",
                        readout::explain(self, c)
                    ),
                    1 => readout::explain(self, c),
                    _ => "用 R01 原文核对「海绵城市」的出处。".into(),
                };
                p.control("read-evidence", "点「查语境」或按 Ctrl+E", why)
            }
            Graph(Step::Tune) => {
                let (kind, param, node, key, trial) =
                    path::trial(c).context("找不到要修改的参数。")?;
                let target = self
                    .graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == kind)
                    .context("找不到要修改的节点。")?;
                let id = &target.node_id;
                let node = if target.label.is_empty() {
                    node
                } else {
                    target.label.as_str()
                };
                let current = &target.config[param];
                let why = format!(
                    "只把「{key}」从 {current} 改成 {trial}。{}",
                    readout::threshold_hint(self, c)
                );
                if self.graph.selected != *id {
                    self.node_prompt(p, id, node, why)
                } else {
                    p.button("edit-node", "参数", format!("「{node}」已选中。{why}"))
                }
            }
            Compare => p.button(
                "compare",
                "对比",
                "把第一次运行作为基准，查看第二次有哪些变化。",
            ),
            Export => return self.result_prompt(p, false),
            Personal(_) | Workshop(_, _) | Complete => anyhow::bail!("本次练习已结束。"),
        })
    }

    fn node_prompt(&self, p: Prompt, id: &str, label: &str, why: String) -> Prompt {
        if self.graph.tree_hidden {
            p.button(
                "workflow-objects",
                "切换节点列表",
                "列表能直接选到画布上的每个节点。",
            )
        } else {
            let mut prompt = p.control(format!("tree-{id}"), format!("选中「{label}」"), why);
            // After a manual scroll the target can leave the list. Use
            // the last frame only for advice, never to redirect a click.
            if let Some(target) = &prompt.target
                && self
                    .coach
                    .practice
                    .current
                    .as_ref()
                    .and_then(|p| p.target.as_ref())
                    == Some(target)
                && self
                    .coach
                    .orb
                    .targets
                    .bounds_of(target, None)
                    .is_none_or(|b| b.size.height < px(12.))
            {
                prompt.why.insert_str(0, "看不到时，请滚动左侧节点列表。");
            }
            prompt
        }
    }

    fn result_prompt(&self, p: Prompt, document: bool) -> Result<Prompt> {
        let c = p.course;
        let key = if document {
            "keyword_result"
        } else {
            readout::key(c)
        };
        let table = results::result_name(key);
        let export = p.stage == Stage::Export;
        if self.find.is_some() {
            let why = if document {
                let units = readout::keyword_totals(self)
                    .unwrap_or_else(|| "机构行汇总了多条材料。".into());
                format!("{units}切到单篇关键词，找 R01 的记录。")
            } else if export {
                "选要保存的统计表。若列表里找不到，请清空查找框。".into()
            } else {
                "切到本次运行的这张表。找不到时，清空查找框再试。".into()
            };
            return Ok(p.control(format!("find-result-{key}"), format!("选「{table}」"), why));
        }
        if self.analysis.key != key {
            let why = if document {
                readout::explain(self, c)
            } else if export && c == 2 && readout::document_table(self) {
                let scope = readout::keyword_scope(self)
                    .unwrap_or_else(|| "关键词表里混合了单篇和项目结果。".into());
                format!("{scope}要按机构看，请切回「{table}」。")
            } else {
                format!(
                    "当前是「{}」。{}要看「{table}」。",
                    results::result_name(&self.analysis.key),
                    if export {
                        "这次导出"
                    } else {
                        "回答开头的问题"
                    }
                )
            };
            return Ok(p.control("find-all", format!("用「查找」定位「{table}」"), why));
        }
        if self.chart_alone() && self.showing_chart() {
            return Ok(p.button("chart-switch", "返回结果表", "核对具体记录需要看数据行。"));
        }
        if export {
            let count = self
                .project()
                .and_then(|pr| pr.result_counts.get(key))
                .context("这次运行缺少目标表。请先核对「运行记录」。")?;
            let why = readout::export_note(self, c);
            return Ok(p.button(
                "export",
                "导出结果",
                format!("「{table}」共 {count} 行。{why}"),
            ));
        }
        let index = readout::exercise_row(self, c, document)
            .context("请核对是否打开了第一次运行的结果，以及本次是否保留了练习里的词。")?;
        if self.grid.items.position(index).is_none() {
            return Ok(p.control(
                "grid-search",
                "清空搜索",
                "筛选隐藏了要核对的这一行。按 Ctrl+F 回到搜索框。",
            ));
        }
        let row = self.record(index).context("找不到这条记录。")?;
        let (title, why) = if document {
            (
                "点 R01 的「海绵城市」这一行".to_string(),
                "看「单篇」记录的排名。每条材料入选的词会计入相应发布机关。".to_string(),
            )
        } else if c == 2 {
            let agency = field(&row, "institution");
            let year = row["year"].as_i64().context("这条记录缺少公布年份。")?;
            (
                format!("选「{agency}」的「{}」", lexicon::phrase(c)),
                format!("看 {year} 年这一行，数的是这个机关当年发布的材料中，提取出该词的条数。"),
            )
        } else {
            (
                row_title(c, &row),
                if c == 0 {
                    "词频是出现的总次数。文档频次只数有多少条材料出现过这个词。"
                } else {
                    "同一条材料可以命中多个窗口。注意区分共现次数和文档支持数。"
                }
                .into(),
            )
        };
        Ok(p.control(format!("result-row-{index}"), title, why)
            .receipt(PracticeOp::Row(index)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Step, Value, lexicon, numbered, path, row_title, tune_check, why_link, why_node};
    use serde_json::json;

    #[test]
    fn graph_prompts_keep_the_same_ordinal_until_confirmation() {
        for title in ["点「连线」", "点「连接」"] {
            assert_eq!(
                numbered(title, Step::Wire, 3, 8),
                format!("{title} · 第 3 条，共 8 条")
            );
        }
        for title in ["点「＋」", "点「添加」"] {
            assert_eq!(
                numbered(title, Step::Prepare, 2, 5),
                format!("{title} · 第 2 个，共 5 个")
            );
        }
    }

    #[test]
    fn each_pair_in_the_three_lessons_explains_its_own_data() {
        let common = [
            "corpus_input",
            "clean_text",
            "normalize_text",
            "tokenize",
            "apply_dictionary_rules",
            "filter_terms",
        ];
        let tails: &[&[&str]] = &[
            &["frequency_statistics", "save_csv"],
            &["cooccurrence_analysis", "save_csv"],
            &[
                "keyword_extraction",
                "institution_keyword_analysis",
                "save_csv",
            ],
        ];
        for (c, tail) in tails.iter().enumerate() {
            let mut route = common.to_vec();
            route.extend_from_slice(tail);
            for pair in route.windows(2) {
                let reason = why_link(pair[0], pair[1], c);
                assert!(!reason.is_empty(), "{pair:?}");
                assert!(reason.chars().count() <= 42, "{reason}");
            }
            assert!(why_link("normalize_text", "tokenize", c).contains(lexicon::phrase(c)));
            assert!(
                why_link("dictionary_input", "apply_dictionary_rules", c)
                    .contains(lexicon::table_name(c))
            );
        }
        assert!(why_link("clean_text", "normalize_text", 0).contains("Ａ"));
        assert!(why_link("missing", "unrelated", 0).is_empty());
    }

    #[test]
    fn reading_title_names_the_selected_words_in_table_order() {
        assert_eq!(
            row_title(0, &json!({"term":"轨道交通"})),
            "点表里的「轨道交通」"
        );
        assert_eq!(
            row_title(1, &json!({"term_a":"综合利用","term_b":"动力电池"})),
            "点「综合利用」和「动力电池」这一行"
        );
        assert_eq!(
            row_title(2, &json!({"keyword":"其他关键词"})),
            "点表里的「其他关键词」"
        );
        assert!(!row_title(2, &Value::Null).contains("海绵城市"));
    }

    #[test]
    fn parameter_checks_name_the_visible_field_and_proposed_value() {
        for (c, meaning) in ["少于", "相邻", "每条"].into_iter().enumerate() {
            let (_, _, _, label, value) = path::trial(c).unwrap();
            let explanation = tune_check(c);
            assert!(explanation.contains(&format!("「{label}」是 {value}")));
            assert!(explanation.contains(meaning));
        }
    }

    #[test]
    fn examples_use_real_descriptions_and_visible_words() {
        for (c, word) in ["轨道交通", "综合利用", "海绵城市"].into_iter().enumerate() {
            assert!(why_node("dictionary_input", c).unwrap().contains(word));
            assert!(
                why_node("apply_dictionary_rules", c)
                    .unwrap()
                    .contains(word)
            );
        }
        assert!(why_node("missing", 0).is_err());
    }
}
