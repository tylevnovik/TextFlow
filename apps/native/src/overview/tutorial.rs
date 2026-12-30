//! The coach's reference material. Reading, editing and comparing use the
//! same documents, workflow graph and history as any other project.
use super::*;
use std::sync::Arc;
use textflow_core::result_base;

/// Each question follows a single, checkable row across the live tables and
/// the two archived runs. Rank alone never identifies a word, pair or source.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Focus {
    Term(&'static str),
    Pair(&'static str, &'static str),
    Institution {
        name: &'static str,
        year: i64,
        keyword: &'static str,
    },
}

impl Focus {
    pub(crate) fn query(self) -> &'static str {
        match self {
            Self::Term(term) | Self::Pair(term, _) => term,
            Self::Institution { keyword, .. } => keyword,
        }
    }

    /// Count the spelling a reader can see, independently of any tokenizer,
    /// dictionary, sampling or filter. Never use this as a result-table count.
    pub(crate) fn title_count(title: &str, term: &str) -> usize {
        title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| word.eq_ignore_ascii_case(term))
            .count()
    }

    pub(crate) fn in_title(self, title: &str) -> bool {
        let has = |term| Self::title_count(title, term) > 0;
        match self {
            Self::Pair(a, b) => has(a) && has(b),
            _ => has(self.query()),
        }
    }

    pub(crate) fn title_words(self) -> String {
        match self {
            Self::Pair(a, b) => format!("{a} 和 {b}"),
            _ => self.query().to_owned(),
        }
    }
}

pub(crate) struct Lesson {
    pub(crate) number: usize,
    id: &'static str,
    slug: &'static str,
    pub(crate) label: &'static str,
    pub(crate) question: &'static str,
    pub(crate) document: &'static str,
    pub(crate) focus: Focus,
    change: &'static str,
    pub(crate) result: &'static str,
    port: &'static str,
    producer: &'static str,
    pub(crate) node: &'static str,
    pub(crate) parameter: &'static str,
    trial: u64,
    alternate: u64,
}

const LESSONS: [Lesson; 3] = [
    Lesson {
        number: 1,
        id: "project-open-papers-01",
        slug: "sample-01-open-papers",
        label: "NASA 光学会议论文",
        question: "统计 optical 出现的次数和含有它的论文篇数",
        document: "NTRS-19930018521",
        focus: Focus::Term("optical"),
        change: "比较词表行数和同一个词的次数。最低词频决定哪些词能进表。",
        result: "frequency_table",
        port: "frequency_table",
        producer: "frequency_statistics",
        node: "filter_terms",
        parameter: "min_term_frequency",
        trial: 8,
        alternate: 2,
    },
    Lesson {
        number: 2,
        id: "project-open-patents-02",
        slug: "sample-02-open-patents",
        label: "NASA 光学专利",
        question: "统计专利标题中 method 和 apparatus 一起出现的次数",
        document: "NTRS-19850021437",
        focus: Focus::Pair("method", "apparatus"),
        change: "对照同一词对的共现次数和覆盖篇数。窗口越窄，能同时看到的词越少。",
        result: "cooccurrence_table",
        port: "cooccurrence_table",
        producer: "cooccurrence_analysis",
        node: "cooccurrence_analysis",
        parameter: "cooccurrence_window",
        trial: 3,
        alternate: 6,
    },
    Lesson {
        number: 3,
        id: "project-open-mixed-03",
        slug: "sample-03-open-mixed",
        label: "NASA 光学论文与专利",
        question: "查找 1990 年把 optical 列为关键词的标题",
        document: "NTRS-19930018521",
        focus: Focus::Institution {
            name: "NASA Langley Research Center",
            year: 1990,
            keyword: "optical",
        },
        change: "在机构表里对照同一年、同一机构和同一个词，比较贡献篇数。",
        result: "institution_keyword_cooccurrence",
        port: "institution_keyword_table",
        producer: "institution_keyword_analysis",
        node: "keyword_extraction",
        parameter: "top_k_per_doc",
        trial: 4,
        alternate: 6,
    },
];

fn identify(id: &str, slug: &str) -> Option<&'static Lesson> {
    // Summaries have only the project ID. A loaded project can also rule out
    // stale or conflicting metadata. Existing user and legacy projects remain
    // ordinary projects even when their visible names resemble a new bundle.
    LESSONS
        .iter()
        .find(|t| id == t.id && (slug.is_empty() || slug == t.slug))
}

pub(crate) fn summary(pr: &model::Summary) -> Option<&'static Lesson> {
    identify(&pr.id, "")
}

