//! Verify the first-run guide through its visible buttons in a clean workspace.
use super::*;
use std::fmt::Write as _;

pub(super) const CHECKPOINT_COLUMNS: &str =
    "course,step,action,page,documents,nodes,edges,runs,table,rows\n";

const LESSON: [&str; 18] = [
    "preview",
    "mapping",
    "import",
    "sheet",
    "phrase",
    "inputs",
    "preparation",
    "statistics",
    "links",
    "layout",
    "saved",
    "run",
    "selection",
    "evidence",
    "tuned",
    "rerun",
    "comparison",
    "export",
];

struct Practice {
    name: &'static str,
    title: &'static str,
    phrase: &'static str,
    analysis: &'static str,
    table: &'static str,
    nodes: usize,
    parameter: &'static str,
    initial: u64,
    trial: u64,
}

const PRACTICES: [Practice; 3] = [
    Practice {
        name: "transport",
        title: "轨道交通早高峰换乘调查",
        phrase: "轨道交通",
        analysis: "frequency_statistics",
        table: "frequency_table",
        nodes: 9,
        parameter: "min_term_frequency",
        initial: 1,
        trial: 3,
    },
    Practice {
        name: "patents",
        title: "电池液冷板的分流结构",
        phrase: "液冷板",
        analysis: "cooccurrence_analysis",
        table: "cooccurrence_table",
        nodes: 9,
        parameter: "cooccurrence_window",
        initial: 5,
        trial: 2,
    },
    Practice {
        name: "institutions",
        title: "雨水花园的土壤渗透试验",
        phrase: "雨水花园",
        analysis: "institution_keyword_analysis",
        table: "institution_keyword_cooccurrence",
        nodes: 10,
        parameter: "top_k_per_doc",
        initial: 10,
        trial: 3,
    },
];

fn table_rows(run: &Value, table: &str) -> Option<u64> {
    rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == table && a["kind"] == "table")?["row_count"]
        .as_u64()
}

fn blank_project(s: &Studio) -> bool {
    s.page == Page::Corpus
        && s.ws.corpus.is_empty()
        && s.graph.draft.nodes.is_empty()
        && s.graph.draft.edges.is_empty()
        && !s.graph.dirty
        && s.project().is_some_and(|p| {
            overview::tutorial::project(p).is_none()
                && p.source_files.is_empty()
                && p.run_history.is_empty()
                && p.result_counts.values().all(|count| *count == 0)
                && p.dictionary_set.collections.len() == 8
                && p.dictionary_set
                    .collections
                    .values()
                    .all(|group| group.tables.is_empty())
        })
}

fn blank_form(s: &Studio) -> bool {
    s.editor.as_ref().is_some_and(|e| {
        e.form.title == "新建项目"
            && e.line_input("name").is_some()
            && e.form
                .fields
                .iter()
                .any(|item| item.key == "starter" && item.value == "false")
    })
}

fn selected_example(s: &Studio, course: &Practice) -> bool {
    let Some(row) = s.selected() else {
        return false;
    };
    if s.page != Page::Results || s.analysis.key != course.table || s.analysis.quick.is_some() {
        return false;
    }
    match course.table {
        "frequency_table" => row["term"] == course.phrase,
        "cooccurrence_table" => {
            let pair = [field(&row, "term_a"), field(&row, "term_b")];
            pair.contains(&course.phrase) && pair.contains(&"电池")
        }
        _ => {
            !field(&row, "keyword").is_empty()
                && !field(&row, "institution").is_empty()
                && row["cooccurrence_count"].as_u64().is_some_and(|n| n > 0)
        }
    }
}

fn evidence(s: &Studio, course: &Practice, selected: &Value) -> bool {
    let Some(reader) = s.analysis.evidence.as_ref() else {
        return false;
    };
    let data = &reader.data;
    if data.occurrences == 0 || data.documents.is_empty() || data.result_key != s.analysis.key {
        return false;
    }
    let note = s.coach_instruction();
    if !note.contains(&data.documents[reader.doc].id) {
        return false;
    }
    match course.table {
        "frequency_table" => {
            data.target.term == course.phrase
                && selected["tf"] == data.occurrences
                && selected["df"] == data.documents.len()
        }
        "cooccurrence_table" => {
            data.window == Some(course.initial as usize)
                && selected["term_a"] == data.target.term
                && data.target.second.as_deref() == selected["term_b"].as_str()
                && selected["cooccurrence_count"] == data.occurrences
        }
        _ => {
            data.result_key == "keyword_result"
                && data.documents.len() == 1
                && selected["keyword"] == data.target.term
                && s.selected().is_some_and(|row| {
                    row["scope"] == "doc" && row["doc_id"] == data.documents[0].id
                })
                && s.ws.corpus.iter().any(|doc| {
                    doc["doc_id"] == data.documents[0].id
                        && doc["institution"] == selected["institution"]
                        && doc["year"] == selected["year"]
                })
        }
    }
}

