//! A per-screen reading cursor, independent of the workbench. Only an
//! available action can offer an explanation. Errors and alternate paths
//! always take precedence over an unfinished explanation.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Scene {
    Project,
    Empty,
    Preview,
    Mapping,
    Checked,
    Imported,
    Options,
    Trial,
    Frequency,
    Counts,
    Reader,
    Switch,
    Other,
    Review,
    Conclusion,
    Export,
    Receipt,
    Transfer,
}

impl Scene {
    fn length(self) -> usize {
        match self {
            Self::Preview => 6,
            Self::Transfer => 3,
            Self::Project
            | Self::Checked
            | Self::Options
            | Self::Trial
            | Self::Frequency
            | Self::Counts
            | Self::Export
            | Self::Receipt
            | Self::Reader => 2,
            _ => 1,
        }
    }
}

#[derive(Default)]
pub(super) struct Pages(HashMap<Scene, usize>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::coach) struct Position {
    scene: Scene,
    index: usize,
}

#[derive(Clone, Copy)]
pub(in crate::coach) enum Turn {
    Back,
    Next,
    Skip,
}

impl Position {
    pub(in crate::coach) fn comparison(self) -> Option<[&'static str; 2]> {
        Some(match (self.scene, self.index) {
            (Scene::Preview, 2) => ["整个文件 · 1 篇", "每个非空行 · 63 篇"],
            (Scene::Preview, 3) => ["法律 · 1 部", "法律 → 条文 · 63 条"],
            _ => return None,
        })
    }

    // The last position is the ordinary action prompt, not another reading.
    pub(in crate::coach) fn reading(self) -> Option<(usize, usize)> {
        let total = self.scene.length();
        (self.index < total).then_some((self.index + 1, total))
    }

    pub(in crate::coach) fn can_back(self) -> bool {
        self.index > 0
    }

    pub(in crate::coach) fn key(self) -> usize {
        // Allocate a disjoint range for each section and its final action.
        (self.scene as usize) << 8 | self.index
    }

    pub(in crate::coach) fn label(self) -> &'static str {
        match self.scene {
            Scene::Project => "新建项目",
            Scene::Empty | Scene::Imported => "语料库",
            Scene::Preview | Scene::Checked => "导入预览",
            Scene::Mapping => "选择正文",
            Scene::Options => "快速统计",
            Scene::Trial => "试切过程",
            Scene::Frequency | Scene::Counts => "词频表",
            Scene::Reader | Scene::Switch | Scene::Other => "查语境",
            Scene::Review | Scene::Conclusion => "对照原文",
            Scene::Export => "导出统计",
            Scene::Receipt => "导出完成",
            Scene::Transfer => "独立练习",
        }
    }
}

impl Pages {
    fn position(&self, scene: Scene) -> Position {
        Position {
            scene,
            index: self.0.get(&scene).copied().unwrap_or_default(),
        }
    }

    fn turn(&mut self, from: Position, direction: Turn) {
        if self.position(from.scene) != from {
            return;
        }
        let last = from.scene.length();
        let index = match direction {
            Turn::Next => (from.index + 1).min(last),
            Turn::Back => from.index.saturating_sub(1),
            Turn::Skip => last,
        };
        self.0.insert(from.scene, index);
    }

    pub(super) fn clear_analysis(&mut self) {
        self.0.retain(|scene, _| {
            matches!(
                scene,
                Scene::Project
                    | Scene::Empty
                    | Scene::Preview
                    | Scene::Mapping
                    | Scene::Checked
                    | Scene::Imported
                    | Scene::Options
            )
        });
    }
}

fn look(subject: Subject, title: impl Into<SharedString>, copy: impl Into<String>) -> Hint {
    Hint::new(Cue::Target(subject), title, copy)
}