pub(crate) fn project(pr: &Project) -> Option<&'static Lesson> {
    identify(&pr.id, field(&pr.settings["sample_project"], "slug"))
}

pub(crate) fn active(studio: &Studio) -> Option<&'static Lesson> {
    let lesson = project(studio.project()?)?;
    lesson
        .owns_workflow(&studio.graph.draft.workflow_id)
        .then_some(lesson)
}

impl Lesson {
    fn owns_workflow(&self, id: &str) -> bool {
        id.strip_prefix("workflow-") == Some(self.slug)
    }

    pub(crate) fn anchor_index(&self, corpus: &[Value]) -> Option<usize> {
        // IDs remain stable if users sort or edit their corpus. Don't recommend
        // a specific title after it has been changed or removed. Bound work per
        // render even if someone imports a large file into a reference project.
        corpus.iter().take(512).position(|doc| {
            field(doc, "doc_id") == self.document
                && self.focus.in_title(&clip(field(doc, "raw_text"), 1600))
                && match self.focus {
                    Focus::Institution { name, year, .. } => {
                        doc["institution"] == name && doc["year"] == year
                    }
                    _ => true,
                }
        })
    }

    /// Use the same keys on the live grid and both archived previews.
    pub(crate) fn matches<'a>(&self, cell: impl Fn(&str) -> &'a Value) -> bool {
        match self.focus {
            Focus::Term(word) => cell("term") == word,
            Focus::Pair(a, b) => {
                (cell("term_a") == a && cell("term_b") == b)
                    || (cell("term_a") == b && cell("term_b") == a)
            }
            Focus::Institution {
                name,
                year,
                keyword,
            } => cell("institution") == name && cell("year") == year && cell("keyword") == keyword,
        }
    }

    pub(crate) fn observation(&self) -> String {
        match self.focus {
            Focus::Term(word) => word.to_owned(),
            Focus::Pair(a, b) => format!("{a} × {b}"),
            Focus::Institution {
                name,
                year,
                keyword,
            } => format!("{name} · {year} · {keyword}"),
        }
    }

    pub(crate) fn change_hint(&self, studio: &Studio) -> String {
        let Some((_, label, value, trial)) = self.target(studio) else {
            return "先在工作流中核对分析节点及其上游连接。".into();
        };
        format!(
            "只把「{label}」从 {value} 改为 {trial}。点「应用修改」后按 F5 再运行。{}",
            self.change
        )
    }

    pub(crate) fn can_compare(&self, project: &Project) -> bool {
        project
            .latest()
            .is_some_and(|run| self.owns_workflow(field(run, "workflow_id")))
            && self
                .pair(
                    &project.run_history,
                    self.key(project).unwrap_or(self.result),
                )
                .is_some()
    }

    pub(crate) fn key<'a>(&self, project: &'a Project) -> Option<&'a str> {
        // The primary branch may now be empty after raising a threshold.
        // A populated sibling is not evidence that the primary still matched.
        if project.latest().is_some_and(|run| {
            rows(&run["artifacts"]).iter().any(|a| {
                a["result_key"] == self.result && a["kind"] == "table" && a["row_count"] == 0
            })
        }) {
            return None;
        }
        project
            .result_keys()
            .into_iter()
            .filter(|key| result_base(key) == self.result)
            .min_by_key(|key| *key != self.result)
    }

    // Bind the edit to the table being shown. A shared export or a copied
    // sibling must not turn the first node of the same kind into our target.
    fn parameter_node<'a>(
        &self,
        graph: &'a Workflow,
        producer: Option<&str>,
    ) -> Option<&'a workflow::Node> {
        let mut outputs = graph.nodes.iter().filter(|n| {
            n.node_type == self.producer
                && !n.bypassed()
                && producer.is_none_or(|id| n.node_id == id)
        });
        let output = outputs.next()?;
        if outputs.next().is_some() {
            return None;
        }
        if self.producer == self.node {
            return Some(output);
        }
        let path = graph.lineage(&output.node_id)?;
        let mut candidates = graph.nodes.iter().filter(|n| {
            n.node_type == self.node
                && !n.bypassed()
                && path.includes(&n.node_id)
                && graph.edges.iter().any(|e| {
                    e.from_node == n.node_id
                        && path.direction(&e.from_node, &e.to_node)
                            == Some(workflow::Direction::Upstream)
                })
        });
        let node = candidates.next()?;
        candidates.next().is_none().then_some(node)
    }

    pub(crate) fn window_disabled(&self, graph: &Workflow) -> bool {
        matches!(self.focus, Focus::Pair(..))
            && self
                .parameter_node(graph, None)
                .is_some_and(Self::not_sliding)
    }

    fn not_sliding(node: &workflow::Node) -> bool {
        matches!(
            node.config["cooccurrence_unit"].as_str(),
            Some("document" | "sentence")
        )
    }

    pub(crate) fn target(&self, studio: &Studio) -> Option<(String, String, u64, u64)> {
        let graph = &studio.graph.draft;
        let project = studio.project()?;
        let previous = project
            .latest()
            .filter(|run| run["workflow_id"] == graph.workflow_id)
            .and_then(|run| self.snapshot(run, self.key(project).unwrap_or(self.result)))
            .map(|s| s.node)
            .filter(|id| !id.is_empty());
        let node = self.parameter_node(graph, previous)?;
        if matches!(self.focus, Focus::Pair(..)) && Self::not_sliding(node) {
            return None;
        }
        let param = studio.ws.definition(self.node)?.parameter(self.parameter)?;
        let value = node
            .config
            .get(self.parameter)
            .filter(|v| !v.is_null())
            .unwrap_or(&param.default_value)
            .as_u64()?;
        let trial = if value == self.trial {
            self.alternate
        } else {
            self.trial
        };
        Some((node.node_id.clone(), param.label.clone(), value, trial))
    }

    fn example(&self, row: &Value) -> Option<String> {
        let name = |key: &str| {
            row[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| clip(s, 22))
        };
        Some(match self.result {
            "frequency_table" => format!(
                "{} · 出现 {} 次，覆盖 {} 篇",
                name("term")?,
                row["tf"].as_u64()?,
                row["df"].as_u64()?
            ),
            "cooccurrence_table" => format!(
                "{} × {} · 共现 {} 次",
                name("term_a")?,
                name("term_b")?,
                row["cooccurrence_count"].as_u64()?
            ),
            _ => {
                let year = row["year"]
                    .as_i64()
                    .map(|y| format!("{y} 年 · "))
                    .unwrap_or_default();
                let measure = if row["contribution"].is_number() {
                    format!("贡献 {} 篇", display(&row["contribution"]))
                } else {
                    format!("{} 次", row["cooccurrence_count"].as_u64()?)
                };
                format!(
                    "{year}{} · {} · {measure}",
                    name("institution")?,
                    name("keyword")?
                )
            }
        })
    }

    fn snapshot<'a>(&self, run: &'a Value, key: &str) -> Option<Snapshot<'a>> {
        if run
            .get("status")
            .is_some_and(|status| status != "completed")
        {
            return None;
        }
        let artifact = rows(&run["artifacts"])
            .iter()
            .find(|a| a["result_key"] == key && a["kind"] == "table")?;
        let node = field(artifact, "node_id");
        let count = artifact["row_count"].as_u64()?;
        let preview = rows(&run["node_runs"])
            .iter()
            .find(|r| !node.is_empty() && r["node_id"] == node)
            .map(|r| rows(&r["output_previews"][self.port]["rows"]))
            .unwrap_or_default();
        Some(Snapshot {
            node,
            time: timestamp(field(run, "ended_at")),
            count,
            documents: run["processed_document_count"].as_u64(),
            preview: &preview[..preview.len().min(count.min(5) as usize)],
            observed: None,
        })
    }

    fn pair<'a>(&self, history: &'a [Value], key: &str) -> Option<(Snapshot<'a>, Snapshot<'a>)> {
        let [.., left, right] = history else {
            return None;
        };
        let b = self.snapshot(right, key)?;
        if b.node.is_empty() || left["workflow_id"] != right["workflow_id"] {
            return None;
        }
        // A copied branch can change its suffix when another node is moved.
        // Match identity, even if the old key is now assigned to its sibling.
        let old = rows(&left["artifacts"]).iter().find(|row| {
            row["node_id"] == b.node
                && row["kind"] == "table"
                && result_base(field(row, "result_key")) == self.result
        })?;
        let a = self.snapshot(left, field(old, "result_key"))?;
        (a.node == b.node).then_some((a, b))
    }

    fn parameter_change(&self, workspace: &Workspace) -> Option<String> {
        let project = workspace.current_project.as_ref()?;
        let (a, b) = self.pair(
            &project.run_history,
            self.key(project).unwrap_or(self.result),
        )?;
        let n = project.run_history.len();
        let previous = workspace.archived_workflow(n.checked_sub(2)?)?;
        let current = workspace.archived_workflow(n.checked_sub(1)?)?;
        let label = &workspace
            .definition(self.node)?
            .parameter(self.parameter)?
            .label;
        self.parameter_summary((&previous, a.node), (&current, b.node), label)
    }

    fn parameter_summary(
        &self,
        (before, a): (&Workflow, &str),
        (after, b): (&Workflow, &str),
        label: &str,
    ) -> Option<String> {
        if before.workflow_id != after.workflow_id || a != b {
            return None;
        }
        let left = self.parameter_node(before, Some(a))?;
        let right = self.parameter_node(after, Some(b))?;
        if left.node_id.is_empty() || left.node_id != right.node_id {
            return None;
        }
        let x = left.config[self.parameter].as_u64()?;
        let y = right.config[self.parameter].as_u64()?;
        Some(format!("{label} {x} → {y}。"))
    }

    fn comparison(&self, a: &Snapshot<'_>, b: &Snapshot<'_>) -> (String, String) {
        let (x, y) = (a.count, b.count);
        let diff = match y.cmp(&x) {
            std::cmp::Ordering::Greater => format!("增加 {} 行", y - x),
            std::cmp::Ordering::Less => format!("减少 {} 行", x - y),
            std::cmp::Ordering::Equal => "行数不变".to_owned(),
        };
        let title = format!("上次 {x} 行 → 本次 {y} 行，{diff}。");
        let scope = if matches!((a.documents, b.documents), (Some(x), Some(y)) if x != y) {
            "两次处理篇数不同，请先核对语料和抽样。"
        } else {
            ""
        };
        (
            title,
            format!("{scope}每次最多列出 5 条归档样例，未显示的条目仍可能在完整结果里。"),
        )
    }
    fn shared_row(&self, before: &Snapshot<'_>, after: &Snapshot<'_>) -> Option<String> {
        // Compare the same observation, never rows that merely share a rank.
        // Missing from either five-row preview does not mean a zero count.
        let example = |row: &&Value| self.matches(|k| &row[k]);
        let old = before.preview.iter().chain(before.observed).find(example)?;
        let new = after.preview.iter().chain(after.observed).find(example)?;
        if matches!(self.focus, Focus::Pair(..)) && old["count_unit"] != new["count_unit"] {
            return Some(format!(
                "{} 的共现单位已改变，先核对两次运行的计数方式。",
                self.observation()
            ));
        }
        let measure = if self.result == "frequency_table" {
            "tf"
        } else if self.number == 3
            && old["contribution"].is_number()
            && new["contribution"].is_number()
        {
            "contribution"
        } else {
            "cooccurrence_count"
        };
        if !old[measure].is_number() || !new[measure].is_number() {
            return None;
        }
        let (x, y) = (display(&old[measure]), display(&new[measure]));
        let mut line = format!(
            "{} 的{} {x} → {y}",
            self.observation(),
            results::column_name(measure)
        );
        let coverage = if matches!(self.focus, Focus::Pair(..)) {
            "document_support"
        } else {
            "df"
        };
        if let (Some(a), Some(b)) = (old[coverage].as_u64(), new[coverage].as_u64()) {
            line.push_str(&format!("，覆盖 {a} → {b} 篇"));
        }
        line.push('。');
        match self.focus {
            Focus::Term(_) if x == y && before.count != after.count => {
                line.push_str("词表行数变了，这个词的出现次数没变。");
            }
            Focus::Pair(..) if old["count_unit"] == "window" => {
                line.push_str("一个标题可命中多个窗口，覆盖篇数只计一篇。");
            }
            Focus::Institution { .. }
                if old["counting"] == "whole" && new["counting"] == "whole" =>
            {
                line.push_str("同一篇里重复出现，只要入选就按一篇计。");
            }
            _ => {}
        }
        Some(line)
    }
}

