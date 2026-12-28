//! Explain just the next visible action. Text for data-dependent steps is
//! derived from the same row, run or edge as the action.
use super::*;
use crate::forms::Intent;

impl Prompt {
    fn describe(
        mut self,
        action: PracticeOp,
        target: Option<Subject>,
        title: impl Into<String>,
        why: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        self.action = action;
        self.target = target;
        self.title = title.into();
        self.why = why.into();
        self.label = label.into();
        self
    }
    fn button(
        self,
        action: PracticeOp,
        id: &'static str,
        label: &str,
        why: impl Into<String>,
    ) -> Self {
        self.describe(
            action,
            Some(Subject::Control(id.into())),
            format!("点「{label}」"),
            why,
            label,
        )
    }
    fn navigate(self, page: Page, why: impl Into<String>) -> Self {
        self.describe(
            PracticeOp::Navigate(page),
            Some(Subject::Page(page)),
            format!("打开「{}」", page.label()),
            why,
            page.label(),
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
    pub(in crate::coach) fn actionable(&self) -> bool {
        !matches!(self.action, PracticeOp::Problem | PracticeOp::Waiting)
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
    pub(in crate::coach) fn practice_prompt(&self) -> Option<Prompt> {
        if !self.practice_locked() {
            return None;
        }
        let b = self.coach.book.as_ref()?;
        let mut p = Prompt {
            project: self.pid().into(),
            course: b.course,
            stage: b.stage(),
            action: PracticeOp::Waiting,
            target: None,
            title: String::new(),
            why: String::new(),
            label: String::new(),
        };
        if self.busy.is_some()
            || self.coach.pending.is_some()
            || (self.page == Page::Results && self.grid.job.is_some())
        {
            p.title = match p.stage {
                Stage::Run | Stage::Rerun => "正在运行流程",
                Stage::Export => "正在导出文件",
                Stage::Compare => "正在对比结果",
                Stage::Preview | Stage::Map => "正在读取预览",
                Stage::Import => "正在导入语料",
                Stage::Table | Stage::Phrase => "正在读取词表",
                _ => "正在准备下一步",
            }
            .into();
            p.why = "完成后，下一处要点的位置会亮起来。".into();
            return Some(p);
        }
        Some(self.practice_next(p.clone(), b).unwrap_or_else(|e| {
            p.describe(
                PracticeOp::Problem,
                None,
                "先停在这里",
                format!("{e:#}"),
                "",
            )
        }))
    }

    fn practice_next(&self, p: Prompt, b: &Bookmark) -> Result<Prompt> {
        use PracticeOp::*;
        use Stage::*;
        let c = p.course;
        let course = COURSES
            .get(c)
            .context("找不到这套练习，请退出后另选一套。")?;
        let step = p.stage;
        ensure!(self.coach.message.is_empty(), "{}", self.coach.message);
        ensure!(
            self.analysis.quick.is_none(),
            "请退出练习，先处理临时统计。"
        );
        // A lesson belongs to one specific workflow even during import,
        // inspection, and export. Never apply a step to an active copy.
        plan::example_graph(self, c, &b.workflow)?;
        if !matches!(step, Preview | Stage::Map | Import) {
            ensure!(
                !self.import.active && self.coach_imported(c),
                "这些文档和练习文件不同。退出练习后可以继续用自己的资料。"
            );
        }
        if matches!(step, Stage::Compare | Stage::Export) {
            ensure!(
                b.matches_run(self, true),
                "当前结果与练习记录不同。请退出练习，核对运行记录。"
            );
        }
        if let Some(e) = self.editor.as_ref() {
            if let Some(error) = &e.error {
                anyhow::bail!("{error}")
            }
            let submit = e.form.confirm;
            if matches!(e.form.intent, Intent::Read) {
                let why = match step {
                    Save if self.coach.practice.dialog == Some(Check) => {
                        "没有缺少的输入。关掉检查结果，接着保存流程。".to_owned()
                    }
                    Stage::Compare if b.ready(self) => {
                        readout::difference(self, c).unwrap_or_else(|| {
                            "看「变化量」这一列。正数表示比第一次多，负数表示少。".into()
                        })
                    }
                    Stage::Export if b.ready(self) => {
                        "表格、图片和网页已保存。上面列出了文件和保存位置。".into()
                    }
                    _ => anyhow::bail!("请退出练习，检查「{}」里的提示。", e.form.title),
                };
                return Ok(p.button(Close, "form-commit", submit, why));
            }
            let why = match self
                .coach
                .practice
                .dialog
                .as_ref()
                .context("这张表单不属于当前步骤，请退出练习。")?
            {
                PracticeOp::Map => {
                    "正文里先放标题，再放摘要。年份和机构分别保留，之后可以按它们统计。".into()
                }
                PracticeOp::Table => format!(
                    "名称已填好。把需要完整保留的词放进「{}」，以后还能继续加。",
                    lexicon::table_name(c)
                ),
                PracticeOp::Phrase => format!(
                    "看「{}」这条词。保存后，分词时它会作为一个完整的词。",
                    lexicon::phrase(c)
                ),
                Add(kind) => match *kind {
                    "corpus_input" => format!(
                        "「语料输入」是流程的起点。运行时会读取这 {} 篇文档。",
                        self.ws.corpus.len()
                    ),
                    "dictionary_input" => {
                        format!("「词表输入」把刚保存的「{}」带进流程。", lexicon::phrase(c))
                    }
                    "save_csv" => "以后每次运行，这张表都会保存一份。".into(),
                    _ => why_node(kind, c)?,
                },
                Link(edge) => format!("{} → {}", edge.source, edge.target),
                Tune => tune_check(c),
                PracticeOp::Compare => {
                    "基准是第一次运行，对照是刚才那次。对比后就能看到哪些数字变了。".into()
                }
                PracticeOp::Export => {
                    "已选 CSV、Excel、PNG 和 HTML。用第二次运行保存的结果直接生成这四种文件。"
                        .into()
                }
                _ => anyhow::bail!("请退出练习后重新打开这一步。"),
            };
            return Ok(p
                .button(Submit, "form-commit", submit, why)
                .with_progress(self));
        }
        let expected = step.page();
        if self.page != expected
            || step == Stage::Table && self.dict.kind != "phrase_lexicon"
            || step == Stage::Phrase && !self.practice_sheet_selected(c)
        {
            let why = match step {
                Stage::Table | Stage::Phrase => format!(
                    "已导入 {} 篇。现在把「{}」存进词表，免得分词时被拆开。",
                    self.ws.corpus.len(),
                    lexicon::phrase(c)
                ),
                Graph(Step::Tune) => format!(
                    "{} 回去只改一个参数，再跑一次。",
                    readout::current_evidence(self, c).unwrap_or_default()
                ),
                Graph(_) | Save | Run | Rerun => {
                    "在画布上，一个方块做一件事。先加方块，再用箭头把它们接起来。".into()
                }
                Stage::Compare => {
                    "两次结果都已保存。去看看改了一个参数后，表里多了什么、少了什么。".into()
                }
                Stage::Export => "回到第二次运行的结果，把表格和图保存到电脑。".into(),
                Inspect | Evidence => "打开刚才生成的表，看看数字来自哪些原文。".into(),
                _ => format!("{} 先把随软件带的练习文件读进来。", course.question),
            };
            return Ok(p.navigate(expected, why));
        }
        let phrase = lexicon::phrase(c);
        Ok(match step {
            Preview if self.coach_preview_ready(c) || self.coach_imported(c) => p.describe(
                Perform,
                None,
                "练习文件已打开",
                "先核对正文用到了哪几列。",
                "查看正文来源",
            ),
            Preview => p.button(
                Perform,
                "import",
                "选择文件",
                format!("{}先预览 18 篇，确认后再导入。", course.question),
            ),
            Stage::Map if self.coach_imported(c) => p.describe(
                Perform,
                None,
                "标题和摘要已合并",
                "这批文档已经导入，不会再次添加。",
                "核对文档",
            ),
            Stage::Map => {
                ensure!(
                    self.coach_preview_ready(c),
                    "预览中的文件已更换。请退出练习并检查导入文件。"
                );
                p.button(
                    PracticeOp::Map,
                    "mapping",
                    "字段映射与正文",
                    "这里决定哪些列会被拿来分析。我们要把标题和摘要拼成一篇正文。",
                )
            }
            Import if self.coach_imported(c) => p.describe(
                Perform,
                None,
                "18 篇文档都在语料库里",
                "数据已导入，接下来为分词做准备。",
                "继续",
            ),
            Import => {
                ensure!(
                    self.coach_map_ready(c),
                    "正文需要同时包含标题和摘要。请退出后继续练习，重新核对这两列。"
                );
                p.button(
                    Perform,
                    "confirm-import",
                    "确认导入",
                    "看第一篇的正文，标题后面是摘要。确认后，18 篇资料都会放进这个项目。",
                )
            }
            Stage::Table if self.coach_has_table(c) => p.describe(
                Perform,
                None,
                "短语表已建好",
                format!("「{}」已经启用，可以往里加词了。", lexicon::table_name(c)),
                "使用这张词表",
            ),
            Stage::Table if self.practice_table_exists(c) => p.describe(
                Perform,
                None,
                "启用已有的短语表",
                format!(
                    "「{}」已停用。重新启用后会保留里面的词条。",
                    lexicon::table_name(c)
                ),
                "启用这张词表",
            ),
            Stage::Table => p.button(
                PracticeOp::Table,
                "new-sheet",
                "新建词表",
                format!("短语表用来保存不想拆开的词。先建一张，再把「{phrase}」加进去。"),
            ),
            Stage::Phrase => match self.practice_phrase(c) {
                lexicon::Phrase::Active => p.describe(
                    Perform,
                    None,
                    "词条已保存",
                    format!("「{phrase}」在这张表里，不用再加一次。"),
                    "继续",
                ),
                lexicon::Phrase::Disabled(_) => p.describe(
                    Perform,
                    None,
                    "启用已有的词条",
                    format!(
                        "「{phrase}」已经在表里，但目前没启用。启用后，分词时它会保留为一个词。"
                    ),
                    "启用词条",
                ),
                lexicon::Phrase::Conflict => anyhow::bail!(
                    "「{}」里有规则把「{phrase}」换成了别的词。请退出练习，停用这条规则后再继续。",
                    lexicon::table_name(c)
                ),
                lexicon::Phrase::Unloaded => p.describe(
                    Perform,
                    None,
                    "先查看已有词条",
                    format!(
                        "读一下「{}」，看看有没有「{phrase}」。",
                        lexicon::table_name(c)
                    ),
                    "读取词表",
                ),
                lexicon::Phrase::Absent => p.button(
                    PracticeOp::Phrase,
                    "add-entry",
                    "添加词条",
                    format!("把「{phrase}」加进短语表，让它在统计时算一个词。"),
                ),
            },
            Graph(s @ (Step::Sources | Step::Prepare | Step::Analyze)) => {
                if let Some(kind) = path::next_node(self, c, s)? {
                    let entry = graph::catalog::entry(kind).context("找不到节点说明。")?;
                    p.describe(
                        Add(kind),
                        Some(Subject::Control("add-node".into())),
                        "点「＋」",
                        format!("添加「{}」。{}", entry.title, why_node(kind, c)?),
                        format!("添加{}", entry.title),
                    )
                    .with_progress(self)
                } else {
                    p.describe(
                        Perform,
                        None,
                        "这组节点已经齐了",
                        "保留现有节点，不会重复添加。",
                        "继续",
                    )
                }
            }
            Graph(Step::Wire) => {
                if let Some(edge) = path::next_link(self, c)? {
                    let flow = &self.graph.draft;
                    let explanation = flow
                        .node(&edge.from)
                        .zip(flow.node(&edge.to))
                        .map(|(a, b)| why_link(&a.node_type, &b.node_type, c))
                        .unwrap_or_default();
                    let why = format!("{} → {}。{explanation}", edge.source, edge.target);
                    p.button(Link(edge), "connect", "连线", why)
                        .with_progress(self)
                } else {
                    p.describe(
                        Perform,
                        None,
                        "所有节点都已接好",
                        "接下来把画布排整齐。",
                        "继续",
                    )
                }
            }
            Graph(Step::Arrange) => p.button(
                Perform,
                "auto-arrange",
                "按依赖整理节点",
                "连线已经接好。按先后顺序排开节点，沿箭头就能看出正文和词表在哪里合到一起。",
            ),
            Save if !self.coach.practice.checked => p.button(
                Check,
                "check-workflow",
                "检查工作流",
                "先查一遍有没有漏接的线、缺少的输入或填错的参数。",
            ),
            Save => p.button(
                Perform,
                "save-graph",
                "保存",
                "保存这套步骤和参数。以后打开项目，还可以照样再跑一遍。",
            ),
            Run | Rerun => {
                b.check_parameters(self, step == Rerun)?;
                p.button(
                    Perform,
                    "run",
                    if self.graph.dirty {
                        "保存并运行"
                    } else {
                        "运行流程"
                    },
                    if step == Run {
                        format!(
                            "从读取正文开始，沿着箭头逐步处理，最后得到{}表。",
                            course.topic
                        )
                    } else {
                        "用新参数再跑一次。第一次的结果会保留，稍后可以对比。".into()
                    },
                )
            }
            Inspect if !self.coach.practice.table_opened || !readout::has_result(self, c) => p
                .button(
                    SelectResult,
                    "result-picker",
                    "结果表",
                    format!(
                        "一次运行会生成好几张表。这次先看「{}」里的「{phrase}」。",
                        course.topic
                    ),
                ),
            Inspect => p.describe(
                Perform,
                Some(Subject::Reading),
                row_title(c, self.selected().as_deref().unwrap_or(&Value::Null)),
                readout::explain(self, c),
                "查看这一行",
            ),
            Evidence if c == 2 && !readout::selected_keyword(self) => p.button(
                SelectDocument,
                "result-picker",
                "结果表",
                "机构汇总里看不到具体哪一篇。切到每篇的关键词，找到 R01 里的「雨水花园」。",
            ),
            Evidence => p.button(
                Perform,
                "read-evidence",
                "查语境",
                if c == 2 {
                    "在 R01 中找到「雨水花园」，看看作者是怎样用这个词的。".to_owned()
                } else {
                    format!("打开包含「{phrase}」的原句，核对刚才那一行的数字。")
                },
            ),
            Graph(Step::Tune) => {
                let (kind, param, node, key, trial) =
                    path::trial(c).context("找不到要修改的参数。")?;
                let current = self
                    .graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == kind)
                    .and_then(|n| n.config[param].as_u64());
                let change = current.map_or_else(
                    || format!("改成 {trial}"),
                    |old| format!("从 {old} 改为 {trial}"),
                );
                p.button(
                    Tune,
                    "edit-node",
                    "参数",
                    format!("在「{node}」里，只把「{key}」{change}。"),
                )
            }
            Stage::Compare if b.ready(self) => p.describe(
                Perform,
                None,
                "已对比过这两次运行",
                readout::difference(self, c)
                    .unwrap_or_else(|| "保留上次的对比，接下来导出结果。".into()),
                "继续",
            ),
            Stage::Export if b.ready(self) => p.describe(
                Perform,
                None,
                "四种文件已经导出",
                "文件在项目的 exports 文件夹里。完成练习后可以自由操作。",
                "完成练习",
            ),
            Stage::Compare => p.button(
                PracticeOp::Compare,
                "compare",
                "对比",
                "对照两次运行，看看改动影响了哪些结果。",
            ),
            Stage::Export => p.button(
                PracticeOp::Export,
                "export",
                "导出结果",
                "把第二次的结果存成文件。表格可以接着算，图片和网页可以直接看。",
            ),
            Personal(_) | Workshop(_, _) | Complete => anyhow::bail!("练习已结束。"),
        })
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
