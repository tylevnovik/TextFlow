//! One foreground command at a time. Draft inspection and result prefetch
//! have their own cancellable handles and never own this command's editor.
use super::*;
use async_channel::Receiver;

/// Foreground policy only. Background reads do not transfer ownership of
/// pending forms, controls, or the follow-up to a draft save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Succeeded,
    Stopped,
    Failed,
    FailedAfterCommit,
    Disconnected,
}

impl Outcome {
    /// A pending editor belongs to its original command. Only a confirmed
    /// pre-commit failure is safe to retry. All other paths consume the editor.
    fn take_editor<T>(self, pending: &mut Option<T>) -> Option<T> {
        pending.take().filter(|_| self == Self::Failed)
    }

    fn take_run(self, op: Op, waiting: &mut Option<RunRequest>) -> Option<RunRequest> {
        waiting
            .take()
            .filter(|_| self == Self::Succeeded && op == Op::SaveProject)
    }

    fn invalidates_preview(self, op: Op) -> bool {
        op == Op::ImportProjectFiles
            && matches!(
                self,
                Self::Failed | Self::FailedAfterCommit | Self::Disconnected
            )
    }
}

/// Loss of an accepted command leaves its result unknown. In this state
/// only an explicit reload can establish which project the new worker owns.
#[derive(Default)]
pub(super) enum Worker {
    #[default]
    Initial,
    Connected(Engine),
    ReloadRequired,
}

impl Worker {
    fn needs_reload(&self) -> bool {
        match self {
            Self::Initial => false,
            Self::Connected(engine) => engine.is_closed(),
            Self::ReloadRequired => true,
        }
    }

    fn submit(
        &mut self,
        op: Op,
        data: Value,
        control: engine::RunControl,
    ) -> anyhow::Result<Receiver<Event>> {
        if self.needs_reload() {
            *self = Self::ReloadRequired;
            anyhow::ensure!(op == Op::LoadWorkspace, "{RELOAD}");
        }
        if !matches!(self, Self::Connected(_)) {
            *self = Self::Connected(Engine::spawn(Config::detect()?)?);
        }
        let Self::Connected(engine) = self else {
            unreachable!()
        };
        let result = engine.submit_watched(op, data, control);
        if result.is_err() && engine.is_closed() {
            *self = Self::ReloadRequired;
            anyhow::bail!("后台已关闭。{RELOAD}");
        }
        result
    }
}

const RELOAD: &str = "请在设置中点「刷新项目」核对结果，勿重复提交。";

struct Command {
    op: Op,
    data: Value,
}

impl Command {
    fn prepare(
        op: Op,
        mut data: Value,
        busy: Option<Op>,
        dirty: bool,
        recovering: bool,
        project: &str,
    ) -> Result<Self, &'static str> {
        if busy.is_some() {
            return Err("请等待当前任务完成");
        }
        if recovering && op != Op::LoadWorkspace {
            return Err(RELOAD);
        }
        if dirty && op.requires_saved_workflow() && !recovering {
            return Err("请先保存或撤销工作流修改");
        }
        if !matches!(op, Op::LoadWorkspace | Op::SaveProject)
            && !op.manages_models()
            && data.get("project_id").is_none()
            && !project.is_empty()
        {
            data["project_id"] = json!(project);
        }
        if matches!(
            op,
            Op::LoadQuickTable | Op::LoadResult | Op::LoadArtifactPayload
        ) {
            data["columnar"] = true.into();
        }
        Ok(Self { op, data })
    }
}

/// The worker may close without a final event. That gives no evidence about
/// whether a write took effect, so it must not reopen a form for resubmission.
enum Completion {
    Reply(Reply),
    Failure(engine::Failure),
    Disconnected,
}

