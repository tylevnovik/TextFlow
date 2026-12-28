//! Reference-project actions invoked by the assistant. The project overview
//! stays the same as for any other project.
use super::*;
use std::sync::Arc;
use textflow_core::result_base;

pub(crate) struct Lesson {
    pub(crate) number: usize,
    id: &'static str,
    slug: &'static str,
    name: &'static str,
    pub(crate) question: &'static str,
    anchor: &'static str,
    read: &'static str,
    look: &'static str,
    change: &'static str,
    result: &'static str,
    port: &'static str,
    producer: &'static str,
    node: &'static str,
    parameter: &'static str,
    trial: u64,
    alternate: u64,
}

const LESSONS: [Lesson; 3] = [
    Lesson {
        number: 1,
        id: "project-1e552b90d841",
        slug: "sample-01-wos-paper-keyword-topic",
        name: "示例 01 - WoS论文关键词与主题流程",
        question: "稀土论文里，哪些高频词也出现在多篇论文中？",
        anchor: "circular",
        read: "数一数第一篇里的 circular。运行后在词频表选中它，按 Ctrl+E 核对原文。",
        look: "看“词频”知道这个词出现了几次，看“文档频次”知道有几篇文章用了它。",
        change: "对照词频表总行数。高频词不变时，低频词也可能被筛掉。",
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
        id: "project-0c3ee4912280",
        slug: "sample-02-incopat-patent-technology-graph",
        name: "示例 02 - IncoPat专利技术识别与图分析",
        question: "同一篇专利里，一对词能算几次共现？",
        anchor: "维修网络",
        read: "找出第一篇的“维修网络”。运行后选中“维修 × 网络”，按 Ctrl+E 查看命中的窗口。",
        look: "共现次数统计包含两个词的滑动窗口。同一篇专利可以命中多个窗口。",
        change: "比较同一词对的共现次数。缩小窗口后，相隔较远的词可能无法同时出现。",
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
        id: "project-2f274eb1bc08",
        slug: "sample-03-paper-patent-integrated-map",
        name: "示例 03 - 论文专利融合分析流程",
        question: "合并论文与专利后，各机构常出现哪些关键词？",
        anchor: "North network",
        read: "找到第一篇中的 North，记下机构和年份。对照另一来源的机构。运行后在表中查找 north。",
        look: "在表格里按机构和年份查关键词。上方条形图按机构汇总，数值可能更大。",
        change: "按同一机构、年份和词比较次数。每篇少选几个词，部分组合可能消失。",
        result: "institution_keyword_cooccurrence",
        port: "institution_keyword_table",
        producer: "institution_keyword_analysis",
        node: "keyword_extraction",
        parameter: "top_k_per_doc",
        trial: 3,
        alternate: 6,
    },
];

fn identify(id: &str, name: &str, description: &str, slug: &str) -> Option<&'static Lesson> {
    // Project summaries have no settings. Match historical bundled identities
    // explicitly, never a generic name prefix or a user's choice of import type.
    LESSONS.iter().find(|t| {
        id == t.id || slug == t.slug || (name == t.name && description.starts_with("教学模拟数据"))
    })
}

pub(crate) fn summary(pr: &model::Summary) -> Option<&'static Lesson> {
    identify(&pr.id, &pr.name, &pr.description, "")
}

pub(crate) fn project(pr: &Project) -> Option<&'static Lesson> {
    identify(
        &pr.id,
        &pr.name,
        &pr.description,
        field(&pr.settings["sample_project"], "slug"),
    )
}

// Prefer a term near the start of the full document. Keep the lookup
// bounded even when a reference project has grown into a much larger corpus.
fn anchor_index(corpus: &[Value], anchor: &str) -> Option<usize> {
    corpus
        .iter()
        .take(12)
        .position(|doc| clip(field(doc, "raw_text"), 1600).contains(anchor))
}