fn tokenization(apply: bool, dictionaries: &model::Dictionary) -> Hint {
    let has_rules = dictionaries
        .collections
        .values()
        .flat_map(|collection| &collection.tables)
        .any(|sheet| sheet.enabled && sheet.entry_count > 0);
    look(
        Subject::Field("dictionary".into()),
        "统计之前要先分清词的边界",
        if !apply {
            "中文通常不用空格隔开词。把一句话拆成词叫分词。词表选项未勾选，这次不用项目词表。"
        } else if !has_rules {
            "中文通常不用空格隔开词。把一句话拆成词叫分词。这里已勾选「应用项目中已启用的词表」，但新项目还没有规则，不会因此少算词。"
        } else {
            "把句子拆成词叫分词。词表已勾选，项目词表指定要忽略的词不会计入结果。"
        },
    )
}

// The chart and table share a page on tall windows. On short windows only
// one is visible. Changing the view never moves the coach's reading cursor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FrequencyView {
    Both,
    ChartOnly,
    TableOnly,
    ChartCollapsed,
}

impl FrequencyView {
    fn current(s: &Studio) -> Self {
        match (
            s.chart_alone(),
            s.showing_chart() && !s.grid.items.visible.is_empty(),
        ) {
            (false, true) => Self::Both,
            (true, true) => Self::ChartOnly,
            (true, false) => Self::TableOnly,
            (false, false) => Self::ChartCollapsed,
        }
    }

    fn describe(self, first: bool) -> Hint {
        match (self, first) {
            (Self::Both | Self::ChartOnly, true) => look(
                Subject::Region("term-chart"),
                "高频词图显示常用词的次数",
                "横条越长，词出现的次数越多。",
            ),
            (Self::TableOnly, true) => Hint::control(
                "chart-switch",
                "高频词图能比较出现次数",
                "点「切换到图表」就能查看高频词图。",
            ),
            (Self::ChartCollapsed, true) => Hint::control(
                "chart-switch",
                "高频词图能比较出现次数",
                "点「显示或收起图表」可以展开图表。",
            ),
            (Self::ChartOnly, false) => Hint::control(
                "chart-switch",
                "词频表可以查到「退货」",
                "点「返回结果表」就能搜索词语。",
            ),
            (_, false) => look(
                Subject::Region("first-terms"),
                "词频表里，每个词占一行",
                "图里只显示排名靠前的词。即使图里没有「退货」，也能在词频表里搜索。",
            ),
        }
    }
}

fn column(row: &Value, first: bool) -> Option<Hint> {
    let (tf, df) = evidence::counts(row)?;
    if row["term"] != TERM {
        return None;
    }
    Some(if first {
        look(
            Subject::Column("tf".into(), None),
            format!("「退货」共出现 {tf} 次"),
            "看「词频」这一列。同一条法条里出现两次，就记两次。",
        )
    } else {
        look(
            Subject::Column("df".into(), None),
            format!("有 {df} 条法条提到「退货」"),
            format!("「文档频次」统计这 {tf} 次涉及的法条数。同一条里写了多次，也只算一条。"),
        )
    })
}

fn trial(meta: &Value, first: bool) -> Option<Hint> {
    let sample = rows(&meta["stage_previews"]).first()?;
    let target = Subject::Field("@0".into());
    let excerpt = |key| {
        rows(&sample[key])
            .iter()
            .filter_map(Value::as_str)
            .take(3)
            .map(|s| clip(s, 8))
            .collect::<Vec<_>>()
            .join(" / ")
    };
    if first {
        let words = excerpt("tokens");
        let copy = if words.is_empty() {
            "这篇没有分出词。向下对照原文和清洗后的文字，看正文有没有被清空。".to_owned()
        } else {
            format!(
                "第一条开头分成了“{words}”等词。斜线隔开了相邻的词。一个词如果被拆开，就不能按整词统计。"
            )
        };
        return Some(look(target, "对照原文看分词", copy));
    }
    let length = meta["options"]["min_token_length"].as_u64().unwrap_or(1);
    let dropped = rows(&sample["drop_examples"])
        .iter()
        .find(|pair| pair[1] == "min_length")
        .and_then(|pair| pair[0].as_str());
    let body = if let Some(word) = dropped {
        format!(
            "最小词长设为 {length}。“{}”比这个长度短，所以保留的词里没有它。要统计单字，可把最小词长改成 1。",
            clip(word, 8)
        )
    } else if length > 1 {
        format!(
            "最小词长是 {length}，不足 {length} 个字的中文词会被过滤。向下看每一步，检查想统计的词有没有保留下来。"
        )
    } else {
        "现在允许保留单字。词表和最低词频也会影响结果。向下看过滤示例，核对想统计的词是否保留下来。"
            .into()
    };
    Some(look(target, "统计时只数保留下来的词", body))
}

