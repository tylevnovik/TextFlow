//! Practice on ordinary controls, explicit handoff, project isolation and the in-form finder.
use super::*;
use crate::coach::Subject;
use std::{fmt::Write as _, time::Instant};

struct CoachPosition {
    viewport: Size<Pixels>,
    bar: Vec<Bounds<Pixels>>,
    target: Bounds<Pixels>,
    orb: Bounds<Pixels>,
    panel: Option<Bounds<Pixels>>,
}

impl CoachPosition {
    fn unchanged_page(&self, before: &Self) -> Result<()> {
        ensure!(
            self.viewport == before.viewport
                && self.bar == before.bar
                && self.target == before.target,
            "the guide moved the page: bar {:?} → {:?}, source {:?} → {:?}",
            before.bar,
            self.bar,
            before.target,
            self.target
        );
        Ok(())
    }
}

impl Host {
    pub(super) async fn coach_tools(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.repair_partial_mapping(cx).await?;
        self.practice_start("轨道交通条款词频与原文核对", cx)
            .await?;
        self.coach_step(1, cx).await?;
        let lesson = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible()
                && s.coach.active_course() == Some(0)
                && s.page == Page::Corpus
                && s.ws.corpus.is_empty())?,
            "expected an empty transport project with the practice guide open"
        );
        self.drag_coach(cx).await?;

        let mut log = String::from("step,elapsed_ms,documents,nodes\n");
        let mut report = String::from(super::coach::CHECKPOINT_COLUMNS);
        let mut selected = Value::Null;
        let mut docs = Vec::new();
        for step in 1..=18 {
            self.coach_step(step, cx).await?;
            let start = Instant::now();
            match step {
                2 => self.handoff_mapping(cx).await?,
                3 => docs = self.handoff_import(cx).await?,
                4 => self.switch_tool_projects(&lesson, &docs, cx).await?,
                7 => {
                    self.frame("coach-paused-graph", cx).await?;
                    self.wait_for_practice_input(step, cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.page == Page::Workflow
                            && s.coach_has_table(0)
                            && s.coach_has_phrase(0)
                            && s.graph.dirty
                            && s.graph.draft.nodes.len() == 2
                            && s.graph.draft.edges.is_empty())?,
                        "the lesson advanced beyond the two inputs without a click"
                    );
                }
                _ => {}
            }
            // A manual import is already complete on resumption. Keep the
            // comparison and export receipts open for the data checks below.
            if step >= 17 {
                self.reveal_practice_receipt(step, cx).await?;
            } else if step != 3 {
                self.practice_step(step, cx).await?;
            }
            self.update(cx, |s, _, _| {
                super::coach::playback_checkpoint(s, step, &lesson, &mut selected, &mut report)
            })??;
            if step == 14 {
                self.frame("coach-playback-evidence", cx).await?;
            } else if step >= 17 {
                self.practice_step(step, cx).await?;
            }
            self.coach_step(step + 1, cx).await?;
            self.update(cx, |s, _, _| -> Result<()> {
                ensure!(
                    s.pid() == lesson
                        && s.practice_visible() == (step < 18)
                        && (step < 3
                            || (s.ws.corpus.as_slice() == docs.as_slice()
                                && !s.import.active
                                && s.coach_imported(0))),
                    "step {step} changed the guide state, project or imported data"
                );
                writeln!(
                    log,
                    "{step},{},{},{}",
                    start.elapsed().as_millis(),
                    s.ws.corpus.len(),
                    s.graph.draft.nodes.len()
                )?;
                Ok(())
            })??;
            fs::write(self.output.join("coach-playback.csv"), &log)?;
            fs::write(self.output.join("coach-playback-steps.csv"), &report)?;
        }
        ensure!(
            self.update(cx, |s, _, _| !s.graph.dirty
                && s.editor.is_none()
                && s.project().is_some_and(|p| p.run_history.len() == 2)
                && s.coach.completed())?,
            "the resumed practice did not finish with two saved runs"
        );
        self.frame("coach-playback-complete", cx).await
    }

    async fn wait_for_practice_input(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        let (caption, target) =
            self.update(cx, |s, _, _| (s.practice_caption(), s.practice_target()))?;
        self.visible_target("practice-hit", 0, cx)?;
        // Wait longer than the former automatic advance interval. Neither a
        // form nor an ordinary step can proceed without the user's next click.
        cx.background_executor()
            .timer(Duration::from_millis(2650))
            .await;
        self.coach_step(step, cx).await?;
        ensure!(
            caption.is_some()
                && self.update(cx, |s, _, _| s.practice_visible()
                    && s.practice_caption() == caption
                    && s.practice_target() == target)?,
            "the exercise changed its prompt without input at step {step}"
        );
        Ok(())
    }

    async fn reveal_practice_receipt(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        // The export form can require several explicit format choices.
        // Check the receipt before using its normal close button.
        let receipt = |s: &Studio| {
            s.editor.as_ref().is_some_and(|e| match step {
                17 => e.form.title == "运行对比",
                18 => e.form.title.starts_with("导出完成"),
                _ => false,
            })
        };
        for _ in 0..24 {
            self.practice_press(cx).await?;
            if self.update(cx, |s, _, _| receipt(s))? {
                break;
            }
            self.coach_step(step, cx).await?;
        }
        self.coach_step(step, cx).await?;
        let close = if step == 17 { "form-commit" } else { "form-x" };
        ensure!(
            self.update(cx, |s, _, _| receipt(s)
                && s.practice_target() == Some(Subject::Control(close.into())))?,
            "step {step} did not stop at the visible receipt's close action"
        );
        if step == 17 {
            self.frame("coach-playback-comparison", cx).await?;
            self.wait_for_practice_input(step, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.export.is_none())?,
                "comparison started an export"
            );
        } else {
            self.frame("coach-playback-export", cx).await?;
        }
        Ok(())
    }

    // Follow the ordinary manual route while the guide points to the shortcut.
    pub(super) async fn open_manual_mapping(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_step(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_target()
                == Some(Subject::Control("import-suggest".into()))
                && s.import_suggestion().is_some()
                && s.editor.is_none()
                && s.coach_preview_ready(0)
                && !s.coach_map_ready(0)
                && s.ws.corpus.is_empty())?,
            "the original preview should offer a suggestion and wait for the user"
        );
        self.visible_target("import-suggest", 0, cx)?;
        capture::checked_click(self.h, "mapping", 0, (24., 16.), cx)?;
        self.coach_step(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some()
                && s.practice_target()
                    == Some(Subject::Control("form-input-body".into())))?,
            "opening the regular mapping form did not redirect guidance to its body field"
        );
        Ok(())
    }

    // Paste a two-line body with a final newline, leave before mapping
    // metadata, import through the ordinary form, then resume in place.
    async fn repair_partial_mapping(&self, cx: &mut AsyncApp) -> Result<()> {
        self.practice_start("部分映射修复练习", cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.practice_step(1, cx).await?;
        self.open_manual_mapping(cx).await?;
        self.enter("body", "标题\n摘要\n", cx)?;
        self.frame("repair-trailing-newline", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .practice_target()
                .is_some_and(|t| t != Subject::Control("form-input-body".into())))?,
            "the trailing newline still blocks the next mapping"
        );
        self.coach_card_button("practice-exit", cx)?;
        self.submit(cx).await?;
        capture::checked_click(self.h, "confirm-import", 0, (34., 16.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.len() == 18
                && !s.coach_imported(0))?,
            "partial handoff must have 18 imported documents with incomplete metadata"
        );
        self.resume_tool_practice(2, cx).await?;
        self.frame("repair-detected", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_caption().is_some_and(|t| [
                "编号", "标题", "年份", "机构"
            ]
            .iter()
            .all(|word| t.contains(word))
                && !t.contains("正文拼接")))?,
            "does not identify exactly which fields are still missing"
        );
        self.coach_card_button("practice-repair", cx)?;
        self.frame("repair-confirm", cx).await?;
        ensure!(self.update(cx, |s, _, _| s.confirm.active() && !s.coach_imported(0))?);
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.practice_visible() && !s.coach_imported(0))?);
        self.coach_card_button("practice-repair", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "dialog-actions", 1, (30., 20.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.confirm.active() && s.coach_imported(0))?,
            "confirmed source mapping did not produce the full example"
        );
        self.coach_step(4, cx).await?;
        self.frame("repair-recovered", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.coach_imported(0)
                && s.ws.corpus.len() == 18
                && s.project().is_some_and(
                    |p| p.source_files.len() == 1 && p.run_history.is_empty()
                ))?,
            "repair duplicated input, changed projects or lost the exercise"
        );
        self.practice_step(4, cx).await?;
        ensure!(self.update(cx, |s, _, _| s.coach_has_table(0) && s.pid() == project)?);
        self.coach_card_button("practice-exit", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "coach-open", 0, (26., 26.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-home", cx)?;
        self.ready(cx).await
    }

    async fn handoff_mapping(&self, cx: &mut AsyncApp) -> Result<()> {
        let (template, body) = self.update(cx, |s, _, _| {
            (
                s.import.template.clone(),
                textflow_core::ingest::field_list(&s.import.template),
            )
        })?;
        self.open_manual_mapping(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.guide_value("body", cx))
                .as_ref()
                == Some(&body))?,
            "the mapping form did not open at the project's ordinary body value"
        );
        self.frame("compact-coach-enter-mapping", cx).await?;
        self.practice_press(cx).await?;
        let focus = self
            .update(cx, |_, w, cx| w.focused(cx))?
            .context("the body field lost focus after typing")?;
        self.coach_card_button("practice-exit", cx)?;
        self.frame("compact-coach-paused-mapping", cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| !s.practice_visible()
                && !s.coach.visible()
                && s.coach.step_number() == 2
                && w.focused(cx).as_ref() == Some(&focus)
                && s.import.template == template
                && s.ws.corpus.is_empty()
                && s.editor
                    .as_ref()
                    .and_then(|e| e.guide_value("body", cx))
                    .as_deref()
                    == Some("标题\n摘要"))?,
            "dismissing the guide should retain keyboard focus and keep the two-line draft uncommitted"
        );
        // Cancel the editor separately, then resume at the original suggestion.
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.import.template == template
                && s.coach_preview_ready(0)
                && !s.coach_map_ready(0))?,
            "cancelling the mapping changed the preview"
        );
        self.resume_tool_practice(2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_target()
                == Some(Subject::Control("import-suggest".into())))?,
            "the guide did not return to the available mapping suggestion"
        );
        self.frame("compact-coach-import-suggestion", cx).await
    }

    async fn handoff_import(&self, cx: &mut AsyncApp) -> Result<Vec<Value>> {
        ensure!(
            self.update(cx, |s, _, _| s.coach_map_ready(0)
                && s.ws.corpus.is_empty()
                && s.practice_target()
                    == Some(Subject::Control("confirm-import".into())))?,
            "applying a suggestion must leave the final import decision to the user"
        );
        self.frame("compact-coach-import-review", cx).await?;
        self.key("escape", cx)?;
        self.frame("compact-coach-paused", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.practice_visible()
                && !s.coach.visible()
                && s.coach.step_number() == 3
                && s.coach_map_ready(0)
                && s.ws.corpus.is_empty())?,
            "leaving practice did not preserve the two-column import preview"
        );
        self.find_mapping_field(cx).await?;
        capture::checked_click(self.h, "confirm-import", 0, (34., 16.), cx)?;
        self.frame("compact-coach-manual-import", cx).await?;
        let docs = self.update(cx, |s, _, _| s.ws.corpus.as_slice().to_vec())?;
        ensure!(
            docs.len() == 18
                && self.update(cx, |s, _, _| !s.practice_visible()
                    && !s.import.active
                    && s.coach_imported(0))?,
            "manual import did not create one complete corpus"
        );
        self.resume_tool_practice(4, cx).await?;
        Ok(docs)
    }

    pub(super) async fn resume_tool_practice(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        // The in-form finder can leave the assistant open. If the ball is
        // collapsed, first open it, then use the saved lesson if offered.
        self.visible_target("coach-open", 0, cx)?;
        if !self.update(cx, |_, _, cx| {
            cx.global::<capture::Preview>()
                .rects
                .contains_key("coach-panel")
        })? {
            capture::checked_click(self.h, "coach-open", 0, (26., 26.), cx)?;
            self.ready(cx).await?;
            ensure!(
                !self.update(cx, |s, _, _| s.practice_visible())?,
                "opening the daily assistant must not restart an exited lesson"
            );
            self.visible_target("coach-resume", 0, cx)?;
        }
        if !self.update(cx, |s, _, _| s.practice_visible())? {
            self.coach_card_button("coach-resume", cx)?;
        }
        self.coach_step(step, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible())?,
            "the practice guide did not return at step {step}"
        );
        Ok(())
    }

    async fn switch_tool_projects(
        &self,
        lesson: &str,
        docs: &[Value],
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.coach_card_button("practice-exit", cx)?;
        self.ready(cx).await?;
        let prefs = preferences::load();
        let saved = serde_json::to_value(prefs.lessons.get(lesson))?;
        ensure!(
            prefs.welcome_seen
                && saved["tracks"][0]["index"] == 3
                && saved["tracks"][0]["closed"] == true
                && self.update(cx, |s, _, _| !s.practice_visible())?,
            "exiting practice did not save the step to the workspace"
        );
        self.find_project_fields(cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        capture::checked_click(self.h, "destinations", 0, (24., 18.), cx)?;
        self.frame("coach-switch-projects", cx).await?;
        let open = self.visible_target(&format!("open-project-{lesson}"), 0, cx)?;
        ensure!(
            !self.visible_target("coach-panel", 0, cx)?.intersects(&open),
            "assistant covered the project entry"
        );
        capture::checked_click(self.h, &format!("open-project-{lesson}"), 0, (24., 16.), cx)?;
        self.frame("coach-resume-hidden", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == lesson
                && s.ws.corpus.as_slice() == docs
                && !s.coach.welcome
                && !s.coach.visible()
                && !s.practice_visible()
                && s.coach.step_number() == 4
                && s.coach_imported(0))?,
            "reopening the lesson lost its progress, closed state or imported data"
        );
        self.resume_tool_practice(4, cx).await?;
        self.frame("coach-resumed", cx).await
    }

    pub(super) fn visible_target(
        &self,
        id: &str,
        index: usize,
        cx: &mut AsyncApp,
    ) -> Result<Bounds<Pixels>> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                capture::check_target(id, index, (12., 12.), w, cx)
            })
        })?
    }

    // Inspect a single fresh layout. A target inside the viewport can still
    // be hidden under the orb or its attached card.
    fn coach_position(
        &self,
        target_id: &str,
        expanded: bool,
        cx: &mut AsyncApp,
    ) -> Result<CoachPosition> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<_> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let rects = &cx.global::<capture::Preview>().rects;
                let bar = rects
                    .get("page-bar")
                    .filter(|v| !v.is_empty())
                    .context("missing page toolbar")?
                    .clone();
                let target = capture::check_target(target_id, 0, (24., 16.), w, cx)?;
                let orb = capture::check_target("coach-open", 0, (51., 51.), w, cx)?;
                ensure!(
                    (orb.size.width - px(52.)).abs() <= px(1.)
                        && (orb.size.height - px(52.)).abs() <= px(1.)
                        && !orb.intersects(&target),
                    "invalid orb bounds {orb:?} near {target_id} {target:?}"
                );
                let panel = if expanded {
                    let card = capture::check_target("coach-panel", 0, (48., 36.), w, cx)?;
                    ensure!(
                        !card.intersects(&target) && !card.intersects(&orb),
                        "floating card {card:?} obscures {target_id} {target:?} or orb {orb:?}"
                    );
                    let exit = capture::check_target("practice-exit", 0, (12., 12.), w, cx)?;
                    let hit = capture::check_target("practice-hit", 0, (12., 12.), w, cx)?;
                    ensure!(
                        card.contains(&exit.center()) && target.contains(&hit.center()),
                        "the exit or the import highlight is misplaced: exit={exit:?}, hit={hit:?}, import={target:?}"
                    );
                    for id in [
                        "coach-hide",
                        "coach-do",
                        "coach-play",
                        "coach-steps",
                        "orb-ask",
                    ] {
                        ensure!(
                            rects.get(id).is_none_or(Vec::is_empty),
                            "unexpected assistant action on the practice card: {id}"
                        );
                    }
                    Some(card)
                } else {
                    ensure!(
                        ["coach-panel", "practice-hit", "practice-exit"]
                            .into_iter()
                            .all(|id| rects.get(id).is_none_or(Vec::is_empty)),
                        "the dismissed exercise retained a card or a highlight"
                    );
                    None
                };
                Ok(CoachPosition {
                    viewport: w.viewport_size(),
                    bar,
                    target,
                    orb,
                    panel,
                })
            })
        })?
    }

    async fn coach_position_frame(
        &self,
        label: &str,
        expanded: bool,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<CoachPosition> {
        self.frame(label, cx).await?;
        let at = self
            .coach_position("orb-file-picker", expanded, cx)
            .with_context(|| format!("measuring {label}"))?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.visible() == expanded
                && s.coach.step_number() == 1
                && s.practice_visible() == expanded
                && s.page == Page::Corpus
                && !s.import.active
                && s.import.paths.is_empty()
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && s.find.is_none()
                && s.editor.is_none()
                && !s.confirm.active())?,
            "moving or toggling the orb changed the exercise at {label}"
        );
        write!(report, "{label},{expanded}")?;
        for rect in [at.orb, at.panel.unwrap_or_default(), at.target] {
            write!(
                report,
                ",{},{},{},{}",
                f32::from(rect.left()),
                f32::from(rect.top()),
                f32::from(rect.size.width),
                f32::from(rect.size.height)
            )?;
        }
        writeln!(report)?;
        fs::write(self.output.join("coach-placement.csv"), report.as_bytes())?;
        Ok(at)
    }

    async fn drag_coach(&self, cx: &mut AsyncApp) -> Result<()> {
        let mut report = String::from(
            "frame,expanded,orb_x,orb_y,orb_w,orb_h,panel_x,panel_y,panel_w,panel_h,source_x,source_y,source_w,source_h\n",
        );
        let desktop = self.drag_coach_at_size("", &mut report, cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        let compact = self.drag_coach_at_size("compact-", &mut report, cx).await?;
        ensure!(
            compact.orb.right() < desktop.orb.right(),
            "the orb did not return to the smaller viewport"
        );
        // Exercise both resize directions and leave the compact preview ready
        // for the mapping and manual import interactions below.
        for (dims, label, before) in [
            ((1280., 800.), "coach-resized-back", &desktop),
            ((724., 501.), "compact-coach-resized-back", &compact),
        ] {
            capture::resize(self.h, dims, cx).await?;
            self.coach_position_frame(label, true, &mut report, cx)
                .await?
                .unchanged_page(before)?;
        }
        Ok(())
    }

    async fn drag_coach_at_size(
        &self,
        prefix: &str,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<CoachPosition> {
        let frame = |suffix: &str| format!("{prefix}coach-{suffix}");
        let initial = self
            .coach_position_frame(&frame("floating"), true, report, cx)
            .await?;
        let center = point(px(26.), px(26.));
        // Release just inside the left snap zone while the guide is open.
        // The separate layer-order replay checks every event during this gesture.
        self.gesture(initial.orb.origin + center, point(px(46.), px(168.)), cx)?;
        let moved = self
            .coach_position_frame(&frame("floating-drag"), true, report, cx)
            .await?;
        moved.unchanged_page(&initial)?;
        ensure!(
            !moved.orb.contains(&initial.orb.center())
                && (moved.orb.left() - px(14.)).abs() <= px(1.),
            "expanded orb did not snap to the left edge: {:?} → {:?}",
            initial.orb,
            moved.orb
        );
        // A click, unlike a drag, dismisses the guide without opening the picker.
        capture::checked_click(self.h, "coach-open", 0, (26., 26.), cx)?;
        let hidden = self
            .coach_position_frame(&frame("minimized"), false, report, cx)
            .await?;
        hidden.unchanged_page(&initial)?;
        // Pull the closed orb beyond the right inset without leaving the window.
        // Park it halfway down the page, between mapping and import actions.
        let end = point(hidden.viewport.width - px(2.), hidden.viewport.height * 0.5);
        self.gesture(hidden.orb.origin + center, end, cx)?;
        let parked = self
            .coach_position_frame(&frame("minimized-drag"), false, report, cx)
            .await?;
        parked.unchanged_page(&initial)?;
        ensure!(
            !parked.orb.contains(&hidden.orb.center())
                && (parked.viewport.width - parked.orb.right() - px(14.)).abs() <= px(1.)
                && (parked.orb.center().y - end.y).abs() <= px(1.),
            "closed orb did not follow the pointer to the right edge: {:?}",
            parked.orb
        );
        self.resume_tool_practice(1, cx).await?;
        let restored = self
            .coach_position_frame(&frame("restored"), true, report, cx)
            .await?;
        restored.unchanged_page(&initial)?;
        Ok(restored)
    }

    async fn find_mapping_field(&self, cx: &mut AsyncApp) -> Result<()> {
        let template = self.update(cx, |s, _, _| s.import.template.clone())?;
        capture::checked_click(self.h, "mapping", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.enter("delimiter", " / ", cx)?;
        // Every column has an identically labelled checkbox. Locate the
        // last one by its real key, well below the initial viewport.
        let (key, original) = self
            .update(cx, |s, _, _| {
                let fields = &s.editor.as_ref()?.form.fields;
                let last = fields
                    .iter()
                    .rev()
                    .find(|f| f.key.starts_with("required-"))?;
                Some((last.key.clone(), last.value == "true"))
            })?
            .context("mapping form has no column requirements")?;
        self.key("f2", cx)?;
        self.find_form_query(&key, &key, cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.frame("compact-coach-field-mapping", cx).await?;
        let marker = self.visible_target(&format!("form-coach-{key}"), 0, cx)?;
        let control = format!("form-switch-{key}");
        ensure!(
            marker.contains(&self.visible_target(&control, 0, cx)?.center()),
            "the finder did not reveal {key}"
        );
        capture::checked_click(self.h, &control, 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| s.find.is_none()
                && s.editor.as_ref().is_some_and(|e| e
                    .line_input("delimiter")
                    .is_some_and(|input| input.read(cx).value().as_str() == " / ")
                    && e.form
                        .fields
                        .iter()
                        .any(|f| f.key == key && (f.value == "true") != original)))?,
            "the revealed checkbox was unreachable or a prior edit was overwritten"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && !s.practice_visible()
                && s.coach.step_number() == 3
                && s.import.template == template
                && s.coach_map_ready(0)
                && s.ws.corpus.is_empty())?,
            "cancelling the mapping edit changed the paused preview"
        );
        Ok(())
    }

    async fn find_project_fields(&self, cx: &mut AsyncApp) -> Result<()> {
        const NAME: &str = "独立项目字段定位";
        const DESCRIPTION: &str = "保留已输入的研究目标";
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", NAME, cx)?;
        self.enter("description", DESCRIPTION, cx)?;
        self.key("f2", cx)?;
        self.find_form_query("项目名称", "name", cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.frame("compact-coach-field-name", cx).await?;
        let marker = self.visible_target("form-coach-name", 0, cx)?;
        ensure!(
            marker.contains(&self.visible_target("form-input-name", 0, cx)?.center()),
            "the finder did not mark the name input"
        );
        let name_focused = |cx: &mut AsyncApp| {
            self.update(cx, |s, w, cx| {
                s.find.is_none()
                    && s.editor
                        .as_ref()
                        .and_then(|e| e.line_input("name"))
                        .is_some_and(|input| {
                            input.focus_handle(cx).is_focused(w)
                                && input.read(cx).value().as_str() == NAME
                        })
            })
        };
        ensure!(
            name_focused(cx)?,
            "finding the name field lost its focus or value"
        );
        self.key("f2", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_some())?,
            "F2 did not reopen the field finder"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            name_focused(cx)?,
            "Esc did not return to the existing editor"
        );
        capture::checked_click(self.h, "form-find", 0, (14., 14.), cx)?;
        self.find_form_query("starter", "starter", cx).await?;
        capture::checked_click(self.h, "find-field-starter", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.frame("compact-coach-field-starter", cx).await?;
        let marker = self.visible_target("form-coach-starter", 0, cx)?;
        ensure!(
            marker.contains(&self.visible_target("form-switch-starter", 0, cx)?.center()),
            "the finder did not reveal the starter option"
        );
        self.select_starter(cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.find.is_none()
                && !s.coach.visible()
                && s.coach.step_number() == 0
                && s.ws.corpus.is_empty()
                && !s.graph.draft.nodes.is_empty()
                && s.project().is_some_and(|p| p.name == NAME
                    && p.description == DESCRIPTION
                    && p.source_files.is_empty()
                    && p.dictionary_set
                        .collections
                        .values()
                        .any(|g| !g.tables.is_empty())))?,
            "new project lost the entered values or inherited lesson data"
        );
        Ok(())
    }

    pub(super) async fn find_form_query(
        &self,
        query: &str,
        key: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let finder = s.find.as_ref().context("missing in-form finder")?;
            finder
                .input
                .update(cx, |input, cx| input.set_value(query.to_owned(), w, cx));
            Ok(())
        })??;
        self.frame(&format!("compact-coach-find-{key}"), cx).await?;
        self.visible_target(&format!("find-field-{key}"), 0, cx)?;
        Ok(())
    }
}