fn check_export(export: &Value) -> Result<()> {
    ensure!(
        rows(&export["missing_formats"]).is_empty(),
        "missing export format"
    );
    for extension in ["csv", "xlsx", "png", "html"] {
        let path = rows(&export["files"])
            .iter()
            .map(|file| std::path::Path::new(field(file, "path")))
            .find(|path| path.extension().is_some_and(|ext| ext == extension))
            .with_context(|| format!("missing {extension} export"))?;
        ensure!(path.metadata()?.len() > 0, "empty {extension} export");
    }
    Ok(())
}

pub(super) fn playback_checkpoint(
    s: &Studio,
    step: usize,
    project: &str,
    selected: &mut Value,
    report: &mut String,
) -> Result<()> {
    let practice = s
        .coach
        .active_course()
        .and_then(|i| PRACTICES.get(i))
        .context("missing course at playback checkpoint")?;
    checkpoint(s, step, project, practice, selected, report)?;
    if step == 13 {
        *selected = s
            .selected()
            .context("missing selected lesson row")?
            .into_owned();
    }
    Ok(())
}

/// Verify the effects of the ordinary project operations, independently of
/// the guide's own criteria for advancing to the next step.
fn checkpoint(
    s: &Studio,
    step: usize,
    project: &str,
    course: &Practice,
    selected: &Value,
    report: &mut String,
) -> Result<()> {
    let p = s.project().context("coach lost the active project")?;
    ensure!(p.id == project, "the coach switched projects");
    let draft = &s.graph.draft;
    let sheets = || {
        p.dictionary_set
            .collections
            .get("phrase_lexicon")
            .and_then(|group| group.tables.first())
    };
    let has = |kind: &str| draft.nodes.iter().any(|node| node.node_type == kind);
    let count = |run: &Value| table_rows(run, course.table);
    let passed = match step {
        1 => {
            s.import.active
                && s.import.preview["samples"][0]["count"] == 18
                && s.ws.corpus.is_empty()
                && rows(&s.import.template["text_build"]["fields"]).len() == 1
        }
        2 => {
            s.import.active
                && s.ws.corpus.is_empty()
                && rows(&s.import.template["text_build"]["fields"]).len() == 2
                && rows(&s.import.preview["samples"][0]["examples"][0]["text_sources"]).len() == 2
        }
        3 => {
            !s.import.active
                && s.ws.corpus.len() == 18
                && s.ws.corpus.iter().any(|doc| {
                    let text = field(doc, "raw_text");
                    text.starts_with(course.title) && text.contains(course.phrase)
                })
        }
        4 => sheets().is_some_and(|sheet| sheet.entry_count == 0 && sheet.editable),
        5 => {
            sheets().is_some_and(|sheet| sheet.entry_count == 1)
                && rows(&s.dict.loaded["entries"])
                    .iter()
                    .any(|entry| entry["source"] == course.phrase && entry["enabled"] == true)
        }
        6 => draft.nodes.len() == 2 && has("corpus_input") && has("dictionary_input"),
        7 => draft.nodes.len() == 7 && has("clean_text") && has("tokenize") && has("filter_terms"),
        8 => draft.nodes.len() == course.nodes && has(course.analysis) && has("save_csv"),
        9 => draft.edges.len() == course.nodes - 1 && s.graph.dirty,
        10 => {
            draft.edges.len() == course.nodes - 1
                && draft.edges.iter().all(|edge| {
                    draft
                        .node(&edge.from_node)
                        .zip(draft.node(&edge.to_node))
                        .is_some_and(|(a, b)| a.position.x < b.position.x)
                })
        }
        11 => !s.graph.dirty && s.ws.workflow() == Some(draft) && p.run_history.is_empty(),
        12 | 16 => {
            let run = p.latest().context("missing saved run")?;
            let n = count(run).with_context(|| format!("missing {}", course.table))?;
            let correct_run = if step == 12 {
                p.run_history.len() == 1
            } else {
                p.run_history.len() == 2
                    && count(&p.run_history[0]).is_some_and(|old| old > n)
                    && p.run_history[0]["workflow_hash"] != run["workflow_hash"]
            };
            correct_run
                && run["status"] == "completed"
                && run["processed_document_count"] == 18
                && n > 0
                && !s.graph.dirty
        }
        13 => selected_example(s, course),
        14 => evidence(s, course, selected),
        15 => {
            s.graph.dirty
                && draft
                    .nodes
                    .iter()
                    .any(|n| n.config[course.parameter] == course.trial)
        }
        17 => s.editor.as_ref().is_some_and(|editor| {
            let summary = s.coach_instruction();
            let fields = &editor.form.fields;
            editor.form.title == "运行对比"
                && p.run_history.len() == 2
                && fields.iter().all(|f| f.label != "这次改动的影响")
                && fields.iter().any(|f| {
                    f.label == "执行统计"
                        && f.value
                            .lines()
                            .any(|line| line.starts_with("处理文档") && line.contains("18 → 18"))
                })
                && fields
                    .iter()
                    .any(|f| f.label == "流程配置" && f.value == "流程版本有变化")
                && match course.name {
                    "transport" => summary.contains("仍出现 17 次，覆盖 13 篇"),
                    "patents" => summary.contains("从 24 次变为 8 次"),
                    "institutions" => {
                        summary.contains("从 8 行变为 0 行") && summary.contains("R01 原排第 7")
                    }
                    _ => false,
                }
                && count(&p.run_history[0])
                    .zip(count(&p.run_history[1]))
                    .is_some_and(|(a, b)| summary.contains(&format!("上次 {a}，本次 {b}")))
                && fields.last().is_some_and(|field_pair| {
                    let a = field(&p.run_history[0], "run_id");
                    let b = field(&p.run_history[1], "run_id");
                    !a.is_empty() && !b.is_empty() && field_pair.value == format!("{a}\n{b}")
                })
        }),
        18 => {
            check_export(s.export.as_ref().context("no saved export")?)?;
            s.editor
                .as_ref()
                .is_some_and(|editor| editor.form.title.starts_with("导出完成"))
        }
        _ => false,
    };
    ensure!(
        passed,
        "{} step {step} did not produce the expected result on {:?}, notice {:?}, editor {:?}",
        course.name,
        s.page,
        s.notice.failure(),
        s.editor.as_ref().map(|e| &e.form.title)
    );
    writeln!(
        report,
        "{},{step},{},{:?},{},{},{},{},{},{}",
        course.name,
        LESSON[step - 1],
        s.page,
        s.ws.corpus.len(),
        draft.nodes.len(),
        draft.edges.len(),
        p.run_history.len(),
        course.table,
        p.latest().and_then(count).unwrap_or_default()
    )?;
    Ok(())
}

