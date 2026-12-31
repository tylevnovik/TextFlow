//! A checkpoint describes what to look for next. The evidence lives in the
//! import preview, graph, dictionary or archived run, never in this file.
use super::*;
use graph::coach::{self as plan, Step};
use serde::{Deserialize, Serialize};

pub(super) struct Course {
    pub name: &'static str,
    pub topic: &'static str,
    pub source: &'static str,
    pub question: &'static str,
    pub change: &'static str,
    pub icon: Icon,
}
pub(super) const COURSES: [Course; 3] = [
    Course {
        name: "轨道交通",
        topic: "词频统计",
        source: "18 条材料中，前 9 条摘自《城市轨道交通运营管理规定》，后 9 条摘自《城市公共交通条例》。",
        question: "查出「轨道交通」的出现次数和涉及的条文数",
        change: "先区分法规标题和正文里的用词，再排除少见的词，比较前后两次的统计。",
        icon: Icon::ChartColumn,
    },
    Course {
        name: "电池回收",
        topic: "词项共现",
        source: "这 18 条材料都摘自《新能源汽车废旧动力电池回收和综合利用管理暂行办法》。",
        question: "比较「动力电池」和「综合利用」在原文里的距离",
        change: "先找出两个词一起出现的地方，再只统计紧挨着的情况，比较两次结果。",
        icon: Icon::Network,
    },
    Course {
        name: "海绵城市",
        topic: "机构与关键词",
        source: "杭州、遂宁、平凉的海绵城市规定各摘录 6 条，共 18 条。每条都保留公布年和发布机关。",
        question: "按发布机关统计把「海绵城市」列为关键词的条文数",
        change: "把每条保留的关键词减少到三个，再看哪些条文的统计结果变了。",
        icon: Icon::Building2,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Personal(personal::Step),
    Workshop(workshops::Route, usize),
    Preview,
    Map,
    Import,
    Table,
    Phrase,
    Graph(Step),
    Save,
    Run,
    Inspect,
    Evidence,
    Rerun,
    Compare,
    Export,
    Complete,
}

use Stage::*;
pub(super) const PATH: [Stage; 19] = [
    Preview,
    Map,
    Import,
    Table,
    Phrase,
    Graph(Step::Sources),
    Graph(Step::Prepare),
    Graph(Step::Analyze),
    Graph(Step::Wire),
    Graph(Step::Arrange),
    Save,
    Run,
    Inspect,
    Evidence,
    Graph(Step::Tune),
    Rerun,
    Compare,
    Export,
    Complete,
];

/// Stored in local preferences under the project id. Never applied to a
/// different project, a template, a copy or an imported project with a new ID.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Bookmark {
    pub(super) track: Track,
    pub(super) course: usize,
    pub(super) workflow: String,
    pub(super) index: usize,
    pub(super) first: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) keyword_example: Option<readout::KeywordExample>,
    pub(super) revision: String,
    pub(super) subject: String,
    pub(super) compared: String,
    pub(super) exported: String,
    pub(super) formats: receipts::Formats,
    pub(super) closed: bool,
}

