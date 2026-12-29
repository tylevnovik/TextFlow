//! Exercise only the fresh, disposable teaching workspace required by --verify.
use super::*;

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
                "3",
            ),
        ] {
            let to = digit.parse::<usize>()?;
            // These are the worked examples in docs/tutorial-samples.md.
            // A changed seed or new algorithm must not silently invalidate the guide.
            let (anchor, expected) = match number {
                1 => ("circular", (180, 400, 148)),
                2 => ("维修网络", (180, 1119, 526)),
                _ => ("North network", (260, 1131, 599)),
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
            self.coach_card_button("tutorial-read", cx)?;
            self.frame(&format!("compact-tutorial-{number}-texts"), cx)
                .await?;
            self.visible_target("coach-panel", 0, cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                    let note = s.reference_note().unwrap_or_default();
                    e.form.title == "文档信息"
                        && e.form.fields.iter().any(|item| {
                            item.value.contains(anchor)
                                && s.ws
                                    .corpus
                                    .iter()
                                    .any(|doc| field(doc, "raw_text") == item.value)
                        })
                        && (number != 3 || (note.contains("WoS") && note.contains("IncoPat")))
                        && e.form.detail.is_empty()
                }))?,
                "sample {number} did not open the ordinary document details"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.reference_note().is_none())?,
                "stale document note"
            );
            self.coach_card_button("tutorial-run", cx)?;
            self.tutorial_select_result(key, cx).await?;
            self.frame(&format!("compact-tutorial-{number}-table"), cx)
                .await?;
            self.visible_target("coach-panel", 0, cx)?;
            let (before, docs) = self.tutorial_table(key, cx)?;
            self.tutorial_evidence(number, from, cx).await?;
            self.tutorial_overview(cx).await?;
            self.frame(&format!("compact-tutorial-{number}-finished"), cx)
                .await?;
            self.coach_card_button("tutorial-results", cx)?;
            self.ready(cx).await?;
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
            self.coach_card_button("tutorial-parameter", cx)?;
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
                    && e.coach_hint().is_some_and(|hint| hint.contains(&suggested))))?,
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
                self.update(cx, |s, _, _| s.page == Page::Overview
                    && s.graph.dirty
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
                self.key("f5", cx)?;
            } else {
                self.coach_card_button("tutorial-run", cx)?;
            }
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
            self.tutorial_evidence(number, to, cx).await?;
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
            self.coach_card_button("tutorial-compare", cx)?;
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
            self.visible_target("coach-panel", 0, cx)?;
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
                            note.contains(&change) && [before, after].into_iter().all(|count|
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
        }
        fs::write(self.output.join("tutorial-runs.csv"), report)?;
        Ok(())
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
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Overview
                && s.orb_reference_hint().is_some())?,
            "overview navigation did not restore the reference actions on the open card"
        );
        Ok(())
    }

    // Both F5 and the assistant's Run shortcut must open the same first
    // table. Only an explicit selection should switch to the worked example.
    async fn tutorial_select_result(&self, key: &str, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        let index = self.update(cx, |s, _, _| -> Result<_> {
            let keys = s.result_choices();
            ensure!(
                s.page == Page::Results
                    && !s.practice_locked()
                    && s.analysis.quick.is_none()
                    && keys.first().copied() == Some(s.analysis.key.as_str()),
                "ordinary run should open the first result, got {} from {keys:?}",
                s.analysis.key
            );
            keys.iter()
                .position(|&k| k == key)
                .with_context(|| format!("missing {key} in {keys:?}"))
        })??;
        if index == 0 {
            return Ok(());
        }
        capture::checked_click(self.h, "result-picker", 0, (24., 14.), cx)?;
        self.ready(cx).await?;
        let visible = self.update(cx, |_, _, cx| -> Result<_> {
            let view = cx.global::<capture::Preview>();
            let (menu, _) = view.menu.context("result picker did not open")?;
            let row = view
                .rects
                .get("sheet-options")
                .and_then(|items| items.get(index));
            Ok(row.is_some_and(|r| {
                menu.contains(&r.center())
                    && menu.top() <= r.top()
                    && menu.bottom() >= r.bottom()
                    && ["coach-panel", "coach-open"].iter().all(|&id| {
                        view.rects
                            .get(id)
                            .is_none_or(|rects| rects.iter().all(|b| !b.contains(&r.center())))
                    })
            }))
        })??;
        if visible {
            capture::checked_click(self.h, "sheet-options", index, (24., 12.), cx)?;
        } else {
            // The selected row starts at the top. Use the native picker to
            // scroll through options below the compact window's visible area.
            self.key("home", cx)?;
            for _ in 0..index {
                self.key("down", cx)?;
            }
            self.key("enter", cx)?;
        }
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.key == key)?,
            "the ordinary result picker did not select {key}"
        );
        Ok(())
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

    async fn tutorial_evidence(
        &self,
        number: usize,
        value: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let example = self
            .update(cx, |s, _, _| {
                (0..s.record_count()).find(|&i| {
                    let cell = |name| s.cell(i, name);
                    match number {
                        1 => cell("term") == "circular" && cell("tf") == 360 && cell("df") == 180,
                        2 => {
                            cell("term_a") == "维修"
                                && cell("term_b") == "网络"
                                && cell("cooccurrence_count") == if value == 6 { 307 } else { 227 }
                        }
                        _ => {
                            cell("institution") == "North Teaching Lab"
                                && cell("year") == 2015
                                && cell("keyword") == "north"
                                && cell("cooccurrence_count") == if value == 6 { 3 } else { 1 }
                        }
                    }
                })
            })?
            .with_context(|| format!("sample {number}: missing example for parameter {value}"))?;
        if number == 3 {
            // The institution-level table does not promise token-level evidence.
            return Ok(());
        }
        // Read the exact worked example, not whichever row the grid selected by default.
        let position = self
            .update(cx, |s, _, _| s.grid.items.position(example))?
            .context("the worked example is not reachable in the result grid")?;
        self.key("home", cx)?;
        for _ in 0..position {
            self.key("down", cx)?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected == Some(example))?,
            "sample {number} could not select the worked example"
        );
        self.key("ctrl-e", cx)?;
        self.frame(&format!("compact-tutorial-{number}-evidence-{value}"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |reader| {
                    let data = &reader.data;
                    data.occurrences > 0
                        && data.result_key == s.analysis.key
                        && s.project()
                            .and_then(Project::latest)
                            .is_some_and(|r| r["run_id"].as_str() == data.run_id.as_deref())
                        && s.selected().is_some_and(|row| {
                            if number == 1 {
                                row["tf"] == data.occurrences && row["df"] == data.documents.len()
                            } else {
                                data.window == Some(value)
                                    && row["cooccurrence_count"] == data.occurrences
                            }
                        })
                }
            ))?,
            "sample {number}: selected counts did not match Ctrl+E evidence for parameter {value}"
        );
        self.key("escape", cx)?;
        self.ready(cx).await
    }
}