impl Completion {
    /// A failed save may leave a dirty graph. Installation already preserves
    /// that graph on a same-project refresh. Never rebind it to another project.
    fn check_refresh(self, op: Op, dirty: bool, current: &str) -> Self {
        if dirty
            && op == Op::LoadWorkspace
            && let Self::Reply(reply) = &self
            && reply
                .workspace
                .as_ref()
                .and_then(|ws| ws.current_project.as_ref())
                .is_none_or(|p| p.id != current)
        {
            return Self::Failure(
                anyhow::anyhow!(
                    "当前工作区已切换项目，已保留画布草稿。请先恢复原项目，或确认放弃修改后刷新。"
                )
                .into(),
            );
        }
        self
    }

    fn outcome(&self, op: Op) -> Outcome {
        match self {
            Self::Reply(reply) if op.stoppable() && reply.value["stopped"] == true => {
                Outcome::Stopped
            }
            Self::Reply(_) => Outcome::Succeeded,
            Self::Failure(err) if err.was_committed() => Outcome::FailedAfterCommit,
            Self::Failure(_) => Outcome::Failed,
            Self::Disconnected => Outcome::Disconnected,
        }
    }

    /// Stop reading at the first terminal event. None means the view itself
    /// has gone away and no longer has any command state to release.
    async fn receive(
        rx: Receiver<Event>,
        mut progress: impl FnMut(Progress) -> bool,
    ) -> Option<Self> {
        loop {
            match rx.recv().await {
                Ok(Event::Progress(p)) => {
                    if !progress(p) {
                        return None;
                    }
                }
                Ok(Event::Complete(Ok(reply))) => return Some(Self::Reply(reply)),
                Ok(Event::Complete(Err(err))) => return Some(Self::Failure(err)),
                Err(_) => return Some(Self::Disconnected),
            }
        }
    }
}

impl Studio {
    pub(crate) fn live_engine(&self) -> Option<&Engine> {
        match &self.worker {
            Worker::Connected(engine) if !engine.is_closed() => Some(engine),
            _ => None,
        }
    }