impl Bookmark {
    pub(super) fn len(&self) -> usize {
        match self.track {
            Track::Example => PATH.len(),
            Track::Personal => personal::PATH.len(),
            Track::Workshop(route) => route.steps().len() + 1,
        }
    }
    // The fixed sample path ends in a receipt, not another user action.
    // The optional self-directed tracks retain their own step numbering.
    pub(super) fn display_count(&self) -> usize {
        self.len() - usize::from(self.track == Track::Example)
    }
    pub(super) fn progress_label(&self) -> String {
        let total = self.display_count();
        format!("{} / {total}", (self.index + 1).min(total))
    }
    pub(super) fn step(&self, index: usize) -> Stage {
        match self.track {
            Track::Example => PATH.get(index).copied().unwrap_or(Complete),
            Track::Personal => personal::PATH
                .get(index)
                .copied()
                .filter(|s| *s != personal::Step::Complete)
                .map_or(Complete, Personal),
            Track::Workshop(route) if index < route.steps().len() => Workshop(route, index),
            Track::Workshop(_) => Complete,
        }
    }
    pub(super) fn stage(&self) -> Stage {
        self.step(self.index)
    }
    pub(super) fn valid(&self) -> bool {
        self.index < self.len() && self.course < COURSES.len()
    }
    pub(super) fn comparison_ready(&self, s: &Studio) -> bool {
        s.coach.project == s.pid()
            && self.compared_run(
                s.pid(),
                latest(s),
                s.editor.as_ref().map(|editor| &editor.form),
                s.coach.comparison.as_ref(),
            )
    }
    pub(super) fn ready(&self, s: &Studio) -> bool {
        let c = self.course;
        let run = latest(s);
        if self.track == Track::Example
            && !matches!(self.stage(), Preview | Map | Import | Complete)
            && !s.coach_imported(c)
        {
            return false;
        }
        if self.track == Track::Example
            && matches!(self.stage(), Graph(_) | Save | Run | Rerun)
            && plan::example_graph(s, c, &self.workflow).is_err()
        {
            return false;
        }
        match self.stage() {
            Personal(step) => step.ready(s),
            Workshop(route, i) => s.coach.witnessed || route.steps()[i].ready(s, None),
            Preview => s.coach_preview_ready(c) || s.coach_imported(c),
            Map => s.coach_map_ready(c) || s.coach_imported(c),
            Import => s.coach_imported(c),
            Table => s.coach_has_table(c),
            Phrase => s.coach_has_phrase(c),
            Graph(edit) => plan::status(s, c, edit).unwrap_or(false),
            Save => !s.graph.dirty && plan::status(s, c, Step::Wire).unwrap_or(false),
            Run => self.matches_run(s, false),
            Inspect => readout::has_result(s, c) || (c != 2 && readout::has_evidence(s, c)),
            Evidence => readout::has_evidence(s, c),
            Rerun => self.matches_run(s, true),
            Compare => self.comparison_ready(s) && self.matches_run(s, true),
            Export => {
                self.exported == run
                    && s.project()
                        .and_then(|pr| pr.result_counts.get(readout::key(c)))
                        .is_some_and(|&n| self.formats.matches(run, c, n as u64))
                    && self.matches_run(s, true)
            }
            Complete => true,
        }
    }

    /// Source previews and unsaved drafts are transient. A new session must
    /// reconstruct them through the ordinary actions, without duplicating data.
    pub(super) fn recover(&mut self, s: &Studio) {
        match self.track {
            Track::Personal => {
                self.index = personal::resume_index(s, self.index);
                return;
            }
            Track::Workshop(route) => {
                self.index = route.resume_index(s, self.index);
                return;
            }
            Track::Example if self.stage() == Stage::Complete => {
                // Review is read-only. Once the project becomes an ordinary
                // workspace, later edits cannot reactivate a finished lesson.
                self.closed = true;
                return;
            }
            Track::Example => {}
        }
        let c = self.course;
        // A bookmark can outlive the version of the teaching file it used.
        // Keep its saved position and documents intact. A matching current
        // source with incomplete mappings still has its normal repair path.
        if !s.ws.corpus.is_empty() && !s.lesson_source_matches(c) {
            self.closed = true;
            return;
        }
        if self.index < Table.index() && s.coach_imported(c) {
            self.index = Table.index();
        }
        let rewind = if s.ws.corpus.is_empty() {
            if s.coach_map_ready(c) {
                Import
            } else if s.coach_preview_ready(c) {
                Map
            } else {
                Preview
            }
        } else if !s.coach_has_table(c) {
            Table
        } else if self.index > Graph(Step::Sources).index()
            && plan::example_graph(s, c, &self.workflow).is_ok()
            && let Some(step) = [Step::Sources, Step::Prepare, Step::Analyze, Step::Wire]
                .into_iter()
                .find(|&edit| {
                    self.index > Graph(edit).index()
                        && matches!(plan::status(s, c, edit), Ok(false))
                })
        {
            Graph(step)
        } else if latest(s).is_empty() && self.index > 11 {
            Run
        } else if matches!(self.stage(), Rerun) && !plan::status(s, c, Step::Tune).unwrap_or(false)
        {
            Graph(Step::Tune)
        } else {
            return;
        };
        self.index = self.index.min(rewind.index());
    }
}