impl Host {
    /// Controls on the card must be reachable within its own bounds, not
    /// merely present somewhere in the window's off-screen layout.
    pub(super) fn coach_card_button(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        let card = self.visible_target("coach-panel", 0, cx)?;
        let button = self.visible_target(id, 0, cx)?;
        ensure!(
            card.contains(&button.center()),
            "{id} {button:?} is outside card {card:?}"
        );
        capture::checked_click(self.h, id, 0, (12., 12.), cx)
    }

    pub(super) fn coach_collapsed(&self, cx: &mut AsyncApp) -> Result<()> {
        // visible_target redraws first, so a dismissed card cannot leave an old probe.
        self.visible_target("coach-open", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, cx| !s.coach.visible()
                && !s.coach.welcome
                && !cx
                    .global::<capture::Preview>()
                    .rects
                    .contains_key("coach-panel"))?,
            "expected only the floating assistant button"
        );
        Ok(())
    }

    pub(super) async fn open_reference(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_card_button("coach-reference", cx)?;
        self.ready(cx).await?;
        self.visible_target("coach-open", 0, cx)?;
        self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.orb_reference_hint().is_some())?,
            "choosing a reference project should keep the assistant open on this overview"
        );
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.welcome
                && !s.coach.visible()
                && s.page == Page::Overview
                && s.project().and_then(overview::tutorial::project).is_some()
                && !s.ws.corpus.is_empty())?,
            "the welcome screen did not open a teaching project"
        );
        Ok(())
    }

    // The import, dictionary and semantic regressions deliberately use the
    // optional starter workflow. A normal Ctrl+N must start with it off.
    pub(super) async fn select_starter(&self, cx: &mut AsyncApp) -> Result<()> {
        let selection = |cx: &mut AsyncApp| {
            self.update(cx, |s, _, _| {
                let form = &s.editor.as_ref()?.form;
                let flag = form.fields.iter().find(|item| item.key == "starter")?;
                Some(flag.value == "true")
            })
        };
        ensure!(
            selection(cx)? == Some(false),
            "Ctrl+N should default to a blank project"
        );
        capture::checked_click(self.h, "form-switch-starter", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            selection(cx)? == Some(true),
            "the starter checkbox did not turn on"
        );
        Ok(())
    }

    async fn coach_frames(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        // Keep the current size first so the subsequent click alternates
        // between a full desktop and the smallest supported window.
        let mut sizes = [("", (1280., 800.)), ("compact-", (724., 501.))];
        if self.update(cx, |s, _, _| s.compact)? {
            sizes.reverse();
        }
        for (prefix, dimensions) in sizes {
            capture::resize(self.h, dimensions, cx).await?;
            self.frame(&format!("{prefix}coach-{name}"), cx).await?;
            if name.ends_with("-01-preview") {
                let card = self.visible_target("coach-panel", 0, cx)?;
                let orb = self.visible_target("coach-open", 0, cx)?;
                for id in ["mapping", "confirm-import", "source-options", "orb-reading"] {
                    let target = self.visible_target(id, 0, cx)?;
                    ensure!(
                        target.intersect(&card).is_empty() && target.intersect(&orb).is_empty(),
                        "assistant obscures {id} in {name} at {dimensions:?}: {card:?}/{orb:?} vs {target:?}"
                    );
                }
            }
            if name == "institutions-document-target" || name.ends_with("-13-selection") {
                cx.update(|cx| {
                    self.h.update(cx, |_, w, cx| -> Result<()> {
                        cx.global_mut::<capture::Preview>().rects.clear();
                        w.refresh();
                        w.draw(cx).clear(cx);
                        let selected =
                            capture::check_target("result-selected-row", 0, (110., 16.), w, cx)?;
                        let area = self
                            .view
                            .read(cx)
                            .grid
                            .scroll
                            .0
                            .borrow()
                            .base_handle
                            .bounds();
                        ensure!(
                            area.contains(&selected.center()),
                            "selected result is outside the visible rows at {name} {dimensions:?}"
                        );
                        Ok(())
                    })
                })??;
            }
        }
        Ok(())
    }

    pub(super) async fn coach_step(&self, number: usize, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        self.update(cx, |s, _, _| {
            let actual = s.coach.step_number();
            ensure!(
                s.coach.visible() && actual == number,
                "expected guide step {number}, got {actual} on {:?}, notice {:?}, editor {:?}",
                s.page,
                s.notice.failure(),
                s.editor.as_ref().map(|e| &e.form.title)
            );
            Ok(())
        })?
    }

    /// A search hit is useful only if it reaches the live field. Redraw
    /// after the scroll anchor settles to exclude stale capture geometry.
    async fn coach_parameter_field(
        &self,
        course: &Practice,
        expected: u64,
        name: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let key = course.parameter;
        self.ready(cx).await?;
        self.frame(name, cx).await?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let s = self.view.read(cx);
                let editor = s.editor.as_ref().context("missing guided node editor")?;
                let input = editor
                    .line_input(key)
                    .with_context(|| format!("missing {key} field"))?;
                ensure!(
                    s.page == Page::Workflow
                        && !s.graph.dirty
                        && editor.error.is_none()
                        && input.focus_handle(cx).is_focused(w)
                        && input.read(cx).value().as_str().parse::<u64>() == Ok(expected),
                    "guidance did not focus {key} at its saved value {expected}"
                );
                let marker =
                    capture::check_target(&format!("form-coach-{key}"), 0, (64., 24.), w, cx)?;
                let target =
                    capture::check_target(&format!("form-input-{key}"), 0, (24., 16.), w, cx)?;
                let card = capture::check_target("coach-panel", 0, (48., 36.), w, cx)?;
                let orb = capture::check_target("coach-open", 0, (24., 24.), w, cx)?;
                ensure!(
                    marker.contains(&target.center())
                        && !card.contains(&target.center())
                        && !orb.contains(&target.center()),
                    "the highlighted {key} input is not reachable under the assistant"
                );
                Ok(())
            })
        })??;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft))?,
            "locating {key} or cancelling the editor changed the saved graph"
        );
        Ok(())
    }

    async fn coach_mapping_field(&self, cx: &mut AsyncApp) -> Result<()> {
        let original = self.update(cx, |s, _, _| s.import.template.clone())?;
        let paths = self.update(cx, |s, _, _| s.import.paths.clone())?;
        self.coach_card_button("coach-locate", cx)?;
        self.ready(cx).await?;
        self.coach_frames("locate-mapping", cx).await?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let s = self.view.read(cx);
                ensure!(
                    s.editor
                        .as_ref()
                        .is_some_and(|e| e.form.title == "字段映射与正文"
                            && e.form.fields.iter().any(|item| item.key == "body"
                                && item.value == "摘要"
                                && !item.hint.contains("第一行填「标题」")
                                && !item.hint.contains("练习"))),
                    "the first preview should map only the summary"
                );
                let field = capture::check_target("form-coach-body", 0, (64., 40.), w, cx)?;
                let card = capture::check_target("coach-panel", 0, (48., 36.), w, cx)?;
                ensure!(
                    !card.contains(&field.center()),
                    "the card covers the body field"
                );
                Ok(())
            })
        })??;
        self.key("escape", cx)?;
        self.coach_step(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.template == original
                && s.ws.corpus.is_empty()
                && s.editor.is_none())?,
            "inspecting the body mapping changed the preview"
        );
        // The normal preview accepts a single column. Use its mapping button,
        // then cancel a real edit so the lesson can still demonstrate both fields.
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "mapping", 0, (24., 16.), cx)?;
        self.coach_frames("guard-hidden", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .title
                == "字段映射与正文"
                && e.form.fields.iter().any(|f| f.key == "body"
                    && f.value == "摘要"
                    && !f.hint.contains("练习")
                    && !f.hint.contains("第一行填「标题」"))))?,
            "the ordinary mapping editor changed the single-column preview"
        );
        self.enter("body", "标题\n摘要", cx)?;
        self.frame("coach-cancel-body-edit", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.coach_step(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.template == original
                && s.import.paths == paths
                && !s.coach_map_ready(0)
                && s.coach_instruction().contains("标题")
                && s.coach_instruction().contains("摘要"))?,
            "a cancelled edit changed the mapping or lost the instructions"
        );
        // The F2 command must still wait for a separate user confirmation.
        self.do_task("确认导入预览中的文件", cx).await?;
        self.coach_frames("guard-finder", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .title
                == "核对导入目标"
                && e.form.fields.iter().any(
                    |f| f.label == "目标项目" && s.project().is_some_and(|p| f.value == p.name)
                )
                && e.form.fields.iter().any(|f| f.label == "首个文件"
                    && paths
                        .first()
                        .is_some_and(|p| p.to_string_lossy() == f.value)))
                && s.import.active
                && s.import.template == original
                && s.ws.corpus.is_empty()
                && s.coach.step_number() == 2)?,
            "F2 skipped the import confirmation or changed the preview"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-back", cx)?;
        self.coach_step(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.paths == paths
                && s.import.template == original
                && s.ws.corpus.is_empty()
                && s.editor.is_none()
                && s.coach.active_course() == Some(0))?,
            "cancelling the F2 import did not restore the untouched lesson"
        );
        Ok(())
    }

    pub(super) async fn coach(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_frames("welcome", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome && s.coach.course == 0)?,
            "a new workspace should start with the transport lesson highlighted"
        );
        self.coach_card_button("coach-blank", cx)?;
        self.frame("coach-own-data", cx).await?;
        self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| blank_form(s))?,
            "the welcome screen did not offer an empty project for personal data"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none() && s.coach.welcome)?,
            "cancelling blank project creation should return to the welcome screen"
        );
        let mut report = String::from(CHECKPOINT_COLUMNS);
        for (index, course) in PRACTICES.iter().enumerate() {
            if index != 0 {
                capture::checked_click(self.h, "coach-courses", index, (24., 16.), cx)?;
                self.coach_frames(&format!("{}-welcome", course.name), cx)
                    .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.coach.welcome && s.coach.course == index)?,
                    "course tab {index} did not open the requested exercise"
                );
            }
            self.practice(course, index == 0, &mut report, cx).await?;
            fs::write(self.output.join("coach-steps.csv"), &report)?;
        }
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.visible()
                && s.pid() == project
                && s.ws.corpus.len() == 18
                && !s.graph.dirty)?,
            "finishing the guide should keep the completed practice project open"
        );
        self.coach_index(cx).await
    }

    async fn practice(
        &self,
        course: &Practice,
        manual: bool,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let original = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        self.coach_card_button("coach-start", cx)?;
        self.coach_frames(&format!("{}-blank", course.name), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.recent_projects.len() == original + 1
                && blank_project(s))?,
            "the coach should create a separate empty project without preloaded terms or nodes"
        );
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        let preview = if manual {
            Some(self.preview_manually(cx).await?)
        } else {
            None
        };
        let mut selected = Value::Null;
        for (index, label) in LESSON.iter().enumerate() {
            let step = index + 1;
            self.coach_step(step, cx).await?;
            if manual && step == 2 {
                self.coach_mapping_field(cx).await?;
            }
            if manual && matches!(step, 4 | 6) {
                capture::checked_click(self.h, "coach-locate", 0, (24., 16.), cx)?;
                self.coach_frames(&format!("locate-{label}"), cx).await?;
                self.coach_step(step, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| {
                        if step == 4 {
                            s.page == Page::Dictionary
                                && s.dict.kind == "phrase_lexicon"
                                && s.dict.table.is_empty()
                        } else {
                            s.page == Page::Workflow
                                && s.graph.draft.nodes.is_empty()
                                && !s.graph.dirty
                        }
                    })?,
                    "locating step {step} did not reveal the empty destination"
                );
            }
            if step == 14 && course.name == "institutions" {
                capture::checked_click(self.h, "coach-locate", 0, (24., 16.), cx)?;
                self.ready(cx).await?;
                self.coach_frames("institutions-document-target", cx)
                    .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.analysis.key == "keyword_result"
                        && s.query == "R01"
                        && s.analysis.evidence.is_none()
                        && s.selected().is_some_and(|r| r["doc_id"] == "R01"
                            && r["scope"] == "doc"
                            && r["keyword"] == course.phrase)
                        && s.result_columns().iter().any(|c| c.0 == "doc_id")
                        && s.evidence_target().is_some()
                        && s.coach_instruction().contains("Ctrl+E"))?,
                    "location must select R01 in the per-document keyword table before opening evidence"
                );
                self.coach_step(step, cx).await?;
            }
            if step == 15 {
                capture::checked_click(self.h, "coach-locate", 0, (24., 16.), cx)?;
                self.coach_parameter_field(
                    course,
                    course.initial,
                    &format!("coach-{}-locate-parameter", course.name),
                    cx,
                )
                .await?;
                self.coach_step(step, cx).await?;
            }
            self.coach_card_button("coach-do", cx)
                .with_context(|| format!("missing action for step {step} ({label})"))?;
            self.coach_frames(&format!("{}-{step:02}-{label}", course.name), cx)
                .await?;
            self.visible_target("coach-open", 0, cx)?;
            self.visible_target("coach-panel", 0, cx)?;
            self.update(cx, |s, _, _| {
                checkpoint(s, step, &project, course, &selected, report)
            })??;
            if step == 1
                && let Some(paths) = &preview
            {
                ensure!(
                    self.update(cx, |s, _, _| &s.import.paths == paths)?,
                    "recognizing a manual preview replaced its source"
                );
            }
            if step == 13 {
                selected = self
                    .update(cx, |s, _, _| s.selected().map(|row| row.into_owned()))?
                    .context("missing selected lesson row")?;
            }
            if matches!(step, 17 | 18) {
                // Never launch an external viewer from an export confirmation.
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_none())?,
                    "closing the {label} dialog did not restore the guide"
                );
                if step == 17 {
                    self.coach_frames(&format!("{}-difference", course.name), cx)
                        .await?;
                }
            }
        }
        self.coach_step(19, cx).await?;
        self.coach_frames(&format!("{}-done", course.name), cx)
            .await?;
        self.coach_card_button("coach-do", cx)?;
        self.frame(&format!("coach-{}-finished", course.name), cx)
            .await?;
        self.visible_target("coach-start", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome
                && !s.coach.playing()
                && s.pid() == project
                && !s.graph.dirty
                && s.ws.corpus.len() == 18
                && s.project().is_some_and(|p| p.run_history.len() == 2))?,
            "finishing {} did not return to the lesson picker with the same project",
            course.name
        );
        Ok(())
    }

    async fn preview_manually(&self, cx: &mut AsyncApp) -> Result<Vec<PathBuf>> {
        self.coach_step(1, cx).await?;
        self.coach_card_button("coach-steps", cx)?;
        self.coach_frames("step-list", cx).await?;
        self.coach_card_button("coach-step-0", cx)?;
        self.coach_step(1, cx).await?;
        self.visible_target("coach-do", 0, cx)?;
        self.coach_card_button("coach-hide", cx)?;
        self.frame("coach-hidden", cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.coach_step(1, cx).await?;
        capture::checked_click(self.h, "coach-locate", 0, (24., 16.), cx)?;
        self.coach_frames("locate", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && !s.import.active
                && s.ws.corpus.is_empty())?,
            "locating the source changed the corpus"
        );
        // A manual preview should be recognized as completed and not
        // import records or append another copy of the source.
        self.coach_card_button("coach-source", cx)?;
        self.frame("coach-manual", cx).await?;
        let preview = self.update(cx, |s, _, _| s.import.paths.clone())?;
        ensure!(
            preview.len() == 1
                && self.update(cx, |s, _, _| s.import.active
                    && s.import.preview["samples"][0]["count"] == 18
                    && s.ws.corpus.is_empty())?,
            "the CSV did not open an 18-record preview"
        );
        Ok(preview)
    }

    async fn coach_index(&self, cx: &mut AsyncApp) -> Result<()> {
        self.key("f2", cx)?;
        self.coach_frames("index", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_some())?,
            "F2 did not show the task index"
        );
        self.key("f2", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none())?,
            "F2 did not close the index"
        );
        self.search_task("每文档关键词数", "parameter", 3, cx)
            .await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        let course = &PRACTICES[2];
        self.coach_parameter_field(
            course,
            course.trial,
            "compact-coach-index-parameter-editor",
            cx,
        )
        .await?;
        self.search_task("新建项目", "project", 0, cx).await?;
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.frame("coach-index-new-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| blank_form(s))?,
            "task execution did not open the actual project form"
        );
        let lesson = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.enter("name", "个人分析 · 空白项目测试", cx)?;
        self.submit(cx).await?;
        self.coach_frames("own-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() != lesson
                && blank_project(s)
                && !s.coach.visible()
                && s.ws.recent_projects.iter().any(|p| p.id == lesson
                    && p.document_count == 18
                    && p.run_count == 2))?,
            "creating an empty project should preserve the lesson and leave its data behind"
        );
        Ok(())
    }

    async fn search_task(
        &self,
        query: &'static str,
        name: &str,
        scope: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.key("f2", cx)?;
        self.ready(cx).await?;
        if scope != 0 {
            capture::checked_click(self.h, "coach-search-scope", scope, (24., 16.), cx)?;
            self.ready(cx).await?;
        }
        self.update(cx, |s, w, cx| -> Result<()> {
            let find = s.find.as_ref().context("missing coach task index")?;
            find.input
                .update(cx, |input, cx| input.set_value(query, w, cx));
            Ok(())
        })??;
        self.frame(&format!("coach-index-{name}-query"), cx).await?;
        self.key("enter", cx)?;
        self.coach_frames(&format!("index-{name}-task"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none()
                && s.coach.visible()
                && !s.coach.lesson()
                && s.editor.is_none())?,
            "selecting {query} should show guidance before execution"
        );
        Ok(())
    }
}
