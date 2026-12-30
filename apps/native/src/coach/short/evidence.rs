//! Count distinct articles opened in the full-text reader.
//! Several hits in one article, or the same article under a different term,
//! cannot substitute for comparing the two passages.
use super::*;
use textflow_core::concordance::Concordance;

pub(super) const PAIR: [&str; 2] = ["A24", "A25"];

#[derive(Default)]
pub(super) struct Visits {
    input: String,
    seen: [bool; 2],
    compared: bool,
}

impl Visits {
    fn record(&mut self, input: &str, id: &str) {
        if self.input != input {
            input.clone_into(&mut self.input);
            self.seen = [false; 2];
            self.compared = false;
        }
        if let Some(i) = PAIR.iter().position(|&key| key == id) {
            self.seen[i] = true;
        }
    }

    pub(super) fn compared_in(&self, input: &str) -> bool {
        self.compared && self.for_input(input) == [true; 2]
    }

    fn for_input(&self, input: &str) -> [bool; 2] {
        if !input.is_empty() && self.input == input {
            self.seen
        } else {
            [false; 2]
        }
    }
}

fn comparable(data: &Concordance) -> bool {
    data.result_key == TABLE
        && data.run_id.is_none()
        && data.target.term == TERM
        && data.target.second.is_none()
        && data.target.document.is_none()
        && PAIR.iter().all(|&key| {
            data.documents
                .iter()
                .any(|d| d.id == key && !d.positions.is_empty())
        })
}

pub(super) fn counts(row: &Value) -> Option<(u64, u64)> {
    let term = field(row, "term").trim();
    let tf = row["tf"].as_u64()?;
    let df = row["df"].as_u64()?;
    if term.is_empty() || df == 0 || tf < df {
        return None;
    }
    Some((tf, df))
}

fn frequency(row: &Value) -> Option<String> {
    let (tf, df) = counts(row)?;
    Some(format!("「退货」出现了 {tf} 次，分布在 {df} 条法条里。"))
}

fn offer_comparison() -> Hint {
    Hint::new(
        Cue::Compare,
        "对照两条原文",
        "点「对照两条原文」，核对两条规定分别在什么情况下适用。",
    )
    .explain(Scene::Review)
}

fn return_to_table() -> Hint {
    Hint::control(
        "back-results",
        "回到词频表，准备保存结果",
        "你已经核对了两条原文。点「返回结果」回到临时统计，刚才查的词还会保留。",
    )
}

fn adjust(meta: &Value) -> Hint {
    if meta["doc_ids"].is_array() {
        Hint::control(
            "quick-adjust",
            "词频表中没有「退货」",
            "点「继续调整」，将最小词长设为 2、最低词频设为 1，核对词表后重新统计。",
        )
    } else {
        Hint::control(
            "end-quick",
            "词频表中没有「退货」",
            "点「返回语料库」，再用默认设置统计。要保存当前表格，请先点「导出统计」。",
        )
    }
}

fn reading(
    data: &Concordance,
    doc: usize,
    occurrence: usize,
    seen: [bool; 2],
    narrow: bool,
) -> Hint {
    if !comparable(data) {
        if data.result_key == TABLE && data.target.term == TERM {
            return Hint::control(
                "back-results",
                "结果中缺少要对照的法条",
                "点「返回结果」，再用「继续调整」检查分词和词表，重新查找第二十四条和第二十五条。",
            );
        }
        return Hint::control(
            "back-results",
            "当前原文对应另一个词",
            format!(
                "「{}」共出现 {} 次。点「返回结果」，在词频表中搜索「退货」。",
                data.target.label(),
                data.occurrences
            ),
        );
    }
    if seen == [true; 2] {
        return offer_comparison();
    }
    let current = &data.documents[doc];
    if let Some(index) = PAIR.iter().position(|&id| current.id == id)
        && !seen[index]
    {
        return Hint::control(
            "evidence-full",
            if index == 0 {
                "阅读第二十四条全文"
            } else {
                "阅读第二十五条全文"
            },
            format!(
                "{}有 {} 处「退货」。\n点「查看全文」或按 Enter 阅读，按 Esc 返回。",
                current.title,
                current.positions.len()
            ),
        )
        .explain(if seen.contains(&true) {
            Scene::Other
        } else {
            Scene::Reader
        });
    }
    let needed = if seen[0] || current.id == PAIR[0] {
        PAIR[1]
    } else {
        PAIR[0]
    };
    let (index, other) = data
        .documents
        .iter()
        .enumerate()
        .find(|(_, d)| d.id == needed)
        .expect("both articles in the comparison");
    let (control, arrow) = if doc < index {
        ("evidence-doc-down", "↓")
    } else {
        ("evidence-doc-up", "↑")
    };
    let distance = doc.abs_diff(index);
    let keys = if distance == 1 {
        format!("按 {arrow}")
    } else {
        format!("连按 {arrow} {distance} 次")
    };
    let (subject, switch) = if narrow {
        (
            Subject::Control(control.into()),
            format!("{keys} 切到{}", other.title),
        )
    } else {
        (
            Subject::Region("reading-docs"),
            format!("点左侧「{}」或{keys} 切换条文", other.title),
        )
    };
    let hint = Hint::new(
        Cue::Target(subject),
        "切换条文可以对照退货条件",
        format!(
            "当前显示{}第 {} 处「退货」。\n{switch}。",
            current.title,
            occurrence + 1
        ),
    );
    if seen.contains(&true) && PAIR.contains(&current.id.as_str()) {
        hint.explain(Scene::Switch)
    } else {
        hint
    }
}

