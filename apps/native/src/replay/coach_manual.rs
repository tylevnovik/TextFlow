//! Follow the single highlighted target at every stage. The expected sequence
//! and checks below are independent of the prompt generator.
use super::*;
use crate::{coach::Subject, forms::Kind};
use std::io::Write as _;
mod graph;
mod independent;
mod results;

const LARGE: (f32, f32) = (1280., 800.);
const SMALL: (f32, f32) = (724., 501.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lesson {
    Transport,
    Batteries,
    Institutions,
}

impl Lesson {
    fn frame(self, suffix: &str) -> String {
        let prefix = match self {
            Self::Transport => "manual",
            Self::Batteries => "manual-batteries",
            Self::Institutions => "manual-institutions",
        };
        format!("{prefix}-{suffix}")
    }

    fn practice(self) -> &'static super::coach::Practice {
        &super::coach::PRACTICES[self as usize]
    }

    fn compact(self) -> bool {
        self == Self::Batteries
    }
}

fn control(id: impl Into<String>) -> Subject {
    Subject::Control(id.into().into())
}

struct Walk<'a> {
    host: &'a Host,
    lesson: Lesson,
    project: String,
    step: usize,
    click: usize,
    trace: Vec<independent::Gesture>,
}

impl Host {
    pub(super) async fn coach_manual(
        &self,
        repeat_without_orb: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let mut log = format!("mode,interaction,{}", super::coach::CHECKPOINT_COLUMNS);
        self.manual_course(
            Lesson::Transport,
            "coach-manual.csv",
            &mut log,
            repeat_without_orb,
            cx,
        )
        .await
    }

    pub(super) async fn coach_manual_extra(&self, cx: &mut AsyncApp) -> Result<()> {
        let mut log = format!("mode,interaction,{}", super::coach::CHECKPOINT_COLUMNS);
        for lesson in [Lesson::Batteries, Lesson::Institutions] {
            self.manual_choices(cx).await?;
            capture::checked_click(self.h, "coach-courses", lesson as usize, (24., 16.), cx)?;
            self.ready(cx).await?;
            self.manual_course(lesson, "coach-manual-extra.csv", &mut log, true, cx)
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
        repeat_without_orb: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        capture::resize(self.h, if lesson.compact() { SMALL } else { LARGE }, cx).await?;
        self.frame(&lesson.frame("welcome"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.welcome
                && s.coach.course == lesson as usize
                && !s.orb_touring())?,
            "wrong course on the welcome screen"
        );
        let projects = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        self.practice_start(lesson.practice().dictionary, cx)
            .await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.active_course()
                == Some(lesson as usize)
                && s.ws.recent_projects.len() == projects + 1
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "practice needs a new empty {lesson:?} project"
        );
        let mut walk = Walk {
            host: self,
            lesson,
            project,
            step: 0,
            click: 0,
            trace: Vec::new(),
        };
        let mut selected = Value::Null;
        let mut snapshots = Vec::new();
        for step in 1..=18 {
            walk.step = step;
            walk.click = 0;
            if let Err(error) = walk.actions(cx).await {
                self.frame(&lesson.frame(&format!("{step:02}-failed")), cx)
                    .await?;
                return Err(error)
                    .with_context(|| format!("{lesson:?} step {step}, target {}", walk.click));
            }
            // Read receipts while they are still visible. Acknowledging them
            // must not repeat either the comparison or the export.
            let mut row = String::new();
            self.update(cx, |s, _, _| {
                super::coach::playback_checkpoint(s, step, &walk.project, &mut selected, &mut row)
            })??;
            if matches!(step, 17 | 18) {
                let before =
                    self.update(cx, |s, _, _| (s.graph.draft.clone(), s.export.clone()))?;
                walk.press(
                    control(if step == 18 { "form-x" } else { "form-commit" }),
                    cx,
                )
                .await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_none()
                        && s.graph.draft == before.0
                        && s.export == before.1
                        && s.project().is_some_and(|p| p.run_history.len() == 2))?,
                    "closing receipt at {step} changed the saved results"
                );
            }
            ensure!(
                self.update(cx, |s, _, _| s.coach.step_number() == step + 1
                    && !s.orb_touring()
                    && s.practice_visible() == (step < 18)
                    && s.editor.is_none())?,
                "step {step} did not advance exactly once"
            );
            snapshots.push(walk.snapshot(step, cx)?);
            log.push_str(&format!("manual,{}-target-clicks,{row}", walk.click));
            fs::write(self.output.join(file), log.as_bytes())?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.coach.completed()
                && s.pid() == walk.project
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft)
                && s.project().is_some_and(|p| p.run_history.len() == 2))?,
            "practice did not finish with exactly two saved runs"
        );
        let complete = lesson.frame("19-complete");
        self.frame(&complete, cx).await?;
        self.check_practice_copy(&complete, cx)?;
        if repeat_without_orb {
            walk.independent(snapshots, cx).await?;
        }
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
}

