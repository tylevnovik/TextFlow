//! Follow the results search and the reader in the actual workbench. No
//! row index, selection or evidence visit is written by the replay.
use super::*;

pub(super) fn unspoiled(hint: &str) -> bool {
    !["质量要求", "无需说明理由", "远程销售", "例外"]
        .iter()
        .any(|text| hint.contains(*text))
}

impl Host {
    pub(super) async fn short_frequency(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "quick", 0, (12., 12.), cx)?;
        self.read_case_pages("05-options", cx).await?;
        self.frame("compact-short-quick", cx).await?;
        self.assistant_clear(true, &[("form-switch-preview_three", 0)], cx)?;
        ensure!(self.update(cx, |s, _, _| s.short_current_target()
            == Some(Subject::Field("preview_three".into())))?);
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == "快速统计 · 63 篇")
                && s.short_instruction().contains("默认")
                && s.analysis.quick.is_none())?,
            "opening quick statistics bypassed the real form"
        );
        // Revisiting the scope does not require finishing the explanation
        // again. The live checkbox must work under the spotlight.
        self.coach_card_button("short-back", cx)?;
        self.frame("compact-short-review-options", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.short_reading_step() == Some((2, 2))
                && s.short_current_target()
                    == Some(Subject::Field("preview_three".into()))
                && s.editor.is_some()
                && s.analysis.quick.is_none())?
        );
        self.assistant_clear(true, &[("form-switch-preview_three", 0)], cx)?;
        capture::checked_click(self.h, "form-switch-preview_three", 0, (12., 12.), cx)?;
        self.frame("compact-short-trial-option", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.key == "preview_three" && f.value == "true"))
                && s.short_instruction().contains("统计全部")
                && s.analysis.quick.is_none())?,
            "the guide must distinguish the three-document trial from the full corpus"
        );
        self.key("escape", cx)?;
        self.frame("compact-short-quick-cancelled", cx).await?;
        self.short_points_to("quick", cx)?;
        capture::checked_click(self.h, "quick", 0, (12., 12.), cx)?;
        self.frame("compact-short-quick-direct", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.short_reading_step() == Some((2, 2))
                && s.short_current_target()
                    == Some(Subject::Field("preview_three".into()))
                && s.analysis.quick.is_none()
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "快速统计 · 63 篇"))?,
            "returning to an unfinished explanation must not submit the form"
        );
        self.assistant_clear(true, &[("form-submit", 0)], cx)?;
        self.submit(cx).await?;
        self.read_case_pages("06-search", cx).await?;
        self.frame("compact-short-unfiltered", cx).await?;
        let first = self.update(cx, |s, _, _| -> Result<String> {
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == "frequency_table"
                    && s.analysis
                        .quick
                        .as_ref()
                        .is_some_and(|m| m["document_count"] == ARTICLE_COUNT)
                    && s.query.is_empty()
                    && s.grid
                        .items
                        .visible
                        .get(39)
                        .is_some_and(|&i| s.cell(i, "term") == TERM),
                "the default table should still be unfiltered, with {TERM} in position 40"
            );
            let selected = s.selected().context("missing initial frequency row")?;
            let term = field(&selected, "term");
            ensure!(
                !term.is_empty() && term != TERM && !s.short_instruction().contains(term)
                    && s.short_instruction().contains(TERM) && !s.short_instruction().contains("158 次"),
                "do not select {TERM} automatically or distract the reader with an unrelated statistic"
            );
            Ok(term.to_owned())
        })??;
        self.short_points_to("grid-search", cx)?;
        // Neither the chart switch nor reading the next card should leave
        // the user needing an extra click before the arrow keys work.
        self.frame("compact-short-table-focused", cx).await?;
        ensure!(
            self.update(cx, |s, w, _| s.focus.is_focused(w)
                && s.selected().is_some_and(|row| row["term"] == first)
                && s.query.is_empty()
                && !s.showing_chart())?,
            "the table must retain keyboard focus and the selected term after reading the chart"
        );
        self.key("down", cx)?;
        self.frame("compact-short-other-word", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.selected
                == s.grid.items.visible.get(1).copied()
                && s.selected().is_some_and(|r| {
                    let term = field(&r, "term");
                    !term.is_empty()
                        && term != first
                        && term != TERM
                        && !s.short_instruction().contains(term)
                        && s.short_instruction().contains(TERM)
                }))?,
            "browsing another word must not change the search instruction"
        );
        self.short_points_to("grid-search", cx)?;
        capture::checked_click(self.h, "grid-search", 0, (12., 12.), cx)?;
        self.frequency_query("不存在的测试词", cx).await?;
        self.frame("compact-short-no-match", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.visible.is_empty()
                && s.selected().is_none()
                && s.short_instruction().contains(TERM))?,
            "an empty search should direct the reader back to the requested term"
        );
        self.short_points_to("grid-search", cx)?;
        self.frequency_query(TERM, cx).await?;
        self.read_case_pages("07-counts", cx).await?;
        self.frame("compact-short-frequency", cx).await?;
        self.short_points_to("read-evidence", cx)?;
        ensure!(
            self.update(cx, |s, _, _| {
                let hint = s.short_instruction();
                s.selected().is_some_and(|r| {
                    r["term"] == TERM
                        && r["tf"] == HITS
                        && r["df"] == MATCHES.len()
                        && r["retained_tokens"] == 2583
                        && r["documents_in_scope"] == ARTICLE_COUNT
                }) && [TERM, "13 次", "6 条", "Ctrl+E"]
                    .iter()
                    .all(|text| hint.contains(*text))
                    && unspoiled(&hint)
            })?,
            "the selected word must account for 13 occurrences in six of the 63 articles"
        );
        capture::resize(self.h, DESKTOP, cx).await?;
        self.frame("short-frequency", cx).await?;
        self.short_points_to("read-evidence", cx)
    }

    /// The caller must focus the actual results field by mouse or shortcut.
    pub(super) async fn frequency_query(&self, query: &str, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == "frequency_table"
                    && s.search.focus_handle(cx).is_focused(w),
                "the results search did not take keyboard focus"
            );
            Ok(())
        })??;
        self.type_value(query, cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| s.query == query
                && s.search.read(cx).value().as_str() == query)?,
            "the search field and the displayed frequency results disagree"
        );
        Ok(())
    }

    pub(super) async fn short_evidence(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "read-evidence", 0, (12., 12.), cx)?;
        self.read_case_pages("08-article-24", cx).await?;
        self.frame("short-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let hint = s.short_instruction();
                s.analysis.evidence.as_ref().is_some_and(|e| {
                    let d = &e.data;
                    d.target.term == TERM
                        && d.result_key == "frequency_table"
                        && d.run_id.is_none()
                        && d.occurrences == HITS
                        && d.documents.len() == MATCHES.len()
                        && d.documents.iter().zip(MATCHES).all(|(doc, (id, hits))| {
                            doc.id == id
                                && doc.positions.len() == hits
                                && s.ws.corpus.iter().any(|a| {
                                    a["doc_id"] == id
                                        && a["title"] == doc.title
                                        && a["raw_text"] == doc.original
                                })
                        })
                        && d.documents[0].original.contains("不符合质量要求")
                        && d.documents[1].original.contains("无需说明理由")
                        && e.doc == 0
                        && e.occurrence == 0
                }) && ["第二十四条", "查看全文", "Enter"]
                    .iter()
                    .all(|s| hint.contains(*s))
                    && unspoiled(&hint)
            })?,
            "the reader must match the original articles and invite comparison before explaining them"
        );
        self.intro_absent(&["short-do", "short-compare", "short-finish"], cx)?;
        self.short_points_to("evidence-full", cx)?;
        self.key("right", cx)?;
        self.frame("short-same-article", cx).await?;
        self.check_unfinished_article("A24", 1, cx)?;
        // A different article that also mentions the word does not satisfy
        // the comparison. Return to the first article without opening A25.
        self.key("end", cx)?;
        self.frame("short-other-article", cx).await?;
        self.check_unfinished_article("A56", 0, cx)?;
        self.key("home", cx)?;
        self.ready(cx).await?;
        self.check_unfinished_article("A24", 0, cx)?;
        self.full_article("A24", "short-full-article-24", cx)
            .await?;
        self.read_case_pages("09-next", cx).await?;
        ensure!(self.update(cx, |s, _, _| {
            ["第二十四条", "第二十五条", "↓"]
                .iter()
                .all(|text| s.short_instruction().contains(text))
        })?);

        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.analysis.evidence.is_none()
            && s.analysis.quick.is_some()
            && s.query == TERM
            && s.prefs.short_lessons.contains(s.pid()))?);
        self.key("ctrl-e", cx)?;
        self.frame("short-keyboard-without-coach", cx).await?;
        self.coach_collapsed(cx)?;
        capture::resize(self.h, SMALL, cx).await?;
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.frame("compact-short-evidence", cx).await?;
        self.check_unfinished_article("A24", 0, cx)?;
        self.short_points_to("evidence-doc-down", cx)?;
        self.press_tour_target(Subject::Control("evidence-doc-down".into()), cx)
            .await?;
        self.read_case_pages("10-article-25", cx).await?;
        self.frame("compact-short-article-25", cx).await?;
        self.check_unfinished_article("A25", 0, cx)?;
        self.intro_absent(&["short-compare"], cx)?;
        self.short_points_to("evidence-full", cx)?;
        self.full_article("A25", "compact-short-full-article-25", cx)
            .await?;
        self.read_case_pages("11-question", cx).await?;
        self.visible_target("short-compare", 0, cx)?;
        self.check_unfinished_article("A25", 0, cx)?;
        self.coach_card_button("short-compare", cx)?;
        self.read_case_pages("12-compare", cx).await?;
        self.frame("compact-short-compare", cx).await?;
        self.intro_absent(&["short-compare"], cx)?;
        self.intro_absent(&["short-finish"], cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.short_instruction().contains("返回结果")
                && s.analysis.evidence.as_ref().is_some_and(|e| e
                    .data
                    .documents
                    .get(e.doc)
                    .is_some_and(|d| d.id == "A25")))?,
            "the comparison must offer the next real action and leave the original open"
        );
        self.short_highlight("back-results", cx)?;
        // A reader can choose to keep the table before dismissing the case.
        // Going back must not lose the conclusion or initiate an export.
        self.press_tour_target(Subject::Control("back-results".into()), cx)
            .await?;
        self.frame("compact-short-keep-table", cx).await?;
        self.explanation_done("return to temporary statistics", cx)?;
        self.short_highlight("export-quick", cx)?;
        self.intro_absent(&["short-finish"], cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.is_some()
                && s.analysis.evidence.is_none()
                && s.editor.is_none()
                && s.query == TERM
                && s.selected().is_some_and(|row| row["term"] == TERM)
                && s.prefs.short_lessons.contains(s.pid()))?,
            "the export suggestion must leave the temporary results unchanged"
        );
        self.key("ctrl-e", cx)?;
        self.frame("compact-short-compare-reopened", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |e| e.data.documents.get(e.doc).is_some_and(|d| d.id == "A24")
            ))?,
            "the reopened concordance must start at article 24"
        );
        self.short_highlight("back-results", cx)?;
        let next = self
            .update(cx, |s, _, _| s.orb_control_bounds("evidence-doc-down"))?
            .context("missing compact article navigation")?;
        let panel = self.visible_target("coach-panel", 0, cx)?;
        let ball = self.visible_target("coach-open", 0, cx)?;
        ensure!(
            !next.intersects(&panel) && !next.intersects(&ball),
            "the comparison blocks the next article button {next:?}: {panel:?}/{ball:?}"
        );
        self.press_tour_target(Subject::Control("evidence-doc-down".into()), cx)
            .await?;
        self.frame("compact-short-compare-restored", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |e| e.data.documents.get(e.doc).is_some_and(|d| d.id == "A25")
            ))?,
            "clicking the next article after reopening the results must return to article 25"
        );
        self.explanation_done("return to the comparison", cx)?;
        self.short_highlight("back-results", cx)?;
        self.intro_absent(&["short-finish"], cx)?;
        Ok(())
    }

    fn check_unfinished_article(&self, id: &str, hit: usize, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |e| e.data.documents.get(e.doc).is_some_and(|d| d.id == id) && e.occurrence == hit
            ) && unspoiled(&s.short_instruction()))?,
            "viewing occurrence {hit} in {id} must not complete the comparison"
        );
        self.intro_absent(&["short-finish"], cx)
    }

    async fn full_article(&self, id: &str, frame: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("enter", cx)?;
        self.frame(frame, cx).await?;
        self.check_article_text(id, cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.analysis.evidence.as_ref().is_some_and(|e| e
                    .data
                    .documents
                    .get(e.doc)
                    .is_some_and(|d| d.id == id)))?,
            "closing the article changed the selected evidence"
        );
        Ok(())
    }

    pub(super) fn check_article_text(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|editor| {
                editor.form.title == "原始文档"
                    && s.ws.corpus.iter().any(|a| {
                        a["doc_id"] == id
                            && editor
                                .form
                                .fields
                                .iter()
                                .any(|f| f.label == "正文" && a["raw_text"] == f.value)
                    })
            }))?,
            "the ordinary full-text reader does not show the source text for {id}"
        );
        Ok(())
    }
}
