//! First-use walkthrough. All navigation and changes to introduction preferences
//! go through the same visible controls as a new user's first session.
use super::*;
use crate::coach::Subject;
use std::fmt::Write as _;

type Snapshot = (String, usize, usize, Subject, String);
const DESKTOP: (f32, f32) = (1280., 800.);
const SMALL: (f32, f32) = (724., 501.);
const COLUMNS: &str = "frame,scene,index,total,subject,x,y,width,height,card_x,card_y,card_width,card_height,explanation\n";

impl Host {
    /// Take the same first-launch path as an ordinary project up to the
    /// choice of a lesson. Only its own prompts should appear from then on.
    pub(super) async fn first_course(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, DESKTOP, cx).await?;
        self.ready(cx).await?;
        let before = self.first_launch(cx)?;
        fs::write(self.output.join("introduction.csv"), COLUMNS)?;
        self.follow_visit(cx).await?;
        self.frame("first-choose-course", cx).await?;
        self.check_choices(before, cx)?;
        // Browse before committing. A tab must not create a project, start
        // the lesson, or silently consume another first-visit introduction.
        for index in [1, 2, 0] {
            capture::checked_click(self.h, "coach-courses", index, (24., 16.), cx)?;
            self.ready(cx).await?;
            self.check_choices(before, cx)?;
            ensure!(self.update(cx, |s, _, _| s.coach.course == index)?);
        }
        let visited = self.update(cx, |s, _, _| s.prefs.introductions.clone())?;
        // The same manual replay also checks each individual target, form and
        // result. Here automatic introductions deliberately remain enabled.
        self.coach_manual(false, cx).await?;
        self.intro_idle(cx)?;
        let prefs = preferences::load();
        ensure!(
            !prefs.manual_introductions
                && prefs.introductions == visited
                && self.update(cx, |s, _, _| s.coach.completed()
                    && s.coach.step_number() == 19
                    && !s.practice_locked()
                    && s.ws.recent_projects.len() == before + 1
                    && !s.prefs.manual_introductions
                    && s.prefs.introductions == visited)?,
            "the lesson did not finish cleanly or consumed ordinary introductions: {:?}",
            prefs.introductions
        );
        // An ordinary first visit immediately after completion must work
        // without a restart. Cancel the blank form without leaving the lesson
        // project or adding an extra project to recent history.
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        capture::resize(self.h, DESKTOP, cx).await?;
        self.key("ctrl-n", cx)?;
        let first = self.intro_at("create", 1, cx).await?;
        ensure!(
            first.3 == Subject::Field("name".into()),
            "the first post-lesson introduction did not start with the project name"
        );
        self.follow_visit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.introductions.contains("create")
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "新建项目"))?,
            "reading the post-lesson introduction closed the project form"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && !s.practice_locked()
                && s.pid() == project
                && s.ws.recent_projects.len() == before + 1
                && s.project().is_some_and(|p| p.run_history.len() == 2))?,
            "cancelling project creation changed the completed practice project"
        );
        // Returning to results from the ordinary form may trigger the
        // first results tour. Read that visit before using the lesson card.
        self.follow_visit(cx).await?;
        self.frame("first-completed", cx).await?;
        self.coach_card_button("coach-own", cx)?;
        self.ready(cx).await?;
        self.follow_visit(cx).await?;
        self.frame("first-own-create", cx).await?;
        ensure!(self.update(cx, |s, _, _| {
            s.editor
                .as_ref()
                .is_some_and(|e| e.form.title == "我的资料")
                && s.pid() == project
        })?);
        self.submit(cx).await?;
        self.follow_visit(cx).await?;
        self.frame("first-own-files", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() != project
                && s.page == Page::Corpus
                && s.ws.recent_projects.len() == before + 2
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && !s.practice_locked()
                && s.coach.lesson()
                && s.coach.step_number() == 1
                && !s.has_example_track()
                && s.ws
                    .recent_projects
                    .iter()
                    .any(|p| p.id == project && p.run_count == 2))?,
            "moving to personal files must start a guided empty project without touching the previous results"
        );
        Ok(())
    }

    fn first_launch(&self, cx: &mut AsyncApp) -> Result<usize> {
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Projects
                && s.coach.welcome
                && s.orb_touring()
                && !s.practice_locked()
                && !s.prefs.manual_introductions
                && s.prefs.introductions.is_empty())?,
            "first launch must introduce the project list before course selection"
        );
        self.update(cx, |s, _, _| s.ws.recent_projects.len())
    }

    fn check_choices(&self, before: usize, cx: &mut AsyncApp) -> Result<()> {
        self.intro_idle(cx)?;
        for id in [
            "coach-blank",
            "coach-start",
            "coach-reference",
            "coach-short",
        ] {
            self.visible_target(id, 0, cx)?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome
                && s.page == Page::Projects
                && s.ws.recent_projects.len() == before
                && !s.practice_locked()
                && s.editor.is_none()
                && !s.prefs.manual_introductions
                && s.prefs.introductions.len() == 1
                && s.prefs.introductions.contains("projects"))?,
            "browsing the first-launch choices opened a project or changed another introduction"
        );
        Ok(())
    }

    /// There is no scripted list of coordinates or fast-forward mutation.
    /// Use only the current card and its real Next button, and prove reading
    /// through a sequence did not apply edits or start a run.
    pub(super) async fn follow_visit(&self, cx: &mut AsyncApp) -> Result<()> {
        if !self.update(cx, |s, _, _| s.orb_touring())? {
            return Ok(());
        }
        let (ws, graph, preview, dirty) = self.update(cx, |s, _, _| {
            (
                s.ws.clone(),
                s.graph.draft.clone(),
                s.import.preview.clone(),
                s.graph.dirty,
            )
        })?;
        let mut report = fs::read_to_string(self.output.join("introduction.csv"))?;
        let mut visited = Vec::new();
        for _ in 0..10 {
            self.ready(cx).await?;
            if !self.update(cx, |s, _, _| s.orb_touring())? {
                break;
            }
            let Some(step) = self.update(cx, |s, _, _| s.orb_tour_snapshot())? else {
                continue;
            };
            ensure!(
                step.1 == visited.len() + 1
                    && !visited.contains(&step.3)
                    && step.4.chars().count() >= 24,
                "step missing or repeated during first visit {step:?}"
            );
            let frame = format!("first-{}-{:02}", step.0, step.1);
            self.intro_shot(&frame, &step, &mut report, cx).await?;
            visited.push(step.3);
            self.coach_card_button("tour-next", cx)?;
        }
        self.intro_idle(cx)?;
        ensure!(
            !visited.is_empty()
                && self.update(cx, |s, _, _| std::sync::Arc::ptr_eq(&s.ws, &ws)
                    && s.graph.draft == graph
                    && s.graph.dirty == dirty
                    && s.import.preview == preview)?,
            "reading a page changed project data"
        );
        Ok(())
    }

    pub(super) async fn introduction(&self, cx: &mut AsyncApp) -> Result<()> {
        let mut report = String::from(COLUMNS);
        capture::resize(self.h, DESKTOP, cx).await?;
        self.frame("intro-opening", cx).await?;
        let before = self.first_launch(cx)?;
        let projects = self.intro_walk("projects", &mut report, cx).await?;
        for anchor in [
            Subject::Region("navigation"),
            Subject::Region("projects-toolbar"),
            Subject::Region("projects-list"),
            Subject::Control("create".into()),
        ] {
            ensure!(projects.contains(&anchor), "project tour missed {anchor:?}");
        }
        self.frame("intro-courses", cx).await?;
        self.check_choices(before, cx)?;
        self.coach_card_button("coach-blank", cx)?;
        let create = self.intro_walk("create", &mut report, cx).await?;
        ensure!(
            create.contains(&Subject::Field("name".into()))
                && create.contains(&Subject::Field("starter".into()))
                && self.update(cx, |s, _, _| s.ws.recent_projects.len() == before
                    && s.editor.as_ref().is_some_and(|e| e.form.title == "新建项目"
                        && e.form
                            .fields
                            .iter()
                            .any(|f| f.key == "starter" && f.value == "false")))?,
            "the project tour must leave the ordinary blank form open: {create:?}"
        );
        self.enter("name", "我的阅读笔记", cx)?;
        self.submit(cx).await?;
        let corpus = self.intro_walk("corpus-empty", &mut report, cx).await?;
        ensure!(
            corpus.contains(&Subject::Region("corpus-empty"))
                && corpus.contains(&Subject::Control("import".into()))
                && corpus.contains(&Subject::Control("new-document".into())),
            "empty corpus tour missed the import controls: {corpus:?}"
        );
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.ws.recent_projects.len() == before + 1
                && s.project().is_some_and(|p| p.name == "我的阅读笔记")
                && !s.has_example_track()
                && s.accepts_files()
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && !s.import.active)?,
            "the blank project contains example data or does not accept files"
        );
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        let path = self.output.join("阅读笔记.csv");
        fs::write(
            &path,
            include_bytes!("../../../../fixtures/native-smoke.csv"),
        )?;
        let position = point(px(680.), px(424.));
        capture::file_drop(
            self.h,
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![path.clone()].into()),
            },
            cx,
        )?;
        capture::file_drop(self.h, FileDropEvent::Pending { position }, cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        let import = self.intro_walk("import", &mut report, cx).await?;
        for id in [
            "import-source",
            "import-reading",
            "import-fields",
            "import-confirm-zone",
        ] {
            ensure!(
                import.contains(&Subject::Region(id)),
                "missing preview region {id}"
            );
        }
        let (preview, template) = self.update(cx, |s, _, _| {
            (s.import.preview.clone(), s.import.template.clone())
        })?;
        let body = textflow_core::ingest::field_list(&template);
        ensure!(
            preview["samples"][0]["count"] == 18
                && !body.is_empty()
                && self.update(cx, |s, _, _| s.import.active
                    && s.import.paths == [path.clone()]
                    && s.ws.corpus.is_empty())?,
            "dropping the selected CSV should only preview its 18 records"
        );
        capture::checked_click(self.h, "mapping", 0, (24., 16.), cx)?;
        let fields = self.intro_walk("mapping", &mut report, cx).await?;
        ensure!(
            fields.first() == Some(&Subject::Field("body".into()))
                && fields.contains(&Subject::Field("delimiter".into()))
                && fields.iter().all(|f| matches!(f, Subject::Field(_))),
            "mapping tour missed visible fields or escaped the dialog: {fields:?}"
        );
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                e.form.title == "字段映射与正文"
                    && e.form
                        .fields
                        .iter()
                        .any(|f| f.key == "body" && f.value == body)
            }))?,
            "skipping the introduction should leave the original body mapping open"
        );
        // Include both sides of a physical-pixel rounding step at 175%
        // and the intermediate height where longer explanations wrap.
        for dimensions in [
            (1050., 670.),
            (1049., 669.),
            (1051., 671.),
            (980., 621.),
            (800., 600.),
            (724., 501.),
        ] {
            capture::resize(self.h, dimensions, cx).await?;
            capture::checked_click(self.h, "form-input-body", 0, (24., 16.), cx)?;
            self.frame(&format!("mapping-focused-{}", dimensions.0), cx)
                .await?;
            ensure!(self.update(cx, |s, w, cx| {
                s.editor
                    .as_ref()
                    .and_then(|e| e.orb_focused_field(w, cx))
                    .as_deref()
                    == Some("body")
            })?);
            self.assistant_clear(true, &[("form-input-body", 0), ("form-submit", 0)], cx)?;
            self.coach_card_button("coach-hide", cx)?;
            self.ready(cx).await?;
            self.assistant_clear(false, &[("form-input-body", 0), ("form-submit", 0)], cx)?;
            capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
            self.frame(&format!("mapping-reopened-{}", dimensions.0), cx)
                .await?;
            // The field outline includes its name and inline hint. Checking
            // only the editable box misses a card hiding the field label.
            self.assistant_clear(
                true,
                &[
                    ("form-input-body", 0),
                    ("orb-highlight", 0),
                    ("form-submit", 0),
                ],
                cx,
            )?;
        }
        // Return keyboard focus to the unchanged draft before Escape.
        capture::checked_click(self.h, "form-input-body", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.key("escape", cx)?;
        self.frame("intro-mapping-dismissed", cx).await?;
        self.intro_idle(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.import.active
                && s.import.preview == preview
                && s.import.template == template
                && s.ws.corpus.is_empty())?,
            "Escape must return to the unchanged preview with the assistant still open"
        );
        capture::checked_click(self.h, "back-corpus", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        self.intro_idle(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && !s.import.active
                && s.import.paths.is_empty()
                && s.ws.corpus.is_empty())?,
            "returning to the corpus did not discard the unconfirmed preview"
        );

        // A page already seen stays quiet, but its title-bar action must still
        // restart at the first item. Switch to manual mode there.
        capture::resize(self.h, SMALL, cx).await?;
        self.coach_card_button("orb-tour", cx)?;
        let repeat = self.intro_at("corpus-empty", 1, cx).await?;
        ensure!(
            Some(&repeat.3) == corpus.first(),
            "replay did not restart at the first stop"
        );
        self.intro_shot("compact-intro-revisit", &repeat, &mut report, cx)
            .await?;
        self.coach_card_button("tour-stop", cx)?;
        self.ready(cx).await?;
        self.intro_idle(cx)?;
        let prefs = preferences::load();
        ensure!(
            prefs.manual_introductions
                && !prefs.introductions.contains("overview")
                && ["projects", "create", "corpus-empty", "import", "mapping"]
                    .iter()
                    .all(|id| prefs.introductions.contains(*id)),
            "manual mode or the completed page introductions were not saved"
        );
        self.key("ctrl-2", cx)?;
        self.frame("compact-intro-manual", cx).await?;
        self.intro_idle(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Overview
                && s.pid() == project
                && !s.prefs.introductions.contains("overview"))?,
            "manual mode must leave the first visit to the overview untouched"
        );
        self.coach_card_button("orb-tour", cx)?;
        let manual = self.intro_at("overview", 1, cx).await?;
        self.intro_shot("compact-intro-manual-overview", &manual, &mut report, cx)
            .await?;
        self.coach_card_button("tour-skip", cx)?;
        self.ready(cx).await?;
        self.intro_idle(cx)?;
        let prefs = preferences::load();
        ensure!(
            prefs.manual_introductions
                && prefs.introductions.contains("overview")
                && self.update(cx, |s, _, _| s.pid() == project
                    && s.ws.corpus.is_empty()
                    && s.project().is_some_and(
                        |p| p.source_files.is_empty() && p.run_history.is_empty()
                    ))?,
            "reviewing a page changed project data or re-enabled automatic introductions"
        );
        self.short_course(cx).await
    }

    async fn short_course(&self, cx: &mut AsyncApp) -> Result<()> {
        let before = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        self.coach_card_button("coach-home", cx)?;
        self.frame("compact-short-choices", cx).await?;
        self.coach_card_button("coach-short", cx)?;
        self.submit(cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.short_lessons.contains(&project)
                && s.ws.recent_projects.len() == before + 1
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && !s.import.active
                && !s.practice_locked())?,
            "short practice must start in its own blank project"
        );
        self.coach_card_button("short-do", cx)?;
        self.frame("compact-short-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.preview["samples"][0]["count"] == 3
                && s.ws.corpus.is_empty())?,
            "short practice did not stop for confirmation"
        );
        self.coach_card_button("short-do", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.ws.corpus.len() == 3 && !s.import.active)?);
        self.coach_card_button("short-do", cx)?;
        self.submit(cx).await?;
        self.frame("compact-short-frequency", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.is_some()
                && s.page == Page::Results
                && s.analysis.key == "frequency_table"
                && s.selected().is_some_and(|r| r["term"] == "换乘"
                    && r["tf"] == 3
                    && r["df"] == 2))?,
            "default settings must expose the repeated word and its document count"
        );
        capture::resize(self.h, DESKTOP, cx).await?;
        self.frame("short-frequency", cx).await?;
        self.coach_card_button("short-do", cx)?;
        self.frame("short-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |e| {
                    let d = &e.data;
                    d.target.term == "换乘"
                        && d.occurrences == 3
                        && d.documents.len() == 2
                        && ["很方便", "很久"]
                            .iter()
                            .all(|text| d.documents.iter().any(|r| r.original.contains(text)))
                }
            ))?,
            "short practice must explain two different opinions from original comments"
        );
        capture::resize(self.h, SMALL, cx).await?;
        self.frame("compact-short-evidence", cx).await?;
        self.coach_card_button("short-do", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.ws.corpus.len() == 3
                && s.analysis.evidence.is_some()
                && s.analysis.quick.is_some()
                && s.project().is_some_and(|p| p.run_history.is_empty())
                && s.graph.draft.nodes.is_empty()
                && !s.prefs.short_lessons.contains(&project))?,
            "finishing the short practice cleared results or committed a workflow"
        );
        Ok(())
    }

    fn intro_idle(&self, cx: &mut AsyncApp) -> Result<()> {
        self.visible_target("coach-open", 0, cx)?;
        self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, cx| !s.orb_touring()
                && s.orb_tour_snapshot().is_none()
                && !cx
                    .global::<capture::Preview>()
                    .rects
                    .contains_key("tour-next"))?,
            "an introduction was still active or restarted unexpectedly"
        );
        Ok(())
    }

    pub(super) async fn intro_at(
        &self,
        scene: &str,
        index: usize,
        cx: &mut AsyncApp,
    ) -> Result<Snapshot> {
        // A new scene first lays out its real controls. An explicit restart
        // needs another frame to measure fields before the stop list is ready.
        for _ in 0..6 {
            self.ready(cx).await?;
            if let Some(step) = self.update(cx, |s, _, _| s.orb_tour_snapshot())? {
                ensure!(
                    step.0 == scene
                        && step.1 == index
                        && (index..=64).contains(&step.2)
                        && step.4.chars().count() >= 24,
                    "expected {scene} stop {index} with instructions, got {step:?}"
                );
                return Ok(step);
            }
        }
        anyhow::bail!("missing introduction {scene} at stop {index}")
    }

    async fn intro_walk(
        &self,
        scene: &str,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<Vec<Subject>> {
        let first = self.intro_at(scene, 1, cx).await?;
        if scene == "projects" {
            self.coach_card_button("tour-next", cx)?;
            let next = self.intro_at(scene, 2, cx).await?;
            let query = next
                .4
                .split_once('「')
                .and_then(|(_, s)| s.split_once('」'))
                .map(|(q, _)| q.to_owned())
                .context("expected a project search example")?;
            ensure!(
                !query.is_empty()
                    && self.update(cx, |s, _, _| s
                        .ws
                        .recent_projects
                        .iter()
                        .any(|p| p.name.contains(&query)))?,
                "tour search example does not name a real project {query}"
            );
            self.update(cx, |s, w, cx| {
                s.search
                    .update(cx, |input, cx| input.set_value(query.clone(), w, cx))
            })?;
            self.frame("intro-search-match", cx).await?;
            ensure!(self.update(cx, |s, _, _| !s.project_search_missed() && s.query == query)?);
            self.update(cx, |s, w, cx| {
                s.search
                    .update(cx, |input, cx| input.set_value("没有这个项目", w, cx))
            })?;
            self.frame("intro-search-miss", cx).await?;
            ensure!(self.update(cx, |s, _, _| s.project_search_missed())?);
            self.coach_card_button("tour-next", cx)?;
            ensure!(
                self.intro_at(scene, 2, cx).await? == next
                    && self.update(cx, |s, _, _| s.query.is_empty())?,
                "a missed search skipped the project-list stop"
            );
            ensure!(
                next.3 != first.3 && next.4 != first.4,
                "next did not change the explanation"
            );
            self.coach_card_button("tour-back", cx)?;
            ensure!(
                self.intro_at(scene, 1, cx).await? == first,
                "back changed the first explanation"
            );
        }
        let mut visited = Vec::new();
        for i in 1..=first.2 {
            let step = self.intro_at(scene, i, cx).await?;
            ensure!(
                step.2 == first.2 && !visited.contains(&step.3),
                "inconsistent tour: {step:?}"
            );
            let name = format!("intro-{scene}-{i:02}");
            self.intro_shot(&name, &step, report, cx).await?;
            // Later rows of a tall form can legitimately be below the fold at
            // compact height. The first body field must remain in view.
            if scene != "mapping" || i == 1 {
                capture::resize(self.h, SMALL, cx).await?;
                self.intro_shot(&format!("compact-{name}"), &step, report, cx)
                    .await?;
                capture::resize(self.h, DESKTOP, cx).await?;
                self.ready(cx).await?;
            }
            visited.push(step.3);
            let skip = scene == "mapping" && i == first.2;
            self.coach_card_button(if skip { "tour-skip" } else { "tour-next" }, cx)?;
        }
        self.ready(cx).await?;
        self.intro_idle(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.introductions.contains(scene)
                && !s.prefs.manual_introductions)?,
            "finishing or skipping {scene} must not disable subsequent introductions"
        );
        Ok(visited)
    }

    async fn intro_shot(
        &self,
        name: &str,
        step: &Snapshot,
        report: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.frame(name, cx).await?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let s = self.view.read(cx);
                ensure!(
                    !s.practice_locked()
                        && s.orb_touring()
                        && s.orb_tour_snapshot().as_ref() == Some(step),
                    "tour moved or overlapped a locked practice step during {name}"
                );
                let target = capture::check_target("orb-highlight", 0, (10., 8.), w, cx)?;
                let card = capture::check_target("coach-panel", 0, (48., 36.), w, cx)?;
                let ball = capture::check_target("coach-open", 0, (51., 51.), w, cx)?;
                let (scene, index, total, subject, explanation) = step;
                if matches!(
                    scene.as_str(),
                    "create" | "corpus-empty" | "import" | "mapping"
                ) {
                    ensure!(
                        !["返回练习", "练习 CSV", "本课"]
                            .iter()
                            .any(|text| explanation.contains(*text)),
                        "ordinary introduction {name} points to lesson-only controls: {explanation}"
                    );
                }
                writeln!(
                    report,
                    "{name},{scene},{index},{total},\"{}\",{},{},{},{},{},{},{},{},\"{}\"",
                    format!("{subject:?}").replace('"', "\"\""),
                    target.left().as_f32(),
                    target.top().as_f32(),
                    target.size.width.as_f32(),
                    target.size.height.as_f32(),
                    card.left().as_f32(),
                    card.top().as_f32(),
                    card.size.width.as_f32(),
                    card.size.height.as_f32(),
                    explanation.replace('"', "\"\"")
                )?;
                fs::write(self.output.join("introduction.csv"), report.as_bytes())?;
                if matches!(
                    subject,
                    Subject::Control(_) | Subject::Page(_) | Subject::Field(_)
                ) {
                    ensure!(
                        target.intersect(&card).is_empty() && target.intersect(&ball).is_empty(),
                        "assistant obscures {subject:?} in {name}: {target:?} vs {card:?}/{ball:?}"
                    );
                } else {
                    // A large table or preview can fill the viewport. The
                    // highlighted content must stay substantially readable.
                    let area = |b: Bounds<Pixels>| {
                        b.size.width.as_f32().max(0.) * b.size.height.as_f32().max(0.)
                    };
                    ensure!(
                        area(target.intersect(&card)) + area(target.intersect(&ball))
                            < area(target) * 0.2,
                        "no readable portion of {subject:?} remains in {name}"
                    );
                }
                if matches!(
                    subject,
                    Subject::Field(_) | Subject::Control(_) | Subject::Page(_)
                ) {
                    let (_, live) = s
                        .orb_control_sample(|what| what == subject)
                        .with_context(|| format!("no live target for {subject:?} in {name}"))?;
                    ensure!(
                        target == live,
                        "highlight is detached from {subject:?} in {name}: {target:?} vs {live:?}"
                    );
                }
                if matches!(subject, Subject::Field(key) if key == "body") {
                    ensure!(
                        target.intersect(&card).is_empty() && target.intersect(&ball).is_empty(),
                        "the first input must stay clear: {target:?} vs {card:?}/{ball:?}"
                    );
                    ensure!(
                        explanation.contains("正文") && explanation.contains("列"),
                        "body explanation does not describe source columns"
                    );
                }
                Ok(())
            })
        })?
    }
}