fn articles(data: &textflow_core::concordance::Concordance) -> Option<Hint> {
    let [one, two] = evidence::PAIR.map(|key| data.documents.iter().find(|doc| doc.id == key));
    let (one, two) = (one?, two?);
    let reason = if one.positions.len() == two.positions.len() {
        format!(
            "{}和{}各写了 {} 次「退货」。数字相同，含义要读原文才能确定。",
            one.title,
            two.title,
            one.positions.len()
        )
    } else {
        format!(
            "{}里有 {} 处「退货」，{}里有 {} 处。要判断用法，需要读原文。",
            one.title,
            one.positions.len(),
            two.title,
            two.positions.len()
        )
    };
    Some(look(
        Subject::Region("reading-docs"),
        format!("语境页列出了 {} 条原文", data.documents.len()),
        reason,
    ))
}

impl Studio {
    pub(in crate::coach) fn showing_alternative(&self, from: Position) -> bool {
        self.coach.short_read.alternate == Some(from)
    }

    // An illustration using the same articles, entirely inside the card.
    // Never switch the user's current CSV to a new file or edit its reader.
    pub(in crate::coach) fn compare_layout(
        &mut self,
        from: Position,
        alternate: bool,
        cx: &mut Context<Self>,
    ) {
        if from.comparison().is_some()
            && self.case_step().is_some()
            && self.short_panel().1 == Some(from)
        {
            self.coach.short_read.alternate = alternate.then_some(from);
            cx.notify();
        }
    }