struct Snapshot<'a> {
    node: &'a str,
    time: String,
    count: u64,
    documents: Option<u64>,
    preview: &'a [Value],
    observed: Option<&'a Value>,
}

impl Snapshot<'_> {
    fn lines(&self, lesson: &Lesson) -> String {
        let mut total = format!("结果共 {} 行", self.count);
        if let Some(n) = self.documents {
            total.push_str(&format!(" · 处理 {n} 篇"));
        }
        let mut lines = vec![total];
        lines.extend(
            self.preview
                .iter()
                .filter_map(|row| lesson.example(row))
                .take(5),
        );
        lines.join("\n")
    }
}

pub(crate) fn probe(id: impl Into<String>, control: impl IntoElement) -> Div {
    probe_alias(id, None, control)
}

pub(crate) fn probe_alias(
    id: impl Into<String>,
    _alias: Option<String>,
    control: impl IntoElement,
) -> Div {
    let _id = id.into();
    let d = div().flex_shrink_0().child(control);
    #[cfg(feature = "capture")]
    let d = d.on_children_prepainted(move |bounds, _, cx| {
        if let Some(b) = bounds.first() {
            gpui_liquid_glass::capture::record(&_id, &[*b], cx);
            if let Some(alias) = &_alias {
                gpui_liquid_glass::capture::record(alias, &[*b], cx);
            }
        }
    });
    d
}