fn search(selected: Option<&Value>, filtered: bool) -> Hint {
    let missing = filtered && selected.is_none();
    let hint = Hint::control(
        "grid-search",
        if missing {
            "词频表里没有匹配的词"
        } else {
            "用搜索框查找「退货」"
        },
        if filtered {
            "把搜索框里的内容改成「退货」，表格会显示包含「退货」的词。"
        } else {
            "在词频表上方的搜索框输入「退货」，表格会只显示匹配的词。"
        },
    );
    if filtered {
        hint
    } else {
        hint.explain(Scene::Frequency)
    }
}

impl Studio {
    pub(in crate::coach) fn short_observe(&mut self) {
        if !self.short_active() {
            self.coach.short_read.resume_reader = None;
            return;
        }
        // Reading the source needs the whole modal. Do not replace the lesson
        // with generic field help. The orb can still be opened intentionally.
        if self.analysis.evidence.is_some()
            && self.editor.as_ref().is_some_and(|e| e.form.is_document())
        {
            if self.coach.short_read.resume_reader.is_none() {
                self.record_open_article();
                let resume = self.coach.orb.expanded
                    && !self.coach.orb.settings
                    && !self.coach.orb.menu
                    && matches!(self.coach.orb.card, None | Some(orb::Card::Home));
                self.coach.short_read.resume_reader = Some((self.pid().to_owned(), resume));
                if resume {
                    self.coach.orb.expanded = false;
                }
            }
            return;
        }
        if self
            .coach
            .short_read
            .resume_reader
            .take()
            .is_some_and(|(id, resume)| resume && id == self.pid())
            && self.editor.is_none()
            && self.analysis.evidence.is_some()
        {
            self.orb_follow();
        }
        if self.analysis.quick.is_none() || self.busy == Some(Op::QuickAnalyze) {
            self.coach.short_read.visits = Visits::default();
            self.coach.short_read.delivery = None;
            self.coach.short_read.pages.clear_analysis();
        }
    }

    fn record_open_article(&mut self) {
        if self.page != Page::Results || self.analysis.key != TABLE {
            return;
        }
        if let Some(meta) = &self.analysis.quick
            && meta["document_count"] == ARTICLES
            && let Some(view) = &self.analysis.evidence
            && comparable(&view.data)
            && self.short_data()
            && let Some(doc) = view.data.documents.get(view.doc)
            && self.editor.as_ref().is_some_and(|e| {
                e.form
                    .fields
                    .iter()
                    .any(|f| f.label == "正文" && f.value == doc.original)
            })
        {
            self.coach
                .short_read
                .visits
                .record(field(meta, "input_sha256"), &doc.id);
        }
    }

    pub(in crate::coach) fn reveal_comparison(&mut self, cx: &mut Context<Self>) {
        if self.short_comparison_ready() && self.case_step().is_some() {
            self.coach.short_read.visits.compared = true;
            cx.notify();
        }
    }