    fn short_reading(&self, position: Position, action: &Hint) -> Option<Hint> {
        let first = position.index == 0;
        Some(match position.scene {
            Scene::Project if first => look(
                Subject::Field("name".into()),
                "这是新建项目的窗口",
                "项目名称方便你以后找回资料。要记下研究的问题，可以写在下方的备注里。",
            ),
            Scene::Project => look(
                Subject::Field("starter".into()),
                "这次不用勾选项目预设",
                "工作流能重复执行同一套步骤，词表能排除指定的词。查「退货」直接用快速统计即可。",
            ),
            Scene::Empty => look(
                Subject::Region("corpus-empty"),
                "新项目的语料库是空的",
                "语料库存放原文。刚才只创建了项目，下一步要把《消费者权益保护法》2013 年修正本导进来。",
            ),
            Scene::Preview if first => look(
                Subject::Region("import-columns"),
                "这张表每行是一条法条",
                "CSV 是一种表格文件。左边的 id 是编号，title 是条号，text 是法条原文。",
            ),
            Scene::Preview if position.index == 1 => look(
                Subject::Region("import-columns"),
                "在这份表里，一条法条算一篇",
                "表格里的一行数据叫一条记录。每条记录单独存成一篇文档，就能数出有几条法条提到了退货。",
            ),
            Scene::Preview if position.index == 2 => look(
                Subject::Region("import-columns"),
                "假如把法条存成 TXT",
                if self.showing_alternative(position) {
                    format!(
                        "按非空行读，前两篇分别从“{}”和“{}”开始。如果一条法条跨了几行，这样读就会把它拆开。",
                        RECORDS[0][2].chars().take(3).collect::<String>(),
                        RECORDS[1][2].chars().take(3).collect::<String>()
                    )
                } else {
                    "把法条各写一行，存成纯文字的 TXT 文件。按整个文件读算 1 篇，按非空行读就有 63 篇。".into()
                },
            ),
            Scene::Preview if position.index == 3 => look(
                Subject::Region("import-columns"),
                "假如把法条存成 JSON",
                if self.showing_alternative(position) {
                    "在「读取设置」里把记录路径填成「法律.条文」。中间的点表示进入下一层，从条文清单逐条读出 63 条。"
                } else {
                    "JSON 可以一层套一层。外层是 1 部法律，里面是条文清单。选外层只能读到一条记录，选清单能读出 63 条。"
                },
            ),
            Scene::Preview if position.index == 4 => look(
                Subject::Region("import-columns"),
                "编号和条号帮你找回原文",
                "A01 和“第一条”是这篇文档的元数据。元数据用来描述文档，例如可以按作者或年份把文章分组。",
            ),
            Scene::Preview => {
                let sample = &self.import.preview["samples"][0];
                let source = crate::ingest::source_fields(sample, &sample["examples"][0]);
                let columns = textflow_core::ingest::field_list(&self.import.template);
                let explanation = if source == "title + text"
                    && columns.lines().eq(["title", "abstract"])
                {
                    "正文是要分析的文字。这里把标题和原文拼在了一起。模板里的 abstract 指摘要，在这份表里对应 text 列。"
                } else if source == "title + text" {
                    "正文是要分析的文字。这里把标题和原文拼在了一起。我们只分析条文内容，所以要把条号移出正文。"
                } else {
                    "正文是要分析的文字。核对右侧「正文来源」。这次要保留标题里的条号，只把 text 列的原文作为正文。"
                };
                look(
                    Subject::Region("import-body"),
                    "把条号留在标题里",
                    explanation,
                )
            }
            Scene::Mapping => look(
                Subject::Field("body".into()),
                "列名决定了正文从哪里取",
                "“字段映射”就是指定每一列的用途。这里每行填一个列名，软件会按顺序把这些列的文字拼成正文。",
            ),
            Scene::Checked if first => look(
                Subject::Region("import-body"),
                "现在正文从“为保护”开始",
                "右边的正文取自 text 列。“第一条”仍然是标题，方便以后按条号找原文，不会计入这次统计。",
            ),
            Scene::Checked => look(
                Subject::Region("import-columns"),
                "预览只列出前 3 条",
                "文件里有 63 条记录。导入前要核对保留的篇数。如果选择跳过重复的内容，也就是去重，保留的篇数可能会变少。",
            ),
            Scene::Imported => look(
                Subject::Region("corpus-table"),
                "63 条法条已存入语料库",
                "列表中每条法条都算一篇文档。这样就能单独统计提到「退货」的法条数。",
            ),
            Scene::Options if first => tokenization(
                checked(self.editor.as_ref()?, "dictionary"),
                &self.project()?.dictionary_set,
            ),
            Scene::Options => look(
                Subject::Field("preview_three".into()),
                "试切可以先检查分词结果",
                "试切只处理前 3 条。先看“消费者”有没有被拆开。要查“退货”，还得统计全部 63 条。",
            ),
            Scene::Trial => return trial(self.analysis.quick.as_ref()?, first),
            Scene::Frequency => FrequencyView::current(self).describe(first),
            Scene::Counts => return column(self.selected().as_deref()?, first),
            Scene::Reader if first => return articles(&self.analysis.evidence.as_ref()?.data),
            Scene::Reader => {
                let view = self.analysis.evidence.as_ref()?;
                let doc = view.data.documents.get(view.doc)?;
                look(
                    Subject::Region("reading-hits"),
                    "高亮处标出了「退货」的位置",
                    format!(
                        "{}的 {}/{} 表示第 {} 处「退货」。片段只显示附近的词，读全文才能核对退货条件。",
                        doc.title,
                        view.occurrence + 1,
                        doc.positions.len(),
                        view.occurrence + 1
                    ),
                )
            }
            Scene::Switch => {
                let Cue::Target(target) = &action.cue else {
                    return None;
                };
                let view = self.analysis.evidence.as_ref()?;
                let current = view.data.documents.get(view.doc)?;
                look(
                    target.clone(),
                    format!("你刚打开了{}全文", current.title),
                    "键盘左右键切换同一条里的「退货」位置。上下键可以切换到另一条法条。",
                )
            }
            Scene::Other => {
                let view = self.analysis.evidence.as_ref()?;
                let current = view.data.documents.get(view.doc)?;
                look(
                    Subject::Region("reading-original"),
                    if current.id == evidence::PAIR[0] {
                        "先读第二十四条的开头"
                    } else {
                        "先读第二十五条的开头"
                    },
                    if current.id == evidence::PAIR[0] {
                        "先看第一句写了什么情况下可以退货，再对照后面的更换、修理等处理方式。"
                    } else {
                        "原文开头列出了网络、电视、电话、邮购等销售方式。读全文时，再看哪些商品不适用。"
                    },
                )
            }
            Scene::Review => look(
                Subject::Region("reading-docs"),
                "把刚读过的两条放在一起看",
                "第二十四条和第二十五条都写了“七日”。对照各自的第一句和后面的限制，才能分清适用条件。",
            ),
            Scene::Export if first => {
                let count = self.analysis.quick.as_ref()?["result_counts"][TABLE].as_u64()?;
                let shown = self.grid.items.visible.len();
                look(
                    Subject::Field("scope".into()),
                    "先核对导出范围",
                    if (shown as u64) < count {
                        format!(
                            "现在只显示 {shown} 行。搜索只改变屏幕上的内容。选「仅当前表」导出 CSV 或 Excel，会保存词频表的全部 {count} 行。"
                        )
                    } else {
                        format!(
                            "「仅当前表」会导出词频表的全部 {count} 行。「完整复核」还会导出逐篇明细，分享前要核对内容。"
                        )
                    },
                )
            }
            Scene::Export => look(
                Subject::Field("csv".into()),
                "CSV 可以用表格软件打开",
                "每一行保存一个词和它的统计数字。要把多张表放在同一个文件里，可以选 Excel。分享前请检查有没有需要保密的内容。",
            ),
            Scene::Receipt if first => look(
                Subject::Field("@0".into()),
                "核对实际保存的行数",
                format!(
                    "这次导出了 {} 行词频数据。打开表格，找到“退货”那一行，就能把两个数字和刚才的结果对照。",
                    self.coach.short_read.delivery?
                ),
            ),
            Scene::Receipt => look(
                Subject::Action,
                "在电脑上找到导出的文件",
                "「打开文件夹」会显示这次保存的文件。表格只保留结果。要回看原文，还需要保留这个项目。",
            ),
            Scene::Transfer if first => look(
                Subject::Control("grid-search".into()),
                "下次先确定要查什么",
                "换成自己的资料，先选一个想查的词。导入时决定什么算一篇，选好正文，再用几篇原文检查分词。",
            ),
            Scene::Transfer if position.index == 1 => look(
                Subject::Control("read-evidence".into()),
                "用原文检查自己的结果",
                "数一数同一个词在一篇里出现了几次，再换一篇核对它的意思。数字和原文对不上时，先检查统计范围和分词。",
            ),
            Scene::Transfer => look(
                Subject::Control("end-quick".into()),
                "也可以自己试试交通规定",
                "在「示例数据」里找 transport.csv。只统计「摘要」列，查出有几篇提到“乘客”，读一篇原文，再导出词频表。",
            ),
            Scene::Conclusion => {
                let view = self.analysis.evidence.as_ref()?;
                let current = view.data.documents.get(view.doc)?;
                let target = if evidence::PAIR.contains(&current.id.as_str()) {
                    Subject::Region("reading-original")
                } else {
                    Subject::Region("reading-docs")
                };
                look(
                    target,
                    "两条法条中的“七日”适用条件不同",
                    "第二十四条针对质量问题。第二十五条写明远程销售中「七日内退货，且无需说明理由」，同时列出鲜活易腐等例外。",
                )
            }
        })
    }

