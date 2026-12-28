//! Guided operation of the live Studio. A lesson only owns the new project
//! it created. Search and contextual help also work outside of lessons.
use super::*;
use graph::coach::{self as plan, Step};
use lesson::{COURSES, Stage, latest};
use std::time::Duration;

mod answers;
mod assist;
mod beacon;
mod chrome;
mod inspect;
mod orb;
mod orientation;
mod placement;
mod reference;
mod sphere;
pub(crate) use inspect::Subject;
mod highlight;
mod import;
mod lesson;
mod lexicon;
mod personal;
mod prefill;
mod readout;
mod receipts;
mod settings;
pub(crate) mod tasks;
mod tracks;
mod view;
mod welcome;
mod workshops;
pub(crate) use assist::Goal;
pub(crate) use highlight::GuidedControl;
use lesson::Bookmark;
pub(crate) use prefill::Prefill;
pub(crate) use tracks::{CourseHistory, Track, read_histories};

#[derive(Default)]
pub(crate) struct Coach {
    pub welcome: bool,
    pub course: usize,
    pub(crate) references_expanded: Option<bool>,
    creating: Option<usize>,
    // Session state. None of this lives in the user's project or run record.
    project: String,
    book: Option<Bookmark>,
    pub(super) personal: personal::Personal,
    workshop: workshops::Targets,
    setting: settings::Locator,
    witnessed: bool,
    goal: Option<Goal>,
    showing: bool,
    orb: orb::Orb,
    pending: Option<Stage>,
    playing: bool,
    generation: u64,
    message: String,
    comparison: Option<String>,
}

impl Coach {
    #[cfg(feature = "capture")]
    pub(crate) fn current_goal(&self) -> Option<&Goal> {
        self.goal.as_ref()
    }
    pub(crate) fn playing(&self) -> bool {
        self.playing
    }
    pub(crate) fn visible(&self) -> bool {
        self.showing && !self.welcome && (self.goal.is_some() || self.book.is_some())
    }
    pub(crate) fn lesson(&self) -> bool {
        self.visible() && self.goal.is_none()
    }
    pub(crate) fn active_course(&self) -> Option<usize> {
        self.book
            .as_ref()
            .filter(|b| self.lesson() && b.track == Track::Example)
            .map(|b| b.course)
    }
    pub(crate) fn step_number(&self) -> usize {
        self.book.as_ref().map_or(0, |b| b.index + 1)
    }
    pub(crate) fn completed(&self) -> bool {
        self.book
            .as_ref()
            .is_some_and(|b| b.stage() == Stage::Complete)
    }
    pub(crate) fn pause(&mut self) {
        self.playing = false;
        self.generation = self.generation.wrapping_add(1);
    }
    pub(crate) fn cancel(&mut self) {
        self.pause();
        self.creating = None;
        self.pending = None;
    }
    fn active_stage(&self) -> Option<Stage> {
        self.book
            .as_ref()
            .filter(|_| self.lesson())
            .map(Bookmark::stage)
    }
}

impl Studio {
    pub(crate) fn lesson_export_defaults(&self) -> bool {
        self.coach.active_course().is_some()
            && self
                .coach
                .book
                .as_ref()
                .is_some_and(|book| book.stage() == Stage::Export && book.matches_run(self, true))
    }

