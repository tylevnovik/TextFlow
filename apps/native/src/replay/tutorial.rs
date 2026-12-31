//! Exercise only the fresh, disposable teaching workspace required by --verify.
use super::*;
use overview::tutorial::{Focus, Lesson};

impl Host {
    pub(super) async fn tutorial(&self, cx: &mut AsyncApp) -> Result<()> {
        let mut report =
            String::from("lesson,table,parameter,before,after,documents,rows_before,rows_after\n");
        for (number, key, parameter, from, digit) in [
            (1, "frequency_table", "min_term_frequency", 2, "8"),
            (2, "cooccurrence_table", "cooccurrence_window", 6, "3"),
            (
                3,
                "institution_keyword_cooccurrence",
                "top_k_per_doc",
                6,
                "4",
            ),
        ] {
            let to = digit.parse::<usize>()?;
            // Check the bundled titles and guide independently of the orb's
            // live values. Numeric expectations stay in the replay only.
            let expected = match number {
                1 => (180, 398, 18),
                2 => (180, 358, 216),
                _ => (260, 1303, 963),
            };
            capture::resize(self.h, (1280., 800.), cx).await?;
            capture::checked_click(self.h, "destinations", 0, (24., 18.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Projects)?,
                "could not open the ordinary projects page"
            );
            if number == 1 {
                self.frame("tutorial-projects", cx).await?;
                capture::resize(self.h, (724., 501.), cx).await?;
                self.frame("compact-tutorial-projects", cx).await?;
                self.tutorial_new_project(cx).await?;
                capture::resize(self.h, (1280., 800.), cx).await?;
            }
            let id = self
                .update(cx, |s, _, _| {
                    s.ws.recent_projects
                        .iter()
                        .find(|pr| {
                            overview::tutorial::summary(pr).is_some_and(|t| t.number == number)
                        })
                        .map(|pr| pr.id.clone())
                })?
                .with_context(|| format!("missing reference project {number}"))?;
            capture::checked_click(self.h, &format!("open-project-{id}"), 0, (32., 16.), cx)?;
            self.frame(&format!("tutorial-{number}-overview"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Overview
                    && s.pid() == id
                    && s.project()
                        .and_then(overview::tutorial::project)
                        .is_some_and(|t| t.number == number)
                    && !s.graph.dirty)?,
                "sample {number} did not open on its overview"
            );
            self.coach_collapsed(cx)?;
            capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
            self.frame(&format!("tutorial-{number}-assistant"), cx)
                .await?;
            capture::resize(self.h, (724., 501.), cx).await?;
            self.frame(&format!("compact-tutorial-{number}"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .orb_reference_hint()
                    .is_some_and(|h| !h.is_empty()))?,
                "sample {number} has no initial advice on the assistant card"
            );
            self.key("ctrl-3", cx)?;
            self.ready(cx).await?;
            let (lesson, row) = self
                .update(cx, |s, _, _| {
                    let lesson = overview::tutorial::active(s)?;
                    let row =
                        s.ws.corpus
                            .iter()
                            .position(|doc| doc["doc_id"] == lesson.document)?;
                    Some((lesson, row))
                })?
                .with_context(|| format!("missing source title for lesson {number}"))?;
            self.key("home", cx)?;
            if number == 2 || row != 0 {
                self.frame(&format!("compact-tutorial-{number}-choose-document"), cx)
                    .await?;
            }
            self.tutorial_select_row(row, cx)?;
            self.frame(&format!("compact-tutorial-{number}-corpus"), cx)
                .await?;
            let read = lesson.document;
            let citation = format!(
                "https://ntrs.nasa.gov/citations/{}",
                read.strip_prefix("NTRS-")
                    .context("missing NTRS document ID")?
            );
            let title = self.update(cx, |s, _, _| -> Result<_> {
                let doc = s.selected().context("missing selected corpus document")?;
                let title = field(&doc, "raw_text");
                ensure!(
                    s.page == Page::Corpus
                        && doc["doc_id"] == read
                        && doc["title"] == title
                        && lesson.focus.in_title(title)
                        && doc["extra_metadata"]["source_url"] == citation
                        && s.orb_reference_hint()
                            .is_some_and(|text| text.contains("全部字段")),
                    "sample {number}: expected {read} with title and source, got {:?}",
                    s.orb_reference_hint()
                );
                Ok(title.to_owned())
            })??;
            self.tutorial_click("view-document", cx)?;
            self.frame(&format!("compact-tutorial-{number}-texts"), cx)
                .await?;
            self.tutorial_clear_target("document text", cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                    let note = s.reference_note().unwrap_or_default();
                    e.form.title == "文档信息"
                        && e.form.fields.iter().any(|item| {
                            item.label == crate::results::column_name("raw_text")
                                && item.value == title
                        })
                        && e.form
                            .fields
                            .iter()
                            .any(|item| item.value.contains(&citation))
                        && note.contains(read)
                        && note.contains(lesson.focus.query())
                        && note.contains("标题")
                        && note.contains("补充信息")
                        && note.contains("source_url")
                        && e.form.detail.is_empty()
                }))?,
                "sample {number} did not open the ordinary document details"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.reference_note().is_none()
                    && s.orb_reference_hint()
                        .is_some_and(|text| text.contains(read)
                            && text.contains("F5")
                            && !text.contains("全部字段")))?,
                "stale document note or the coach did not observe the read document"
            );
            self.frame(&format!("compact-tutorial-{number}-read"), cx)
                .await?;
            self.key("f5", cx)?;
            self.tutorial_select_result(key, cx).await?;
            self.frame(&format!("compact-tutorial-{number}-table"), cx)
                .await?;
            self.visible_target("coach-panel", 0, cx)?;
            let (before, docs) = self.tutorial_table(key, cx)?;
            let first = self.tutorial_evidence(lesson, from, cx).await?;
            self.tutorial_overview(cx).await?;
            self.frame(&format!("compact-tutorial-{number}-finished"), cx)
                .await?;
            self.key("ctrl-6", cx)?;
            self.ready(cx).await?;
            self.tutorial_table_picker(key, cx).await?;
            ensure!(
                self.tutorial_table(key, cx)? == (before, docs),
                "sample {number} reopened a different table"
            );
            self.tutorial_overview(cx).await?;
            let suggested = format!("从 {from} 改为 {to}");
            ensure!(
                self.update(cx, |s, _, _| s.orb_reference_hint().is_some_and(
                    |hint| hint.contains(&suggested) && hint.contains("应用修改")
                ))?,
                "sample {number} did not show the parameter change on the assistant card"
            );
            self.tutorial_parameter(number, parameter, cx).await?;
            self.frame(&format!("compact-tutorial-{number}-settings"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, cx| s.editor.as_ref().is_some_and(|e| e
                    .line_input(parameter)
                    .is_some_and(|input| input
                        .read(cx)
                        .value()
                        .as_str()
                        .parse::<usize>()
                        == Ok(from))
                    && !e.form.detail.contains(&suggested)
                    && s.orb_reference_hint()
                        .is_some_and(|hint| hint.contains(&suggested))))?,
                "sample {number} did not expose the suggested parameter"
            );
            // Stay at the minimum window size. A field may exist in the form
            // yet be inaccessible under a toolbar or outside the viewport.
            let node = self.update(cx, |s, _, _| s.graph.selected.clone())?;
            let card = self.visible_target("coach-panel", 0, cx)?;
            let orb = self.visible_target("coach-open", 0, cx)?;
            let input = format!("form-input-{parameter}");
            for id in [input.as_str(), "form-submit"] {
                let target = self.visible_target(id, 0, cx)?.center();
                ensure!(
                    !card.contains(&target) && !orb.contains(&target),
                    "sample {number}: assistant is covering {id}"
                );
            }
            capture::checked_click(self.h, &input, 0, (24., 16.), cx)?;
            self.key(
                if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                },
                cx,
            )?;
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| -> Result<()> {
                    ensure!(
                        w.dispatch_keystroke(Keystroke::parse(digit)?, cx),
                        "{parameter} did not accept input"
                    );
                    w.draw(cx).clear(cx);
                    Ok(())
                })
            })??;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Workflow
                    && s.graph.dirty
                    && s.orb_reference_hint().is_some_and(
                        |hint| hint.contains("F5") && hint.contains("保存并运行")
                    )
                    && s.ws
                        .workflow()
                        .and_then(|flow| flow.node(&node))
                        .is_some_and(|n| n.config[parameter] == from)
                    && s.graph
                        .draft
                        .node(&node)
                        .is_some_and(|n| n.config[parameter] == to))?,
                "{parameter} edit did not reach the workflow draft"
            );
            if number == 2 {
                self.coach_card_button("coach-hide", cx)?;
                self.ready(cx).await?;
                self.coach_collapsed(cx)?;
            }
            self.key("f5", cx)?;
            self.tutorial_select_result(key, cx).await?;
            if number == 2 {
                self.coach_collapsed(cx)?;
                self.frame("compact-tutorial-2-manual-table", cx).await?;
            } else {
                self.visible_target("coach-panel", 0, cx)?;
            }
            let (after, repeated_docs) = self.tutorial_table(key, cx)?;
            ensure!(
                docs == repeated_docs && (docs, before, after) == expected,
                "sample {number}: {parameter} {from} → {to} disagrees with the guide, got {before} → {after} {key} rows, {docs} → {repeated_docs} documents"
            );
            let second = self.tutorial_evidence(lesson, to, cx).await?;
            if number == 2 {
                self.coach_collapsed(cx)?;
                capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
                self.ready(cx).await?;
            }
            self.tutorial_overview(cx).await?;
            self.frame(&format!("compact-tutorial-{number}-updated"), cx)
                .await?;
            if number == 1 {
                capture::resize(self.h, (1280., 800.), cx).await?;
                self.frame("tutorial-updated", cx).await?;
                capture::resize(self.h, (724., 501.), cx).await?;
            }
            self.ready(cx).await?;
            self.key("ctrl-7", cx)?;
            self.frame(&format!("compact-tutorial-{number}-history"), cx)
                .await?;
            self.tutorial_click("compare", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                    e.form.title == "对比两次运行"
                        && e.form.fields.len() == 4
                        && e.form.fields[2].key == "top_k"
                        && e.form.fields[2].value == "25"
                        && e.form.fields[3].key == "term"
                        && e.form.fields[0].key == "left_run_id"
                        && e.form.fields[1].key == "right_run_id"
                        && s.project().is_some_and(|pr| {
                            pr.run_history.len() == 2
                                && pr.run_history[0]["run_id"] == e.form.fields[0].value
                                && pr.run_history[1]["run_id"] == e.form.fields[1].value
                        })
                        && s.reference_note().is_none()
                }))?,
                "expected regular run selector"
            );
            self.frame(&format!("compact-tutorial-{number}-choose-runs"), cx)
                .await?;
            capture::checked_click(self.h, "form-submit", 0, (20., 12.), cx)?;
            self.ready(cx).await?;
            // The archived workflows are verified on a background thread,
            // independently of the result table's normal loading indicator.
            let change = format!("{from} → {to}");
            for _ in 0..120 {
                self.ready(cx).await?;
                if self.update(cx, |s, _, _| {
                    s.reference_note()
                        .is_some_and(|note| note.contains(&change))
                })? {
                    break;
                }
            }
            let frame = if number == 1 {
                "compact-tutorial-comparison".into()
            } else {
                format!("compact-tutorial-{number}-comparison")
            };
            self.frame(&frame, cx).await?;
            self.tutorial_clear_target("parameter change", cx)?;
            let observation = lesson.observation();
            let measure = match lesson.focus {
                Focus::Term(_) => "tf",
                Focus::Pair(..) => "cooccurrence_count",
                Focus::Institution { .. } => "contribution",
            };
            let change_in_row = format!(
                "{} {} → {}",
                crate::results::column_name(measure),
                display(&first[measure]),
                display(&second[measure])
            );
            self.update(cx, |s, _, _| -> Result<()> {
                let form = &s.editor.as_ref().context("missing comparison")?.form;
                ensure!(
                    s.project().is_some_and(|p| p.run_history.len() == 2
                        && p.run_history[0]["workflow_hash"] != p.run_history[1]["workflow_hash"]
                        && p.run_history[0]["run_id"] != p.run_history[1]["run_id"])
                        && !s.graph.dirty
                        && form.title == "运行对比"
                        && form.fields.iter().any(|f|f.label == "执行统计")
                        && form.fields.iter().any(|f|f.label == "产物记录数")
                        && form.fields.iter().any(|f| f.label.starts_with("节点与输入变化")&&f.value.contains(&change))
                        && !form.detail.contains(&change)
                        && s.reference_note().is_some_and(|note|
                            note.starts_with(&observation) && note.contains(&change_in_row)
                            && note.contains(&change) && [before, after].into_iter().all(|count|
                                note.contains(&format!("结果共 {count} 行 · 处理 {docs} 篇")))),
                    "sample {number}: expected a normal comparison and an orb explanation of {parameter} {change} and {before} → {after}, got {:?}", s.reference_note()
                );
                Ok(())
            })??;
            report.push_str(&format!(
                "{number},{key},{parameter},{from},{to},{docs},{before},{after}\n"
            ));
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.coach_card_button("coach-hide", cx)?;
            self.ready(cx).await?;
            self.coach_collapsed(cx)?;
            self.tutorial_export(number, key, after, &second, cx)
                .await?;
        }
        fs::write(self.output.join("tutorial-runs.csv"), report)?;
        Ok(())
    }

    fn tutorial_clear_target(&self, label: &str, cx: &mut AsyncApp) -> Result<()> {
        let card = self.visible_target("coach-panel", 0, cx)?;
        let orb = self.visible_target("coach-open", 0, cx)?;
        let target = self
            .update(cx, |s, _, _| s.reference_target_bounds())?
            .with_context(|| format!("reference target {label} is not visible"))?;
        ensure!(
            !card.intersects(&target) && !orb.intersects(&target),
            "the reference overlay obscures {label}: {target:?}, card {card:?}, orb {orb:?}"
        );
        Ok(())
    }

    /// Use the ordinary control measured on the current page. The simulator
    /// clicks its visible center without invoking the assistant's dispatcher.
    fn tutorial_click(&self, id: &'static str, cx: &mut AsyncApp) -> Result<()> {
        let bounds = self
            .update(cx, |s, _, _| s.orb_control_bounds(id))?
            .with_context(|| format!("missing ordinary control {id}"))?;
        let at = bounds.center();
        self.update(cx, |_, w, cx| -> Result<()> {
            ensure!(
                at.x >= px(0.)
                    && at.y >= px(0.)
                    && at.x < w.viewport_size().width
                    && at.y < w.viewport_size().height,
                "{id} is outside the window"
            );
            let view = cx.global::<capture::Preview>();
            for name in ["coach-open", "coach-panel"] {
                ensure!(
                    view.rects
                        .get(name)
                        .is_none_or(|list| list.iter().all(|b| !b.contains(&at))),
                    "{name} covers {id} at {at:?}"
                );
            }
            Ok(())
        })??;
        self.gesture(at, at, cx)
    }

    async fn tutorial_parameter(&self, number: usize, key: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-5", cx)?;
        self.ready(cx).await?;
        let (here, there, label) = self.update(cx, |s, _, _| -> Result<_> {
            let graph = &s.graph;
            let lesson = overview::tutorial::active(s).context("lost reference workflow")?;
            let (id, label, _, _) = lesson.target(s).context("missing reference parameter")?;
            let index = |id: &str| {
                graph
                    .draft
                    .nodes
                    .iter()
                    .position(|node| node.node_id == id)
                    .with_context(|| format!("no node {id} on workflow"))
            };
            Ok((index(&graph.selected)?, index(&id)?, label))
        })??;
        for _ in 0..here.abs_diff(there) {
            self.key(if here < there { "pagedown" } else { "pageup" }, cx)?;
        }
        self.frame(&format!("compact-tutorial-{number}-node"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .graph
                .draft
                .nodes
                .get(there)
                .is_some_and(|node| node.node_id == s.graph.selected))?,
            "node list did not reach parameter {key}"
        );
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.key("f2", cx)?;
        self.find_form_query(&label, key, cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        let marker = self.visible_target(&format!("form-coach-{key}"), 0, cx)?;
        ensure!(
            marker.contains(
                &self
                    .visible_target(&format!("form-input-{key}"), 0, cx)?
                    .center()
            ),
            "F2 failed to reveal {key}"
        );
        Ok(())
    }

    async fn tutorial_export(
        &self,
        number: usize,
        key: &str,
        expected: usize,
        observation: &Value,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.key("ctrl-6", cx)?;
        self.ready(cx).await?;
        self.tutorial_table_picker(key, cx).await?;
        self.coach_collapsed(cx)?;
        self.tutorial_click("export", cx)?;
        self.ready(cx).await?;
        self.manual_pick("scope", |id, _| id == "current", None, cx)
            .await?;
        for key in ["xlsx", "csv", "png", "html"] {
            let enabled = self
                .update(cx, |s, _, _| {
                    s.editor
                        .as_ref()?
                        .form
                        .fields
                        .iter()
                        .find(|f| f.key == key)
                        .map(|f| f.value == "true")
                })?
                .with_context(|| format!("missing export option {key}"))?;
            if enabled != (key == "csv") {
                capture::checked_click(self.h, &format!("form-switch-{key}"), 0, (12., 12.), cx)?;
                self.ready(cx).await?;
            }
        }
        self.frame(&format!("tutorial-{number}-export"), cx).await?;
        self.submit(cx).await?;
        self.frame(&format!("tutorial-{number}-receipt"), cx)
            .await?;
        let export = self.update(cx, |s, _, _| -> Result<Value> {
            let report = s.export.as_ref().context("missing export receipt")?;
            super::coach::check_export(report)?;
            ensure!(
                s.project()
                    .is_some_and(|p| p.run_history.len() == 2
                        && p.run_history[1]["run_id"] == report["run_id"])
                    && report["current_table"] == key
                    && report["tables"][0]["rows"] == expected
                    && rows(&report["files"]).len() == 1,
                "sample {number} exported the wrong run, table or formats"
            );
            Ok(report.clone())
        })??;
        // Read the file independently of the receipt. Institution names may
        // include commas or quotes. Compare with the exact selected table row.
        let columns: &[&str] = match number {
            1 => &["term", "tf", "df"],
            2 => &["term_a", "term_b", "cooccurrence_count", "document_support"],
            _ => &[
                "institution",
                "year",
                "keyword",
                "cooccurrence_count",
                "contribution",
            ],
        };
        let mut csv = csv::Reader::from_path(field(&export["files"][0], "path"))?;
        let header = csv.headers()?.clone();
        let mut row_count = 0;
        let mut found = false;
        for row in csv.deserialize::<std::collections::HashMap<String, String>>() {
            let row = row?;
            row_count += 1;
            found |= columns.iter().all(|&key| {
                row.get(key).is_some_and(|cell| match &observation[key] {
                    Value::Number(n) => cell.parse::<f64>().ok() == n.as_f64(),
                    Value::String(text) => cell == text,
                    _ => false,
                })
            });
        }
        ensure!(
            row_count == expected && found,
            "sample {number}: expected {expected} rows with the changed observation, got {row_count} and {header:?}"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)
    }

    async fn tutorial_new_project(&self, cx: &mut AsyncApp) -> Result<()> {
        let (project, last) = self.update(cx, |s, _, cx| -> Result<_> {
            let last = cx
                .global::<capture::Preview>()
                .rects
                .get("page-bar")
                .and_then(|buttons| buttons.len().checked_sub(1))
                .context("missing project actions")?;
            Ok((s.pid().to_owned(), last))
        })??;
        capture::checked_click(self.h, "page-bar", last, (24., 18.), cx)?;
        self.frame("compact-tutorial-create-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .title
                == "新建项目"
                && e.line_input("name").is_some()
                && e.form
                    .fields
                    .iter()
                    .any(|f| f.key == "starter" && f.value == "false")))?,
            "the projects page did not offer a blank project"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.page == Page::Projects
                && s.pid() == project)?,
            "cancelling project creation changed the current project"
        );
        Ok(())
    }

    async fn tutorial_overview(&self, cx: &mut AsyncApp) -> Result<()> {
        // On the compact rail the second item is the ordinary overview.
        capture::checked_click(self.h, "destinations", 1, (24., 18.), cx)?;
        self.ready(cx).await?;
        self.visible_target("coach-panel", 0, cx)?;
        let (page, hint, touring, busy) = self.update(cx, |s, _, _| {
            (
                s.page,
                s.orb_reference_hint(),
                s.orb_touring(),
                s.busy.is_some(),
            )
        })?;
        if page != Page::Overview || hint.is_none() {
            self.frame("tutorial-overview-return", cx).await?;
            anyhow::bail!(
                "overview navigation did not restore the reference actions on the open card: page={page:?}, touring={touring}, busy={busy}, hint={hint:?}"
            );
        }
        Ok(())
    }

    // F5 must open the ordinary first result. Only a user's selection may
    // switch to the table relevant to the question.
    async fn tutorial_select_result(&self, key: &str, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let keys = s.result_choices();
            ensure!(
                s.page == Page::Results
                    && !s.practice_visible()
                    && s.analysis.quick.is_none()
                    && keys.first().copied() == Some(s.analysis.key.as_str()),
                "ordinary run should open the first result, got {} from {keys:?}",
                s.analysis.key
            );
            Ok(())
        })??;
        self.tutorial_table_picker(key, cx).await
    }

    async fn tutorial_table_picker(&self, key: &str, cx: &mut AsyncApp) -> Result<()> {
        if self.update(cx, |s, _, _| s.analysis.key == key)? {
            return Ok(());
        }
        let index = self.update(cx, |s, _, _| -> Result<_> {
            let keys = s.result_choices();
            keys.iter()
                .position(|&k| k == key)
                .with_context(|| format!("missing {key} in {keys:?}"))
        })??;
        capture::checked_click(self.h, "result-picker", 0, (24., 14.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |_, _, cx| cx
                .global::<capture::Preview>()
                .menu
                .is_some())?,
            "result picker did not open for {key}"
        );
        // A compact menu may have scrolled or flipped after the preceding
        // table changed. Navigate from the start of the real picker, using
        // the order of its choices, independent of visible row geometry.
        self.key("home", cx)?;
        for _ in 0..index {
            self.key("down", cx)?;
        }
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            ensure!(
                s.analysis.key == key,
                "result picker should select {key} at {index}, now {} among {:?}",
                s.analysis.key,
                s.result_choices()
            );
            Ok(())
        })?
    }

    fn tutorial_table(&self, key: &str, cx: &mut AsyncApp) -> Result<(usize, u64)> {
        self.update(cx, |s, _, _| {
            let p = s.project().context("missing teaching project")?;
            let run = p.latest().context("missing tutorial run")?;
            let docs = run["processed_document_count"]
                .as_u64()
                .context("missing sample size")?;
            let count = s.record_count();
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == key
                    && s.analysis.quick.is_none()
                    && run["status"] == "completed"
                    && docs > 0
                    && count > 0
                    && p.result_counts.get(key) == Some(&count),
                "sample did not land on a populated {key}"
            );
            Ok((count, docs))
        })?
    }

    fn tutorial_select_row(&self, example: usize, cx: &mut AsyncApp) -> Result<()> {
        let position = self
            .update(cx, |s, _, _| s.grid.items.position(example))?
            .context("the worked example is not reachable in the result grid")?;
        self.key("home", cx)?;
        for _ in 0..position {
            self.key("down", cx)?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected == Some(example))?,
            "could not select the worked example at {position}"
        );
        Ok(())
    }

    async fn tutorial_evidence(
        &self,
        lesson: &Lesson,
        value: usize,
        cx: &mut AsyncApp,
    ) -> Result<Value> {
        let number = lesson.number;
        let id = lesson.document;
        let example = self
            .update(cx, |s, _, _| {
                (0..s.record_count()).find(|&i| lesson.matches(|key| s.cell(i, key)))
            })?
            .with_context(|| {
                format!(
                    "sample {number}: missing {} for parameter {value}",
                    lesson.observation()
                )
            })?;
        // The same row must be reachable by the user even after another
        // result is selected. Don't assume which keyword ranks first.
        let guided = number != 2 || value == 6;
        if number == 3 && value == 6 {
            let other = self
                .update(cx, |s, _, _| {
                    s.grid
                        .items
                        .visible
                        .iter()
                        .copied()
                        .find(|&i| s.cell(i, "keyword") != lesson.focus.query())
                })?
                .context("missing another keyword for the row selection check")?;
            self.tutorial_select_row(other, cx)?;
            self.ready(cx).await?;
            if self.update(cx, |s, _, _| s.reference_target_bounds().is_some())? {
                self.tutorial_clear_target("institution and keyword", cx)?;
            }
            ensure!(
                self.update(cx, |s, _, _| s.coach_result_row() == Some(example)
                    && s.orb_reference_hint().is_some_and(|text| text
                        .contains(&clip(&display(s.cell(other, "keyword")), 20))
                        && text.contains(&lesson.observation())))?,
                "the institution prompt must distinguish the current row from the target"
            );
        }
        self.tutorial_select_row(example, cx)?;
        let observation = self
            .update(cx, |s, _, _| s.selected().map(|v| v.into_owned()))?
            .context("missing selected row after keyboard selection")?;
        let matches = match number {
            1 => {
                id == "NTRS-19930018521"
                    && observation["term"] == "optical"
                    && observation["tf"] == 73
                    && observation["df"] == 71
            }
            2 => {
                id == "NTRS-19850021437"
                    && observation["term_a"] == "method"
                    && observation["term_b"] == "apparatus"
                    && observation["cooccurrence_count"] == if value == 6 { 15 } else { 12 }
                    && observation["document_support"] == 10
            }
            _ => {
                id == "NTRS-19930018521"
                    && observation["institution"] == "NASA Langley Research Center"
                    && observation["year"] == 1990
                    && observation["keyword"] == "optical"
                    && observation["cooccurrence_count"] == if value == 6 { 3 } else { 1 }
            }
        };
        ensure!(
            matches,
            "sample {number}: unexpected observation for {value} in {id}: {observation}"
        );
        self.frame(&format!("compact-tutorial-{number}-selected-{value}"), cx)
            .await?;
        self.assistant_clear(guided, &[("result-selected-row", 0)], cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame(&format!("tutorial-{number}-selected-{value}"), cx)
            .await?;
        self.assistant_clear(guided, &[("result-selected-row", 0)], cx)?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.ready(cx).await?;
        if number == 1 && value == 2 {
            let (total, limit) = self.update(cx, |s, _, _| {
                let total = s.record_count();
                let limit = s
                    .project()
                    .and_then(|pr| s.analysis.frequency_limit(pr, total));
                (total, limit)
            })?;
            ensure!(
                self.update(cx, |s, _, _| s.grid.items.visible.len()
                    == limit.unwrap_or(total)
                    && s.orb_reference_hint().is_some_and(|h| h.contains("240 篇")
                        && h.contains("180 篇")
                        && h.contains(&format!("{total} 个词"))
                        && h.contains(&format!("{} 次", observation["tf"]))
                        && limit.is_none_or(|n| h.contains(&format!("前 {n} 个")))))?,
                "input documents, processed documents, vocabulary, display limit and occurrence count were conflated"
            );
            if limit.is_some() {
                self.tutorial_click("toggle-top", cx)?;
                self.frame("compact-tutorial-1-full-table", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| {
                        s.grid.items.visible.len() == total
                            && s.project().is_some_and(|p| p.run_history.len() == 1)
                            && s.orb_reference_hint().is_some_and(|h| {
                                h.contains(&format!("{total} 个词")) && !h.contains("显示前")
                            })
                    })?,
                    "expanding the vocabulary must not rerun the workflow or leave a stale limit"
                );
            }
        } else if let Focus::Institution {
            name,
            year,
            keyword,
        } = lesson.focus
        {
            // Aggregate rows have no token-level evidence. Verify the actual
            // node output and then follow the title's own keyword row.
            ensure!(
                self.update(cx, |s, _, _| {
                    s.evidence_target().is_none()
                        && observation["counting"] == "whole"
                        && observation["cooccurrence_count"].as_u64().is_some_and(|n| {
                            n > 0 && observation["contribution"].as_f64() == Some(n as f64)
                        })
                        && s.orb_reference_hint().is_some_and(|h| {
                            h.contains(keyword)
                                && h.contains(name)
                                && h.contains(&year.to_string())
                                && h.contains("关键词提取")
                                && h.contains(&format!(
                                    "贡献 {} 篇",
                                    display(&observation["contribution"])
                                ))
                        })
                })?,
                "the institution row must lead to the contributing keywords"
            );
            self.tutorial_table_picker("keyword_result", cx).await?;
            let (index, rank) = self
                .update(cx, |s, _, _| {
                    (0..s.record_count()).find_map(|i| {
                        let rank = s.cell(i, "rank").as_u64()?;
                        (s.cell(i, "scope") == "doc"
                            && s.cell(i, "doc_id") == id
                            && s.cell(i, "keyword") == keyword
                            && (1..=value as u64).contains(&rank))
                        .then_some((i, rank))
                    })
                })?
                .context("missing contributing document keyword")?;
            ensure!(
                rank == 4,
                "sample 3: {keyword} in {id} has rank {rank}, expected 4"
            );
            self.tutorial_select_row(index, cx)?;
            self.frame(&format!("compact-tutorial-3-keyword-{value}"), cx)
                .await?;
            self.assistant_clear(true, &[("result-selected-row", 0)], cx)?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .orb_reference_hint()
                    .is_some_and(|h| h.contains(id)
                        && h.contains(&format!("第 {rank}"))
                        && h.contains("Ctrl+E")))?,
                "ordinary keyword selection did not point to its own context"
            );
        }
        self.key("ctrl-e", cx)?;
        self.frame(&format!("compact-tutorial-{number}-evidence-{value}"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |reader| {
                    let data = &reader.data;
                    data.occurrences > 0
                        && data.documents.iter().any(|d| {
                            d.id == id
                                && !d.positions.is_empty()
                                && lesson.focus.in_title(&d.original)
                                && s.ws
                                    .corpus
                                    .iter()
                                    .any(|doc| doc["doc_id"] == id && doc["raw_text"] == d.original)
                        })
                        && data.result_key == s.analysis.key
                        && s.project()
                            .and_then(Project::latest)
                            .is_some_and(|r| r["run_id"].as_str() == data.run_id.as_deref())
                        && s.selected().is_some_and(|row| {
                            if number == 1 {
                                row["tf"] == data.occurrences && row["df"] == data.documents.len()
                            } else if number == 2 {
                                data.window == Some(value)
                                    && row["cooccurrence_count"] == data.occurrences
                                    && row["document_support"] == data.documents.len()
                            } else {
                                let Focus::Institution {
                                    name,
                                    year,
                                    keyword,
                                } = lesson.focus
                                else {
                                    return false;
                                };
                                data.target.term == keyword
                                    && data.documents.len() == 1
                                    && data.documents[0].id == id
                                    && row["doc_id"] == data.documents[0].id
                                    && s.ws.corpus.iter().any(|doc| {
                                        doc["doc_id"] == row["doc_id"]
                                            && doc["year"] == year
                                            && doc["institution"] == name
                                    })
                            }
                        })
                }
            ))?,
            "sample {number}: selected counts did not match Ctrl+E evidence for parameter {value}"
        );
        if guided {
            ensure!(
                self.update(cx, |s, _, _| s
                    .orb_reference_hint()
                    .is_some_and(|h| h.contains(id) && h.contains("命中")))?,
                "the context prompt lost the original document {id}"
            );
            let (current, first, at, last) = self
                .update(cx, |s, _, _| {
                    let reader = s.analysis.evidence.as_ref()?;
                    let docs = &reader.data.documents;
                    Some((
                        docs[reader.doc].id.clone(),
                        reader.doc,
                        docs.iter().position(|d| d.id == id)?,
                        docs.len() - 1,
                    ))
                })?
                .with_context(|| {
                    format!("the originally read {id} is missing from this evidence")
                })?;
            if first != at {
                ensure!(
                    self.update(cx, |s, _, _| s.orb_reference_hint().is_some_and(|h| h
                        .contains(&current)
                        && h.contains(&format!("第 {} 篇", at + 1))))?,
                    "the current document {current} was confused with the originally read {id}"
                );
                if last - at < at {
                    self.key("end", cx)?;
                    for _ in at..last {
                        self.key("up", cx)?;
                    }
                } else {
                    self.key("home", cx)?;
                    for _ in 0..at {
                        self.key("down", cx)?;
                    }
                }
                self.frame(&format!("compact-tutorial-{number}-original-{value}"), cx)
                    .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                        |r| {
                            let d = &r.data.documents[r.doc];
                            d.id == id
                                && s.orb_reference_hint().is_some_and(|h| {
                                    h.contains(&format!("{id} 命中 {} 次", d.positions.len()))
                                })
                        }
                    ))?,
                    "could not return to the selected corpus document {id} in evidence"
                );
            }
        }
        self.key("escape", cx)?;
        self.ready(cx).await?;
        Ok(observation)
    }
}
