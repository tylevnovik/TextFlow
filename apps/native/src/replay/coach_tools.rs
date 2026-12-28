//! Real-time playback, handoff, project isolation and the in-form finder.
//! This replay deliberately uses the application's timers, never a virtual clock.
use super::*;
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
        capture::checked_click(self.h, "coach-start", 0, (36., 18.), cx)?;
        self.coach_step(1, cx).await?;
        let lesson = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.active_course() == Some(0)
                && s.page == Page::Corpus
                && s.ws.corpus.is_empty())?,
            "expected a new transport project"
        );
        self.drag_coach(cx).await?;

        let mut log = String::from("from,step,playing,elapsed_ms,documents,nodes\n");
        self.play_until(1, 3, &mut log, cx).await?;
        self.frame("compact-coach-paused", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach_map_ready(0) && s.ws.corpus.is_empty())?,
            "pause did not leave the two-column preview ready for manual import"
        );
        self.coach_position("mapping", true, cx)?;
        self.find_mapping_field(cx).await?;
        self.coach_position("confirm-import", true, cx)?;
        capture::checked_click(self.h, "confirm-import", 0, (34., 16.), cx)?;
        self.frame("compact-coach-manual-import", cx).await?;
        self.coach_step(3, cx).await?;
        let docs = self.update(cx, |s, _, _| s.ws.corpus.as_slice().to_vec())?;
        ensure!(
            docs.len() == 18
                && self.update(cx, |s, _, _| !s.import.active && s.coach_imported(0))?,
            "manual import did not create one complete corpus"
        );
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.coach_step(4, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.as_slice() == docs.as_slice()
                && !s.import.active
                && s.coach_imported(0))?,
            "acknowledging the manual import imported it again"
        );

        // Switch projects while the guide is hidden. Neither its visibility
        // nor its progress should be inherited by the other project.
        capture::checked_click(self.h, "coach-hide", 0, (14., 14.), cx)?;
        self.ready(cx).await?;
        let prefs = preferences::load();
        let saved = serde_json::to_value(prefs.lessons.get(&lesson))?;
        ensure!(
            prefs.welcome_seen
                && saved["tracks"][0]["index"] == 3
                && saved["tracks"][0]["closed"] == true,
            "the hidden step was not saved to the workspace"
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
                && s.ws.corpus.as_slice() == docs.as_slice()
                && !s.coach.welcome
                && !s.coach.visible()
                && !s.coach.playing()
                && s.coach.step_number() == 4
                && s.coach_imported(0))?,
            "reopening the lesson lost its progress, hidden state or imported data"
        );
        // F2 reopened the ball in the other project. The window stays
        // expanded but the previously closed lesson needs an explicit resume.
        self.visible_target("coach-panel", 0, cx)?;
        capture::checked_click(self.h, "coach-resume", 0, (24., 12.), cx)?;
        self.coach_step(4, cx).await?;
        self.frame("coach-resumed", cx).await?;
        self.play_until(4, 7, &mut log, cx).await?;
        self.frame("coach-paused-graph", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == lesson
                && s.ws.corpus.as_slice() == docs.as_slice()
                && s.coach_imported(0)
                && s.coach_has_table(0)
                && s.page == Page::Workflow
                && s.graph.dirty
                && s.graph.draft.nodes.len() == 2
                && s.graph.draft.edges.is_empty())?,
            "playback did not stop after adding the two input nodes"
        );
        fs::write(self.output.join("coach-playback.csv"), log)?;
        self.finish_playback(&lesson, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == lesson
                && s.ws.corpus.as_slice() == docs.as_slice()
                && !s.graph.dirty
                && s.project().is_some_and(|p| p.run_history.len() == 2)
                && s.coach.completed()
                && !s.coach.playing())?,
            "continuing the demonstration did not finish the original project"
        );
        Ok(())
    }

    async fn finish_playback(&self, project: &str, cx: &mut AsyncApp) -> Result<()> {
        let mut selected = Value::Null;
        let mut report = String::from(super::coach::CHECKPOINT_COLUMNS);
        let started = Instant::now();
        let mut last = started;
        for step in 7..=18 {
            // Only two user gestures start playback, once after manually
            // pausing at the graph and once after reviewing the comparison.
            if matches!(step, 7 | 18) {
                capture::checked_click(self.h, "coach-play", 0, (14., 14.), cx)?;
                last = Instant::now();
            }
            loop {
                self.ready(cx).await?;
                let advanced = self.update(cx, |s, w, _| -> Result<bool> {
                    let current = s.coach.step_number();
                    let playing = s.coach.playing();
                    let advanced = current == step + 1;
                    ensure!(
                        (current == step || advanced)
                            && s.coach.active_course() == Some(0)
                            && playing != (advanced && step >= 17)
                            && last.elapsed() < Duration::from_secs(30),
                        "playback stalled at {step}: observed {current}, playing={playing}, active={}, editor={:?}, notice={:?}",
                        w.is_window_active(),
                        s.editor.as_ref().map(|e| &e.form.title),
                        s.notice.failure()
                    );
                    if advanced {
                        ensure!(
                            step == 18 || started.elapsed() >= Duration::from_secs(2 * (step - 7) as u64),
                            "step {step} ran before its scheduled delay"
                        );
                        super::coach::playback_checkpoint(s, step, project, &mut selected, &mut report)?;
                    }
                    Ok(advanced)
                })??;
                if advanced {
                    last = Instant::now();
                    break;
                }
            }
            fs::write(self.output.join("coach-playback-steps.csv"), &report)?;
            if step == 14 {
                self.frame("coach-playback-evidence", cx).await?;
            } else if matches!(step, 17 | 18) {
                if step == 17 {
                    self.frame("coach-playback-comparison", cx).await?;
                    cx.background_executor()
                        .timer(Duration::from_millis(2650))
                        .await;
                    ensure!(
                        self.update(cx, |s, _, _| s.coach.step_number() == 18
                            && !s.coach.playing()
                            && s.export.is_none()
                            && s.editor
                                .as_ref()
                                .is_some_and(|e| e.form.title == "运行对比"))?,
                        "playback continued past the comparison without user input"
                    );
                } else {
                    self.frame("coach-playback-export", cx).await?;
                }
                self.key("escape", cx)?;
                self.coach_step(step + 1, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_none() && !s.coach.playing())?,
                    "dismissing the step {step} dialog restarted playback"
                );
            }
        }
        self.frame("coach-playback-complete", cx).await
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
                    for id in ["coach-hide", "coach-do", "coach-play"] {
                        let button = capture::check_target(id, 0, (12., 12.), w, cx)?;
                        ensure!(
                            card.contains(&button.center()),
                            "{id} is outside the floating card"
                        );
                    }
                    Some(card)
                } else {
                    ensure!(
                        rects.get("coach-panel").is_none_or(Vec::is_empty),
                        "the collapsed guide still has a floating card"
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
                && !s.coach.playing()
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
        // for the real playback, mapping and import interactions below.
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
        capture::checked_click(self.h, "coach-hide", 0, (14., 14.), cx)?;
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
        capture::checked_click(self.h, "coach-open", 0, (51., 51.), cx)?;
        let restored = self
            .coach_position_frame(&frame("restored"), true, report, cx)
            .await?;
        restored.unchanged_page(&initial)?;
        Ok(restored)
    }

    async fn play_until(
        &self,
        from: usize,
        through: usize,
        log: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let toggle =
            |cx: &mut AsyncApp| capture::checked_click(self.h, "coach-play", 0, (14., 14.), cx);
        let start = Instant::now();
        toggle(cx)?;
        // The first action is immediate. Subsequent steps must come from
        // the real delayed callback, with no further synthetic input.
        for expected in from + 1..=through {
            loop {
                self.ready(cx).await?;
                let step = self.update(cx, |s, w, _| -> Result<usize> {
                    let step = s.coach.step_number();
                    let playing = s.coach.playing();
                    let active = w.is_window_active();
                    ensure!(
                        playing
                            && s.coach.active_course() == Some(0)
                            && step <= expected
                            && start.elapsed() < Duration::from_secs(15),
                        "expected {expected}, saw {step}, playing={playing}, active={active}, {:?}",
                        s.notice.failure()
                    );
                    if step < expected {
                        return Ok(step);
                    }
                    let elapsed = start.elapsed().as_millis();
                    ensure!(
                        elapsed >= (step - from - 1) as u128 * 2000,
                        "auto action advanced without waiting"
                    );
                    let valid = match step {
                        2 => s.coach_preview_ready(0) && !s.coach_map_ready(0),
                        3 => s.coach_map_ready(0),
                        5 => s.coach_has_table(0) && !s.coach_has_phrase(0),
                        6 => s.coach_has_phrase(0),
                        7 => s.graph.draft.nodes.len() == 2,
                        _ => false,
                    };
                    ensure!(
                        valid,
                        "step {step} advanced without the expected project changes"
                    );
                    writeln!(
                        log,
                        "{from},{step},true,{elapsed},{},{}",
                        s.ws.corpus.len(),
                        s.graph.draft.nodes.len()
                    )?;
                    Ok(step)
                })??;
                if step == expected {
                    break;
                }
            }
        }
        toggle(cx)?;
        self.coach_step(through, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.playing())?,
            "pause button did not stop playback"
        );
        // Wait beyond the next 2.3 s callback. A cancelled timer must
        // neither change the project nor issue another operation.
        cx.background_executor()
            .timer(Duration::from_millis(2650))
            .await;
        self.coach_step(through, cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            ensure!(!s.coach.playing(), "playback resumed by itself");
            writeln!(
                log,
                "{from},{through},false,{},{},{}",
                start.elapsed().as_millis(),
                s.ws.corpus.len(),
                s.graph.draft.nodes.len()
            )?;
            Ok(())
        })?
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
        self.coach_step(3, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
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

    async fn find_form_query(&self, query: &str, key: &str, cx: &mut AsyncApp) -> Result<()> {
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