    pub(super) fn short_results(&self, meta: &Value) -> Hint {
        let seen = self
            .coach
            .short_read
            .visits
            .for_input(field(meta, "input_sha256"));
        if let Some(view) = &self.analysis.evidence {
            if meta["document_count"] != ARTICLES {
                return Hint::control(
                    "back-results",
                    "本次统计只包含部分法条",
                    "点「返回结果」查看统计范围。要对照整部法律，请重新统计全部 63 条。",
                );
            }
            let hint = reading(
                &view.data,
                view.doc,
                view.occurrence,
                seen,
                self.panel_width < 727.,
            );
            return if hint.cue == Cue::Compare && self.coach.short_read.visits.compared {
                return_to_table().explain(Scene::Conclusion)
            } else {
                hint
            };
        }
        if meta["document_count"] != ARTICLES {
            if results::QuickRepeat::Full.available(meta)
                && rows(&meta["all_doc_ids"]).len() == ARTICLES
            {
                return Hint::control(
                    "quick-trace",
                    "这里只统计了 63 条中的前 3 条",
                    "点「试切过程」，对照原文看软件把哪些字分成了一个词。此时还不能判断整部法律里有多少处“退货”。",
                );
            }
            return Hint::control(
                "end-quick",
                "本次统计只包含部分法条",
                "要保存表格，先点「导出统计」。再点「返回语料库」清除筛选，重新统计全部 63 条。",
            );
        }
        let total = meta["result_counts"][TABLE].as_u64().unwrap_or_default() as usize;
        if total == 0 {
            return adjust(meta);
        }
        if self.analysis.key != TABLE {
            return Hint::control(
                "result-picker",
                "「词频统计」列出每个词的次数",
                "在「结果表」下拉框里选「词频统计」，再搜索「退货」。",
            );
        }
        if self.short_saving() {
            return self.after_comparison();
        }
        let selected = self.selected();
        let row = selected.as_deref();
        if let Some(row) = row
            && row["term"] == TERM
            && let Some(copy) = frequency(row)
            && self.evidence_target().is_some()
        {
            let action = if self.panel_width > 815. {
                "点「查语境」"
            } else {
                "点书本图标"
            };
            return Hint::control(
                "read-evidence",
                "原文记载了具体的退货条件",
                format!("{copy}{action}或按 Ctrl+E 查看原文。"),
            )
            .explain(Scene::Counts);
        }
        if !(0..self.record_count()).any(|i| self.cell(i, "term") == TERM) {
            return if self.record_count() < total {
                Hint::control(
                    "load-all",
                    "词频表还没有加载完整",
                    "点「加载全部」读入剩余的词，再搜索「退货」。",
                )
            } else {
                adjust(meta)
            };
        }
        search(row, !self.query.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Concordance, Cue, RECORDS, Scene, Subject, TABLE, TERM, Visits, comparable, frequency,
        json, reading, return_to_table, search,
    };
    use textflow_core::concordance::{Passage, Target};

    fn sample_reader() -> Concordance {
        let mut documents = Vec::new();
        for &[id, title, text] in RECORDS.iter() {
            let positions: Vec<_> = text.match_indices(TERM).map(|(offset, _)| offset).collect();
            if !positions.is_empty() {
                let mut d = Passage::default();
                d.id = id.into();
                d.title = title.into();
                d.original = text.into();
                d.positions = positions;
                documents.push(d);
            }
        }
        documents.sort_by_key(|d| std::cmp::Reverse(d.positions.len()));
        Concordance {
            handle: String::new(),
            target: Target::for_row(TABLE, &json!({"term":TERM})).unwrap(),
            run_id: None,
            occurrences: documents.iter().map(|d| d.positions.len()).sum(),
            documents,
            window: None,
            count_unit: None,
            cross_sentence: false,
            focused: false,
            result_key: TABLE.into(),
        }
    }

    #[test]
    fn the_comparison_is_a_subset_of_the_real_matches() {
        let data = sample_reader();
        assert_eq!(data.documents.len(), 6);
        assert_eq!(data.occurrences, 13);
        assert_eq!(
            data.documents
                .iter()
                .map(|d| (d.id.as_str(), d.positions.len()))
                .collect::<Vec<_>>(),
            [
                ("A24", 4),
                ("A25", 4),
                ("A54", 2),
                ("A48", 1),
                ("A52", 1),
                ("A56", 1)
            ]
        );
        assert!(data.documents[0].original.contains("不符合质量要求"));
        assert!(data.documents[1].original.contains("无需说明理由"));
        assert!(data.documents[1].original.contains("鲜活易腐"));
    }

    #[test]
    fn the_live_reader_decides_which_explanation_is_relevant() {
        let data = sample_reader();
        for (first, second, seen) in [(0, 1, [true, false]), (1, 0, [false, true])] {
            let prompt = |doc, visited| reading(&data, doc, 0, visited, false);
            assert_eq!(prompt(first, [false; 2]).scene, Some(Scene::Reader));
            assert_eq!(prompt(first, seen).scene, Some(Scene::Switch));
            assert_eq!(prompt(second, seen).scene, Some(Scene::Other));
            // A detour must not be described as the required second article.
            assert_eq!(prompt(2, seen).scene, None);
            let review = prompt(second, [true; 2]);
            assert_eq!(review.scene, Some(Scene::Review));
            assert!(review.cue == Cue::Compare);
        }
        assert_eq!(search(None, false).scene, Some(Scene::Frequency));
        assert_eq!(search(None, true).scene, None);
    }

    #[test]
    fn different_occurrences_or_other_articles_do_not_reveal_the_conclusion() {
        let data = sample_reader();
        let mut visits = Visits::default();
        for i in 0..2 {
            let first = reading(&data, i, 0, visits.for_input("input"), true);
            assert!(first.cue == Cue::Target(Subject::Control("evidence-full".into())));
            assert!(first.copy.contains(&data.documents[i].title) && !first.copy.contains("例外"));
        }
        for index in 0..4 {
            visits.record("input", &data.documents[0].id);
            let prompt = reading(&data, 0, index, visits.for_input("input"), true);
            assert!(prompt.cue == Cue::Target(Subject::Control("evidence-doc-down".into())));
            assert!(prompt.copy.contains("第二十五条") && !prompt.copy.contains("例外"));
        }
        visits.record("input", &data.documents[2].id);
        let up = reading(&data, 2, 0, visits.for_input("input"), true);
        assert!(up.cue == Cue::Target(Subject::Control("evidence-doc-up".into())));
        assert!(up.copy.contains("第五十四条") && up.copy.contains("第二十五条"));
        let from_last = reading(&data, 5, 0, visits.for_input("input"), true);
        assert!(from_last.copy.contains("连按 ↑ 4 次"));
        let second = reading(&data, 1, 0, visits.for_input("input"), true);
        assert!(second.cue == Cue::Target(Subject::Control("evidence-full".into())));
        visits.record("input", &data.documents[1].id);
        let done = reading(&data, 1, 0, visits.for_input("input"), true);
        assert!(done.cue == Cue::Compare && done.copy.contains("对照两条原文"));
        let back = return_to_table();
        assert!(back.cue == Cue::Target(Subject::Control("back-results".into())));
        assert!(back.copy.contains("返回结果") && back.copy.contains("临时"));
    }

    #[test]
    fn either_order_works_but_only_in_the_same_analysis() {
        let data = sample_reader();
        let mut visits = Visits::default();
        visits.record("abc", "A25");
        visits.record("abc", "A52");
        assert_eq!(visits.for_input("abc"), [false, true]);
        let next = reading(&data, 1, 0, visits.for_input("abc"), false);
        assert!(next.cue == Cue::Target(Subject::Region("reading-docs")));
        assert!(next.copy.contains("第二十四条") && next.copy.contains('↑'));
        visits.record("abc", "A24");
        visits.compared = true;
        assert_eq!(visits.for_input("abc"), [true, true]);
        assert_eq!(visits.for_input("other"), [false, false]);
        visits.record("other", "A25");
        assert!(!visits.compared);
        assert_eq!(visits.for_input("abc"), [false, false]);
        assert_eq!(visits.for_input("other"), [false, true]);
        visits.record("", "A24");
        visits.record("", "A25");
        assert_eq!(visits.for_input(""), [false, false]);
    }

    #[test]
    fn another_term_or_table_can_be_read_without_finishing() {
        let mut data = sample_reader();
        assert!(comparable(&data));
        data.target.term = "消费者".into();
        let back = reading(&data, 0, 0, [true, true], false);
        assert!(back.cue == Cue::Target(Subject::Control("back-results".into())));
        assert!(back.copy.contains("消费者") && !back.copy.contains("例外"));
        data.target.term = TERM.into();
        data.result_key = "selected_feature_terms".into();
        assert!(!comparable(&data));
        data.result_key = TABLE.into();
        data.documents.remove(0);
        assert!(!comparable(&data));
    }

    #[test]
    fn use_the_actual_row_and_redirect_empty_or_unrelated_searches() {
        let row = json!({"term":"消费者","tf":158,"df":56});
        let prompt = search(Some(&row), false);
        assert!(prompt.cue == Cue::Target(Subject::Control("grid-search".into())));
        assert!(
            !prompt.copy.contains("消费者")
                && !prompt.copy.contains("158 次")
                && prompt.copy.contains("退货")
        );
        let empty = search(None, true);
        assert!(empty.copy.contains("改成") && !empty.copy.contains("出现"));
        assert_eq!(
            frequency(&json!({"term":"退货","tf":7,"df":5})).as_deref(),
            Some("「退货」出现了 7 次，分布在 5 条法条里。")
        );
        assert!(frequency(&json!({"term":"退货","tf":2,"df":5})).is_none());
    }
}