    pub(in crate::coach) fn short_panel(&self) -> (Hint, Option<Position>) {
        let action = self.short_action();
        let Some(scene) = action.scene else {
            return (action, None);
        };
        let position = self.coach.short_read.pages.position(scene);
        if (scene == Scene::Counts || scene == Scene::Frequency && position.reading().is_none())
            && FrequencyView::current(self) == FrequencyView::ChartOnly
        {
            // A search or a click on a bar can already have selected the
            // term. Ask for the table only to inspect its actual columns.
            let hint = Hint::control(
                "chart-switch",
                "词频表能核对「退货」的用法",
                if scene == Scene::Counts {
                    "点「返回结果表」对照出现次数和篇数。"
                } else {
                    "点「返回结果表」，再搜索「退货」。"
                },
            );
            return (hint, (scene == Scene::Frequency).then_some(position));
        }
        if position.reading().is_some() {
            return match self.short_reading(position, &action) {
                Some(lesson) => (lesson, Some(position)),
                None => (action, None),
            };
        }
        (action, Some(position))
    }

    pub(super) fn short_hint(&self) -> Hint {
        self.short_panel().0
    }

    pub(in crate::coach) fn case_reading(&self) -> bool {
        self.short_panel().1.and_then(Position::reading).is_some()
    }

