//! Keep one observation in view even when the grid starts on another row,
//! the user sorts or filters, or a later run changes the order.
use super::*;
use textflow_core::result_base;

fn scope(run: &Value) -> String {
    let Some(done) = run["processed_document_count"].as_u64() else {
        return "核对本次运行".to_owned();
    };
    match run["execution_plan"]["input_total"].as_u64() {
        Some(total) if total != done => format!("输入 {total} 篇，处理 {done} 篇"),
        _ => format!("本次处理 {done} 篇"),
    }
}

fn vocabulary(total: usize, loaded: usize, limit: Option<usize>) -> String {
    if loaded < total {
        format!("共 {total} 个词，预览 {loaded} 个。")
    } else if let Some(n) = limit {
        format!("共 {total} 个词，先显示前 {n} 个。")
    } else {
        format!("词表共 {total} 个词。")
    }
}

fn sampled<'a>(run: &'a Value, id: &str) -> Option<&'a Value> {
    if id.is_empty() {
        return None;
    }
    let mut samples = rows(&run["node_runs"])
        .iter()
        .filter(|r| r["node_type"] == "sample_corpus");
    let sample = samples.next()?;
    if samples.next().is_some() {
        return None;
    }
    rows(&sample["output_previews"]["sampled_corpus"]["rows"])
        .iter()
        .find(|row| row["doc_id"] == id)
}

fn checked_document(run: &Value, id: &str, matches: Option<usize>) -> String {
    if id.is_empty() {
        return String::new();
    }
    let short = clip(id, 24);
    if let Some(count) = matches {
        return format!("选读的 {short} 命中 {count} 次。");
    }
    if sampled(run, id).is_some() {
        return format!("{short} 已抽中，这里未命中。");
    }
    format!("此处未见 {short}，仅凭预览无法判断是否抽中。")
}