    #[cfg(feature = "capture")]
    pub(crate) fn coach_current_ready(&self) -> bool {
        self.coach.lesson() && self.coach.book.as_ref().is_some_and(|b| b.ready(self))
    }
    pub(crate) fn coach_install(&mut self, op: Op, changed: bool, cx: &mut Context<Self>) {
        if changed || op == Op::LoadWorkspace {
            let starting = self
                .coach
                .creating
                .take()
                .filter(|_| changed && op == Op::CreateProject);
            let pid = self.pid().to_owned();
            let mut book = starting
                .map(|course| Bookmark {
                    course,
                    workflow: self.graph.draft.workflow_id.clone(),
                    ..Default::default()
                })
                .or_else(|| {
                    self.prefs
                        .lessons
                        .get(&pid)
                        .and_then(CourseHistory::current)
                        .cloned()
                });
            if let Some(b) = &mut book {
                b.recover(self);
            }
            let welcome = op == Op::LoadWorkspace
                && !self.prefs.welcome_seen
                && self.ws.index_warnings.is_empty()
                && self
                    .ws
                    .recent_projects
                    .iter()
                    .all(|p| overview::tutorial::summary(p).is_some() && p.run_count == 0);
            let mut orb = std::mem::take(&mut self.coach.orb);
            let first_load = orb.scope.is_none();
            // Window furniture survives project activation and workspace refresh.
            // A stored lesson may reopen on launch, never against an explicit close.
            let showing = book.as_ref().is_some_and(|b| !b.closed)
                && (first_load || orb.expanded || starting.is_some());
            orb.expanded |= (welcome || showing) && !self.prefs.orb_hidden;
            if changed {
                orb.rebind();
            }
            self.coach = Coach {
                orb,
                showing,
                welcome,
                project: pid,
                book,
                generation: self.coach.generation.wrapping_add(1),
                ..Default::default()
            };
            self.coach.personal = personal::Personal::bind(self);
            if welcome && first_load {
                self.page = Page::Projects;
            }
            if op == Op::CreateProject || starting.is_some() {
                self.prefs.welcome_seen = true;
                self.coach_store(cx);
            }
        }
        if op == Op::DeleteProject {
            self.prefs
                .lessons
                .retain(|id, _| self.ws.recent_projects.iter().any(|p| &p.id == id));
            self.save_preferences(cx);
        }
    }
    fn coach_store(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = &self.coach.book
            && !self.pid().is_empty()
            && self.coach.project == self.pid()
        {
            let mut snapshot = b.clone();
            if b.track == Track::Personal {
                self.coach.personal.stamp(&mut snapshot, &self.ws);
            }
            self.prefs
                .lessons
                .entry(self.coach.project.clone())
                .or_default()
                .put(snapshot);
        }
        self.save_preferences(cx);
    }
    pub(crate) fn coach_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.coach.pause();
        self.orb_follow();
        self.coach.orb.expanded = true;
        self.coach.orb.orientation.interrupt();
        self.coach.welcome = true;
        self.coach.course = self.coach.book.as_ref().map_or(0, |b| b.course);
        w.focus(&self.focus, cx);
        cx.notify()
    }
    fn leave_welcome(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let show_reference =
            !self.prefs.welcome_seen && self.teaching_project() && self.page == Page::Projects;
        if show_reference {
            // Choosing a project is navigation. Keep the card on the new page.
            self.go(Page::Overview, w, cx);
        } else {
            self.orb_close(w, cx);
        }
    }
    pub(crate) fn coach_leave_courses(&mut self, cx: &mut Context<Self>) {
        if !self.coach.welcome {
            return;
        }
        self.coach.welcome = false;
        if !self.prefs.welcome_seen {
            self.prefs.welcome_seen = true;
            self.save_preferences(cx);
        }
    }
    fn start_lesson(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach_can_act() || !self.coach.welcome {
            return;
        }
        if self.analysis.quick.is_some() {
            self.coach.message = "请先按需导出临时统计，点「返回语料库」后再开始练习。".into();
            cx.notify();
            return;
        }
        if self.import.active || self.graph.dirty {
            self.coach.message =
                "请先确认或取消导入预览，保存或撤销工作流修改，再开始练习。".into();
            cx.notify();
            return;
        }
        let c = self.coach.course;
        let Some(course) = COURSES.get(c) else { return };
        let base = format!("{} · {}练习", course.name, course.topic);
        let mut name = base.clone();
        let mut n = 1;
        while self.ws.recent_projects.iter().any(|pr| pr.name == name) {
            n += 1;
            name = format!("{base} ({n})");
        }
        self.coach.creating = Some(c);
        self.send(
            Op::CreateProject,
            json!({
                "empty":true,"name":name,
                "description":"模拟数据 · 虚构记录"
            }),
            w,
            cx,
        );
        if self.busy != Some(Op::CreateProject) {
            self.coach.creating = None;
        }
    }
    pub(crate) fn coach_toggle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_toggle(w, cx);
    }
    fn coach_hide(&mut self, cx: &mut Context<Self>) {
        self.coach.welcome = false;
        self.prefs.welcome_seen = true;
        self.orb_follow();
        self.coach.orb.expanded = false;
        self.coach.orb.orientation.interrupt();
        self.coach.pause();
        self.coach.showing = false;
        self.coach.goal = None;
        self.coach.message.clear();
        if let Some(b) = &mut self.coach.book {
            b.closed = true;
        }
        self.coach_store(cx);
        cx.notify()
    }
    pub(crate) fn coach_resume(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_follow();
        self.coach.cancel();
        self.coach.goal = None;
        self.coach.showing = true;
        self.coach.orb.expanded = true;
        self.coach.orb.orientation.interrupt();
        self.coach.welcome = false;
        self.coach.message.clear();
        if let Some(b) = &mut self.coach.book {
            b.closed = false;
            self.coach_store(cx);
        }
        w.focus(&self.focus, cx);
        cx.notify()
    }
    pub(crate) fn coach_compare_request(&self, data: &mut Value) {
        if self.coach.project == self.pid()
            && let Some(b) = &self.coach.book
            && b.track == Track::Example
            && b.course == 2
            && !b.first.is_empty()
            && data["left_run_id"] == b.first
            && data["right_run_id"] == latest(self)
        {
            data["match_rows"] = readout::keyword_query();
        }
    }
    pub(crate) fn coach_observe(&mut self, op: Op, v: &Value) {
        self.workshop_observe(op, v);
        if matches!(op, Op::RunWorkflow | Op::CompareRuns) {
            self.coach.comparison = None;
        }
        self.coach.personal.observe(op, v, &self.ws);
        if op == Op::RunWorkflow
            && self.coach.lesson()
            && self.coach.project == self.pid()
            && let Some(b) = &self.coach.book
            && matches!(b.stage(), Stage::Run | Stage::Rerun)
        {
            self.coach.message = b.run_feedback(self, b.stage() == Stage::Rerun);
        }
        if !matches!(op, Op::CompareRuns | Op::ExportProject) {
            return;
        }
        let Some(pr) = self.ws.current_project.as_ref() else {
            return;
        };
        let run = latest(self).to_owned();
        if self.coach.project != pr.id {
            return;
        }
        let Some(b) = &mut self.coach.book else {
            return;
        };
        if b.track != Track::Example || b.first.is_empty() || run.is_empty() {
            return;
        }
        if op == Op::CompareRuns
            && v["right_run_id"] == run
            && v["left_run_id"] == b.first
            && run != b.first
        {
            b.compared = run;
            if let Some(e) = &mut b.keyword_example {
                let counts = &v["matched_rows"];
                e.counts = counts["left"].as_u64().zip(counts["right"].as_u64());
            }
            // Wait for the matched keyword rows from this very comparison,
            // even when the underlying lesson immediately advances to export.
            self.coach.comparison = self.lesson_comparison(v);
        } else if op == Op::ExportProject && b.formats.observe(v, &run) {
            b.exported = run;
        } else if op == Op::ExportProject && b.stage() == Stage::Export {
            self.coach.message = format!(
                "本次运行还需导出{}。勾选缺少的格式和「从已保存的数据表重新生成」，或点「导出四种格式」。",
                b.formats.missing(&run)
            );
        }
    }

    /// Only successful engine responses may finish asynchronous actions. This
    /// runs after chained Save -> Run and EditTable -> LoadTable have settled.
    pub(crate) fn coach_settle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(stage) = self.coach.pending.take() else {
            return;
        };
        if self.coach.project != self.pid() || self.coach.active_stage() != Some(stage) {
            self.coach.pause();
            return;
        }
        if !self.coach.book.as_ref().is_some_and(|b| b.ready(self)) {
            self.coach.pause();
            cx.notify();
            return;
        }
        let run = latest(self).to_owned();
        let keyword_example = if stage == Stage::Run && self.coach.active_course() == Some(2) {
            readout::keyword_example(self)
        } else {
            None
        };
        if let Some(b) = &mut self.coach.book {
            if stage == Stage::Run {
                b.first = run;
                b.keyword_example = keyword_example;
                b.compared.clear();
                b.exported.clear();
                b.formats = Default::default();
            }
            b.index = (b.index + 1).min(b.len() - 1);
            self.coach.witnessed = false;
            if b.stage() == Stage::Complete {
                self.coach.pause();
            }
        }
        self.coach.message.clear();
        self.coach_store(cx);
        if self.coach.playing {
            if self.editor.is_some() || self.confirm.active() || self.monitor.panel.is_some() {
                self.coach.pause();
            } else {
                self.coach_schedule(w, cx);
            }
        }
        cx.notify();
    }

    fn coach_schedule(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.coach.generation = self.coach.generation.wrapping_add(1);
        let token = self.coach.generation;
        let step = self.coach.active_stage();
        let delay = match step {
            Some(Stage::Graph(Step::Tune) | Stage::Evidence | Stage::Compare) => 4000,
            _ => 2300,
        };
        cx.spawn_in(w, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = view.update_in(cx, move |s, w, cx| {
                if s.coach.generation != token || !s.coach.playing || step != s.coach.active_stage()
                {
                    return;
                }
                if !s.coach_can_act() || !w.is_window_active() {
                    s.coach.pause();
                    cx.notify();
                    return;
                }
                s.coach_do(w, cx)
            });
        })
        .detach();
    }
    fn coach_can_act(&self) -> bool {
        self.ready
            && self.busy.is_none()
            && !self.confirm.active()
            && self.find.is_none()
            && self.guide.is_none()
            && self.monitor.panel.is_none()
            && self.editor.is_none()
            && self.coach.project == self.pid()
            && self.coach.pending.is_none()
    }

    fn coach_do(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.coach.visible() || !self.coach_can_act() {
            return;
        }
        // A command may open a new dialog. Let the dialog install its own
        // focus while leaving the floating card visible and non-modal.
        w.focus(&self.focus, cx);
        self.coach.message.clear();
        if let Some(goal) = self.coach.goal.clone() {
            if let Err(e) = goal.perform(self, w, cx) {
                self.coach_problem(format!("{e:#}"), cx);
            }
            return;
        }
        let Some(b) = self.coach.book.as_ref() else {
            return;
        };
        let (stage, c, ready) = (b.stage(), b.course, b.ready(self));
        if stage == Stage::Complete {
            self.coach_home(w, cx);
            return;
        }
        self.coach.pending = Some(stage);
        if !ready && let Err(err) = self.coach_action(stage, c, w, cx) {
            self.coach_problem(format!("{err:#}"), cx);
            return;
        }
        self.coach_witness(None);
        self.coach_settle(w, cx);
        cx.notify()
    }
    fn coach_problem(&mut self, message: String, cx: &mut Context<Self>) {
        self.coach.cancel();
        self.coach.message = message;
        cx.notify()
    }
}