pub(super) fn latest(s: &Studio) -> &str {
    s.project()
        .and_then(Project::latest)
        .filter(|r| r["target_scope"].is_null() && r["status"] == "completed")
        .map_or("", |r| field(r, "run_id"))
}
pub(super) fn on_file(s: &Studio, c: usize) -> bool {
    s.project()
        .is_some_and(|p| p.result_counts.get(readout::key(c)).is_some_and(|n| *n > 0))
}

impl Stage {
    pub(super) fn finding(self, s: &Studio, c: usize) -> Option<String> {
        Some(match self {
            Preview if !s.coach_imported(c) => {
                if s.lesson_needs_mapping() {
                    "看「正文来源」。点「使用建议」后，法规标题和「摘要」列的条文都会参加统计。"
                        .into()
                } else {
                    "预览中的正文已包含标题和摘要。请再核对首条记录的顺序。".into()
                }
            }
            Map if !s.coach_imported(c) => {
                "标题在前，条文在后，中间换行。「年份」是公布年，「机构」是发布机关。".into()
            }
            Import => format!(
                "已导入 {} 条。每行作为一份文档，接下来给分词准备一张短语表。",
                s.ws.corpus.len()
            ),
            Table => format!(
                "「{}」用于保护专业词。还需要把希望完整保留的短语加进去。",
                lexicon::table_name(c)
            ),
            Phrase => format!(
                "「{}」已启用。稍后在切词结果中核对它是否保留为一个词。",
                lexicon::phrase(c)
            ),
            Graph(Step::Sources) => {
                "语料输入提供正文，词表输入提供规则。两条路径将在「套用词表」汇合。".into()
            }
            Graph(Step::Prepare) => {
                "先清洗和统一写法，再切词、套用词表并过滤。顺序由连线决定。".into()
            }
            Graph(Step::Analyze) => {
                "分析节点负责生成表格，「保存 CSV」负责把结果写成文件。接下来要连好输入和输出。"
                    .into()
            }
            Graph(Step::Wire) => {
                "看「套用词表」的两个输入端口，分别接收切词结果和词表。按 L 整理画布。".into()
            }
            Graph(Step::Arrange) => {
                "布局只改变节点的位置。沿箭头检查两条输入路径，再保存流程。".into()
            }
            Save => "流程已保存。第一次运行会留下参数和结果，供改动后对比。".into(),
            Run => format!(
                "第一次运行已完成。记下「{}」的结果，稍后只改变一个参数。",
                COURSES[c].topic
            ),
            Inspect => readout::explain(s, c),
            Evidence => readout::current_evidence(s, c)?,
            Graph(Step::Tune) => format!("{}再次运行后，才能看到新参数的效果。", COURSES[c].change),
            Rerun => "两次运行都已保留。选第一次作基准，检查改动前后的差异。".into(),
            Compare => readout::difference(s, c)?,
            Export => s.coach.book.as_ref()?.formats.summary(latest(s), c)?,
            _ => return None,
        })
    }

