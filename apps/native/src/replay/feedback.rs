//! A first project from a real CSV drop through a saved, manually wired run.
//! The fixture has an empty response, a duplicate and a quoted multiline field.
use super::*;

impl Host {
    pub(super) async fn feedback(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (724., 501.), cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "门店回访", cx)?;
        self.submit(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.ws.corpus.is_empty()
            && s.graph.draft.nodes.is_empty()
            && s.project().unwrap().run_history.is_empty())?);
        let file = self.output.join("feedback.csv");
        fs::write(&file, include_bytes!("../../../../fixtures/feedback.csv"))?;
        self.key("ctrl-3", cx)?;
        self.ready(cx).await?;
        // A user can ignore the welcome card and create a project directly.
        // Drop on the part of the corpus that the expanded card covers.
        self.frame("feedback-before-drag", cx).await?;
        let position = self.visible_target("coach-panel", 0, cx)?.center();
        capture::file_drop(
            self.h,
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![file].into()),
            },
            cx,
        )?;
        capture::file_drop(self.h, FileDropEvent::Pending { position }, cx)?;
        ensure!(
            self.visible_target("coach-panel", 0, cx).is_err()
                && self.visible_target("coach-open", 0, cx).is_err(),
            "the assistant still intercepted the file drop"
        );
        capture::save_frame(self.h, self.output.join("feedback-drag.png"), cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        self.frame("feedback-unmapped", cx).await?;
        self.assistant_clear(true, &[], cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.import.blocked_file() == Some(0)
                && !s
                    .pending_body_columns(s.import_suggestion().as_ref())
                    .is_empty())?,
            "a CSV without a recognized body should ask for a column"
        );
        capture::checked_click(self.h, "import-suggest", 0, (12., 9.), cx)?;
        self.frame("feedback-preview", cx).await?;
        ensure!(self.update(cx, |s, _, _| {
            s.pending_body_columns(s.import_suggestion().as_ref())
                .is_empty()
        })?);
        let plan = self.update(cx, |s, _, _| s.import.plan(0).clone())?;
        ensure!(
            plan["kept"] == 7 && plan["empty"] == 1 && plan["duplicate_text"] == 1,
            "wrong CSV preview: {plan}"
        );
        capture::checked_click(self.h, "confirm-import", 0, (12., 9.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.len() == 7
                && s.ws.corpus[0]["doc_id"] == "001"
                && s.ws.corpus[0]["institution"] == "城东"
                && s.ws.corpus[0]["year"] == 2024
                && s.ws.corpus[0]["extra_metadata"]["打分"] == "5"
                && s.ws.corpus[0]["raw_text"] == "充电速度很快，续航也不错！"
                && s.ws.corpus[6]["doc_id"] == "008"
                && s.ws.corpus[6]["raw_text"] == "退货,退款等了七天。\n不会回购。")?,
            "wrong corpus, metadata, body or quoted newline"
        );
        self.feedback_filter(cx).await?;
        self.frame("feedback-filter", cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        for exit in ["back", "sidebar", "shortcut", "draft"] {
            if exit == "sidebar" {
                capture::resize(self.h, (1280., 800.), cx).await?;
                self.ready(cx).await?;
            }
            self.click("quick", 0, cx)?;
            self.ready(cx).await?;
            if exit == "draft" {
                self.enter("min_term_frequency", "2", cx)?;
            }
            self.submit(cx).await?;
            if exit == "back" {
                self.frame("feedback-quick", cx).await?;
            }
            if exit != "draft" {
                self.feedback_toolbar(&["quick-keep-one"], cx)?;
            }
            self.feedback_frequency(true, cx)?;
            match exit {
                "back" => self.click("quick-actions", 0, cx)?,
                "sidebar" => self.click("destinations", 3, cx)?,
                "shortcut" => self.key("ctrl-3", cx)?,
                _ => {
                    self.click("quick-resume", 1, cx)?;
                    self.submit(cx).await?;
                    self.key("ctrl-k", cx)?;
                    self.frame("feedback-draft", cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                            .form
                            .fields
                            .iter()
                            .any(|f| f.value.contains("3 / 7 篇"))
                            && e.form
                                .fields
                                .iter()
                                .any(|f| f.label.contains("差异") && f.value.contains("1 → 2"))))?,
                        "missing scope or changed threshold"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                    self.key("ctrl-z", cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| !s.graph.dirty && s.graph.draft == original)?,
                        "conversion did not undo as one change"
                    );
                    break;
                }
            }
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Corpus
                    && s.query == "城东"
                    && s.grid.items.visible == [0, 2, 5]
                    && s.analysis.quick.is_none())?,
                "lost filter via {exit}"
            );
        }
        self.key("ctrl-3", cx)?;
        self.ready(cx).await?;
        self.feedback_filter(cx).await?;
        self.click("corpus-to-flow", 0, cx)?;
        self.submit(cx).await?;
        let source = self.update(cx, |s, _, _| s.graph.selected.clone())?;
        self.click("add-node", 0, cx)?;
        self.ready(cx).await?;
        self.library_pick("frequency_statistics", "feedback-library", cx)
            .await?;
        self.submit(cx).await?;
        let target = self.update(cx, |s, _, _| s.graph.selected.clone())?;
        self.key("l", cx)?;
        self.ready(cx).await?;
        self.key("home", cx)?;
        self.frame("feedback-pins", cx).await?;
        self.pin(&target, "in", 0, cx).await?;
        self.pin(&source, "out", 0, cx).await?;
        self.frame("feedback-tokenize", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some()
                && s.graph.draft.nodes.len() == 2
                && s.graph.draft.edges.is_empty())?,
            "tokenization needs explicit consent"
        );
        self.submit(cx).await?;
        ensure!(self.update(cx, |s, _, _| {
            s.graph.draft.nodes.len() == 3
                && s.graph.draft.edges.len() == 2
                && s.graph
                    .draft
                    .nodes
                    .iter()
                    .any(|n| n.node_type == "tokenize")
        })?);
        self.key("l", cx)?;
        self.ready(cx).await?;
        self.key("home", cx)?;
        self.frame("feedback-connected", cx).await?;
        self.key("f5", cx)?;
        self.frame("feedback-run", cx).await?;
        self.feedback_frequency(false, cx)?;
        self.feedback_actions(cx).await
    }

    fn feedback_toolbar(&self, extra: &[&'static str], cx: &mut AsyncApp) -> Result<()> {
        let orb = self.visible_target("coach-open", 0, cx)?;
        for id in [
            "quick-adjust",
            "quick-draft",
            "quick-details",
            "read-evidence",
            "columns",
            "row-details",
            "chart-switch",
        ]
        .into_iter()
        .chain(extra.iter().copied())
        {
            let b = self
                .update(cx, |s, _, _| s.orb_control_bounds(id))?
                .with_context(|| format!("missing quick action {id}"))?;
            ensure!(!orb.intersects(&b), "{id} {b:?} overlapped by {orb:?}");
        }
        Ok(())
    }

    // Use F2 and its confirmation, including the previously inaccessible
    // actions. Repeating an analysis must keep the original document set.
    async fn feedback_actions(&self, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-3", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.search.update(cx, |v, cx| v.set_value("", w, cx))
        })?;
        self.ready(cx).await?;
        self.click("quick", 0, cx)?;
        self.ready(cx).await?;
        self.enter("min_term_frequency", "1", cx)?;
        self.enter("preview_three", "true", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Results && s.editor.is_none())?,
            "trial opened a second window"
        );
        self.frame("feedback-trial", cx).await?;
        self.feedback_toolbar(&["quick-trace", "quick-all"], cx)?;
        self.do_task("查看试切过程", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title.contains("3 / 7 篇")))?,
            "trial guidance did not open the preview"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.do_task("试切后统计全部", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(
                |m| m["document_count"] == 7
                    && m["form_values"]["preview_three"] == false
                    && m["preparation"]["empty_documents"] == 1
            ))?,
            "did not return to the complete set after a trial"
        );
        self.do_task("用词长 1 重试", cx).await?;
        self.frame("feedback-singles", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(
                |m| m["document_count"] == 7 && m["preparation"]["empty_documents"] == 0
            ) && s
                .data()
                .iter()
                .any(|r| r["term"] == "贵" && r["df"] == 1))?,
            "retry did not recover the single-character review"
        );
        self.do_task("继续调整快速统计", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.key == "min_token_length" && f.value == "1")))?,
            "adjustment did not preserve the last successful retry"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.analysis.quick.is_some()
            && s.project().unwrap().run_history.len() == 1)?);
        Ok(())
    }

    async fn feedback_filter(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.search
                .update(cx, |input, cx| input.set_value("城东", w, cx))
        })?;
        self.ready(cx).await?;
        let ids = self.update(cx, |s, _, _| {
            s.grid
                .items
                .visible
                .iter()
                .map(|&i| s.ws.corpus[i]["doc_id"].clone())
                .collect::<Vec<_>>()
        })?;
        ensure!(ids == ["001", "003", "007"], "filtered IDs: {ids:?}");
        Ok(())
    }

    fn feedback_frequency(&self, quick: bool, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, _, _| {
            let project = s.project().context("missing project")?;
            if quick {
                let meta = s
                    .analysis
                    .quick
                    .as_ref()
                    .context("missing quick statistics")?;
                ensure!(
                    meta["doc_ids"] == json!(["001", "003", "007"])
                        && project.run_history.is_empty(),
                    "wrong temporary scope"
                );
            } else {
                ensure!(
                    s.analysis.quick.is_none()
                        && project.run_history.len() == 1
                        && project.latest().unwrap()["processed_document_count"] == 3,
                    "the formal run did not process three documents"
                );
            }
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == "frequency_table"
                    && s.data()
                        .iter()
                        .any(|r| r["term"] == "充电" && r["tf"] == 2 && r["df"] == 2),
                "unexpected result: {} {:?}",
                s.analysis.key,
                s.data()
            );
            Ok(())
        })?
    }
}
