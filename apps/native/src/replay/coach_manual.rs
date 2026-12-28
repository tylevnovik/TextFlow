//! Follow the lessons without using a single delegated action.
//! The guide's next button is only pressed after its own completion check
//! and the independent project checkpoint both pass.
use super::*;
use crate::forms::Kind;
mod graph;
mod results;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lesson {
    Transport,
    Patents,
    Institutions,
}

impl Lesson {
    fn frame(self, suffix: &str) -> String {
        let prefix = match self {
            Self::Transport => "manual",
            Self::Patents => "manual-patents",
            Self::Institutions => "manual-institutions",
        };
        format!("{prefix}-{suffix}")
    }

    fn dictionary(self) -> (&'static str, &'static str) {
        match self {
            Self::Transport => ("交通短语", "轨道交通"),
            Self::Patents => ("专利短语", "液冷板"),
            Self::Institutions => ("机构研究短语", "雨水花园"),
        }
    }

    fn action(self, step: usize) -> &'static str {
        match (self, step) {
            (Self::Patents, 13) => "select-battery-pair",
            (Self::Patents, 15) => "edit-window",
            (Self::Institutions, 9) => "link-nine-port-pairs",
            (Self::Institutions, 13) => "select-institution-keyword",
            (Self::Institutions, 14) => "search-document-keyword-ctrl-e",
            (Self::Institutions, 15) => "edit-keywords-per-document",
            _ => ACTIONS[step - 1],
        }
    }
}

const ACTIONS: [&str; 18] = [
    "open-practice-csv",
    "map-title-and-summary",
    "confirm-import",
    "create-phrase-sheet",
    "add-phrase",
    "pick-inputs",
    "pick-processing",
    "pick-analysis-and-output",
    "link-eight-port-pairs",
    "arrange",
    "ctrl-k-then-ctrl-s",
    "f5",
    "select-term",
    "ctrl-e",
    "edit-threshold",
    "f5-save-and-run",
    "compare-archived-runs",
    "export-four-formats",
];

impl Host {
    pub(super) async fn coach_manual(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        let mut log = format!("mode,interaction,{}", super::coach::CHECKPOINT_COLUMNS);
        self.manual_course(Lesson::Transport, "coach-manual.csv", &mut log, cx)
            .await
    }

    pub(super) async fn coach_manual_extra(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        let mut log = format!("mode,interaction,{}", super::coach::CHECKPOINT_COLUMNS);
        for lesson in [Lesson::Patents, Lesson::Institutions] {
            if lesson == Lesson::Institutions {
                capture::checked_click(self.h, "coach-home", 0, (24., 16.), cx)?;
                self.ready(cx).await?;
            }
            capture::checked_click(self.h, "coach-courses", lesson as usize, (24., 16.), cx)?;
            self.frame(&lesson.frame("welcome"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.coach.welcome
                    && s.coach.course == lesson as usize)?,
                "the welcome screen did not switch to {lesson:?}"
            );
            self.manual_course(lesson, "coach-manual-extra.csv", &mut log, cx)
                .await
                .with_context(|| format!("{lesson:?} manual exercise"))?;
        }
        Ok(())
    }

