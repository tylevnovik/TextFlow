//! Examine a word in the Consumer Rights Protection Law, then repeat
//! the analysis on a different file with the coach closed.
//! Only the bundled material and lesson controls live in the floating card.
use super::*;
use std::path::Path;

mod first_visit;
mod guidance;
mod independent;
mod reading;
mod source;

// Expected values from the shipped text, independent of the prompt generator.
const ARTICLE_COUNT: usize = 63;
const TERM: &str = "退货";
const HITS: usize = 13;
const MATCHES: [(&str, usize); 6] = [
    ("A24", 4),
    ("A25", 4),
    ("A54", 2),
    ("A48", 1),
    ("A52", 1),
    ("A56", 1),
];

impl Host {
    pub(super) async fn short_course(&self, notes: &Path, cx: &mut AsyncApp) -> Result<()> {
        let before = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        // Exercise the default behaviour too. A quiet lesson must be a
        // property of the lesson, independent of the user's tour preference.
        self.coach_card_button("orb-preferences", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "intro-mode", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("orb-back", cx)?;
        self.ready(cx).await?;
        let saved = preferences::load();
        ensure!(!saved.manual_introductions);

        self.coach_card_button("coach-home", cx)?;
        self.frame("compact-short-choices", cx).await?;
        self.manual_choices(cx).await?;
        capture::checked_click(self.h, "coach-courses", 1, (24., 16.), cx)?;
        self.frame("compact-manual-batteries", cx).await?;
        self.manual_choice(1, cx)?;
        self.coach_card_button("coach-choices", cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-short", cx)?;
        self.click_project_entry(cx).await?;
        self.read_case_pages("01-name", cx).await?;
        self.frame("compact-short-create", cx).await?;
        self.name_project("消费者权益保护法 · 退货", cx).await?;
        self.submit(cx).await?;
        self.read_case_pages("02-source", cx).await?;
        self.frame("compact-short-empty", cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| blank_project(s)
                && s.prefs.short_lessons.contains(&project)
                && s.ws.recent_projects.len() == before + 1
                && !s.import.active
                && !s.practice_visible()
                && !s.orb_touring())?,
            "short practice must start in its own blank project"
        );
        self.short_preview(cx).await?;
        self.short_frequency(cx).await?;
        self.short_evidence(cx).await?;
        // The alternative route ends early. Export and independent work
        // must still be available through the standard controls.
        self.coach_card_button("short-leave", cx)?;
        self.frame("compact-short-finished", cx).await?;
        self.coach_collapsed(cx)?;
        let prefs = preferences::load();
        ensure!(
            prefs.introductions == saved.introductions
                && !prefs.manual_introductions
                && !prefs.short_lessons.contains(&project)
                && self.update(cx, |s, _, _| s.pid() == project
                    && s.ws.corpus.len() == ARTICLE_COUNT
                    && s.analysis.evidence.as_ref().is_some_and(|view| view
                        .data
                        .documents
                        .get(view.doc)
                        .is_some_and(|d| d.id == "A25"))
                    && s.analysis.quick.is_some()
                    && s.project().is_some_and(|p| p.run_history.is_empty())
                    && s.graph.draft.nodes.is_empty()
                    && !s.prefs.short_lessons.contains(&project)
                    && !s.orb_touring())?,
            "finishing changed the workbench, committed a workflow or consumed another introduction"
        );
        self.short_handoff(&project, before + 1, cx).await?;
        self.repeat_without_coach(notes, cx).await
    }

    /// Check the live control and the drawn highlight, including in a layout
    /// where a button has become an icon. A text-only hint is insufficient.
    fn short_points_to(&self, id: &'static str, cx: &mut AsyncApp) -> Result<()> {
        self.intro_absent(&["short-do", "short-finish", "tour-next"], cx)?;
        self.visible_target("short-leave", 0, cx)?;
        self.short_highlight(id, cx)
    }

    fn short_highlight(&self, id: &str, cx: &mut AsyncApp) -> Result<()> {
        self.assistant_clear(true, &[("orb-highlight", 0)], cx)?;
        let highlight = self.visible_target("orb-highlight", 0, cx)?;
        let control = self.update(cx, |s, _, _| {
            s.orb_control_sample(|what| matches!(what,Subject::Control(key) if key.as_str()==id))
                .map(|(_, b)| b)
        })?;
        ensure!(
            control == Some(highlight),
            "short practice points at {highlight:?}, expected {id} at {control:?}"
        );
        Ok(())
    }

    // The in-page confirmation must be available immediately with no
    // duplicate toast blocking the article list.
    async fn confirm_articles(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "confirm-import", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.ws.corpus.len() == ARTICLE_COUNT
                && s.analysis.quick.is_none())?,
            "confirmation must only import the 63 articles"
        );
        ensure!(self.update(cx, |s, _, _| s.last_import.is_some())?);
        self.intro_absent(&["notice-parts"], cx)?;
        Ok(())
    }

    async fn short_preview(&self, cx: &mut AsyncApp) -> Result<()> {
        self.pick_articles(true, cx).await?;
        self.read_case_pages("03-preview", cx).await?;
        self.press_tour_target(Subject::Control("mapping".into()), cx)
            .await?;
        self.read_case_pages("03b-mapping", cx).await?;
        self.edit_body("text", cx).await?;
        self.submit(cx).await?;
        self.read_case_pages("03d-checked", cx).await?;
        self.frame("compact-short-preview", cx).await?;
        self.short_points_to("confirm-import", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.preview["samples"][0]["count"] == ARTICLE_COUNT
                && matches!(rows(&s.import.preview["samples"][0]["examples"]),
                    [first, _, third]
                        if first["mapped"]["doc_id"] == "A01"
                            && third["mapped"]["doc_id"] == "A03")
                && textflow_core::ingest::field_list(&s.import.template) == "text"
                && s.import.paths.len() == 1
                && s.import.paths[0].ends_with("consumer.csv")
                && s.ws.corpus.is_empty())?,
            "short practice did not stop for confirmation"
        );
        capture::checked_click(self.h, "back-corpus", 0, (12., 12.), cx)?;
        self.frame("compact-short-discard-preview", cx).await?;
        self.explanation_done("return to empty corpus", cx)?;
        ensure!(
            self.update(cx, |s, _, _| blank_project(s)
                && !s.import.active
                && s.import.paths.is_empty()
                && s.prefs.short_lessons.contains(s.pid()))?,
            "a discarded preview must leave no documents or staged file"
        );
        self.pick_articles(false, cx).await?;
        self.ready(cx).await?;
        self.press_tour_target(Subject::Control("mapping".into()), cx)
            .await?;
        self.edit_body("text", cx).await?;
        self.submit(cx).await?;
        self.ready(cx).await?;
        self.explanation_done("repeat preview", cx)?;
        self.short_points_to("confirm-import", cx)?;
        self.confirm_articles(cx).await?;
        self.read_case_pages("04-documents", cx).await?;
        self.frame("compact-short-corpus", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.ws.corpus.len() == ARTICLE_COUNT
                && (1..=ARTICLE_COUNT).all(|n| {
                    let id = format!("A{n:02}");
                    s.ws.corpus.iter().any(|article| {
                        article["doc_id"] == id
                            && !field(article, "title").is_empty()
                            && !field(article, "raw_text").is_empty()
                    })
                })
                && s.ws.corpus.iter().all(|article| {
                    let expected = MATCHES
                        .iter()
                        .find(|(id, _)| article["doc_id"] == *id)
                        .map_or(0, |(_, count)| *count);
                    field(article, "raw_text").matches(TERM).count() == expected
                })
                && s.project().is_some_and(|p| p.source_files.len() == 1)
                && s.analysis.quick.is_none())?,
            "confirmation imported the wrong material or also ran the analysis"
        );
        self.short_points_to("quick", cx)
    }

    async fn short_handoff(&self, source: &str, count: usize, cx: &mut AsyncApp) -> Result<()> {
        self.key("escape", cx)?;
        self.frame("compact-short-return", cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.frame("compact-short-temporary", cx).await?;
        self.intro_absent(
            &["coach-personal", "short-do", "short-finish", "tour-next"],
            cx,
        )?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;

        // Export from the original results toolbar while the coach is closed.
        capture::checked_click(self.h, "quick-actions", 1, (12., 12.), cx)?;
        self.frame("compact-short-export", cx).await?;
        self.submit(cx).await?;
        self.frame("compact-short-exported", cx).await?;
        let saved = self.check_short_export(source, cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "quick-actions", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        self.offer_own_project(source, count, saved, cx).await
    }

    fn check_short_export(
        &self,
        source: &str,
        cx: &mut AsyncApp,
    ) -> Result<(std::path::PathBuf, String)> {
        let export = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("missing temporary export")?;
        let file = Path::new(field(&export, "export_dir")).join("frequency_table.csv");
        let table = fs::read_to_string(&file)?;
        ensure!(
            rows(&export["files"]).len() == 1
                && table.lines().any(|line| line.starts_with("退货,13,6,"))
                && self.update(cx, |s, _, _| s.analysis.quick.is_some()
                    && s.pid() == source
                    && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "temporary export did not preserve the original count and document frequency"
        );
        Ok((file, table))
    }

    async fn offer_own_project(
        &self,
        source: &str,
        count: usize,
        (file, table): (std::path::PathBuf, String),
        cx: &mut AsyncApp,
    ) -> Result<()> {
        capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
        self.frame("compact-short-personal-entry", cx).await?;
        let visited = preferences::load().introductions;
        self.coach_card_button("coach-personal", cx)?;
        self.personal_project_entry(cx).await?;
        self.frame("compact-short-own-create", cx).await?;
        self.initial_project_name("我的资料", cx)?;
        self.key("escape", cx)?;
        self.frame("compact-short-own-cancelled", cx).await?;
        // Returning from this form must restore its original caller. Do
        // not dismiss a surprise tour here or mark the corpus page as read.
        let (touring, tour) =
            self.update(cx, |s, _, _| (s.orb_touring(), s.orb_tour_snapshot()))?;
        ensure!(
            !touring && tour.is_none() && preferences::load().introductions == visited,
            "cancelling the personal project triggered or consumed a page introduction: {tour:?}"
        );
        ensure!(
            self.update(cx, |s, _, _| s.pid() == source
                && s.page == Page::Corpus
                && s.ws.corpus.len() == ARTICLE_COUNT
                && s.analysis.quick.is_none()
                && !s.import.active
                && s.ws.recent_projects.len() == count
                && s.editor.is_none()
                && !s.coach.lesson()
                && s.can_use_my_files()
                && !s.prefs.lessons.contains_key(source))?,
            "cancelling the handoff must leave the sample open and the personal entry available"
        );
        self.coach_card_button("coach-personal", cx)?;
        self.personal_project_entry(cx).await?;
        self.frame("compact-short-own-retry", cx).await?;
        self.initial_project_name("我的资料", cx)?;
        self.submit(cx).await?;
        self.frame("compact-short-own-files", cx).await?;
        self.check_personal_start(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() != source
                && s.ws.recent_projects.len() == count + 1
                && s.ws.recent_projects.iter().any(|p| p.id == source
                    && p.document_count == ARTICLE_COUNT
                    && p.run_count == 0))?
                && fs::read_to_string(file)? == table,
            "the personal project changed the original articles or the exported results"
        );
        Ok(())
    }

    async fn repeat_without_coach(&self, path: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.coach_card_button("coach-hide", cx)?;
        capture::resize(self.h, DESKTOP, cx).await?;
        self.coach_collapsed(cx)?;
        self.drop_reading_notes(path, cx)?;
        self.frame("independent-notes-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.paths.len() == 1
                && s.import.paths[0] == path
                && notes::preview(&s.import.preview)
                && s.ws.corpus.is_empty())?,
            "personal preview reused the short lesson's material"
        );
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "confirm-import", 0, (12., 12.), cx)?;
        self.frame("independent-notes-corpus", cx).await?;
        self.coach_collapsed(cx)?;
        let imported = self.update(cx, |s, _, _| s.ws.clone())?;
        notes::check_import(&imported, path)?;
        ensure!(self.update(cx, |s, _, _| s.last_import.is_some())?);
        self.intro_absent(&["notice-parts"], cx)?;
        capture::checked_click(self.h, "quick", 0, (12., 12.), cx)?;
        self.frame("independent-notes-quick", cx).await?;
        self.coach_collapsed(cx)?;
        self.submit(cx).await?;
        self.frame("independent-notes-frequency", cx).await?;
        self.coach_collapsed(cx)?;
        let query = notes::TERM;
        ensure!(
            self.update(cx, |s, _, _| s
                .selected()
                .is_some_and(|r| notes::first_frequency(&r)))?,
            "the independent analysis should start on the first term of the selected notes"
        );
        self.unassisted_chart_navigation(cx).await?;
        self.key("ctrl-f", cx)?;
        self.frequency_query(query, cx).await?;
        self.frame("independent-notes-search", cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "result-selected-row", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        let row = self
            .update(cx, |s, _, _| s.selected().map(|r| r.into_owned()))?
            .context("no frequency row in the independent analysis")?;
        self.key("ctrl-e", cx)?;
        self.frame("independent-notes-evidence", cx).await?;
        self.coach_collapsed(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.key == "frequency_table"
                && s.query == query
                && row["term"] == query
                && row["term"] != TERM
                && s.analysis
                    .quick
                    .as_ref()
                    .is_some_and(|m| m["document_count"] == 18)
                && s.analysis.evidence.as_ref().is_some_and(|v| {
                    let data = &v.data;
                    data.run_id.is_none()
                        && row["term"] == data.target.term
                        && row["tf"] == data.occurrences
                        && row["df"] == data.documents.len()
                        && notes::evidence(data, &s.ws.corpus)
                })
                && s.graph.draft.nodes.is_empty()
                && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "independent concordance must match its own document selection and frequency counts"
        );
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.key("escape", cx)?;
        self.frame("independent-notes-return", cx).await?;
        self.coach_collapsed(cx)?;
        capture::checked_click(self.h, "quick-actions", 1, (12., 12.), cx)?;
        self.frame("independent-notes-export", cx).await?;
        self.coach_collapsed(cx)?;
        self.submit(cx).await?;
        self.frame("independent-notes-receipt", cx).await?;
        self.coach_collapsed(cx)?;
        self.check_independent_export(&project, query, 7, 4, cx)
    }
}