    pub(in crate::coach) fn turn_case(
        &mut self,
        from: Position,
        direction: Turn,
        cx: &mut Context<Self>,
    ) {
        // A click can arrive after the user has submitted a form or switched
        // documents. It must never advance another screen or issue an action.
        if self.case_step().is_some()
            && self.short_action().scene == Some(from.scene)
            && self.coach.short_read.pages.position(from.scene) == from
        {
            self.coach.short_read.alternate = None;
            self.coach.short_read.pages.turn(from, direction);
            cx.notify();
        }
    }

    #[cfg(feature = "capture")]
    pub(crate) fn short_reading_step(&self) -> Option<(usize, usize)> {
        self.case_step()?;
        self.short_panel().1?.reading()
    }

    #[cfg(feature = "capture")]
    pub(crate) fn short_current_target(&self) -> Option<Subject> {
        self.case_step()?;
        self.short_target()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cue, FrequencyView, Pages, Scene, Subject, TERM, Turn, column, json, model, tokenization,
    };

    #[test]
    fn name_and_presets_tokenization_and_scope_chart_and_rows_are_separate() {
        let mut pages = Pages::default();
        for scene in [Scene::Project, Scene::Options, Scene::Frequency] {
            let first = pages.position(scene);
            assert_eq!(first.reading(), Some((1, 2)));
            pages.turn(first, Turn::Next);
            let second = pages.position(scene);
            assert_eq!(second.reading(), Some((2, 2)));
            pages.turn(second, Turn::Next);
            let action = pages.position(scene);
            assert_eq!(action.reading(), None);
            pages.turn(action, Turn::Back);
            assert_eq!(pages.position(scene), second);
        }
        pages.clear_analysis();
        assert_eq!(pages.position(Scene::Options).reading(), Some((2, 2)));
        assert_eq!(pages.position(Scene::Frequency).reading(), Some((1, 2)));
    }

    #[test]
    fn graph_and_table_explanations_follow_the_user_view() {
        use FrequencyView::*;
        let toggle = Cue::Target(Subject::Control("chart-switch".into()));
        for view in [Both, ChartOnly] {
            let chart = view.describe(true);
            assert!(chart.cue == Cue::Target(Subject::Region("term-chart")));
            assert!(chart.copy.contains("横条") && chart.copy.contains("次数"));
        }
        assert!(TableOnly.describe(true).cue == toggle);
        assert!(TableOnly.describe(true).copy.contains("切换到图表"));
        assert!(ChartCollapsed.describe(true).cue == toggle);
        assert!(ChartOnly.describe(false).cue == toggle);
        assert!(ChartOnly.describe(false).copy.contains("返回结果表"));
        for view in [Both, TableOnly, ChartCollapsed] {
            assert!(view.describe(false).cue == Cue::Target(Subject::Region("first-terms")));
        }
    }

    #[test]
    fn dictionary_explanation_is_conditional_on_the_live_setting() {
        let empty = model::Dictionary {
            collections: Default::default(),
        };
        for (enabled, label) in [(true, "已勾选"), (false, "未勾选")] {
            let hint = tokenization(enabled, &empty);
            assert!(hint.cue == Cue::Target(Subject::Field("dictionary".into())));
            assert!(
                hint.copy.contains(label)
                    && hint.copy.contains("分词")
                    && hint.copy.contains("词表")
            );
        }
        assert!(tokenization(true, &empty).copy.contains("不会因此少算词"));
        for (enabled, count, active) in [(true, 0, false), (false, 3, false), (true, 3, true)] {
            let sheets: model::Dictionary = serde_json::from_value(json!({
                "collections": { "stopwords": {
                    "name":"停用词", "description":"", "tables":[{
                        "id":"one","name":"我的词表","editable":true,"built_in":false,
                        "enabled":enabled,"entry_count":count
                    }]
                }}
            }))
            .unwrap();
            assert_eq!(
                tokenization(true, &sheets).copy.contains("指定要忽略"),
                active
            );
            assert!(tokenization(false, &sheets).copy.contains("未勾选"));
        }
    }

