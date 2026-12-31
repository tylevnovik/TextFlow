//! Guided operation of the live Studio. A lesson only owns the new project
//! it created. Search and contextual help also work outside of lessons.
use super::*;
use forms::FormRole;
use graph::coach::{self as plan, Step};
use lesson::{COURSES, Stage, latest};

mod answers;
mod assist;
mod beacon;
mod chrome;
mod inspect;
mod opening;
mod orb;
mod orientation;
mod placement;
mod reference;
mod sphere;
pub(crate) use inspect::Subject;
mod highlight;
mod import;
pub(crate) mod language;
mod lesson;
mod lexicon;
mod personal;
mod practice;
mod prefill;
mod readout;
mod receipts;
mod settings;
mod short;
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
    opening: Option<opening::Tour>,
    opening_buttons: Option<opening::Buttons>,
    opening_exit: Option<std::time::Instant>,
    choice: welcome::Choice,
    pub course: usize,
    creating: Option<usize>,
    launch: Option<short::Launch>,
    short_read: short::Reading,
    reference: reference::Session,
    // Session state. None of this lives in the user's project or run record.
    project: String,
    book: Option<Bookmark>,
    pub(super) personal: personal::Personal,
    workshop: workshops::Targets,
    setting: settings::Locator,
    witnessed: bool,
    goal: Option<Goal>,
    question: Option<language::Topic>,
    showing: bool,
    orb: orb::Orb,
    pending: Option<Stage>,
    practice: practice::Session,
    message: String,
    comparison: Option<String>,
    reference_note: Option<(FocusHandle, String)>,
}