impl Studio {
    fn reference_keyword_key<'a>(&self, lesson: &Lesson, run: &'a Value) -> Option<&'a str> {
        if lesson.number != 3 {
            return None;
        }
        let (id, _, _, _) = lesson.target(self)?;
        let artifact = rows(&run["artifacts"]).iter().find(|a| {
            a["node_id"] == id
                && a["kind"] == "table"
                && result_base(field(a, "result_key")) == "keyword_result"
                && a["row_count"].as_u64().is_some_and(|n| n > 0)
        })?;
        Some(field(artifact, "result_key"))
    }

    fn reference_keyword_row(&self, lesson: &Lesson, run: &Value, row: usize) -> bool {
        let Focus::Institution {
            name,
            year,
            keyword,
        } = lesson.focus
        else {
            return false;
        };
        if self.cell(row, "scope") != "doc"
            || self.cell(row, "keyword") != keyword
            || self.cell(row, "doc_id") != lesson.document
        {
            return false;
        }
        // An institution total cannot identify one contributing title. Verify
        // the same ID, year and institution against this run, never live edits.
        sampled(run, lesson.document)
            .is_some_and(|doc| doc["institution"] == name && doc["year"] == year)
    }

    fn reference_row(
        &self,
        lesson: &Lesson,
        run: &Value,
        keywords: bool,
    ) -> Option<(usize, usize)> {
        let matches = |i| {
            if keywords {
                self.reference_keyword_row(lesson, run, i)
            } else {
                lesson.matches(|key| self.cell(i, key))
            }
        };
        // Check a user's actual selection even outside the bounded lookup.
        // Never expand the table or change the sort order on their behalf.
        if let Some(i) = self.grid.items.selected
            && i < self.record_count()
            && matches(i)
        {
            return Some((self.grid.items.position(i)?, i));
        }
        self.grid
            .items
            .visible
            .iter()
            .copied()
            .take(200)
            .enumerate()
            .find(|&(_, i)| matches(i))
    }

    pub(super) fn reference_results(&self, lesson: &Lesson, run: &Value, key: &str) -> Advice {
        let heading = scope(run);
        let title = self.result_title(key);
        let observation = lesson.observation();
        if self.page != Page::Results {
            return hint(
                heading,
                format!("到「分析结果」选「{title}」，核对 {observation}。"),
                Subject::Page(Page::Results),
            );
        }
        let keyword_key = self.reference_keyword_key(lesson, run);
        let current = self.analysis.key.as_str();
        let keywords = keyword_key == Some(current);
        if current != key && !keywords {
            let id = &self.coach.reference.read;
            let read = if sampled(run, id).is_some() {
                format!("选读的 {} 已抽中。", clip(id, 20))
            } else {
                String::new()
            };
            return hint(
                heading,
                format!("在顶部「结果表」切换到「{title}」，找 {observation}。{read}"),
                control("result-picker"),
            );
        }
        let loaded = self.record_count();
        let total = self
            .project()
            .and_then(|pr| pr.result_counts.get(current))
            .copied()
            .unwrap_or(loaded);
        let limit = self
            .project()
            .and_then(|pr| self.analysis.frequency_limit(pr, loaded))
            .filter(|_| !self.analysis.all_frequencies);
        let Some((slot, row)) = self.reference_row(lesson, run, keywords) else {
            if loaded < total {
                return hint(
                    "预览中没找到目标行",
                    format!(
                        "当前只载入 {loaded} 行，点「加载全部 {}」再查。",
                        count(total)
                    ),
                    control("load-all"),
                );
            }
            if limit.is_some() {
                return hint(
                    "展开完整词表",
                    format!(
                        "点「显示全部 {} 项」再查 {observation}。无需重跑。",
                        count(total)
                    ),
                    control("toggle-top"),
                );
            }
            let query = if keywords {
                lesson.document
            } else {
                lesson.focus.query()
            };
            return hint(
                "当前列表没找到目标行",
                format!("清空筛选或按 Ctrl+F 搜 {query}。若仍找不到，核对本次参数和语料。"),
                control("grid-search"),
            );
        };
        let cell = |name| self.cell(row, name);
        let trace = |mut advice: Advice| {
            advice.row = Some(row);
            advice
        };
        if self.grid.items.selected != Some(row) {
            let selected = self
                .grid
                .items
                .selected
                .map(|i| {
                    let label = |key| clip(&display(self.cell(i, key)), 20);
                    match lesson.focus {
                        Focus::Term(_) => label("term"),
                        Focus::Pair(..) => format!("{} × {}", label("term_a"), label("term_b")),
                        Focus::Institution { keyword, .. }
                            if self.cell(i, "keyword") != keyword =>
                        {
                            label("keyword")
                        }
                        Focus::Institution { .. } if keywords => {
                            format!("{} · {}", label("doc_id"), label("keyword"))
                        }
                        _ => format!(
                            "{} · {} · {}",
                            label("institution"),
                            label("year"),
                            label("keyword")
                        ),
                    }
                })
                .unwrap_or_default();
            let context = if selected.is_empty() {
                String::new()
            } else {
                format!("当前选中 {selected}。")
            };
            let subject = if keywords {
                format!("{} · {}", string(cell("doc_id")), string(cell("keyword")))
            } else {
                observation.to_owned()
            };
            let navigation = match self
                .grid
                .items
                .selected
                .and_then(|i| self.grid.items.position(i))
            {
                Some(here) if here.abs_diff(slot) <= 12 => {
                    let arrow = if here < slot { "↓" } else { "↑" };
                    format!("按 {arrow} {} 次。", here.abs_diff(slot))
                }
                _ if slot == 0 => "按 Home 回到首行。".to_owned(),
                _ => "可滚动表格选中这一行。".to_owned(),
            };
            return trace(hint(
                format!("选表格第 {} 行", slot + 1),
                format!("请选 {subject}。{navigation}{context}"),
                Subject::Control(format!("result-row-{row}").into()),
            ));
        }
        if let Focus::Institution {
            name,
            year,
            keyword,
        } = lesson.focus
            && !keywords
        {
            let title = if cell("contribution").is_number() {
                format!(
                    "{year} 年 {keyword} · 贡献 {} 篇",
                    display(cell("contribution"))
                )
            } else {
                format!(
                    "{year} 年 {keyword} · 共现 {} 次",
                    display(cell("cooccurrence_count"))
                )
            };
            let Some(key) = keyword_key else {
                return trace(hint(
                    title,
                    format!(
                        "这行只统计 {name}。要核对单篇标题，先到「工作流」检查上游关键词节点。"
                    ),
                    Subject::Page(Page::Workflow),
                ));
            };
            let measure = match cell("counting").as_str() {
                Some("whole") => "每篇选出这个词的文档计 1 篇。",
                Some("fractional") => "贡献篇数会在多个机构间分配。",
                _ => "请核对这行的计数方式。",
            };
            return trace(hint(
                title,
                format!(
                    "在「结果表」切到「{}」核对单篇标题。这里看 {name}。{measure}",
                    self.result_title(key)
                ),
                control("result-picker"),
            ));
        }
        let text = match lesson.focus {
            Focus::Term(word) => format!(
                "{}{word} 出现 {} 次，覆盖 {} 篇。",
                vocabulary(total, loaded, limit),
                string(cell("tf")),
                string(cell("df"))
            ),
            Focus::Pair(a, b) => {
                let unit = match cell("count_unit").as_str() {
                    Some("window") => "个窗口",
                    Some("sentence") => "个句子",
                    Some("document") => "篇文档",
                    _ => "次",
                };
                format!(
                    "{a} × {b} 一起命中 {} {unit}，来自 {} 篇专利。",
                    string(cell("cooccurrence_count")),
                    string(cell("document_support"))
                )
            }
            Focus::Institution { keyword, .. } => format!(
                "{} 的单篇关键词 {keyword} 排第 {}。",
                string(cell("doc_id")),
                string(cell("rank"))
            ),
        };
        if self.evidence_target().is_none() {
            return trace(hint(
                heading,
                format!("{text}本次没有可核对的语境，去「工作流」查看参数。"),
                Subject::Page(Page::Workflow),
            ));
        }
        trace(hint(
            heading,
            format!("按 Ctrl+E 查语境。{text}"),
            control("read-evidence"),
        ))
    }

    pub(super) fn reference_evidence_matches(&self, lesson: &Lesson) -> bool {
        let Some(data) = self.analysis.evidence.as_ref().map(|r| &r.data) else {
            return false;
        };
        let Some(project) = self.project() else {
            return false;
        };
        let Some(run) = project.latest() else {
            return false;
        };
        let Some(row) = self.grid.items.selected else {
            return false;
        };
        if data.run_id.as_deref() != run["run_id"].as_str()
            || data.result_key != self.analysis.key
            || self.evidence_target().as_ref() != Some(&data.target)
            || data.occurrences == 0
            || run["workflow_id"] != self.graph.draft.workflow_id
        {
            return false;
        }
        if matches!(lesson.focus, Focus::Institution { .. }) {
            return self.reference_keyword_key(lesson, run) == Some(data.result_key.as_str())
                && self.reference_keyword_row(lesson, run, row)
                && data.documents.len() == 1
                && self.cell(row, "doc_id") == data.documents[0].id.as_str();
        }
        let (hits, docs) = if lesson.number == 1 {
            ("tf", "df")
        } else {
            ("cooccurrence_count", "document_support")
        };
        lesson.key(project) == Some(data.result_key.as_str())
            && lesson.matches(|key| self.cell(row, key))
            && self.cell(row, hits) == data.occurrences
            && self.cell(row, docs) == data.documents.len()
    }

    pub(super) fn reference_evidence(&self, lesson: &Lesson) -> Option<Advice> {
        let reader = self.analysis.evidence.as_ref()?;
        let data = &reader.data;
        let run = self.project()?.latest()?;
        if !self.reference_evidence_matches(lesson) {
            return Some(hint(
                format!("正在读 {}", clip(&data.target.label(), 24)),
                if matches!(lesson.focus, Focus::Institution { .. }) {
                    format!(
                        "按 Esc 返回，在「关键词提取」选 {} 的 {} 再查。",
                        lesson.document,
                        lesson.focus.query()
                    )
                } else {
                    format!("按 Esc 返回，选 {} 对应的行再查。", lesson.observation())
                },
                control("back-results"),
            ));
        }
        let read = &self.coach.reference.read;
        let current = data.documents.get(reader.doc)?;
        if current.id != *read
            && !read.is_empty()
            && let Some((index, doc)) = data
                .documents
                .iter()
                .enumerate()
                .find(|(_, d)| d.id == *read)
        {
            // The reader opens on the highest match count, which can differ
            // from the document selected in the corpus (notably the patents).
            let key = if index > reader.doc { "↓" } else { "↑" };
            let end = data.documents.len() - 1;
            let keys = if index > end / 2 && end - index < index.abs_diff(reader.doc) {
                if index == end {
                    "按 End".into()
                } else {
                    format!("按 End 再按 ↑ {} 次", end - index)
                }
            } else if index < index.abs_diff(reader.doc) {
                if index == 0 {
                    "按 Home".into()
                } else {
                    format!("按 Home 再按 ↓ {index} 次")
                }
            } else {
                format!("按 {key} {} 次", index.abs_diff(reader.doc))
            };
            return Some(hint(
                format!(
                    "当前 {} · {} 次",
                    clip(&current.id, 20),
                    current.positions.len()
                ),
                format!(
                    "选读的 {} 在第 {} 篇，命中 {} 次。{keys}可核对。",
                    clip(read, 20),
                    index + 1,
                    doc.positions.len()
                ),
                Subject::Region("reading-docs"),
            ));
        }
        let matches = (current.id == *read).then_some(current.positions.len());
        let times = data.occurrences;
        let docs = data.documents.len();
        let (title, explanation) = match lesson.focus {
            Focus::Term(word) => (
                format!("{word} · {times} 次，{docs} 篇"),
                "一个标题里多次命中，文档频次只加 1。".to_owned(),
            ),
            Focus::Pair(a, b) => (
                format!("{a} × {b} · {times} 次"),
                if let Some(n) = data.window {
                    format!("每窗最多 {n} 个保留词，覆盖 {docs} 篇。← → 看窗口。")
                } else {
                    format!("共命中 {docs} 篇。回表核对「计数单位」。")
                },
            ),
            Focus::Institution { keyword, .. } => (
                format!("核对标题中的 {keyword}"),
                "这里数词出现几次，机构表看多少篇选出这个词。".to_owned(),
            ),
        };
        let document = checked_document(run, read, matches);
        Some(hint(
            title,
            format!("{document}{explanation}按 Esc 返回结果。"),
            control("back-results"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{checked_document, scope, vocabulary};
    use serde_json::json;

    #[test]
    fn read_document_is_not_excluded_just_because_it_is_missing_from_a_preview() {
        let run = json!({"node_runs":[{"node_type":"sample_corpus","output_previews":{
            "sampled_corpus":{"rows":[{"doc_id":"a"}]}
        }}]});
        assert!(checked_document(&run, "a", None).contains("已抽中"));
        assert!(checked_document(&run, "b", None).contains("无法判断"));
        assert!(checked_document(&run, "b", Some(2)).contains("命中 2 次"));
        assert_eq!(checked_document(&run, "", None), "");
    }

    #[test]
    fn reading_scope_distinguishes_documents_terms_visible_limit_and_partial_loading() {
        assert_eq!(
            scope(&json!({"processed_document_count":180,"execution_plan":{"input_total":240}})),
            "输入 240 篇，处理 180 篇"
        );
        assert_eq!(
            vocabulary(400, 400, Some(200)),
            "共 400 个词，先显示前 200 个。"
        );
        assert_eq!(vocabulary(400, 400, None), "词表共 400 个词。");
        assert_eq!(vocabulary(400, 50, None), "共 400 个词，预览 50 个。");
    }
}