    pub(super) fn index(self) -> usize {
        PATH.iter().position(|s| *s == self).expect("lesson stage")
    }
    pub(super) fn title(self) -> &'static str {
        match self {
            Personal(step) => step.title(),
            Workshop(route, i) => route.steps()[i].task.title(),
            Preview => "先看原始文件",
            Map => "用两列拼出正文",
            Import => "确认导入",
            Table => "建一张短语表",
            Phrase => "保护完整的词",
            Graph(Step::Sources) => "添加两种输入",
            Graph(Step::Prepare) => "搭建预处理流程",
            Graph(Step::Analyze) => "接入分析和输出",
            Graph(Step::Wire) => "连接节点",
            Graph(Step::Arrange) => "整理画布",
            Save => "检查并保存流程",
            Run => "第一次运行",
            Inspect => "读懂一行结果",
            Evidence => "回到原文核对",
            Graph(Step::Tune) => "只改一个参数",
            Rerun => "用新参数再跑一次",
            Compare => "比较两次运行",
            Export => "导出分析结果",
            Complete => "练习完成",
        }
    }
    pub(super) fn page(self) -> Page {
        match self {
            Personal(step) => step.page(),
            Workshop(route, i) => route.steps()[i].task.page(),
            Preview | Map | Import => Page::Corpus,
            Table | Phrase => Page::Dictionary,
            Graph(_) | Save | Run | Rerun => Page::Workflow,
            Compare => Page::History,
            Inspect | Evidence | Export | Complete => Page::Results,
        }
    }
    pub(super) fn how(self, s: &Studio, c: usize) -> String {
        match self {
            Personal(step)=>step.how(s),
            Workshop(route,i)=>route.steps()[i].how(s),
            Complete if s.coach.active_course().is_none() => match s.coach.book.as_ref().map(|b|b.track) {
                Some(Track::Personal) => format!("已分析 {} 篇文档。运行记录中可查参数和结果，在项目的 exports 文件夹查看导出。",s.ws.corpus.len()),
                Some(Track::Workshop(route)) => format!("已完成「{}」。按 F2 选择下一项练习，或继续操作当前项目。",route.title()),
                _=>"练习完成。按 F2 选择下一项练习。".into()
            },
            Preview => format!("点「选择文件」，在「示例数据」里选 {}，点「打开」预览。", import::file_name(c).unwrap_or("本课的 CSV")),
            Map => "点「使用建议」，核对标题在前、「摘要」里的条文在后。两列都会参加统计。".into(),
            Import => "点「确认导入」。18 条材料各算一份文档，公布年和发布机关单独保存。".into(),
            Table => lexicon::table_hint(c),
            Phrase => lexicon::phrase_hint(c),
            Graph(step) => plan::next_hint(s,c,step).unwrap_or_else(||step.how(c)),
            Save => "按 Ctrl+K 检查输入与输出，关闭检查结果后按 Ctrl+S 保存。".into(),
            Run => "点右上角「运行流程」或按 F5。每次运行都会保存当时的参数和结果。".into(),
            Inspect if c==1=>format!("在「词项共现」里选中「动力电池」和「{}」组成的词对。", lexicon::phrase(c)),
            Inspect if c==2=>format!("在「机构与关键词」里选「{}」这一行，核对发布机关和公布年。", lexicon::phrase(c)),
            Inspect => format!("在「分析结果」切换至{}，选中含“{}”的行。", COURSES[c].topic, lexicon::phrase(c)),
            Evidence if c==2 => readout::keyword_hint(s),
            Evidence => format!("{} 选中这一行按 Ctrl+E，检查词在什么上下文出现。", readout::explain(s,c)),
            Rerun => format!("点「保存并运行」或按 F5。{}", COURSES[c].change),
            Compare => "点「对比」，基准选练习的第一次运行，对照选本次运行，再点「对比」。变化量为本次减去基准。".into(),
            Export => format!("回到「{}」，点「导出结果」。范围选「仅当前表」，用 CSV 或 Excel 保存完整数据。",COURSES[c].topic),
            Complete => readout::conclusion(s,c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Bookmark, COURSES, PATH, Stage, json, lexicon, readout};
    #[test]
    fn completion_receipt_is_not_counted_as_a_nineteenth_operation() {
        let mut b = Bookmark::default();
        assert_eq!(b.progress_label(), "1 / 18");
        b.index = 17;
        assert_eq!(b.progress_label(), "18 / 18");
        b.index = 18;
        assert_eq!(b.stage(), Stage::Complete);
        assert_eq!(b.progress_label(), "18 / 18");
    }
    #[test]
    fn all_steps_are_distinct_and_addressable() {
        for (i, &step) in PATH.iter().enumerate() {
            assert_eq!(step.index(), i);
            assert!(!step.title().is_empty());
        }
        assert_eq!(Bookmark::default().stage(), Stage::Preview);
        assert_eq!(PATH.last(), Some(&Stage::Complete));
        for (i, course) in COURSES.iter().enumerate() {
            assert!(!course.question.is_empty());
            assert!(!lexicon::phrase(i).is_empty());
            assert!(!readout::key(i).is_empty());
            assert_eq!(course.topic, crate::results::result_name(readout::key(i)));
            assert!(course.question.contains(lexicon::phrase(i)));
        }
    }
    #[test]
    fn unknown_lesson_never_impersonates_a_valid_one() {
        let book: Bookmark = serde_json::from_value(json!({"course":3,"index":99})).unwrap();
        assert!(!book.valid());
        assert!(
            !Bookmark {
                index: PATH.len(),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Bookmark {
                course: usize::MAX,
                ..Default::default()
            }
            .valid()
        );
    }
}