impl Coach {
    #[cfg(feature = "capture")]
    pub(crate) fn current_goal(&self) -> Option<&Goal> {
        self.goal.as_ref()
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
    pub(crate) fn cancel(&mut self) {
        self.creating = None;
        self.launch = None;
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
    pub(crate) fn coach_install(&mut self, op: Op, changed: bool, cx: &mut Context<Self>) {
        if changed || op == Op::LoadWorkspace {
            let fresh = changed
                && op == Op::CreateProject
                && self.ws.corpus.is_empty()
                && self.graph.draft.nodes.is_empty()
                && self.graph.draft.edges.is_empty()
                && self.project().is_some_and(|p| p.run_history.is_empty());
            let starting = self.coach.creating.take().filter(|_| fresh);
            let pid = self.pid().to_owned();
            let launch = self.coach.launch.take().filter(|_| {
                fresh
                    && self.coach.short_read.opening.is_some()
                    && self.coach.orb.expanded
                    && !self.prefs.orb_hidden
            });
            if launch == Some(short::Launch::Short) {
                self.prefs.short_lessons.insert(pid.clone());
            }
            self.personal_retain_valid_bookmarks();
            let mut book = starting
                .map(|course| Bookmark {
                    course,
                    workflow: self.graph.draft.workflow_id.clone(),
                    ..Default::default()
                })
                .or_else(|| {
                    (launch == Some(short::Launch::Personal)).then(|| Bookmark {
                        track: Track::Personal,
                        workflow: self.graph.draft.workflow_id.clone(),
                        ..Default::default()
                    })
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
                && (first_load || orb.expanded || starting.is_some() || launch.is_some());
            let warmup =
                self.prefs.short_lessons.contains(&pid) && (first_load || launch.is_some());
            orb.expanded |= ((welcome && !self.prefs.manual_introductions) || showing || warmup)
                && !self.prefs.orb_hidden;
            if changed {
                orb.rebind();
            }
            self.coach = Coach {
                opening: (first_load
                    && welcome
                    && orb.expanded
                    && !self.prefs.manual_introductions)
                    .then(opening::Tour::default),
                orb,
                showing,
                welcome,
                project: pid,
                book,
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
                .short_lessons
                .retain(|id| self.ws.recent_projects.iter().any(|p| &p.id == id));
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
        self.coach.cancel();
        self.coach.practice.advance();
        self.orb_follow();
        self.coach.orb.expanded = true;
        self.coach.orb.orientation.interrupt();
        self.coach.welcome = true;
        self.coach.choice = welcome::Choice::default();
        self.coach.message.clear();
        self.coach.course = self.coach.book.as_ref().map_or(0, |b| b.course);
        w.focus(&self.focus, cx);
        cx.notify()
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
        if !self.coach_can_act()
            || !self.coach.welcome
            || self.coach.choice != welcome::Choice::Manual
        {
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
        if COURSES.get(self.coach.course).is_none() {
            return;
        }
        self.coach.creating = Some(self.coach.course);
        self.coach.practice.advance();
        self.coach_leave_courses(cx);
        self.coach.showing = false;
        self.coach.goal = None;
        self.coach.message.clear();
        self.orb_follow();
        w.focus(&self.focus, cx);
        cx.notify();
    }
    pub(crate) fn coach_toggle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.orb_toggle(w, cx);
    }
    fn coach_hide(&mut self, cx: &mut Context<Self>) {
        self.coach.opening = None;
        // Closing from Help or the task index also abandons the pending
        // lesson. An ordinary Ctrl+N afterwards must start without a course.
        self.coach.cancel();
        self.coach.practice.advance();
        self.coach.welcome = false;
        self.prefs.welcome_seen = true;
        self.orb_follow();
        self.coach.orb.expanded = false;
        self.coach.orb.orientation.interrupt();
        self.coach.showing = false;
        self.coach.goal = None;
        self.coach.message.clear();
        self.coach.comparison = None;
        if let Some(b) = &mut self.coach.book {
            b.closed = true;
        }
        self.coach_store(cx);
        cx.notify()
    }
    pub(crate) fn practice_store_receipt(&mut self, cx: &mut Context<Self>) {
        if self.coach.book.as_ref().is_some_and(|b| {
            b.track == Track::Example
                && matches!(b.stage(), Stage::Compare | Stage::Export)
                && b.ready(self)
        }) {
            self.coach_store(cx);
        }
    }
    pub(crate) fn coach_resume(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut book) = self.coach.book.take() {
            if book.track == Track::Example && book.stage() != Stage::Complete {
                book.recover(self);
            }
            self.coach.book = Some(book);
        }
        self.coach.practice.advance();
        self.orb_follow();
        self.coach.cancel();
        self.coach.goal = None;
        self.coach.showing = true;
        self.coach.orb.expanded = true;
        self.coach.orb.orientation.interrupt();
        self.coach.welcome = false;
        self.coach.message.clear();
        if let Some(b) = &mut self.coach.book {
            b.closed = b.track == Track::Example && b.stage() == Stage::Complete;
            self.coach_store(cx);
        }
        w.focus(&self.focus, cx);
        cx.notify()
    }
    pub(crate) fn comparison_probe(
        &self,
        data: &Value,
    ) -> Option<textflow_core::engine::RowMatch<'static>> {
        if self.practice_active()
            && data["project_id"] == self.pid()
            && self.coach.project == self.pid()
            && let Some(b) = &self.coach.book
            && b.track == Track::Example
            && b.course == 2
            && self.coach_imported(b.course)
            && !b.first.is_empty()
            && data["left_run_id"] == b.first
            && data["right_run_id"] == latest(self)
        {
            Some(readout::keyword_query())
        } else {
            None
        }
    }
    pub(crate) fn coach_observe(&mut self, op: Op, v: &Value) {
        self.observe_short_export(op, v);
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
            if b.track == Track::Example {
                self.coach.pending = Some(b.stage());
            }
        }
        if !matches!(op, Op::CompareRuns | Op::ExportProject) || v["chart_export"] == true {
            return;
        }
        let Some(pr) = self.ws.current_project.as_ref() else {
            return;
        };
        let run = latest(self).to_owned();
        if self.coach.project != pr.id {
            return;
        }
        let visible = self.coach.lesson();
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
                e.counts = readout::keyword_query().counts(v);
            }
            // Wait for the matched keyword rows from this very comparison,
            // even when the underlying lesson immediately advances to export.
            if visible {
                self.coach.comparison = self.lesson_comparison(v);
            }
        } else if op == Op::ExportProject && b.formats.observe(v, &run, b.course) {
            b.exported = run;
            if visible {
                self.coach.message.clear();
            }
        } else if visible && op == Op::ExportProject && b.stage() == Stage::Export {
            self.coach.message = b.formats.missing(&run, b.course);
        }
    }

    /// Only successful engine responses may finish asynchronous actions. This
    /// runs after chained Save -> Run and EditTable -> LoadTable have settled.
    pub(crate) fn coach_settle(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(stage) = self.coach.pending.take() else {
            return;
        };
        if self.coach.project != self.pid() || self.coach.active_stage() != Some(stage) {
            return;
        }
        if !self.coach.book.as_ref().is_some_and(|b| b.ready(self)) {
            cx.notify();
            return;
        }
        let run = latest(self).to_owned();
        let keyword_example = if stage == Stage::Run && self.coach.active_course() == Some(2) {
            readout::keyword_example(self)
        } else {
            None
        };
        let tally = (stage == Stage::Inspect && self.coach.active_course() == Some(2))
            .then(|| readout::institution_tally(self))
            .flatten();
        if let Some(b) = &mut self.coach.book {
            if let (Some(example), Some(tally)) = (&mut b.keyword_example, tally) {
                example.tally = Some(tally);
            }
            if stage == Stage::Run {
                b.first = run;
                b.keyword_example = keyword_example;
                b.compared.clear();
                b.exported.clear();
                b.formats = Default::default();
            }
            b.index = (b.index + 1).min(b.len() - 1);
            self.coach.witnessed = false;
            if b.track == Track::Example {
                self.coach.practice.advance();
                if b.stage() == Stage::Complete {
                    self.coach.practice.finished_here = true;
                    b.closed = true;
                }
            }
        }
        self.coach.message.clear();
        self.coach_store(cx);
        cx.notify();
    }

    fn coach_can_act(&self) -> bool {
        self.ready
            && self.busy.is_none()
            && !self.confirm.active()
            && self.files.is_none()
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
