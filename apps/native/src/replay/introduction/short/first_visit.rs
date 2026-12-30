//! The uninterrupted first run, including the temporary result and its export.
//! The longer introduction replay exercises cancellation and alternate paths.
use super::*;

impl Host {
    pub(in crate::replay) async fn visit_frame(
        &self,
        name: &str,
        target: Option<&'static str>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        if let Some(movie) = &self.movie {
            self.ready(cx).await?;
            return movie.action(self, name, cx);
        }
        for (prefix, size) in [("", DESKTOP), ("compact-", SMALL)] {
            capture::resize(self.h, size, cx).await?;
            self.frame(&format!("{prefix}case-{name}"), cx).await?;
            if target == Some("evidence-doc-down") && size == DESKTOP {
                let light = self.visible_target("orb-highlight", 0, cx)?;
                let docs = self.update(cx, |s, _, _| {
                    s.orb_control_sample(|what| *what == Subject::Region("reading-docs"))
                })?;
                ensure!(
                    docs.is_some_and(|(_, b)| b == light),
                    "wide reader does not point at the original list"
                );
            } else if let Some(id) = target {
                self.short_points_to(id, cx)?;
            }
        }
        Ok(())
    }

    pub(in crate::replay) async fn first_visit_case(
        &self,
        original_count: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let mut visit = guidance::Visit::new(self);
        visit.frame("01-name", None, cx).await?;
        self.name_project("消费者权益保护法 · 退货", cx).await?;
        visit.frame("01b-confirm", None, cx).await?;
        self.guided_submit(cx)?;
        self.submit(cx).await?;
        visit.frame("02-source", None, cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(self.update(cx, |s, _, _| {
            blank_project(s)
                && s.prefs.short_lessons.contains(&project)
                && s.ws.recent_projects.len() == original_count + 1
        })?);
        self.pick_articles(true, cx).await?;
        visit.frame("03-preview", Some("mapping"), cx).await?;
        self.press_tour_target(Subject::Control("mapping".into()), cx)
            .await?;
        visit.frame("03b-mapping", None, cx).await?;
        self.edit_body("text", cx).await?;
        visit.frame("03c-update", None, cx).await?;
        self.submit(cx).await?;
        visit
            .frame("03d-checked", Some("confirm-import"), cx)
            .await?;
        ensure!(self.update(cx, |s, _, _| {
            s.ws.corpus.is_empty()
                && s.import.preview["samples"][0]["count"] == ARTICLE_COUNT
                && textflow_core::ingest::field_list(&s.import.template) == "text"
        })?);
        self.confirm_articles(cx).await?;
        visit.frame("04-documents", Some("quick"), cx).await?;
        ensure!(self.update(cx, |s, _, _| s.ws.corpus.len() == ARTICLE_COUNT
            && s.analysis.quick.is_none())?);
        capture::checked_click(self.h, "quick", 0, (12., 12.), cx)?;
        visit.frame("05-options", None, cx).await?;
        self.assistant_clear(true, &[("form-switch-preview_three", 0)], cx)?;
        ensure!(self.update(cx, |s, _, _| s.short_current_target()
            == Some(Subject::Field("preview_three".into())))?);
        capture::checked_click(self.h, "form-switch-preview_three", 0, (12., 12.), cx)?;
        visit.frame("05b-ready", None, cx).await?;
        self.guided_submit(cx)?;
        self.submit(cx).await?;
        visit.frame("05c-sample", Some("quick-trace"), cx).await?;
        let trial = self
            .update(cx, |s, _, _| {
                s.analysis
                    .quick
                    .as_ref()
                    .filter(|m| {
                        s.editor.is_none()
                            && s.page == Page::Results
                            && m["document_count"] == 3
                            && rows(&m["all_doc_ids"]).len() == ARTICLE_COUNT
                    })
                    .map(|m| m["stage_previews"].clone())
            })?
            .context("trial must stop on a three-document result, no implicit dialog")?;
        ensure!(
            rows(&trial).len() == 3
                && trial[0]["doc_id"] == "A01"
                && field(&trial[0], "raw_text").starts_with("为保护")
        );
        fs::write(
            self.output.join("trial.json"),
            serde_json::to_vec_pretty(&trial)?,
        )?;
        self.press_tour_target(crate::coach::Subject::Control("quick-trace".into()), cx)
            .await?;
        visit.frame("05d-trace", None, cx).await?;
        self.guided_submit(cx)?;
        self.submit(cx).await?;
        visit.frame("06-search", Some("grid-search"), cx).await?;
        capture::checked_click(self.h, "grid-search", 0, (12., 12.), cx)?;
        self.frequency_query(TERM, cx).await?;
        visit.frame("07-counts", Some("read-evidence"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.selected().is_some_and(|row| row["term"]
                == TERM
                && row["tf"] == HITS
                && row["df"] == MATCHES.len()
                && row["documents_in_scope"] == ARTICLE_COUNT))?
        );
        capture::checked_click(self.h, "read-evidence", 0, (12., 12.), cx)?;
        for (i, name, full) in [
            (0, "08-article-24", "09-full-24"),
            (1, "10-article-25", "11-full-25"),
        ] {
            if i == 1 {
                self.press_tour_target(Subject::Control("evidence-doc-down".into()), cx)
                    .await?;
            }
            visit.frame(name, Some("evidence-full"), cx).await?;
            self.intro_absent(&["short-compare", "short-finish"], cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                    |view| view.doc == i
                        && view.data.documents[i].id == MATCHES[i].0
                        && view.data.documents[i].positions.len() == MATCHES[i].1
                ))?
            );
            ensure!(
                self.update(cx, |s, w, _| s.focus.is_focused(w))?,
                "reader focus was lost while resizing article {}",
                MATCHES[i].0
            );
            if i == 0 {
                self.press_tour_target(Subject::Control("evidence-full".into()), cx)
                    .await?;
            } else {
                self.key("enter", cx)?;
            }
            visit.frame(full, None, cx).await?;
            self.intro_absent(&["coach-panel", "short-compare", "short-finish"], cx)?;
            self.visible_target("coach-open", 0, cx)?;
            self.visible_target("reader-position", 0, cx)?;
            self.check_article_text(MATCHES[i].0, cx)?;
            // At the smaller size the last lines can be below the fold.
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    let position = Bounds::new(Point::default(), w.viewport_size()).center();
                    capture::Pointer::Move.dispatch(position, w, cx);
                    w.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position,
                            delta: ScrollDelta::Pixels(point(px(0.), px(-520.))),
                            ..Default::default()
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                })
            })?;
            if let Some(movie) = &self.movie {
                movie.take(self, &format!("case-{full}-end"), 5200, cx)?;
            } else {
                self.frame(&format!("compact-case-{full}-end"), cx).await?;
            }
            self.key("escape", cx)?;
            self.ready(cx).await?;
            if i == 0 {
                visit
                    .frame("09-next", Some("evidence-doc-down"), cx)
                    .await?;
            } else {
                visit.frame("11-question", None, cx).await?;
                self.visible_target("short-compare", 0, cx)?;
            }
        }
        self.coach_card_button("short-compare", cx)?;
        visit.frame("12-compare", None, cx).await?;
        let back = self
            .update(cx, |s, _, _| s.orb_control_bounds("back-results"))?
            .context("missing return to results")?;
        ensure!(
            !self.visible_target("coach-panel", 0, cx)?.intersects(&back),
            "summary covers return to results"
        );
        self.intro_absent(&["short-finish"], cx)?;
        self.press_tour_target(Subject::Control("back-results".into()), cx)
            .await?;
        visit.frame("13-return", Some("export-quick"), cx).await?;
        self.press_tour_target(Subject::Control("export-quick".into()), cx)
            .await?;
        visit.frame("14-export", None, cx).await?;
        self.guided_submit(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.visible.len() == 1
                && s.editor.as_ref().is_some_and(|e| e
                    .form
                    .detail
                    .contains("导出当前表全部 629 行")))?,
            "filtered table must explain that the whole table will be exported"
        );
        let before_export = self.update(cx, |s, _, _| s.export.clone())?;
        self.key("escape", cx)?;
        visit
            .frame("14b-cancelled", Some("export-quick"), cx)
            .await?;
        ensure!(self.update(cx, |s, _, _| s.export == before_export
            && s.editor.is_none()
            && s.query == TERM)?);
        self.press_tour_target(Subject::Control("export-quick".into()), cx)
            .await?;
        visit.frame("14c-reopened", None, cx).await?;
        self.guided_submit(cx)?;
        self.submit(cx).await?;
        visit.frame("15-saved", Some("form-cancel"), cx).await?;
        let (file, table) = self.check_short_export(&project, cx)?;
        ensure!(
            table.lines().count() == 630
                && self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields[0]
                    .value
                    .contains("已导出整表")))?
        );
        self.press_tour_target(Subject::Control("form-cancel".into()), cx)
            .await?;
        visit.frame("16-next-project", None, cx).await?;
        ensure!(self.update(cx, |s, _, _| s.editor.is_none()
            && s.query == TERM
            && s.short_instruction().contains("Ctrl+N"))?);
        self.coach_card_button("short-finish", cx)?;
        visit.frame("17-finished", None, cx).await?;
        self.coach_collapsed(cx)?;
        let saved = preferences::load();
        ensure!(
            saved.welcome_seen
                && saved.introductions.is_empty()
                && !saved.short_lessons.contains(&project)
        );
        self.fresh_transit_project(&project, &file, &table, cx)
            .await
    }
}