impl Walk<'_> {
    fn target(&self, cx: &mut AsyncApp) -> Result<Subject> {
        self.host.update(cx, |s, _, _| {
            s.practice_target().with_context(|| {
                format!(
                    "missing target at {} on {:?}: {:?}",
                    self.step,
                    s.page,
                    s.practice_caption()
                )
            })
        })?
    }

    async fn actions(&mut self, cx: &mut AsyncApp) -> Result<()> {
        match self.step {
            1 => {
                self.press(control("import"), cx).await?;
                let samples = crate::files::examples().context("no samples")?;
                let sample = samples.join(match self.lesson {
                    Lesson::Transport => "transport.csv",
                    Lesson::Batteries => "batteries.csv",
                    Lesson::Institutions => "institutions.csv",
                });
                let place = self
                    .host
                    .update(cx, |s, _, _| {
                        s.files.as_ref().and_then(|b| b.place_index(&samples))
                    })?
                    .context("no sample directory in ordinary places")?;
                self.press(control(format!("file-place-{place}")), cx)
                    .await?;
                let entry = self
                    .host
                    .update(cx, |s, _, _| {
                        s.files
                            .as_ref()
                            .filter(|b| b.at(&samples) && !b.picked(&sample))
                            .and_then(|b| b.file_index(&sample))
                    })?
                    .context("missing CSV or automatic selection")?;
                let other_path = samples.join(if self.lesson == Lesson::Transport {
                    "batteries.csv"
                } else {
                    "transport.csv"
                });
                let other = self
                    .host
                    .update(cx, |s, _, _| {
                        s.files.as_ref().and_then(|b| b.file_index(&other_path))
                    })?
                    .context("missing alternate CSV")?;
                // A compact card may overlap the size column of a different
                // file. Click its visible name, as a user would, and check the
                // actual selection before returning to the exercise file.
                let row = self
                    .host
                    .visible_target(&format!("file-entry-{other}"), 0, cx)?;
                let name = point(row.left() + px(66.), row.center().y);
                ensure!(
                    row.contains(&name)
                        && !self
                            .host
                            .visible_target("coach-panel", 0, cx)?
                            .contains(&name)
                        && !self
                            .host
                            .visible_target("coach-open", 0, cx)?
                            .contains(&name),
                    "an alternate file name is behind the assistant at {name:?}"
                );
                cx.update(|cx| {
                    self.host.h.update(cx, |_, w, cx| {
                        use capture::Pointer;
                        for event in [Pointer::Move, Pointer::Down, Pointer::Up] {
                            event.dispatch(name, w, cx);
                            w.draw(cx).clear(cx);
                        }
                    })
                })?;
                self.host.ready(cx).await?;
                ensure!(
                    self.host.update(cx, |s, _, _| s
                        .files
                        .as_ref()
                        .is_some_and(|b| b.picked(&other_path) && !b.picked(&sample))
                        && !s.import.active
                        && s.practice_visible())?,
                    "the guide must leave the ordinary file selection intact"
                );
                self.press(control(format!("file-entry-{entry}")), cx)
                    .await?;
                ensure!(
                    self.host.update(cx, |s, _, _| s
                        .files
                        .as_ref()
                        .is_some_and(|b| b.picked(&sample))
                        && !s.import.active)?,
                    "CSV must be manually selected before opening"
                );
                self.press(control("file-accept"), cx).await?;
                ensure!(
                    self.host.update(cx, |s, _, _| s.import.paths == [sample]
                        && s.files.is_none()
                        && s.ws.corpus.is_empty()
                        && s.import.preview["samples"][0]["count"] == 18
                        && s.import.template["text_build"]["fields"] == json!(["title", "abstract"])
                        && s.import.preview["samples"][0]["suggested_template"]["text_build"]["fields"] == json!(["标题", "摘要"]))?,
                    "expected an editable suggestion and no silent change or import"
                );
                Ok(())
            }
            2 => {
                self.press(control("import-suggest"), cx).await?;
                ensure!(
                    self.host.update(cx, |s, _, _| {
                        let preview = &s.import.preview["samples"][0];
                        let row = &preview["examples"][0];
                        let body = field(&row["mapped"], "raw_text");
                        s.ws.corpus.is_empty()
                            && s.import.active
                            && !s.import.stale
                            && s.import.blocked_file().is_none()
                            && s.import.plan(0)["kept"] == 18
                            && row["text_sources"] == json!(["标题", "摘要"])
                            && body.starts_with(field(&row["source"], "标题"))
                            && body.ends_with(field(&row["source"], "摘要"))
                            && row["mapped"]["institution"] == row["source"]["机构"]
                    })?,
                    "the reviewed title and abstract must be visible before confirmation"
                );
                Ok(())
            }
            3 => self.press(control("confirm-import"), cx).await,
            4 => {
                self.press(Subject::Page(Page::Dictionary), cx).await?;
                self.press(control("new-sheet"), cx).await?;
                self.choose("kind", "phrase_lexicon", cx).await?;
                self.press(control("form-input-name"), cx).await?;
                self.commit(cx).await
            }
            5 => {
                self.press(control("add-entry"), cx).await?;
                self.press(control("form-input-source"), cx).await?;
                self.commit(cx).await
            }
            6..=12 | 15 | 16 => self.graph(cx).await,
            13 | 14 | 17 | 18 => self.results(cx).await,
            _ => unreachable!(),
        }
    }
    async fn choose(&mut self, key: &str, value: &str, cx: &mut AsyncApp) -> Result<()> {
        let option = self.host.update(cx, |s, _, _| {
            let item = s
                .editor
                .as_ref()?
                .form
                .fields
                .iter()
                .find(|f| f.key == key)?;
            let Kind::Pick(options) = &item.kind else {
                return None;
            };
            (item.value != value)
                .then(|| options.iter().position(|(v, _)| v == value))
                .flatten()
        })?;
        if let Some(index) = option {
            self.press(control(format!("form-select-{key}")), cx)
                .await?;
            self.press(control(format!("form-option-{key}-{index}")), cx)
                .await?;
        }
        ensure!(
            self.host.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.guide_value(key, cx))
                .as_deref()
                == Some(value))?,
            "{key} should be {value}"
        );
        Ok(())
    }

    async fn commit(&mut self, cx: &mut AsyncApp) -> Result<()> {
        self.press(control("form-commit"), cx).await
    }

    async fn press(&mut self, target: Subject, cx: &mut AsyncApp) -> Result<()> {
        self.click += 1;
        let name = self
            .lesson
            .frame(&format!("{:02}-{:02}", self.step, self.click));
        let compact = self.lesson.compact();
        // Repeat only representative dialogs at both sizes. All clicks on
        // the battery exercise, including every connection, use the small window.
        if !compact
            && matches!(
                (self.step, self.click),
                (2, 1) | (6, 3) | (13, 2) | (15, 3) | (17, 4)
            )
        {
            capture::resize(self.host.h, SMALL, cx).await?;
            self.record(&format!("compact-{name}"), &target, true, cx)
                .await?;
            capture::resize(self.host.h, LARGE, cx).await?;
        }
        let photo = std::env::var("TEXTFLOW_CAPTURE_MANUAL_ALL").as_deref() == Ok("1")
            || !matches!(self.step, 7..=9)
            || self.click <= 2
            || self.step == 7 && self.click == 6;
        let name = if compact {
            format!("compact-{name}")
        } else {
            name
        };
        self.record(&name, &target, photo, cx).await?;
        self.remember(&target, cx)?;
        self.host.practice_press(cx).await?;
        ensure!(
            self.host
                .update(cx, |s, _, _| !s.orb_touring() && s.pid() == self.project)?,
            "a page introduction or another project interrupted {name}"
        );
        Ok(())
    }

    async fn record(
        &self,
        name: &str,
        target: &Subject,
        photo: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        if photo {
            self.host.frame(name, cx).await?;
        }
        let hit = self.host.visible_target("practice-hit", 0, cx)?;
        self.host.check_practice_copy(name, cx)?;
        let state = self.host.update(cx, |s, w, cx| -> Result<_> {
            let caption = self.check_hit(name, target, hit, s, cx)?;
            let library = s.editor.as_ref().and_then(|e| e.node_library_snapshot());
            let viewport = w.viewport_size();
            let size = hit.size;
            let fallback = !cx
                .global::<capture::Preview>()
                .rects
                .contains_key("orb-highlight");
            Ok(json!({
                "course": self.lesson as usize + 1, "step": self.step, "click": self.click,
                "frame": photo.then_some(name),
                "text_overflow": s.practice_copy_overflow().as_f32(),
                "size": [viewport.width.as_f32(), viewport.height.as_f32()],
                "target": format!("{target:?}"), "caption": caption, "fallback": fallback,
                "hit": [hit.left().as_f32(), hit.top().as_f32(),
                    size.width.as_f32(), size.height.as_f32()],
                "page": s.page.label(), "dialog": s.editor.as_ref().map(|e| &e.form.title),
                "nodes": s.graph.draft.nodes.len(), "edges": s.graph.draft.edges.len(),
                "selected_node": s.graph.selected, "result": s.analysis.key,
                "library":library,"files":s.files.is_some()
            }))
        })??;
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.host.output.join("manual-targets.jsonl"))?;
        writeln!(log, "{state}")?;
        Ok(())
    }

    fn check_hit(
        &self,
        name: &str,
        target: &Subject,
        hit: Bounds<Pixels>,
        s: &Studio,
        cx: &App,
    ) -> Result<String> {
        let step = self.step;
        let actual = s.practice_target();
        let caption = s
            .practice_caption()
            .context("practice has no visible guidance")?;
        ensure!(
            s.practice_visible()
                && !s.orb_touring()
                && s.pid() == self.project
                && s.coach.active_course() == Some(self.lesson as usize)
                && s.coach.step_number() == step
                && actual.as_ref() == Some(target)
                && !s.confirm.active()
                && !caption.trim().is_empty(),
            "{name}: expected {target:?}, got {actual:?} on {:?}, step {}, {caption}",
            s.page,
            s.coach.step_number()
        );
        let rects = &cx.global::<capture::Preview>().rects;
        let rect = |id: &str| rects.get(id).and_then(|v| v.first()).copied();
        if let Subject::Control(id) = target
            && let Some((key, _)) = id
                .strip_prefix("form-option-")
                .and_then(|v| v.rsplit_once('-'))
            && let Some(label) = rect(&format!("form-select-{key}"))
            && let Some(form) = s.editor.as_ref().map(|e| e.viewport())
        {
            ensure!(
                label.top() >= form.top() - px(1.) && label.bottom() <= hit.top() + px(3.),
                "{name}: {key} label {label:?} scrolled out of the form {form:?} above {hit:?}"
            );
        }
        let panel = rect("coach-panel").context("missing practice caption panel")?;
        let ball = rect("coach-open").context("missing assistant")?;
        let fallback = rect("orb-highlight").is_none();
        if (s.analysis.evidence.is_some() && s.editor.is_none())
            || s.editor
                .as_ref()
                .is_some_and(|e| e.form.title == "运行对比")
        {
            let areas = rects
                .get("orb-reading-areas")
                .context("missing visible context or comparison counts")?;
            if s.editor.is_some() {
                ensure!(
                    areas.len() >= 2,
                    "comparison needs visible inputs and outputs"
                );
            }
            ensure!(
                areas
                    .iter()
                    .all(|area| !area.intersects(&ball) && !area.intersects(&panel)),
                "{name}: the assistant covers visible evidence {areas:?}, card {panel:?}, orb {ball:?}"
            );
        }
        ensure!(
            rects["practice-hit"].len() == 1 && !ball.contains(&hit.center()),
            "expected one reachable action at {name}"
        );
        ensure!(!fallback, "a real control must always be highlighted");
        {
            ensure!(
                rect("orb-highlight") == Some(hit) && !panel.contains(&hit.center()),
                "the click target and visible highlight disagree at {name}"
            );
            let live = match target {
                Subject::Reading => {
                    Some(rect("result-selected-row").context("selected row is off screen")?)
                }
                Subject::Control(id) if id.as_str() == "form-commit" => {
                    Some(rect("form-submit").context("missing live submit button")?)
                }
                _ => s
                    .orb_control_sample(|subject| subject == target)
                    .map(|(_, b)| b),
            };
            if let Some(bounds) = live {
                ensure!(
                    bounds.contains(&hit.center()),
                    "highlight {hit:?} is outside {target:?} {bounds:?} in {name}"
                );
            }
        }
        if let Subject::Page(page) = target {
            ensure!(
                caption.contains(page.label()),
                "wrong page name for {target:?}: {caption}"
            );
        }
        if *target == control("form-commit") {
            ensure!(
                s.editor
                    .as_ref()
                    .is_some_and(|e| caption.contains(e.form.confirm)),
                "the prompt and the form do not name the same action: {caption}"
            );
        }

        Ok(caption)
    }
}
