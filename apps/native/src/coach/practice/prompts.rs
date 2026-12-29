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
        "corpus_input" => "从当前项目读取刚导入的 18 篇文档。".into(),
        "dictionary_input" => format!(
            "读入「{}」，让分词保留「{}」。",
            lexicon::table_name(c),
            lexicon::phrase(c)
        ),
        "clean_text" => "去掉网页标签、网址和多余的空格。".into(),
        "normalize_text" => "可在切词前统一数字、日期等写法。".into(),
        "tokenize" => format!("把句子拆成词，保留完整的「{}」。", lexicon::phrase(c)),
        "apply_dictionary_rules" => format!(
            "切词时保留「{}」，这里还能合并同义词、去掉停用词。",
            lexicon::phrase(c)
        ),
        "filter_terms" => "按词长和出现次数筛选要统计的词。".into(),
        "frequency_statistics" => "统计每个词出现几次、涉及几篇文档。".into(),
        "cooccurrence_analysis" => "看看哪些词常在「液冷板」附近出现。".into(),
        "keyword_extraction" => "从每篇文章挑出能概括内容的词。".into(),
        "institution_keyword_analysis" => "看哪些机构的文档把「雨水花园」列为关键词。".into(),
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
        ("corpus_input", "clean_text") => "先去掉网址，免得网址里的字混进统计。".into(),
        ("clean_text", "normalize_text") => {
            "清洗会统一全角「Ａ」和半角「A」，接着可以处理数字和日期。".into()
        }
        ("normalize_text", "tokenize") => format!(
            "先处理完整的句子，再把「{}」作为一个词切出来。",
            lexicon::phrase(course)
        ),
        ("tokenize", "apply_dictionary_rules") => "先把句子切成词，才能逐个查词表。".into(),
        ("dictionary_input", "apply_dictionary_rules") => format!(
            "切好的词已经接入。再接上「{}」，才能查表。",
            lexicon::table_name(course)
        ),
        ("apply_dictionary_rules", "filter_terms") => {
            "有同义词时，先合并再按总次数筛选，免得分开算时都被滤掉。".into()
        }
        ("filter_terms", "frequency_statistics") => {
            "同一个词在一篇里出现两次，词频加 2，篇数只加 1。".into()
        }
        ("filter_terms", "cooccurrence_analysis") => {
            "把相邻几个词当作窗口，数一数「电池」和「液冷板」同在几个窗口里。".into()
        }
        ("filter_terms", "keyword_extraction") => "从筛选后的词里，给每篇文章挑关键词。".into(),
        ("keyword_extraction", "institution_keyword_analysis") => {
            "按机构和年份汇总各篇的关键词，才能比较不同机构。".into()
        }
        ("frequency_statistics", "save_csv") => "把每个词的出现次数和覆盖篇数保存到表格。".into(),
        ("cooccurrence_analysis", "save_csv") => "每行保存一对词和它们的共现次数。".into(),
        ("institution_keyword_analysis", "save_csv") => {
            "把机构、年份、关键词和对应篇数存进同一张表。".into()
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
        0 => format!("在全部文档中出现少于 {value} 次的词会被滤掉。"),
        1 => format!("每次只看相邻的 {value} 个词，距离远的词对就不算了。"),
        2 => format!("每篇最多保留 {value} 个关键词，排在后面的会被去掉。"),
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
        if self.page != Page::Projects {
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
                "左边是常用位置。以后导入自己的资料，也可以从这里找文件夹。",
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
                    format!(
                        "这里没有 {name}。请检查程序目录下的 resources/coach，再刷新文件列表。"
                    ),
                ));
            };
            let title = COURSES[p.course].name;
            return Ok(p.control(
                format!("file-entry-{index}"),
                format!("选中 {name}"),
                format!("这是「{title}」的 18 条模拟记录。单击这份 CSV 即可选中。"),
            ));
        }
        Ok(p.button(
            "file-accept",
            "打开",
            format!("先预览 {name} 的列和内容。核对后再导入项目。"),
        ))
    }

    fn mapping_prompt(&self, p: Prompt, e: &Editor, cx: &App) -> Result<Prompt> {
        for (key, wanted) in import::mapping_fields(&self.import.template) {
            let Some(value) = e.guide_value(&key, cx) else {
                anyhow::bail!("映射表单已改变，请退出练习后检查预览。")
            };
            if import::matches_field(&key, &value, &wanted) {
                continue;
            }
            let (label,why)=match key.as_str(){
                "body"=>("正文填两行".to_string(),"选中框里原来的内容，第一行输入「标题」，按回车，第二行输入「摘要」。两列都会参加分析。".to_string()),
                "delimiter"=>("把分隔符改为 \\n".into(),"这里输入反斜杠和字母 n，让标题和摘要之间只换一次行。".into()),
                "skip_empty"=>("勾选「跳过空字段」".into(),"如果某篇缺少摘要，就只用标题。".into()),
                _=>{
                    let item=e.form.fields.iter().find(|it|it.key==key).context("找不到该列")?;
                    let open=e.guide_target(&key,&wanted).is_some_and(|id|id.starts_with("form-option-"));
                    let label=if open {format!("选「{wanted}」")}else{format!("展开「{}」",item.label)};
                    let why=match wanted.as_str(){
                        "编号"=>"每一行都有一个编号，查原文时可以用它找回这篇文档。",
                        "标题"=>"把文件里的标题显示为文档名称。",
                        "摘要"=>"把摘要保存为原始正文。分析时仍会按刚才的顺序拼接标题和摘要。",
                        "年份"=>"按年份统计需要这一列。",
                        "机构"=>"这一列记录每篇文章来自哪个机构。",
                        _=>"给这个字段选择对应的文件列。",
                    };
                    (label,why.into())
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
        if step == Export && b.ready(self) {
            return Ok(p
                .button(
                    "form-x",
                    "关闭",
                    "四种文件已保存。上面列出了文件名和保存位置。关掉这张回执就完成了。",
                )
                .receipt(PracticeOp::Finish));
        }
        if matches!(e.form.intent, Intent::Read) {
            let (action, why) = match step {
                Save => (
                    PracticeOp::Checked,
                    "检查通过了。节点的输入和连线都已接好，接下来保存工作流。".to_string(),
                ),
                Compare if b.ready(self) => (
                    PracticeOp::Finish,
                    readout::difference(self, c)
                        .unwrap_or_else(|| "看变化量这一列，正数是增加，负数是减少。".into()),
                ),
                _ => anyhow::bail!("请先核对「{}」的内容。", e.form.title),
            };
            return Ok(p.button("form-commit", e.form.confirm, why).receipt(action));
        }
        let text = |key| e.guide_value(key, cx).unwrap_or_default();
        let why = match step {
            Map => return self.mapping_prompt(p, e, cx),
            Table => {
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
                        "短语保护会让指定的词在分词时保持完整。",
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
                if text("source") != term {
                    return p.field(
                        e,
                        "source",
                        term,
                        format!("输入「{term}」"),
                        "只填这一个词。保存后，分词会把它当作一个整体。",
                    );
                }
                if text("enabled") != "true" {
                    return p.field(
                        e,
                        "enabled",
                        "true",
                        "勾选「启用」",
                        "勾选后，这条规则才会参加分析。",
                    );
                }
                format!("保存后，分词时会把「{term}」作为一个完整的词。")
            }
            Graph(s @ (Step::Sources | Step::Prepare | Step::Analyze)) => {
                let kind = path::next_node(self, c, s)?.context("这组节点已经全部加好了。")?;
                let entry = graph::catalog::entry(kind).context("找不到节点说明。")?;
                if self.coach.practice.chosen != Some(kind)
                    || e.node_library_selected() != Some(kind)
                {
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
                        .receipt(PracticeOp::ChooseNode(kind))
                        .with_progress(self));
                }
                format!("把「{}」放到画布上。{}", entry.title, why_node(kind, c)?)
            }
            Graph(Step::Wire) => {
                let edge = path::next_link(self, c)?.context("连线已完成。")?;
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
                let (_, key, _, label, trial) = path::trial(c).context("找不到参数。")?;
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
                    text("left_run_id") == b.first && text("right_run_id") == latest(self),
                    "所选的两次运行与练习记录不符。"
                );
                "基准是第一次运行，对照是刚才那次。看看只改一个参数，哪些数字发生了变化。".into()
            }
            Export => {
                for (k, label, why) in [
                    ("xlsx", "Excel", "把多张表放进同一个工作簿。"),
                    ("csv", "CSV", "每张表单独保存，方便继续计算。"),
                    ("png", "PNG", "把图保存成图片，可以放进报告。"),
                    ("html", "HTML", "用浏览器就能查看报告。"),
                    (
                        "from_snapshot",
                        "从已保存的数据表重新生成",
                        "补齐这次没输出的文件格式，无需重跑分析。",
                    ),
                ] {
                    if e.guide_value(k, cx).is_some_and(|v| v != "true") {
                        return p.field(e, k, "true", format!("勾选「{label}」"), why);
                    }
                }
                "四种格式都选好了。导出的是第二次运行的结果。".into()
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
        ensure!(self.coach.message.is_empty(), "{}", self.coach.message);
        ensure!(
            self.analysis.quick.is_none(),
            "请先退出练习，处理临时统计。"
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
                "已有文档或分析记录与练习不符。已保留项目，不会再次导入。按 Esc 退出后可核对资料。"
            );
        }
        if !matches!(step, Preview | Map | Import) {
            ensure!(
                !self.import.active && self.coach_imported(c),
                "项目中的文档已改变。退出练习后可继续用自己的资料。"
            );
        }
        if matches!(step, Compare | Export) {
            ensure!(
                b.matches_run(self, true),
                "当前结果与练习记录不同。请退出练习，核对运行记录。"
            );
        }
        if let Some(browser) = &self.files {
            ensure!(step == Preview, "当前操作不需要选择文件。");
            return self.file_prompt(p, browser);
        }
        if let Some(e) = self.editor.as_ref() {
            return self.edit_prompt(p, b, e, cx);
        }
        let expected = step.page();
        if self.page != expected {
            let why = match step {
                Table | Phrase => format!(
                    "已导入 {} 篇。现在把「{phrase}」存进词表，免得分词时被拆开。",
                    self.ws.corpus.len()
                ),
                Graph(Step::Tune) => format!(
                    "{} 接着改一个参数，再跑一次。",
                    readout::current_evidence(self, c).unwrap_or_default()
                ),
                Graph(_) | Save | Run | Rerun => {
                    "这里用节点表示每一步处理。先添加节点，再连线，最后运行。".into()
                }
                Compare => "两次结果都已保存。去对比一下改动前后的数字。".into(),
                Export => "把第二次运行的表格和图保存到电脑。".into(),
                Inspect | Evidence => "打开刚才生成的表，看看数字来自哪些原文。".into(),
                _ => format!("{} 先把这批文档放进语料库。", course.question),
            };
            return Ok(p.navigation(expected, why));
        }
        Ok(match step {
            Preview => {
                ensure!(
                    !self.import.active,
                    "文件与本课不符。请退出练习检查预览，原文件不会被改动。"
                );
                p.button(
                    "import",
                    "导入语料",
                    "语料库用来管理原文。先在文件选择器里找到随软件提供的 CSV。",
                )
            }
            Map => {
                ensure!(
                    self.coach_preview_ready(c),
                    "当前预览与练习要求不符。退出后请核对所选文件与读取设置。"
                );
                p.button("mapping","字段映射与正文","第一行是文件里的列名。接下来选出要分析的两列，再告诉软件哪一列是年份、哪一列是机构。")
            }
            Import => {
                ensure!(
                    self.coach_map_ready(c),
                    "请核对预览，确认标题和摘要已拼成正文。"
                );
                p.button(
                    "confirm-import",
                    "确认导入",
                    "看第一篇的正文，标题后面应该是摘要。确认后，18 篇文档都会放进项目。",
                )
            }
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
                    "词表里已有把「{phrase}」改成别的词的规则。请先退出练习，核对这条规则。"
                ),
                lexicon::Phrase::Unloaded | lexicon::Phrase::Active => p.wait("正在读取词条"),
                lexicon::Phrase::Absent => p.button(
                    "add-entry",
                    "添加词条",
                    format!("把「{phrase}」加进短语表，让它在统计时算一个词。"),
                ),
            },
            Graph(s @ (Step::Sources | Step::Prepare | Step::Analyze)) => {
                let kind = path::next_node(self, c, s)?.context("这组节点已经齐了。")?;
                let entry = graph::catalog::entry(kind).context("找不到节点说明。")?;
                p.control(
                    "add-node",
                    "点「＋」添加节点",
                    format!("接下来加「{}」。{}", entry.title, why_node(kind, c)?),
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
                if self.graph.selected != edge.from {
                    self.node_prompt(
                        p,
                        &edge.from,
                        &edge.source,
                        format!("连线要从起点开始。接下来把它连到「{}」。", edge.target),
                    )
                } else {
                    p.button(
                        "connect",
                        "连线",
                        format!("{} → {}。{explanation}", edge.source, edge.target),
                    )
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
                        format!("按箭头顺序处理 18 篇文档，最后得到{}表。", course.topic)
                    } else {
                        "这次会用新参数。第一次的结果仍会保留，稍后可以对比。".into()
                    },
                )
            }
            Inspect => return self.result_prompt(p, false),
            Evidence
                if c == 2
                    && (!self.coach.practice.read_document || !readout::selected_keyword(self)) =>
            {
                return self.result_prompt(p, true);
            }
            Evidence => {
                let why = if c == 2 {
                    "看看 R01 的原文里怎样用「雨水花园」这个词。".into()
                } else {
                    format!(
                        "{} 看看「{phrase}」出现在哪些原句里。",
                        readout::explain(self, c)
                    )
                };
                p.button("read-evidence", "查语境", why)
            }
            Graph(Step::Tune) => {
                let (kind, _, node, key, trial) = path::trial(c).context("找不到要修改的参数。")?;
                let id = &self
                    .graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == kind)
                    .context("找不到要修改的节点。")?
                    .node_id;
                if self.graph.selected != *id {
                    self.node_prompt(
                        p,
                        id,
                        node,
                        format!("在这个节点里把「{key}」改为 {trial}。"),
                    )
                } else {
                    p.button(
                        "edit-node",
                        "参数",
                        format!("在「{node}」里，只把「{key}」改为 {trial}。"),
                    )
                }
            }
            Compare => p.button(
                "compare",
                "对比",
                "把第一次运行作为基准，查看第二次有哪些变化。",
            ),
            Export => p.button(
                "export",
                "导出结果",
                "把第二次的结果存成文件。表格可以接着算，图片和网页可以直接看。",
            ),
            Personal(_) | Workshop(_, _) | Complete => anyhow::bail!("本次练习已结束。"),
        })
    }

    fn node_prompt(&self, p: Prompt, id: &str, label: &str, why: String) -> Prompt {
        if self.graph.tree_hidden {
            p.button(
                "workflow-objects",
                "节点列表",
                "列表能直接选到画布上的每个节点。",
            )
        } else {
            p.control(format!("tree-{id}"), format!("选中「{label}」"), why)
        }
    }

    fn result_prompt(&self, p: Prompt, document: bool) -> Result<Prompt> {
        let c = p.course;
        let key = if document {
            "keyword_result"
        } else {
            readout::key(c)
        };
        let table = if document {
            "每篇的关键词"
        } else {
            COURSES[c].topic
        };
        if self.find.is_some() {
            return Ok(p.control(
                format!("find-result-{key}"),
                format!("选「{}」", results::result_name(key)),
                format!("这次有好几张表。点这项就能看到{table}。"),
            ));
        }
        if self.analysis.key != key || self.analysis.comparison.is_some() {
            let why = if document {
                format!(
                    "{} 切到每篇的关键词表，找出 R01 的记录。",
                    readout::explain(self, c)
                )
            } else {
                format!("这次生成了多张表。用查找直接跳到{table}表。")
            };
            return Ok(p.control("find-all", "点工具栏的查找按钮", why));
        }
        let index = readout::exercise_row(self, c, document).context("请核对当前表和筛选条件。")?;
        let row = self.record(index).context("找不到这条记录。")?;
        let (title, why) = if document {
            (
                "点 R01 的「雨水花园」这一行".to_string(),
                "这条记录来自一篇文章。接下来可以查看原句。".to_string(),
            )
        } else if c == 2 {
            (
                "选「清源生态研究院」的「雨水花园」".into(),
                "看同一年里，这个机构有几篇文章把它选作关键词。".into(),
            )
        } else {
            (
                row_title(c, &row),
                if c == 0 {
                    "词频是出现的总次数，文档频次是出现过这个词的篇数。"
                } else {
                    "同一篇文章中，两个词可能在多个窗口里同时出现。"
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
            row_title(1, &json!({"term_a":"液冷板","term_b":"电池"})),
            "点「液冷板」和「电池」这一行"
        );
        assert_eq!(
            row_title(2, &json!({"keyword":"其他关键词"})),
            "点表里的「其他关键词」"
        );
        assert!(!row_title(2, &Value::Null).contains("雨水花园"));
    }

    #[test]
    fn parameter_checks_name_the_visible_field_and_proposed_value() {
        for (c, meaning) in ["少于", "相邻", "每篇"].into_iter().enumerate() {
            let (_, _, _, label, value) = path::trial(c).unwrap();
            let explanation = tune_check(c);
            assert!(explanation.contains(&format!("「{label}」是 {value}")));
            assert!(explanation.contains(meaning));
        }
    }

    #[test]
    fn examples_use_real_descriptions_and_visible_words() {
        for (c, word) in ["轨道交通", "液冷板", "雨水花园"].into_iter().enumerate() {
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
