//! Interruption and resume checks in an isolated project. Simulate the
//! window's close request without ever approving an application exit.
use super::*;

impl Host {
    fn practice_confirmation(&self, cx: &mut AsyncApp) -> Result<()> {
        let card = self.visible_target("coach-panel", 0, cx)?;
        self.visible_target("coach-open", 0, cx)?;
        for index in 0..2 {
            let button = self.visible_target("dialog-actions", index, cx)?;
            ensure!(
                !card.intersects(&button),
                "assistant obscured a confirmation action: {card:?}, {button:?}"
            );
        }
        ensure!(
            self.update(cx, |s, _, cx| {
                let probes = &cx.global::<capture::Preview>().rects;
                !s.practice_locked()
                    && s.confirm.active()
                    && !probes.contains_key("practice-hit")
                    && !probes.contains_key("practice-exit")
            })?,
            "exercise overlay intercepted the system confirmation"
        );
        Ok(())
    }

    pub(super) async fn check_mapping_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        let state =
            |s: &Studio, cx: &App| s.editor.as_ref().and_then(|e| e.exercise_text("body", cx));
        let before = self
            .update(cx, |s, _, cx| state(s, cx))?
            .context("no body field")?;
        for escape in [true, false] {
            ensure!(
                self.update(cx, |s, w, cx| !s.request_close(w, cx))?,
                "unsaved mapping would have closed the application"
            );
            self.frame("coach-mapping-close-request", cx).await?;
            self.practice_confirmation(cx)?;
            if escape {
                self.key("escape", cx)?;
            } else {
                capture::checked_click(self.h, "dialog-actions", 0, (16., 14.), cx)?;
            }
            self.coach_step(2, cx).await?;
            ensure!(
                self.update(cx, |s, _, cx| s.practice_locked()
                    && !s.confirm.active()
                    && state(s, cx).as_ref() == Some(&before))?,
                "cancelling close discarded the active mapping"
            );
            self.visible_target("practice-hit", 0, cx)?;
        }
        // Remove the unimported source while the daily UI is available.
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| !s.practice_locked()
                && state(s, cx).as_ref() == Some(&before))?,
            "exiting the guide must leave the ordinary draft open"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "back-corpus", 0, (16., 14.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active && s.ws.corpus.is_empty())?,
            "discarding the preview committed documents"
        );
        self.resume_tool_practice(1, cx).await?;
        self.practice_step(1, cx).await?;
        self.coach_step(2, cx).await
    }

    pub(super) async fn check_phrase_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_card_button("practice-exit", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.send(
                Op::EditTable,
                json!({
                    "kind":"phrase_lexicon","operation":"append","table_id":s.dict.table,
                    "entries":[{"source":"轨道交通","target":"轨交","enabled":true}]
                }),
                w,
                cx,
            )
        })?;
        self.ready(cx).await?;
        let conflict = self.update(cx, |s, _, _| s.dict.loaded["entries"][0].clone())?;
        ensure!(
            conflict["target"] == "轨交" && conflict["enabled"] == true,
            "missing conflicting source"
        );
        self.resume_tool_practice(5, cx).await?;
        self.frame("coach-conflicting-phrase", cx).await?;
        for _ in 0..2 {
            self.key("enter", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, cx| s.practice_locked()
                    && s.editor.is_none()
                    && s.practice_caption()
                        .is_some_and(|text| text.contains("别的词"))
                    && !cx
                        .global::<capture::Preview>()
                        .rects
                        .contains_key("practice-hit")
                    && rows(&s.dict.loaded["entries"])
                        == std::slice::from_ref(&conflict))?,
                "the exercise tried to append a duplicate phrase"
            );
        }
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            let mut entry = conflict.clone();
            entry["target"] = Value::Null;
            entry["enabled"] = false.into();
            s.send(
                Op::EditTable,
                json!({"kind":"phrase_lexicon","operation":"update",
                "table_id":s.dict.table,"entry_id":entry["id"],"entries":[entry]}),
                w,
                cx,
            );
        })?;
        self.ready(cx).await?;
        self.resume_tool_practice(5, cx).await?;
        self.frame("coach-disabled-phrase", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .practice_caption()
                .is_some_and(|text| text.contains("重新启用"))
                && s.dict.loaded["entries"][0]["id"] == conflict["id"])?,
            "the existing disabled phrase should be offered for reuse"
        );
        Ok(())
    }

    pub(super) async fn check_completed_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        // Recreate the book from persisted preferences against an empty
        // draft, as after later user edits. No graph mutation is submitted.
        self.update(cx, |s, w, cx| -> Result<()> {
            s.coach_resume(w, cx);
            let persisted = serde_json::to_value(s.prefs.lessons.get(s.pid()))?;
            ensure!(
                persisted["tracks"][0]["closed"] == true,
                "review reopened a finished lesson"
            );
            let saved = s.graph.draft.clone();
            s.graph.draft.nodes.clear();
            s.graph.draft.edges.clear();
            s.coach_install(Op::LoadWorkspace, true, cx);
            s.graph.draft = saved;
            ensure!(
                s.coach.completed() && !s.practice_locked() && !s.coach.visible(),
                "a completed lesson locked an edited project after reopening"
            );
            s.coach_resume(w, cx);
            Ok(())
        })??;
        self.coach_step(19, cx).await
    }

    pub(super) async fn check_partial_graph_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        self.coach_card_button("practice-exit", cx)?;
        self.ready(cx).await?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.practice_locked()
                && s.graph.draft.nodes.len() == 1)?,
            "undo after leaving the lesson did not remove exactly one source"
        );
        self.resume_tool_practice(6, cx).await?;
        self.practice_step(6, cx).await?;
        self.coach_step(7, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.nodes.len() == 2)?,
            "resuming the missing source duplicated nodes"
        );
        Ok(())
    }

    pub(super) async fn check_upgrade_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, _, _| -> Result<()> {
            let mut prefs = serde_json::to_value(&s.prefs)?;
            prefs["pending_upgrade"] = true.into();
            s.prefs = serde_json::from_value(prefs)?;
            Ok(())
        })??;
        for cancel in [true, false] {
            self.practice_press(cx).await?;
            self.frame("coach-run-upgrade-confirm", cx).await?;
            self.practice_confirmation(cx)?;
            if cancel {
                self.key("escape", cx)?;
                self.coach_step(12, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.practice_locked()
                        && s.project().is_some_and(|p| p.run_history.is_empty()))?,
                    "cancelling the upgrade ran the workflow or left the lesson"
                );
            } else {
                capture::checked_click(self.h, "dialog-actions", 1, (16., 14.), cx)?;
                self.coach_step(13, cx).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn check_export_recovery(&self, cx: &mut AsyncApp) -> Result<()> {
        let receipt = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("missing export receipt")?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some() && !s.practice_locked())?,
            "exit should leave the receipt open"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-resume", cx)?;
        self.frame("coach-resume-after-export", cx).await?;
        self.coach_step(19, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref() == Some(&receipt)
                && s.editor.is_none())?,
            "resuming an exported lesson wrote another set of files"
        );
        Ok(())
    }
}