    #[test]
    fn filtering_explanation_uses_only_the_actual_stage_preview() {
        let mut meta = json!({"options":{"min_token_length":2},"stage_previews":[{"tokens":["甲","乙"],"drop_examples":[["甲","min_length"]]}]});
        let hint = super::trial(&meta, true).unwrap();
        assert!(hint.copy.contains("甲 / 乙"));
        assert!(super::trial(&meta, false).unwrap().copy.contains("甲"));
        meta["stage_previews"][0]["drop_examples"] = json!([]);
        assert!(!super::trial(&meta, false).unwrap().copy.contains("甲"));
        assert!(super::trial(&json!({}), true).is_none());
    }

    #[test]
    fn each_screen_remembers_its_place_even_after_skipping_or_revisiting() {
        let mut pages = Pages::default();
        let first = pages.position(Scene::Preview);
        assert_eq!(first.reading(), Some((1, 6)));
        assert!(!first.can_back());
        pages.turn(first, Turn::Back);
        assert_eq!(pages.position(Scene::Preview), first);
        pages.turn(first, Turn::Next);
        let second = pages.position(Scene::Preview);
        assert_eq!(second.reading(), Some((2, 6)));
        assert!(second.can_back());
        assert_ne!(first.key(), second.key());
        pages.turn(first, Turn::Skip);
        assert_eq!(
            pages.position(Scene::Preview),
            second,
            "ignore stale clicks"
        );
        let imported = pages.position(Scene::Imported);
        assert_eq!(imported.reading(), Some((1, 1)));
        pages.turn(imported, Turn::Next);
        assert_eq!(pages.position(Scene::Preview), second);
        pages.turn(second, Turn::Back);
        pages.turn(first, Turn::Skip);
        let action = pages.position(Scene::Preview);
        assert_eq!(action.reading(), None);
        pages.turn(action, Turn::Back);
        assert_eq!(pages.position(Scene::Preview).reading(), Some((6, 6)));
        assert_eq!(pages.position(Scene::Imported).reading(), None);
    }

    #[test]
    fn a_new_analysis_reopens_its_explanations_only() {
        let mut pages = Pages::default();
        for scene in [
            Scene::Imported,
            Scene::Options,
            Scene::Frequency,
            Scene::Counts,
            Scene::Reader,
            Scene::Review,
            Scene::Conclusion,
        ] {
            pages.turn(pages.position(scene), Turn::Skip);
            assert_eq!(pages.position(scene).reading(), None);
        }
        pages.clear_analysis();
        assert_eq!(pages.position(Scene::Imported).reading(), None);
        assert_eq!(pages.position(Scene::Options).reading(), None);
        assert_eq!(pages.position(Scene::Counts).reading(), Some((1, 2)));
        assert_eq!(pages.position(Scene::Conclusion).reading(), Some((1, 1)));
    }

    #[test]
    fn count_explanations_follow_the_real_row_and_its_two_distinct_columns() {
        let mut term = json!({"term":TERM,"tf":21,"df":9});
        let tf = column(&term, true).unwrap();
        let df = column(&term, false).unwrap();
        assert!(tf.cue == Cue::Target(Subject::Column("tf".into(), None)));
        assert!(tf.title.contains("21 次") && tf.copy.contains("词频"));
        assert!(df.cue == Cue::Target(Subject::Column("df".into(), None)));
        assert!(
            df.title.contains("9 条") && df.copy.contains("21 次") && df.copy.contains("文档频次")
        );
        term["term"] = json!("消费者");
        assert!(column(&term, true).is_none());
        assert!(column(&json!({"term":TERM,"tf":2,"df":3}), false).is_none());
    }
}
