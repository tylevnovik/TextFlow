//! Manual tours on an unmodified reference project. Rebuild the itinerary at
//! each size so a desktop-only control cannot stand in for a compact one.
use super::*;
use crate::coach::Subject;
use std::{fmt::Write as _, sync::Arc};

type FormStops = (&'static str, &'static [&'static str]);

type Stop = (String, usize, usize, Subject, String);

fn required(page: Page) -> (&'static str, &'static [&'static str]) {
    match page {
        Page::Projects => (
            "projects",
            &["navigation", "projects-toolbar", "projects-list"],
        ),
        Page::Overview => ("overview", &["overview-cover", "overview-metrics"]),
        Page::Corpus => ("corpus", &["corpus-toolbar", "corpus-table"]),
        Page::Dictionary => ("dictionary", &["dictionary-category"]),
        Page::Workflow => (
            "workflow",
            &[
                "workflow-canvas",
                "workflow-list",
                "workflow-actions",
                "workflow-properties",
            ],
        ),
        Page::Results => ("results-empty", &["results-workflow"]),
        Page::History => ("history-empty", &[]),
        Page::Reviews => ("reviews", &["reviews-start"]),
        Page::Experiments => ("experiments", &[]),
        Page::Models => (
            "models",
            &[
                "models-status",
                "models-library",
                "models-filter",
                "models-entry",
            ],
        ),
        Page::Settings => ("settings", &[]),
    }
}

impl Host {
    pub(super) async fn page_tours(&self, cx: &mut AsyncApp) -> Result<()> {
        // replay.rs opens the optional Projects tour, then clicks "tour-stop".
        // That choice should return to the launcher and persist across pages.
        let prefs = preferences::load();
        ensure!(
            prefs.manual_introductions
                && prefs.introductions.contains("projects")
                && self.update(cx, |s, _, _| s.page == Page::Projects
                    && s.coach.welcome
                    && s.prefs.manual_introductions
                    && !s.orb_touring())?,
            "stopping the optional project tour did not return to the launcher in manual mode"
        );
        self.visible_target("coach-reference", 0, cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.open_reference(cx).await?;
        let (workspace, draft) =
            self.update(cx, |s, _, _| (s.ws.clone(), s.graph.draft.clone()))?;
        ensure!(
            !draft.nodes.is_empty()
                && workspace
                    .current_project
                    .as_ref()
                    .is_some_and(|p| p.run_history.is_empty()),
            "expected a reference workflow with no saved runs"
        );
        let mut report = String::from(concat!(
            "frame,scene,index,total,subject,window_width,window_height,x,y,width,height,",
            "card_x,card_y,card_width,card_height,ball_x,ball_y,ball_width,ball_height,",
            "visible_fraction,explanation\n"
        ));
        for (prefix, dimensions) in [("", (1280., 800.)), ("compact-", (724., 501.))] {
            capture::resize(self.h, dimensions, cx).await?;
            for page in Page::ALL {
                self.walk_page(page, prefix, &mut report, cx)
                    .await
                    .with_context(|| format!("manual tour of {page:?} at {dimensions:?}"))?;
                self.walk_related_forms(page, prefix, &mut report, cx)
                    .await
                    .with_context(|| format!("form tours of {page:?} at {dimensions:?}"))?;
                ensure!(
                    self.update(cx, |s, _, _| Arc::ptr_eq(&workspace, &s.ws)
                        && !s.graph.dirty
                        && s.graph.draft == draft
                        && s.editor.is_none()
                        && !s.confirm.active()
                        && s.page == page)?,
                    "tour changed the reference, its draft or active page on {page:?}"
                );
            }
        }
        let prefs = preferences::load();
        ensure!(
            prefs.manual_introductions
                && Page::ALL
                    .iter()
                    .all(|&p| prefs.introductions.contains(required(p).0)),
            "manual mode or one of the eleven completed introductions was not saved"
        );
        Ok(())
    }

    async fn walk_page(
        &self,
        page: Page,
        prefix: &str,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.coach_collapsed(cx)?;
        // The rail has nine tabs plus separate model and settings buttons.
        // Dispatch a pointer gesture at the measured page control in all cases.
        self.press_tour_target(Subject::Page(page), cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.page == page && !s.orb_touring())?,
            "navigation failed or started an automatic tour"
        );
        capture::checked_click(self.h, "coach-open", 0, (51., 51.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("orb-tour", cx)?;
        let (scene, regions) = required(page);
        let mut step = self.page_stop(scene, 1, cx).await?;
        let total = step.2;
        let mut visited = Vec::new();
        for i in 1..=total {
            if i > 1 {
                step = self.page_stop(scene, i, cx).await?;
            }
            ensure!(
                step.2 == total && !visited.contains(&step.3),
                "changed or repeated step {step:?}"
            );
            if i == 1 && page != Page::Projects {
                ensure!(step.3 == Subject::Page(page), "wrong first target {step:?}");
            }
            if i == 1 && matches!(page, Page::Results | Page::History) {
                ensure!(
                    step.4.contains("工作流") && step.4.contains("运行"),
                    "empty state omits how to obtain a run: {step:?}"
                );
            }
            let name = format!("{prefix}page-tour-{scene}-{i:02}");
            self.frame(&name, cx).await?;
            self.audit_page_stop(&step, &name, report, cx)
                .with_context(|| format!("checking {name}"))?;
            visited.push(step.3.clone());
            self.coach_card_button("tour-next", cx)?;
        }
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.orb_touring()
                && s.orb_tour_snapshot().is_none()
                && s.prefs.manual_introductions
                && s.prefs.introductions.contains(scene))?,
            "finishing {scene} did not return to the manual card"
        );
        self.visible_target("orb-tour", 0, cx)?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        for &id in regions {
            ensure!(
                visited.contains(&Subject::Region(id)),
                "missing {id} in {visited:?}"
            );
        }
        let controls: &[&str] = match page {
            Page::Projects => &["create"],
            Page::Workflow => &["run"],
            Page::Reviews => &["new-review"],
            Page::Experiments => &["new-experiment"],
            Page::Settings => &["themes", "materials", "motion"],
            _ => &[],
        };
        for &key in controls {
            ensure!(
                visited.contains(&Subject::Control(key.to_owned().into())),
                "missing {key} in {visited:?}"
            );
        }
        if page == Page::History {
            ensure!(
                visited.contains(&Subject::Page(Page::Workflow)),
                "history does not explain where a run comes from"
            );
        }
        if page == Page::Dictionary {
            ensure!(
                visited.contains(&Subject::Region("dictionary-empty"))
                    || visited.contains(&Subject::Region("dictionary-sheet"))
                        && visited.contains(&Subject::Region("dictionary-tools")),
                "missing dictionary details in {visited:?}"
            );
        }
        Ok(())
    }

    pub(super) async fn press_tour_target(&self, target: Subject, cx: &mut AsyncApp) -> Result<()> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                let (_, bounds) = self
                    .view
                    .read(cx)
                    .orb_control_sample(|s| *s == target)
                    .with_context(|| format!("missing live control {target:?}"))?;
                for action in [
                    capture::Pointer::Move,
                    capture::Pointer::Down,
                    capture::Pointer::Up,
                ] {
                    action.dispatch(bounds.center(), w, cx);
                    w.draw(cx).clear(cx);
                }
                Ok(())
            })
        })??;
        self.ready(cx).await?;
        Ok(())
    }

    /// Walk the real multi-step forms, then cancel without saving a proposal,
    /// experimental configuration, or project in the reference workspace.
    async fn walk_related_forms(
        &self,
        page: Page,
        prefix: &str,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let (control, forms): (&str, &[FormStops]) = match page {
            Page::Projects => ("create", &[("create", &["name", "starter"])]),
            Page::Experiments => (
                "new-experiment",
                &[
                    ("experiment", &["name", "param"]),
                    ("experiment-values", &["base", "values"]),
                ],
            ),
            Page::Reviews => (
                "new-review",
                &[
                    ("review", &["kind", "reason"]),
                    ("review-terms", &["source_term", "target_term"]),
                ],
            ),
            _ => return Ok(()),
        };
        self.press_tour_target(Subject::Control(control.into()), cx)
            .await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (51., 51.), cx)?;
        self.ready(cx).await?;
        for (round, &(scene, required)) in forms.iter().enumerate() {
            if round > 0 {
                if page == Page::Experiments {
                    self.enter("name", "比较词长", cx)?;
                }
                self.submit(cx).await?;
            }
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_some() && !s.orb_touring())?,
                "manual mode opened an automatic introduction or lost the form in {scene}"
            );
            self.coach_card_button("orb-tour", cx)?;
            let first = self.page_stop(scene, 1, cx).await?;
            let mut seen = Vec::new();
            for i in 1..=first.2 {
                let step = if i == 1 {
                    first.clone()
                } else {
                    self.page_stop(scene, i, cx).await?
                };
                let Subject::Field(key) = &step.3 else {
                    anyhow::bail!("tour escaped the form {step:?}");
                };
                ensure!(
                    !seen.contains(key) && step.2 == first.2,
                    "repeated/missing form step {step:?}"
                );
                let name = format!("{prefix}form-tour-{scene}-{i:02}");
                self.frame(&name, cx).await?;
                self.audit_page_stop(&step, &name, report, cx)
                    .with_context(|| format!("checking {name}"))?;
                seen.push(key.clone());
                self.coach_card_button("tour-next", cx)?;
            }
            self.ready(cx).await?;
            ensure!(
                required.iter().all(|k| seen.iter().any(|s| s == k)),
                "form {scene} visited {seen:?}"
            );
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_some()
                    && !s.orb_touring()
                    && s.prefs.introductions.contains(scene))?,
                "reading {scene} submitted the form or lost the introduction"
            );
        }
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.visible_target("coach-panel", 0, cx)?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)
    }

    async fn page_stop(&self, scene: &str, index: usize, cx: &mut AsyncApp) -> Result<Stop> {
        // Starting a tour takes a measurement pass before the first stop.
        for _ in 0..6 {
            self.ready(cx).await?;
            if let Some(step) = self.update(cx, |s, _, _| s.orb_tour_snapshot())? {
                ensure!(
                    step.0 == scene
                        && step.1 == index
                        && (index..=64).contains(&step.2)
                        && step.4.chars().count() >= 24,
                    "expected {scene}/{index}, got {step:?}"
                );
                return Ok(step);
            }
        }
        anyhow::bail!("missing step {scene}/{index}")
    }

    fn audit_page_stop(
        &self,
        step: &Stop,
        frame: &str,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let s = self.view.read(cx);
                ensure!(s.orb_touring() && s.orb_tour_snapshot().as_ref() == Some(step), "tour moved during capture");
                let (scene, index, total, subject, explanation) = step;
                let target = capture::check_target("orb-highlight", 0, (14., 12.), w, cx)?;
                let min_width = if matches!(subject, Subject::Region("workflow-canvas" | "corpus-table")) {221.5} else {250.};
                let card = capture::check_target("coach-panel", 0, (min_width, 110.), w, cx)?;
                let ball = capture::check_target("coach-open", 0, (51., 51.), w, cx)?;
                let area = |b: Bounds<Pixels>| b.size.width.as_f32() * b.size.height.as_f32();
                let visible = 1. - (area(target.intersect(&card)) + area(target.intersect(&ball))) / area(target);
                let window = w.viewport_size();
                let xywh = |b: Bounds<Pixels>| format!("{},{},{},{}", b.left().as_f32(), b.top().as_f32(),
                    b.size.width.as_f32(), b.size.height.as_f32());
                writeln!(report,
                    "{frame},{scene},{index},{total},\"{}\",{},{},{},{},{},{visible:.4},\"{}\"",
                    format!("{subject:?}").replace('"', "\"\""), window.width.as_f32(), window.height.as_f32(),
                    xywh(target), xywh(card), xywh(ball), explanation.replace('"', "\"\""))?;
                fs::write(self.output.join("page-tours.csv"), report.as_bytes())?;
                ensure!(!card.intersects(&ball), "ball overlaps panel {ball:?} / {card:?}");
                for id in ["tour-skip", "tour-back", "tour-next", "coach-hide"] {
                    if *index==1 && id=="tour-back" {
                        ensure!(!cx.global::<capture::Preview>().rects.contains_key("tour-back"), "no back step at the start");
                        continue;
                    }
                    let button = capture::check_target(id, 0, (12., 12.), w, cx)?;
                    let inside = card.dilate(px(0.5));
                    ensure!(inside.contains(&button.origin) && inside.contains(&button.bottom_right()), "{id} clipped by card: {button:?}/{card:?}");
                }
                match subject {
                    Subject::Page(_) | Subject::Control(_) | Subject::Field(_) => {
                        let (_, live) = s.orb_control_sample(|hit| hit == subject)
                            .with_context(|| format!("unreachable target {subject:?}"))?;
                        ensure!(target == live && !target.intersects(&card) && !target.intersects(&ball),
                            "detached or covered {subject:?}: {target:?}, live {live:?}, panel {card:?}, ball {ball:?}");
                    }
                    // Regions can include entire tables, whose center may
                    // correctly resolve to a more specific row or button.
                    Subject::Region(_) => ensure!(visible >= 0.995, "covered {subject:?} ({visible:.3} visible)"),
                    _ => anyhow::bail!("unexpected page target {subject:?}"),
                }
                Ok(())
            })
        })?
    }
}
