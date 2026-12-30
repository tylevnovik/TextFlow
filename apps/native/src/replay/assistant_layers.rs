//! Real layer ordering and dispatch, including a pointer held across redraws.
//! Every workspace for this replay is disposable. No confirmation is accepted.
use super::*;
use capture::Pointer;
use std::{fmt::Write as _, time::Instant};
struct FrameClock;
impl Drop for FrameClock {
    fn drop(&mut self) {
        capture::set_frame_time(None);
    }
}

impl Host {
    fn assistant_bounds(&self, cx: &mut AsyncApp) -> Result<(Bounds<Pixels>, Bounds<Pixels>)> {
        let ball = self.visible_target("coach-open", 0, cx)?;
        let panel = self.visible_target("coach-panel", 0, cx)?;
        ensure!(
            ball.intersect(&panel).is_empty(),
            "ball behind panel: {ball:?} {panel:?}"
        );
        ensure!(
            panel.contains(&self.visible_target("coach-hide", 0, cx)?.center()),
            "missing close control"
        );
        Ok((ball, panel))
    }
    fn check_layers(&self, name: &str, report: &mut String, cx: &mut AsyncApp) -> Result<()> {
        let (ball, panel) = self
            .assistant_bounds(cx)
            .with_context(|| format!("missing floating layer in {name}"))?;
        writeln!(
            report,
            "{name},{},{},{},{},{},{}",
            ball.left().as_f32(),
            ball.top().as_f32(),
            panel.left().as_f32(),
            panel.top().as_f32(),
            panel.size.width.as_f32(),
            panel.size.height.as_f32()
        )?;
        fs::write(self.output.join("layers.csv"), report)?;
        Ok(())
    }
    pub(super) async fn assistant_layers(&self, cx: &mut AsyncApp) -> Result<()> {
        self.open_reference(cx).await?;
        let identity = self.update(cx, |s, _, _| {
            (
                s.pid().to_owned(),
                s.ws.corpus.len(),
                s.graph.draft.nodes.len(),
            )
        })?;
        let mut log = String::from("scene,orb_x,orb_y,card_x,card_y,width,height\n");
        self.click("coach-open", 0, cx)?;
        for (prefix, dims) in [("", (1280., 800.)), ("compact-", (724., 501.))] {
            let label = |suffix: &str| format!("{prefix}layers-{suffix}");
            capture::resize(self.h, dims, cx).await?;
            self.ready(cx).await?;
            self.key("ctrl-2", cx)?;
            self.ready(cx).await?;
            // Park it where the panel cannot cover the top toolbar.
            let (ball, _) = self.assistant_bounds(cx)?;
            self.gesture(ball.center(), point(px(dims.0 - 28.), px(dims.1 - 50.)), cx)?;
            self.check_layers(&label("start"), &mut log, cx)?;
            for (key, kind) in [
                ("ctrl-n", "editor"),
                ("ctrl-p", "finder"),
                ("f1", "guide"),
                ("ctrl-shift-m", "resources"),
            ] {
                self.key(key, cx)?;
                self.frame(&label(kind), cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| match kind {
                        "editor" => s.editor.is_some(),
                        "finder" => s.find.as_ref().is_some_and(|f| !f.in_orb()),
                        "guide" => s.guide.is_some(),
                        _ => s.monitor.panel.is_some(),
                    })?,
                    "{kind} did not open using {key}"
                );
                self.check_layers(&label(kind), &mut log, cx)?;
                if kind == "editor" {
                    self.enter("name", "暂存但不提交", cx)?;
                    self.key("f2", cx)?;
                    self.frame(&label("field-index"), cx).await?;
                    self.check_layers(&label("field-index"), &mut log, cx)?;
                    ensure!(
                        self.update(cx, |s, _, _| s.find.as_ref().is_some_and(|f| f.in_orb()))?
                    );
                    self.key("ctrl-enter", cx)?;
                    self.ready(cx).await?;
                    let draft = self.update(cx, |s, _, cx| {
                        (
                            s.editor
                                .as_ref()
                                .and_then(|e| e.line_input("name"))
                                .is_some_and(|line| {
                                    line.read(cx).value().as_str() == "暂存但不提交"
                                }),
                            s.find.is_some(),
                            s.editor.is_some(),
                        )
                    })?;
                    ensure!(
                        draft == (true, true, true),
                        "Ctrl+Enter in field search: draft, index, editor = {draft:?}"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                    ensure!(self.update(cx, |s, _, _| s.find.is_none() && s.editor.is_some())?);
                }
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.orb_on_page())?,
                    "Escape left the wrong layer in {kind}"
                );
                self.check_layers(&label(&format!("after-{kind}")), &mut log, cx)?;
            }
            self.update(cx, |s, w, cx| {
                s.ask(
                    Question::new("放弃未保存的修改？", "恢复到上次保存的流程。", "放弃修改")
                        .destructive(),
                    shell::Confirm::Discard,
                    w,
                    cx,
                )
            })?;
            self.frame(&label("confirmation"), cx).await?;
            self.check_layers(&label("confirmation"), &mut log, cx)?;
            self.key("shift-f1", cx)?;
            self.ready(cx).await?;
            self.check_layers(&label("explain-confirm"), &mut log, cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.confirm.active()
                    && !s.orb_inspecting()
                    && s.orb_readout().is_none())?,
                "Shift+F1 must never inspect a control underneath a confirmation"
            );
            let (at, _) = self.assistant_bounds(cx)?;
            let target = self.visible_target("dialog-actions", 1, cx)?.center();
            for (event, pos) in [
                (Pointer::Move, at.center()),
                (Pointer::Down, at.center()),
                (Pointer::Drag, target),
                (Pointer::Up, target),
            ] {
                cx.update(|cx| {
                    self.h.update(cx, |_, w, cx| {
                        event.dispatch(pos, w, cx);
                        w.draw(cx).clear(cx);
                    })
                })?;
                self.check_layers(&label(&format!("drag-{event:?}")), &mut log, cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s.confirm.active())?,
                    "drag clicked through to confirmation"
                );
            }
            self.frame(&label("over-confirm"), cx).await?;
            let (over, _) = self.assistant_bounds(cx)?;
            ensure!(
                over.contains(&target),
                "ball did not remain on the confirmation"
            );
            // This click must hit the visible ball, not the live button
            // underneath it. Then restore it and cancel the underlying dialog.
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.confirm.active())?
                    && self.visible_target("coach-panel", 0, cx).is_err()
            );
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            self.check_layers(&label("restored"), &mut log, cx)?;
            ensure!(self.update(cx, |s, _, _| s.confirm.active())?);
            self.gesture(
                self.visible_target("coach-open", 0, cx)?.center(),
                point(px(dims.0 - 40.), px(dims.1 - 42.)),
                cx,
            )?;
            self.click("dialog-actions", 0, cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| !s.confirm.active())?);
            self.check_layers(&label("after-confirm"), &mut log, cx)?;

            self.key("ctrl-3", cx)?;
            self.ready(cx).await?;
            self.check_layers(&label("page"), &mut log, cx)?;
            let initial = self.update(cx, |s, _, _| s.import.scope.clone())?;
            self.click("corpus-view", 0, cx)?;
            self.frame(&label("picker"), cx).await?;
            self.check_layers(&label("picker"), &mut log, cx)?;
            // The upper rows in the compact picker are directly over the
            // selected document. Use a lower item so the live reading region
            // and the highlighted footer can both stay clear of the card.
            let index = if dims.0 < 800. { 5 } else { 2 };
            let option = self.visible_target("sheet-options", index, cx)?;
            let drop_at = point(option.left() + px(38.), option.center().y);
            ensure!(option.contains(&drop_at));
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.gesture(
                self.visible_target("coach-open", 0, cx)?.center(),
                drop_at,
                cx,
            )?;
            self.click("corpus-view", 0, cx)?;
            self.frame(&label("over-picker"), cx).await?;
            self.check_layers(&label("over-picker"), &mut log, cx)?;
            let ball = self.visible_target("coach-open", 0, cx)?;
            ensure!(
                self.visible_target("sheet-options", index, cx)?
                    .contains(&ball.center()),
                "launcher did not cover picker item {index} at {drop_at:?}: {ball:?}"
            );
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.visible_target("coach-panel", 0, cx).is_err()
                    && self.update(cx, |s, _, _| s.import.scope == initial)?,
                "menu intercepted an orb click"
            );
            if self.visible_target("sheet-options", index, cx).is_ok() {
                self.key("escape", cx)?;
                self.ready(cx).await?;
            }
            self.click("coach-open", 0, cx)?;
            self.ready(cx).await?;
            self.gesture(
                self.visible_target("coach-open", 0, cx)?.center(),
                point(px(dims.0 - 38.), px(dims.1 - 50.)),
                cx,
            )?;
            self.check_layers(&label("menu-end"), &mut log, cx)?;
        }
        self.click("orb-preferences", 0, cx)?;
        self.frame("layers-preferences", cx).await?;
        self.click("orb-hide-ball", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.visible_target("coach-open", 0, cx).is_err() && preferences::load().orb_hidden
        );
        self.key("f2", cx)?;
        self.frame("layers-unhide-index", cx).await?;
        self.check_layers("after-unhide", &mut log, cx)?;
        ensure!(
            !preferences::load().orb_hidden
                && self.update(cx, |s, _, _| s.find.as_ref().is_some_and(|f| f.in_orb()))?
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.click("coach-hide", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == identity.0
                && s.ws.corpus.len() == identity.1
                && s.graph.draft.nodes.len() == identity.2
                && !s.graph.dirty
                && !s.import.active)?,
            "operating the assistant modified the project"
        );
        let _clock = FrameClock;
        let base = Instant::now();
        let at = |ms| capture::set_frame_time(Some(base + Duration::from_millis(ms)));
        at(0);
        self.update(cx, |_, w, cx| appearance::set_motion(Motion::Full, w, cx))?;
        for ms in [0, 500, 1000, 2000, 3000, 4000, 5000, 6000] {
            at(ms);
            self.frame(&format!("layers-flow-{ms:04}"), cx).await?;
        }
        self.update(cx, |_, w, cx| {
            appearance::set_motion(Motion::Reduced, w, cx)
        })?;
        for ms in [7000, 8300] {
            at(ms);
            self.frame(&format!("layers-reduced-{ms}"), cx).await?;
        }
        Ok(())
    }
}