fn examples<'a>(corpus: &'a [Value], anchor: &str) -> Vec<&'a Value> {
    // Read from the live project, including edited documents. Rotate across
    // source profiles before using another document from the same profile.
    let mut selected = vec![];
    let mut rest = vec![];
    let start = anchor_index(corpus, anchor).unwrap_or(0);
    let (head, tail) = corpus.split_at(start);
    for doc in tail.iter().chain(head) {
        if field(doc, "raw_text").trim().is_empty() {
            continue;
        }
        if selected
            .iter()
            .all(|&other| field(other, "source_profile") != field(doc, "source_profile"))
        {
            selected.push(doc);
        } else if rest.len() < 2 {
            rest.push(doc);
        }
        if selected.len() == 3 || (selected.len() == 2 && !rest.is_empty()) {
            break;
        }
    }
    selected.extend(rest.into_iter().take(3 - selected.len()));
    selected
}

impl Lesson {
    pub(crate) fn read_hint(&self, studio: &Studio) -> String {
        let tip = if anchor_index(&studio.ws.corpus, self.anchor).is_some() {
            self.read
        } else {
            self.look
        };
        let sample = if studio
            .graph
            .draft
            .nodes
            .iter()
            .any(|node| node.node_type == "sample_corpus" && !node.bypassed())
        {
            "流程会抽样，选读的原文未必入选。"
        } else {
            ""
        };
        format!("{}{tip}{sample}", self.question)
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
        self.pair(
            &project.run_history,
            self.key(project).unwrap_or(self.result),
        )
        .is_some()
    }

    fn key<'a>(&self, project: &'a Project) -> Option<&'a str> {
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
                format!(
                    "{year}{} · {} · {} 次",
                    name("institution")?,
                    name("keyword")?,
                    row["cooccurrence_count"].as_u64()?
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
        let shared = self.shared_row(a, b).unwrap_or_default();
        let scope = if matches!((a.documents, b.documents), (Some(x), Some(y)) if x != y) {
            "两次处理篇数不同，请先核对语料和抽样。"
        } else {
            ""
        };
        (
            title,
            format!("{scope}{shared}每次最多列出 5 条归档样例，未显示的条目仍可能在完整结果里。"),
        )
    }
    fn shared_row(&self, before: &Snapshot<'_>, after: &Snapshot<'_>) -> Option<String> {
        // Compare the same observation, never rows that merely share a rank.
        let (keys, measure): (&[&str], _) = match self.result {
            "frequency_table" => (&["term"], "tf"),
            "cooccurrence_table" => (&["term_a", "term_b"], "cooccurrence_count"),
            _ => (&["institution", "keyword", "year"], "cooccurrence_count"),
        };
        let mut first = None;
        for old in before.preview.iter().take(5) {
            if self.example(old).is_none() {
                continue;
            }
            let Some(new) = after
                .preview
                .iter()
                .take(5)
                .find(|r| keys.iter().all(|&k| old[k] == r[k]))
            else {
                continue;
            };
            let (Some(a), Some(b)) = (old[measure].as_u64(), new[measure].as_u64()) else {
                continue;
            };
            let name = keys
                .iter()
                .map(|&k| string(&old[k]))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let unit = results::column_name(measure);
            let line = if a == b {
                format!("{}的{unit}仍为 {a}。", clip(&name, 55))
            } else {
                format!("{}的{unit}从 {a} 变为 {b}。", clip(&name, 55))
            };
            if a != b {
                return Some(line);
            }
            first.get_or_insert(line);
        }
        first
    }
}