impl Studio {
    pub fn open_tutorial_result(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pr) = self.project() else {
            return false;
        };
        let Some(lesson) = active(self) else {
            return false;
        };
        if !pr
            .latest()
            .is_some_and(|run| run["workflow_id"] == self.graph.draft.workflow_id)
        {
            return false;
        }
        let Some(key) = lesson.key(pr).map(str::to_owned) else {
            self.notice.attention(format!(
                "没有可查看的{}行，请核对输入、节点和筛选条件",
                results::result_name(lesson.result)
            ));
            return false;
        };
        self.choose_result(key, w, cx);
        true
    }

    pub(crate) fn read_tutorial(
        &mut self,
        lesson: &Lesson,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = lesson
            .anchor_index(&self.ws.corpus)
            .and_then(|i| self.ws.corpus.get(i))
            .or_else(|| {
                self.ws
                    .corpus
                    .iter()
                    .find(|doc| !field(doc, "raw_text").trim().is_empty())
            });
        let Some(record) = doc.cloned() else {
            self.go(Page::Corpus, w, cx);
            return;
        };
        // Read exactly the same record and overlay as opening “全部字段”.
        self.document_info(&record, w, cx);
    }

    pub(crate) fn tune_tutorial(
        &mut self,
        lesson: &Lesson,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, label, previous, trial)) = lesson.target(self) else {
            self.go(Page::Workflow, w, cx);
            return;
        };
        self.graph.center(&id);
        self.edit_node(w, cx);
        if self.coach_field(lesson.parameter, w, cx)
            && let Some(e) = self.editor.as_mut()
        {
            // Use the same real field and scroll logic as a direct lookup.
            // The trial is a suggestion only. Keep the draft unchanged.
            e.coach_suggest(format!(
                "试着把「{label}」从 {previous} 改为 {trial}，再点「应用修改」。{}",
                lesson.change
            ));
        }
    }

    pub(crate) fn compare_tutorial(
        &mut self,
        lesson: &Lesson,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pr) = self.project().filter(|pr| lesson.can_compare(pr)) else {
            return;
        };
        // Use the same editable pair as selecting the latest history row.
        self.compare_form_at(pr.run_history.len() - 1, w, cx);
    }

    /// Explain only the exact pair that was compared. Summary and archived
    /// parameters never change the fields in the ordinary comparison receipt.
    pub(crate) fn explain_run_comparison(
        &mut self,
        result: &Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pr) = self.project() else {
            return;
        };
        let Some(lesson) = active(self) else {
            return;
        };
        let [.., left, right] = pr.run_history.as_slice() else {
            return;
        };
        if result["left_run_id"] != left["run_id"]
            || result["right_run_id"] != right["run_id"]
            || right["workflow_id"] != self.graph.draft.workflow_id
        {
            return;
        }
        let Some((mut a, mut b)) =
            lesson.pair(&pr.run_history, lesson.key(pr).unwrap_or(lesson.result))
        else {
            return;
        };
        if a.count > 0 {
            a.observed = self.reference_observation(left, a.node);
        }
        if b.count > 0 {
            b.observed = self.reference_observation(right, b.node);
        }
        let observation = lesson.shared_row(&a, &b).unwrap_or_else(|| {
            format!(
                "预览中没有可核对的同一行。请在完整表查找「{}」。",
                lesson.observation()
            )
        });
        let (summary, examples) = lesson.comparison(&a, &b);
        let summary = format!("{} · {summary}", results::result_name(lesson.result));
        let examples = format!(
            "{examples}\n上次 · {}\n{}\n本次 · {}\n{}",
            a.time,
            a.lines(lesson),
            b.time,
            b.lines(lesson)
        );
        let Some(id) = self.attach_reference_note(format!("{observation}{summary}{examples}"))
        else {
            return;
        };
        let ws = self.ws.clone();
        cx.spawn_in(w, async move |this, cx| {
            let source = ws.clone();
            let Some(parameter) = cx
                .background_spawn(async move { lesson.parameter_change(&source) })
                .await
            else {
                return;
            };
            let _ = this.update(cx, move |s, cx| {
                if Arc::ptr_eq(&s.ws, &ws) && s.editor.as_ref().is_some_and(|e| e.identity() == &id)
                {
                    s.attach_reference_note(format!("{observation}{parameter}{summary}{examples}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::{Focus, LESSONS, identify};
    use serde_json::{Value, json};
    use textflow_core::workflow::{Edge, Node, Workflow};

    #[test]
    fn comparison_summary_exposes_both_counts_and_checks_workflow_and_branch_identity() {
        let lesson = &LESSONS[0];
        let mut before = run(0, "freq", 400, json!([]));
        before["workflow_id"] = json!("a");
        let mut after = run(0, "freq", 148, json!([]));
        after["workflow_id"] = json!("b");
        let mut runs = vec![before, after];
        assert!(lesson.pair(&runs, lesson.result).is_none());
        runs[1]["workflow_id"] = json!("a");
        runs[1]["status"] = json!("failed");
        assert!(lesson.pair(&runs, lesson.result).is_none());
        runs[1]["status"] = json!("completed");
        let (a, b) = lesson.pair(&runs, lesson.result).unwrap();
        assert_eq!(
            lesson.comparison(&a, &b).0,
            "上次 400 行 → 本次 148 行，减少 252 行。"
        );
        assert!(lesson.comparison(&b, &a).0.ends_with("增加 252 行。"));
        assert!(lesson.comparison(&a, &a).0.ends_with("行数不变。"));
        runs[0]["artifacts"][0]["result_key"] = json!("frequency_table__2");
        runs[0]["artifacts"].as_array_mut().unwrap().push(json!({
            "node_id":"sibling","kind":"table","result_key":"frequency_table","row_count":11
        }));
        assert_eq!(lesson.pair(&runs, lesson.result).unwrap().0.count, 400);
    }

    #[test]
    fn parameter_comparisons_use_the_archived_producer_and_only_its_active_ancestors() {
        let node = |id: &str, kind: &str, config: Value| Node {
            node_id: id.into(),
            node_type: kind.into(),
            config,
            ..Default::default()
        };
        let edge = |from: &str, to: &str| Edge {
            from_node: from.into(),
            to_node: to.into(),
            ..Default::default()
        };
        let before = Workflow {
            workflow_id: "saved".into(),
            nodes: vec![
                node("sibling", "filter_terms", json!({"min_term_frequency":99})),
                node("cut", "filter_terms", json!({"min_term_frequency":2})),
                node("freq", "frequency_statistics", json!({})),
                node("other", "frequency_statistics", json!({})),
                node("csv", "save_csv", json!({})),
            ],
            edges: vec![
                edge("sibling", "other"),
                edge("cut", "freq"),
                edge("freq", "csv"),
                edge("other", "csv"),
            ],
            ..Default::default()
        };
        let lesson = &LESSONS[0];
        assert!(lesson.parameter_node(&before, None).is_none());
        let summary = |after: &Workflow| {
            lesson.parameter_summary((&before, "freq"), (after, "freq"), "最小词频")
        };
        let mut after = before.clone();
        after.nodes[1].config["min_term_frequency"] = json!(8);
        assert_eq!(summary(&after).as_deref(), Some("最小词频 2 → 8。"));
        after.edges.push(edge("sibling", "freq"));
        assert!(summary(&after).is_none());
        after.edges.pop();
        after.nodes[1].ui_state = json!({"bypassed":true});
        assert!(summary(&after).is_none());
        after.nodes[1].ui_state = json!({});
        after.nodes[1].config = json!({});
        assert!(summary(&after).is_none());
        after.nodes[1].config = json!({"min_term_frequency":12});
        after.workflow_id = "different".into();
        assert!(summary(&after).is_none());
        let mut co = Workflow {
            nodes: vec![node(
                "co",
                "cooccurrence_analysis",
                json!({"cooccurrence_window":6}),
            )],
            ..Default::default()
        };
        assert_eq!(LESSONS[1].parameter_node(&co, None).unwrap().node_id, "co");
        assert!(!LESSONS[1].window_disabled(&co));
        co.nodes[0].config["cooccurrence_unit"] = json!("sentence");
        assert!(LESSONS[1].window_disabled(&co));
        co.nodes[0].config["cooccurrence_unit"] = json!("window");
        assert!(!LESSONS[1].window_disabled(&co));
        co.nodes[0].ui_state = json!({"bypassed":true});
        assert!(LESSONS[1].parameter_node(&co, Some("co")).is_none());
    }

    #[test]
    fn reference_projects_require_current_ids_and_matching_workflows() {
        for lesson in &LESSONS {
            assert!(lesson.owns_workflow(&format!("workflow-{}", lesson.slug)));
            assert!(!lesson.owns_workflow("workflow-own"));
            assert!(!lesson.owns_workflow(&format!("workflow-{}-copy", lesson.slug)));
            assert!(!lesson.owns_workflow(lesson.slug));
            assert_eq!(identify(lesson.id, "").unwrap().number, lesson.number);
            assert_eq!(
                identify(lesson.id, lesson.slug).unwrap().number,
                lesson.number
            );
            assert!(identify(lesson.id, "older-revision").is_none());
            assert!(identify("ordinary", lesson.slug).is_none());
        }
        assert!(identify("project-1e552b90d841", "").is_none());
    }

    #[test]
    fn reading_uses_the_original_record_and_checks_the_displayed_title() {
        let lesson = &LESSONS[0];
        let word = lesson.focus.query();
        let mut docs = vec![json!({"doc_id":"other","raw_text":word}); 360];
        assert_eq!(lesson.anchor_index(&docs), None);
        docs[350] =
            json!({"doc_id":lesson.document, "raw_text":format!("{} {word}", "a".repeat(1600))});
        assert_eq!(lesson.anchor_index(&docs), None);
        docs[350]["raw_text"] = json!(word.to_ascii_uppercase());
        assert_eq!(lesson.anchor_index(&docs), Some(350));
        assert_eq!(
            Focus::title_count(
                "Optical Disk Technology Spaceflight Optical Disk Recorder (SODR)",
                "optical"
            ),
            2
        );
        docs[350]["raw_text"] = json!(format!("{word}s"));
        assert_eq!(lesson.anchor_index(&docs), None);
        let Focus::Pair(a, b) = LESSONS[1].focus else {
            unreachable!()
        };
        assert!(!LESSONS[1].focus.in_title(a));
        assert!(LESSONS[1].focus.in_title(&format!("{a}–{b}")));
    }

    fn run(n: usize, node: &str, count: usize, rows: Value) -> Value {
        let lesson = &LESSONS[n];
        json!({
            "artifacts":[{"kind":"table","result_key":lesson.result,"node_id":node,"row_count":count}],
            "node_runs":[{"node_id":node,"output_previews":{(lesson.port):{"rows":rows}}}]
        })
    }

    #[test]
    fn comparison_warns_about_different_sample_sizes_and_keeps_missing_counts_unknown() {
        let lesson = &LESSONS[1];
        let mut before = run(1, "co", 17, json!([]));
        let mut after = run(1, "co", 9, json!([]));
        before["processed_document_count"] = json!(180);
        let a = lesson.snapshot(&before, lesson.result).unwrap();
        assert_eq!(a.lines(lesson), "结果共 17 行 · 处理 180 篇");
        let unknown = lesson.snapshot(&after, lesson.result).unwrap();
        assert_eq!(unknown.lines(lesson), "结果共 9 行");
        assert!(!lesson.comparison(&a, &unknown).1.contains("篇数不同"));
        after["processed_document_count"] = json!(100);
        let b = lesson.snapshot(&after, lesson.result).unwrap();
        assert!(lesson.comparison(&a, &b).1.contains("篇数不同"));
        assert!(!lesson.comparison(&a, &a).1.contains("篇数不同"));
    }

    #[test]
    fn comparisons_match_actual_pairs_even_when_order_changes_or_a_table_empties() {
        let lesson = &LESSONS[1];
        let Focus::Pair(a, b) = lesson.focus else {
            unreachable!()
        };
        let before = run(
            1,
            "paired",
            18,
            json!([{"term_a":a,"term_b":b,"cooccurrence_count":8,"document_support":3}]),
        );
        let after = run(
            1,
            "paired",
            11,
            json!([
                {"term_a":"other","term_b":b,"cooccurrence_count":7},
                {"term_a":b,"term_b":a,"cooccurrence_count":4,"document_support":2},
            ]),
        );
        let mut history = vec![before, after];
        let (a, b) = lesson.pair(&history, lesson.result).unwrap();
        assert_eq!((a.count, b.count), (18, 11));
        assert!(
            lesson
                .shared_row(&a, &b)
                .unwrap()
                .contains("8 → 4，覆盖 3 → 2 篇")
        );
        assert!(lesson.pair(&history, "cooccurrence_table__2").is_none());
        history.push(run(1, "paired", 0, json!([])));
        let (a, b) = lesson.pair(&history, lesson.result).unwrap();
        assert!(lesson.shared_row(&a, &b).is_none());
        assert_eq!(b.count, 0);
        history.push(run(1, "other", 2, json!([])));
        assert!(lesson.pair(&history, lesson.result).is_none());
    }

    #[test]
    fn selected_row_can_supply_a_missing_preview_but_never_override_it() {
        let lesson = &LESSONS[0];
        let word = lesson.focus.query();
        let left = run(0, "output", 20, json!([{"term":word,"tf":7,"df":5}]));
        let right = run(0, "output", 12, json!([{"term":"other","tf":4,"df":3}]));
        let mut a = lesson.snapshot(&left, lesson.result).unwrap();
        let mut b = lesson.snapshot(&right, lesson.result).unwrap();
        assert!(lesson.shared_row(&a, &b).is_none());
        let picked = json!({"term":word,"tf":6,"df":5});
        b.observed = Some(&picked);
        a.observed = Some(&picked);
        assert!(lesson.shared_row(&a, &b).unwrap().contains("7 → 6"));
        let unrelated = json!({"term":"other","tf":99,"df":5});
        b.observed = Some(&unrelated);
        assert!(lesson.shared_row(&a, &b).is_none());
    }

    #[test]
    fn institution_comparison_does_not_merge_years_or_infer_missing_counts() {
        let lesson = &LESSONS[2];
        let row = |year| json!({"institution":"研究院","keyword":"铁","year":year,"cooccurrence_count":7});
        let history = vec![
            run(2, "rel", 1, json!([row(2023)])),
            run(2, "rel", 1, json!([row(2024)])),
        ];
        let (a, b) = lesson.pair(&history, lesson.result).unwrap();
        assert!(lesson.shared_row(&a, &b).is_none());
        assert!(a.lines(lesson).contains("2023 年"));
        assert!(
            LESSONS[0]
                .example(&json!({"term":"tracking","tf":3}))
                .is_none()
        );
        assert_eq!(
            LESSONS[0]
                .example(&json!({"term":"tracking","tf":3,"df":2}))
                .unwrap(),
            "tracking · 出现 3 次，覆盖 2 篇"
        );
    }

    #[test]
    fn institution_example_wins_over_a_changed_first_row_and_missing_means_unknown() {
        let lesson = &LESSONS[2];
        let Focus::Institution {
            name,
            year,
            keyword,
        } = lesson.focus
        else {
            unreachable!()
        };
        let item = |keyword, year, count| {
            json!({
                "institution":name,"year":year,"keyword":keyword,"cooccurrence_count":count
            })
        };
        let before = run(
            2,
            "rel",
            3,
            json!([item("other", year, 1), item(keyword, year, 3)]),
        );
        let after = run(
            2,
            "rel",
            3,
            json!([item("other", year, 5), item(keyword, year, 1)]),
        );
        let missing = run(
            2,
            "rel",
            3,
            json!([item(keyword, year + 1, 7), item("other", year, 4)]),
        );
        let a = lesson.snapshot(&before, lesson.result).unwrap();
        let b = lesson.snapshot(&after, lesson.result).unwrap();
        let c = lesson.snapshot(&missing, lesson.result).unwrap();
        let line = lesson.shared_row(&a, &b).unwrap();
        assert!(line.contains(&lesson.observation()) && line.contains("3 → 1"));
        assert!(!line.contains("other"));
        assert!(lesson.shared_row(&a, &c).is_none());
        assert!(lesson.shared_row(&c, &c).is_none());
    }

    #[test]
    fn frequent_example_stays_visible_even_when_a_lower_ranked_term_changes() {
        let lesson = &LESSONS[0];
        let word = lesson.focus.query();
        let item = |term, tf| json!({"term":term,"tf":tf,"df":180});
        let before = run(0, "freq", 400, json!([item("other", 306), item(word, 360)]));
        let after = run(0, "freq", 148, json!([item(word, 360), item("other", 300)]));
        let a = lesson.snapshot(&before, lesson.result).unwrap();
        let b = lesson.snapshot(&after, lesson.result).unwrap();
        let line = lesson.shared_row(&a, &b).unwrap();
        assert!(line.contains(word) && line.contains("360 → 360") && line.contains("180 → 180 篇"));
    }

    #[test]
    fn institution_comparison_uses_the_visible_contribution_column_when_weights_differ() {
        let lesson = &LESSONS[2];
        let Focus::Institution {
            name,
            year,
            keyword,
        } = lesson.focus
        else {
            unreachable!()
        };
        let sample = |weight: f64| {
            run(
                2,
                "rel",
                1,
                json!([{
                    "institution":name, "year":year, "keyword":keyword,
                    "cooccurrence_count":3, "contribution":weight
                }]),
            )
        };
        let left = sample(3.0);
        let right = sample(1.5);
        let a = lesson.snapshot(&left, lesson.result).unwrap();
        let b = lesson.snapshot(&right, lesson.result).unwrap();
        assert!(
            lesson
                .shared_row(&a, &b)
                .unwrap()
                .contains("贡献篇数 3 → 1.5")
        );
    }
}