    pub fn send(&mut self, op: Op, data: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.rejected = None;
        let command = match Command::prepare(
            op,
            data,
            self.busy,
            self.graph.dirty,
            self.worker.needs_reload(),
            self.pid(),
        ) {
            Ok(command) => command,
            Err(message) => {
                // A refusal cannot release another command's control or editor.
                if self.busy.is_none() && op == Op::SaveProject {
                    self.run_after_save = None;
                    self.graph.saving = false;
                }
                self.rejected = Some(message.into());
                self.notice.attention(message);
                cx.notify();
                return;
            }
        };
        let control = if op.stoppable() {
            engine::RunControl::watched().with_memory_reserve_mib(self.prefs.reserve_mib)
        } else {
            engine::RunControl::default()
        };
        let rx = match self.submit_foreground(command, control.clone()) {
            Ok(rx) => rx,
            Err(err) => {
                // The form callback has not transferred its editor yet. It
                // consumes rejected synchronously and retains the draft.
                let message = format!("{err:#}");
                self.rejected = Some(message.clone());
                self.error = Some(message);
                self.abort_command(op);
                cx.notify();
                return;
            }
        };
        self.error = None;
        self.control = control;
        self.monitor.begin(op);
        self.busy = Some(op);
        if matches!(op, Op::RunWorkflow | Op::RunExperimentMatrix) {
            self.node_progress.clear();
        }
        self.progress(Progress {
            progress: 0.,
            message: if self.ready {
                "正在准备任务…"
            } else {
                "正在打开本地工作区…"
            }
            .into(),
            detail: None,
        });
        cx.spawn_in(w, async move |this, cx| {
            let end = Completion::receive(rx, |p| {
                this.update(cx, |view, cx| {
                    view.progress(p);
                    cx.notify();
                })
                .is_ok()
            })
            .await;
            if let Some(end) = end {
                let _ = this.update_in(cx, |s, w, cx| s.finish_command(op, end, w, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn submit_foreground(
        &mut self,
        Command { op, mut data }: Command,
        control: engine::RunControl,
    ) -> anyhow::Result<Receiver<Event>> {
        if op == Op::CompareRuns
            && let Some(probe) = self.comparison_probe(&data)
        {
            probe.supply_if_absent(&mut data);
        }
        self.workshop_request(op, &data);
        self.worker.submit(op, data, control)
    }

    fn progress(&mut self, p: Progress) {
        if let Some(detail) = p.detail.as_ref() {
            if let Some(resources) = detail.get("resources") {
                self.monitor.admission(resources);
            }
            for key in ["node_states", "node_state_delta"] {
                if let Some(map) = detail[key].as_object() {
                    self.node_progress
                        .extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
            }
        }
        self.progress = Some(p);
    }

    fn finish_command(&mut self, op: Op, end: Completion, w: &mut Window, cx: &mut Context<Self>) {
        let monitor_focus = self.monitor.panel.as_ref().and_then(|_| w.focused(cx));
        let end = end.check_refresh(op, self.graph.dirty, self.pid());
        let outcome = end.outcome(op);
        if matches!(outcome, Outcome::Disconnected | Outcome::FailedAfterCommit)
            || (op == Op::LoadWorkspace && outcome == Outcome::Failed)
        {
            self.worker = Worker::ReloadRequired;
        }
        // Release every handle before applying a reply. The reply may itself
        // open a new editor or start another task (save -> run, edit -> load).
        self.monitor.finish();
        self.busy = None;
        self.progress = None;
        self.control = Default::default();
        let pending = outcome.take_editor(&mut self.pending);
        let continuation = outcome.take_run(op, &mut self.run_after_save);
        if outcome != Outcome::Succeeded {
            self.abort_command(op);
        }
        if outcome.invalidates_preview(op) {
            self.import.stale = true;
        }

        match end {
            Completion::Reply(mut reply) => {
                // A stopped matrix can still have a newer workspace. Install
                // that snapshot without treating the command as a success.
                if let Some(snapshot) = reply.workspace.take() {
                    self.install(snapshot, op, cx);
                }
                if op == Op::SaveProject {
                    self.graph.saving = false;
                }
                if outcome == Outcome::Stopped {
                    if op == Op::InspectSources && !self.import.active {
                        self.import.discard();
                    }
                    self.restore_command_focus(w, cx);
                    self.notice
                        .attention(field(&reply.value, "message").to_owned());
                } else {
                    self.apply_reply(op, reply, continuation, w, cx);
                }
            }
            Completion::Failure(err) => {
                if op == Op::VerifyModel {
                    self.models.failed_check();
                }
                let mut message = err.into_message();
                if outcome == Outcome::FailedAfterCommit {
                    message.push_str(RELOAD);
                }
                if let Some(mut edit) = pending {
                    edit.error = Some(message.clone());
                    edit.focus(w, cx);
                    self.editor = Some(edit);
                } else {
                    self.restore_command_focus(w, cx);
                }
                self.error = Some(message);
            }
            Completion::Disconnected => {
                self.restore_command_focus(w, cx);
                self.error = Some(format!("后台连接意外关闭，任务结果尚未确认。{RELOAD}"));
            }
        }
        // Defer a newly opened or restored editor's focus until the monitor
        // above it closes. A confirmation always retains its own focus.
        if let Some(focus) = monitor_focus
            && !self.confirm.active()
            && !focus.is_focused(w)
            && let Some(panel) = &mut self.monitor.panel
        {
            panel.previous = w.focused(cx);
            w.focus(&focus, cx);
        }
        cx.notify();
    }

    fn abort_command(&mut self, op: Op) {
        self.quick_session.pending = Value::Null;
        self.coach.cancel();
        if op == Op::SaveProject {
            self.graph.saving = false;
        }
        if matches!(op, Op::RunWorkflow | Op::RunExperimentMatrix) {
            self.node_progress.clear();
        }
    }

    fn restore_command_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none()
            && self.files.is_none()
            && self.find.is_none()
            && self.guide.is_none()
            && self.monitor.panel.is_none()
            && !self.confirm.active()
            && !self.search.focus_handle(cx).is_focused(w)
        {
            w.focus(&self.focus, cx);
        }
    }
}

#[cfg(test)]
mod tests;
