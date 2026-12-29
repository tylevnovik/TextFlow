//! Drive the everyday assistant through the real GPUI event and rendering path.
use super::*;
use crate::coach::Subject;

impl Host {
    /// check_target alone checks the viewport. Also check both actual,
    /// pixel-snapped assistant bounds in the very same rendered frame.
    pub(super) fn assistant_clear(
        &self,
        expanded: bool,
        controls: &[(&str, usize)],
        cx: &mut AsyncApp,
    ) -> Result<()> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                cx.global_mut::<capture::Preview>().rects.clear();
                w.refresh();
                w.draw(cx).clear(cx);
                let ball = capture::check_target("coach-open", 0, (51., 51.), w, cx)?;
                let panel = if expanded {
                    Some(capture::check_target("coach-panel", 0, (48., 36.), w, cx)?)
                } else {
                    ensure!(!cx.global::<capture::Preview>().rects.contains_key("coach-panel"));
                    None
                };
                for &(id, index) in controls {
                    let control = capture::check_target(id, index, (12., 12.), w, cx)?;
                    ensure!(
                        !ball.intersects(&control) && panel.is_none_or(|p| !p.intersects(&control)),
                        "assistant obscures {id}[{index}] at {:?}: {ball:?}/{panel:?} vs {control:?}",
                        w.viewport_size()
                    );
                }
                Ok(())
            })
        })?
    }

    fn orb_click(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, name, 0, (12., 12.), cx)
    }

    pub(super) async fn ask_orb(
        &self,
        question: &str,
        enter: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.orb_click("orb-input", cx)?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let input = s.orb_query_input().context("assistant has no input")?;
            ensure!(
                input.focus_handle(cx).is_focused(w),
                "click did not focus assistant input"
            );
            input.update(cx, |t, cx| t.set_value(question.to_owned(), w, cx));
            Ok(())
        })??;
        self.ready(cx).await?;
        if enter {
            self.key("enter", cx)?;
        } else {
            self.orb_click("orb-send", cx)?;
        }
        self.ready(cx).await
    }

    async fn inspect_orb(
        &self,
        choose: impl Fn(&Subject) -> bool,
        label: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.ready(cx).await?;
        let (expected, bounds) = self
            .update(cx, |s, _, _| s.orb_control_sample(choose))?
            .with_context(|| format!("no visible target for {label}"))?;
        // Use the dark-mode segment itself, not empty space in a settings row.
        let pos = if matches!(&expected,Subject::Control(id) if id.as_str()=="themes") {
            point(bounds.right() - px(30.), bounds.center().y)
        } else {
            bounds.center()
        };
        if matches!(expected, Subject::Port(..)) {
            self.frame("orb-port-target", cx).await?;
            let ball = self.visible_target("coach-open", 0, cx)?;
            ensure!(
                !ball.contains(&pos),
                "ball over target {expected:?} at {pos:?}, ball {ball:?}"
            );
        }
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                for pointer in [
                    capture::Pointer::Move,
                    capture::Pointer::Down,
                    capture::Pointer::Up,
                ] {
                    pointer.dispatch(pos, w, cx);
                    w.draw(cx).clear(cx);
                }
            })
        })?;
        if matches!(expected, Subject::Port(..)) {
            ensure!(
                self.update(cx, |s, _, _| s
                    .orb_readout()
                    .is_some_and(|(what, _)| what.as_ref() == Some(&expected))
                    && s.graph.pending_link().is_none())?,
                "first click missed {expected:?} at {pos:?}"
            );
        }
        // Native double clicks arrive as a second down/up pair following
        // the first release. They must not be delivered to the workbench.
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position: pos,
                        click_count: 2,
                        ..Default::default()
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position: pos,
                        click_count: 2,
                        ..Default::default()
                    }),
                    cx,
                );
                w.draw(cx).clear(cx);
            })
        })?;
        self.frame(label, cx).await?;
        let (subject, body) = self
            .update(cx, |s, _, _| s.orb_readout())?
            .with_context(|| format!("no explanation for {expected:?}"))?;
        ensure!(
            subject == Some(expected.clone()) && !body.is_empty(),
            "expected {expected:?}, got {subject:?} for {label}"
        );
        let panel = self.visible_target("coach-panel", 0, cx)?;
        let ball = self.visible_target("coach-open", 0, cx)?;
        ensure!(
            panel.intersect(&bounds).is_empty() && ball.intersect(&bounds).is_empty(),
            "assistant covers its subject in {label}: {panel:?}/{ball:?} vs {bounds:?}"
        );
        Ok(())
    }

    pub(super) async fn orb(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.open_reference(cx).await?;
        self.frame("orb-idle", cx).await?;
        self.key("shift-f1", cx)?;
        self.inspect_orb(|s| matches!(s, Subject::Year(..)), "orb-year", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Overview)?,
            "inspecting a year applied a filter"
        );
        self.orb_click("orb-year", cx)?;
        self.frame("orb-year-filter", cx).await?;
        let filtered = self.update(cx, |s, _, _| s.grid.items.visible.len())?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && filtered > 0
                && filtered < s.ws.corpus.len())?,
            "open year did not filter the corpus"
        );
        self.key("shift-f1", cx)?;
        self.inspect_orb(
            |s| matches!(s,Subject::Control(id) if id.as_str()=="corpus-view"),
            "orb-corpus-view",
            cx,
        )
        .await?;
        self.orb_click("orb-do", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some()
                && s.grid.items.visible.len() == filtered)?,
            "explaining the current scope removed the filter instead of showing choices"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.orb_click("coach-hide", cx)?;
        self.key("ctrl-2", cx)?;
        self.frame("orb-year-return", cx).await?;
        let home = self.visible_target("coach-open", 0, cx)?;
        self.orb_click("coach-open", cx)?;
        self.frame("orb-overview", cx).await?;
        ensure!(
            self.visible_target("coach-open", 0, cx)? == home,
            "opening the assistant moved its button"
        );
        self.ask_orb("词频和文档频次有什么区别？", true, cx).await?;
        self.frame("orb-answer", cx).await?;
        self.orb_click("orb-input", cx)?;
        self.key("ctrl-n", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none())?,
            "shortcut leaked out of the question input"
        );
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Overview
                && s.orb_readout()
                    .is_some_and(|(_, body)| body.contains("同篇只算一次")))?,
            "question failed or opened a different page"
        );

        capture::resize(self.h, (724., 501.), cx).await?;
        self.key("shift-f1", cx)?;
        self.key("backspace", cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.orb_input_focused(w, cx)
                && s.orb_query_input().is_some_and(
                    |q| q.read(cx).value().as_str() == "词频和文档频次有什么区别？"
                ))?,
            "picker cancellation lost or changed the question"
        );
        let compact = self.visible_target("coach-open", 0, cx)?;
        self.ask_orb("词表", true, cx).await?;
        ensure!(
            self.visible_target("coach-open", 0, cx)? == compact,
            "longer suggestions moved the orb"
        );
        self.frame("compact-orb-choices", cx).await?;
        self.visible_target("orb-choice-0", 0, cx)?;
        self.visible_target("orb-choice-1", 0, cx)?;
        let before = self.update(cx, |s, _, _| s.prefs.mode)?;
        self.ask_orb("带我去设置主题", false, cx).await?;
        self.frame("compact-orb-suggestion", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Overview && s.editor.is_none())?,
            "typing a command executed it"
        );
        self.orb_click("orb-locate", cx)?;
        self.frame("compact-orb-setting", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Settings
                && s.prefs.mode == before
                && s.editor.is_none())?,
            "locating theme changed it"
        );
        let row = self.visible_target("coach-setting-themes", 0, cx)?;
        ensure!(
            row.intersect(&self.visible_target("coach-panel", 0, cx)?)
                .is_empty(),
            "locate hid the setting"
        );
        self.orb_click("coach-hide", cx)?;
        self.key("shift-f1", cx)?;
        self.frame("compact-orb-point", cx).await?;
        self.inspect_orb(
            |s| matches!(s, Subject::Control(key) if key.as_str()=="themes"),
            "compact-orb-explain-setting",
            cx,
        )
        .await?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.mode == before && s.editor.is_none())?,
            "pointing at theme changed it"
        );
        self.orb_click("orb-do", cx)?;
        self.frame("compact-orb-assisted-theme", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.mode == before && s.editor.is_some())?,
            "assistant did not leave the theme decision to the user"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        if self.update(cx, |s, _, _| s.coach.visible())? {
            self.orb_click("coach-hide", cx)?;
        }

        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        const DRAFT: &str = "表单里的未提交草稿";
        self.update(cx, |s, w, cx| -> Result<()> {
            let input = s
                .editor
                .as_ref()
                .and_then(|e| e.line_input("name"))
                .context("project name missing")?;
            input.update(cx, |i, cx| {
                i.set_value(DRAFT, w, cx);
                i.focus(w, cx);
            });
            Ok(())
        })??;
        self.key("shift-f1", cx)?;
        self.frame("compact-orb-field", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.orb_readout().is_some_and(|(sub, body)| sub
                == Some(Subject::Field("name".into()))
                && !body.contains(DRAFT)))?,
            "field help should describe the field, not read the draft"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.line_input("name"))
                .is_some_and(
                    |i| i.focus_handle(cx).is_focused(w) && i.read(cx).value().as_str() == DRAFT
                ))?,
            "closing field help lost the draft or field focus"
        );
        self.key("shift-f1", cx)?;
        self.orb_click("orb-find-field", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.find.is_none()
                && s.editor
                    .as_ref()
                    .and_then(|e| e.line_input("name"))
                    .is_some_and(|i| i.focus_handle(cx).is_focused(w)
                        && i.read(cx).value().as_str() == DRAFT))?,
            "locating the explained field opened another search or lost the draft"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;

        capture::resize(self.h, (1280., 800.), cx).await?;
        self.key("shift-f1", cx)?;
        self.inspect_orb(|s| matches!(s, Subject::Page(Page::Corpus)), "orb-page", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Settings)?,
            "explaining a navigation item opened it"
        );
        self.orb_click("orb-open-page", cx)?;
        self.ready(cx).await?;
        let selected = self.update(cx, |s, _, _| s.grid.items.selected)?;
        self.visible_target("coach-panel", 0, cx)
            .context("navigation dismissed the assistant")?;
        self.orb_click("orb-pick", cx)?;
        self.frame("orb-point-table", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus && s.orb_inspecting())?,
            "corpus inspection did not start"
        );
        self.inspect_orb(|s| matches!(s, Subject::Column(_, Some(_))), "orb-cell", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected == selected
                && s.editor.is_none())?,
            "inspection selected a different row"
        );
        // Change selection with the real grid navigation shortcut. The old
        // explanation must no longer offer actions on the new selection.
        self.key("down", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected != selected
                && s.orb_readout().is_some_and(
                    |(subject, body)| subject.is_none() && body.contains("之前的内容")
                ))?,
            "a stale explanation survived a row change"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.orb_inspecting())?,
            "Escape did not close explanation"
        );
        let now = self.update(cx, |s, _, _| s.grid.items.selected)?;
        self.key("shift-f1", cx)?;
        self.inspect_orb(
            |s| matches!(s,Subject::Column(_,Some(at)) if Some(at.record)!=now),
            "orb-select-row",
            cx,
        )
        .await?;
        let row = self
            .update(cx, |s, _, _| match s.orb_readout()?.0? {
                Subject::Column(_, Some(at)) => Some(at.record),
                _ => None,
            })?
            .context("no record selected by the pointer")?;
        self.orb_click("orb-column", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected == Some(row)
                && s.editor.is_none())?,
            "assisted row selection acted on the wrong row or opened its editor"
        );
        self.key("shift-f1", cx)?;
        self.inspect_orb(
            |s| matches!(s, Subject::Column(_, None)),
            "orb-sort-column",
            cx,
        )
        .await?;
        let heading = self
            .update(cx, |s, _, _| match s.orb_readout()?.0? {
                Subject::Column(key, None) => Some(key),
                _ => None,
            })?
            .context("no column selected by the pointer")?;
        self.orb_click("orb-column", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .grid
                .items
                .sort
                .as_ref()
                .is_some_and(|(col, _)| *col == heading))?,
            "assisted sort used the wrong column"
        );
        self.key("ctrl-5", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| s.configure(0, 2, w, cx))?;
        self.frame("orb-dark", cx).await?;
        self.key("shift-f1", cx)?;
        self.inspect_orb(|s| matches!(s, Subject::Node(_)), "orb-node", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.dirty && s.editor.is_none())?,
            "inspection edited the workflow"
        );
        self.key("escape", cx)?;
        self.key("shift-f1", cx)?;
        self.inspect_orb(|s| matches!(s, Subject::Port(_, _, _)), "orb-port", cx)
            .await?;
        self.key("escape", cx)?;
        self.update(cx, |s, w, cx| s.configure(1, 1, w, cx))?;
        self.orb_click("coach-open", cx)?;
        self.frame("orb-solid", cx).await?;
        self.orb_click("orb-pick", cx)?;
        self.key("escape", cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.orb_click("coach-open", cx)?;
        self.orb_click("orb-index", cx)?;
        self.frame("orb-catalog", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_some())?,
            "operation index did not open"
        );
        Ok(())
    }
}