    async fn manual_course(
        &self,
        lesson: Lesson,
        file: &str,
        log: &mut String,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let projects = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        capture::checked_click(self.h, "coach-start", 0, (24., 16.), cx)?;
        self.coach_step(1, cx).await?;
        self.follow_visit(cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.active_course()
                == Some(lesson as usize)
                && s.ws.recent_projects.len() == projects + 1
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "manual practice needs a new empty {lesson:?} project"
        );
        let mut selected = Value::Null;
        for step in 1..=ACTIONS.len() {
            let action = lesson.action(step);
            self.coach_step(step, cx).await?;
            if let Err(error) = self.manual_action(lesson, step, cx).await {
                self.frame(&lesson.frame(&format!("{step:02}-failed")), cx)
                    .await?;
                return Err(error).with_context(|| format!("manual step {step}: {action}"));
            }
            self.frame(&lesson.frame(&format!("{step:02}-{action}")), cx)
                .await?;
            let mut row = String::new();
            self.update(cx, |s, _, _| {
                super::coach::playback_checkpoint(s, step, &project, &mut selected, &mut row)
            })??;
            if matches!(step, 17 | 18) {
                // Close the comparison or export receipt without opening any file.
                self.key("escape", cx)?;
                self.ready(cx).await?;
            }
            self.manual_next(lesson, step, cx).await?;
            log.push_str(&format!("manual,{action},{row}"));
            fs::write(self.output.join(file), log.as_bytes())?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.coach.completed()
                && s.pid() == project
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft)
                && s.project().is_some_and(|p| p.run_history.len() == 2))?,
            "the manual course did not finish with exactly two saved runs"
        );
        self.frame(&lesson.frame("19-complete"), cx).await
    }

    async fn manual_next(&self, lesson: Lesson, step: usize, cx: &mut AsyncApp) -> Result<()> {
        let (workspace, graph, dirty, preview) = self.update(cx, |s, _, _| -> Result<_> {
            ensure!(
                s.coach.active_course() == Some(lesson as usize)
                    && s.coach.step_number() == step
                    && !s.coach.playing()
                    && s.coach_current_ready()
                    && s.editor.is_none()
                    && !s.confirm.active(),
                "the guide did not recognize manual step {step} on {:?}",
                s.page
            );
            Ok((
                s.ws.clone(),
                s.graph.draft.clone(),
                s.graph.dirty,
                s.import.preview.clone(),
            ))
        })??;
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.coach_step(step + 1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| std::sync::Arc::ptr_eq(&s.ws, &workspace)
                && s.graph.draft == graph
                && s.graph.dirty == dirty
                && s.import.preview == preview
                && !s.coach.playing()
                && s.editor.is_none())?,
            "acknowledging step {step} repeated the action or changed project data"
        );
        Ok(())
    }

    async fn manual_action(&self, lesson: Lesson, step: usize, cx: &mut AsyncApp) -> Result<()> {
        match step {
            1 => capture::checked_click(self.h, "coach-source", 0, (24., 16.), cx)?,
            2 => {
                capture::checked_click(self.h, "mapping", 0, (24., 16.), cx)?;
                self.ready(cx).await?;
                self.follow_visit(cx).await?;
                self.enter("body", "标题\n摘要", cx)?;
                self.frame(&lesson.frame("map-form"), cx).await?;
                self.submit(cx).await?;
            }
            3 => capture::checked_click(self.h, "confirm-import", 0, (24., 16.), cx)?,
            4 => {
                self.manual_page(4, Page::Dictionary, cx).await?;
                self.manual_bar(2, "新建词表", cx).await?;
                self.manual_pick("kind", |key, _| key == "phrase_lexicon", None, cx)
                    .await?;
                self.enter("name", lesson.dictionary().0, cx)?;
                self.submit(cx).await?;
            }
            5 => {
                self.manual_bar(1, "添加词条", cx).await?;
                self.enter("source", lesson.dictionary().1, cx)?;
                self.submit(cx).await?;
            }
            6..=12 | 15 | 16 => self.manual_graph(lesson, step, cx).await?,
            13 => self.manual_term(lesson, cx).await?,
            14 => self.manual_evidence(lesson, cx).await?,
            17 => {
                self.manual_page(8, Page::History, cx).await?;
                capture::checked_click(self.h, "compare", 0, (24., 16.), cx)?;
                self.ready(cx).await?;
                self.follow_visit(cx).await?;
                self.frame(&lesson.frame("comparison-pair"), cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.form.title == "对比两次运行"))?,
                    "the history comparison picker was not shown"
                );
                self.submit(cx).await?;
            }
            18 => self.manual_export(lesson, cx).await?,
            _ => unreachable!(),
        }
        self.ready(cx).await?;
        self.follow_visit(cx).await
    }

    async fn manual_page(&self, index: usize, page: Page, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "destinations", index, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.follow_visit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == page)?,
            "could not open {page:?}"
        );
        Ok(())
    }

    async fn manual_bar(&self, from_end: usize, title: &str, cx: &mut AsyncApp) -> Result<()> {
        let index = self
            .update(cx, |_, _, cx| {
                cx.global::<capture::Preview>()
                    .rects
                    .get("page-bar")?
                    .len()
                    .checked_sub(from_end)
            })?
            .context("missing page actions")?;
        capture::checked_click(self.h, "page-bar", index, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.follow_visit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == title))?,
            "expected {title} from the toolbar"
        );
        Ok(())
    }

    /// Inspect the offered choices, then use the ordinary popup keyboard
    /// controls. Never assign an internal value or infer a port by position.
    pub(super) async fn manual_pick(
        &self,
        key: &str,
        matches: impl Fn(&str, &str) -> bool,
        frame: Option<&str>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let (index, value) = self.update(cx, |s, _, _| -> Result<_> {
            let editor = s.editor.as_ref().context("picker has no editor")?;
            let field = editor
                .form
                .fields
                .iter()
                .find(|f| f.key == key)
                .with_context(|| format!("no {key} field in {}", editor.form.title))?;
            let Kind::Pick(choices) = &field.kind else {
                anyhow::bail!("{key} is not a picker")
            };
            let mut options = choices
                .iter()
                .enumerate()
                .filter(|(_, (id, name))| matches(id, name));
            let (index, (value, _)) = options
                .next()
                .with_context(|| format!("missing option in {key}: {choices:?}"))?;
            ensure!(options.next().is_none(), "ambiguous option in {key}");
            Ok((index, value.clone()))
        })??;
        self.manual_popup(&format!("form-select-{key}"), index, frame, cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.key == key && f.value == value)))?,
            "keyboard selection did not reach {key} = {value}"
        );
        Ok(())
    }

    async fn manual_popup(
        &self,
        probe: &str,
        index: usize,
        frame: Option<&str>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        capture::checked_click(self.h, probe, 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.key("home", cx)?;
        for _ in 0..index {
            self.key("down", cx)?;
        }
        if let Some(name) = frame {
            self.frame(name, cx).await?;
        }
        self.key("enter", cx)?;
        self.ready(cx).await
    }

    async fn manual_export(&self, lesson: Lesson, cx: &mut AsyncApp) -> Result<()> {
        self.manual_page(7, Page::Results, cx).await?;
        self.manual_bar(1, "导出本次运行", cx).await?;
        self.frame(&lesson.frame("export-defaults"), cx).await?;
        let check_options = |png: bool, cx: &mut AsyncApp| -> Result<()> {
            self.update(cx, |s, _, _| -> Result<()> {
                let editor = s.editor.as_ref().context("missing export form")?;
                let flag = |key: &str| {
                    editor
                        .form
                        .fields
                        .iter()
                        .find(|f| f.key == key)
                        .map(|f| f.value.as_str())
                };
                for key in ["xlsx", "csv", "png", "html"] {
                    let value = if key == "png" && !png {
                        "false"
                    } else {
                        "true"
                    };
                    ensure!(
                        flag(key) == Some(value),
                        "expected export option {key} = {value}"
                    );
                }
                // A run without any pre-existing report files is always rebuilt.
                ensure!(
                    flag("from_snapshot") == Some("true")
                        || (flag("from_snapshot").is_none()
                            && flag("include_audit") == Some("false")
                            && s.project()
                                .is_some_and(|p| rows(&p.results["report_files"]).is_empty())),
                    "the practice export should regenerate from the saved run"
                );
                Ok(())
            })?
        };
        check_options(true, cx)?;
        for png in [false, true] {
            capture::checked_click(self.h, "form-switch-png", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
            check_options(png, cx)?;
        }
        self.frame(&lesson.frame("export-options"), cx).await?;
        self.submit(cx).await
    }
}