struct Snapshot<'a> {
    node: &'a str,
    time: String,
    count: u64,
    documents: Option<u64>,
    preview: &'a [Value],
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
        let Some(lesson) = project(pr) else {
            return false;
        };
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
        let docs = examples(&self.ws.corpus, lesson.anchor);
        let Some(&doc) = docs.first() else {
            self.go(Page::Corpus, w, cx);
            return;
        };
        let mut note = lesson.read_hint(self);
        for doc in &docs {
            let source = match field(doc, "source_profile") {
                "wos" => "WoS",
                "incopat" => "IncoPat",
                other => other,
            };
            note.push_str(&format!(
                "\n{} · {} · {}",
                source,
                field(doc, "doc_id"),
                clip(field(doc, "raw_text"), 100)
            ));
        }
        let record = doc.clone();
        self.document_info(&record, w, cx);
        self.attach_reference_note(note);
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
        let Some(lesson) = project(pr) else {
            return;
        };
        let [.., left, right] = pr.run_history.as_slice() else {
            return;
        };
        if result["left_run_id"] != left["run_id"] || result["right_run_id"] != right["run_id"] {
            return;
        }
        let Some((a, b)) = lesson.pair(&pr.run_history, lesson.key(pr).unwrap_or(lesson.result))
        else {
            return;
        };
        let (summary, examples) = lesson.comparison(&a, &b);
        let summary = format!("{} · {summary}", results::result_name(lesson.result));
        let examples = format!(
            "{examples}\n上次 · {}\n{}\n本次 · {}\n{}",
            a.time,
            a.lines(lesson),
            b.time,
            b.lines(lesson)
        );
        let Some(id) = self.attach_reference_note(format!("{summary}{examples}")) else {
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
                    s.attach_reference_note(format!("{summary}{parameter}{examples}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::{LESSONS, examples, identify};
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
        co.nodes[0].ui_state = json!({"bypassed":true});
        assert!(LESSONS[1].parameter_node(&co, Some("co")).is_none());
    }

    #[test]
    fn teaching_identity_uses_bundled_ids_or_explicit_sample_metadata() {
        for lesson in &LESSONS {
            for visible in [
                identify(lesson.id, "重命名后的示例", "", ""),
                identify("legacy", "旧版教学项目", "", lesson.slug),
                identify("new-id", lesson.name, "教学模拟数据，仅供练习", ""),
            ] {
                assert_eq!(visible.unwrap().number, lesson.number);
            }
            assert!(identify("ordinary", lesson.name, "自己的研究", "").is_none());
        }
        assert!(identify("other", "示例 01", "教学模拟数据", "unknown").is_none());
    }

    #[test]
    fn initial_reading_samples_different_sources_and_keeps_real_content() {
        let corpus = vec![
            json!({"source_profile":"wos","raw_text":"  "}),
            json!({"source_profile":"wos","raw_text":"a"}),
            json!({"source_profile":"wos","raw_text":"b"}),
            json!({"source_profile":"wos","raw_text":"c"}),
            json!({"source_profile":"incopat","raw_text":"专利"}),
        ];
        assert_eq!(examples(&corpus[..1], "missing").len(), 0);
        assert_eq!(
            examples(&corpus[..4], "missing"),
            vec![&corpus[1], &corpus[2], &corpus[3]]
        );
        assert_eq!(
            examples(&corpus, "missing"),
            vec![&corpus[1], &corpus[4], &corpus[2]]
        );
        assert_eq!(
            examples(&corpus, "c"),
            vec![&corpus[3], &corpus[4], &corpus[1]]
        );
    }

    #[test]
    fn reading_hint_only_names_a_term_within_the_displayed_excerpt() {
        let mut docs = vec![json!({"raw_text":"普通记录"}); 13];
        docs[0] = json!({"raw_text":format!("{}轨道交通","文".repeat(1600))});
        docs[12] = json!({"raw_text":"轨道交通"});
        assert_eq!(super::anchor_index(&docs, "轨道交通"), None);
        docs[11] = json!({"raw_text":"轨道交通"});
        assert_eq!(super::anchor_index(&docs, "轨道交通"), Some(11));
        assert_eq!(
            examples(&docs, "轨道交通").first().copied(),
            Some(&docs[11])
        );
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
        let before = run(
            1,
            "paired",
            18,
            json!([{"term_a":"磁体","term_b":"材料","cooccurrence_count":8}]),
        );
        let after = run(
            1,
            "paired",
            11,
            json!([
                {"term_a":"专利","term_b":"材料","cooccurrence_count":7},
                {"term_a":"磁体","term_b":"材料","cooccurrence_count":4},
            ]),
        );
        let mut history = vec![before, after];
        let (a, b) = lesson.pair(&history, lesson.result).unwrap();
        assert_eq!((a.count, b.count), (18, 11));
        assert!(lesson.shared_row(&a, &b).unwrap().contains("从 8 变为 4"));
        assert!(lesson.pair(&history, "cooccurrence_table__2").is_none());
        history.push(run(1, "paired", 0, json!([])));
        let (a, b) = lesson.pair(&history, lesson.result).unwrap();
        assert!(lesson.shared_row(&a, &b).is_none());
        assert_eq!(b.count, 0);
        history.push(run(1, "other", 2, json!([])));
        assert!(lesson.pair(&history, lesson.result).is_none());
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
}
