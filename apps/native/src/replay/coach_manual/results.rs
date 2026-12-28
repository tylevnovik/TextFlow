//! Look up the exercise examples through the same table picker and grid as a reader.
use super::*;

impl Host {
    pub(super) async fn manual_term(&self, lesson: Lesson, cx: &mut AsyncApp) -> Result<()> {
        self.manual_page(7, Page::Results, cx).await?;
        match lesson {
            Lesson::Transport => {
                self.manual_row(
                    "轨道交通",
                    |r| r["term"] == "轨道交通" && r["tf"] == 17 && r["df"] == 13,
                    cx,
                )
                .await
            }
            Lesson::Patents => {
                self.manual_table(lesson, "cooccurrence_table", cx).await?;
                self.manual_row(
                    "电池 × 液冷板",
                    |r| {
                        let pair = [field(r, "term_a"), field(r, "term_b")];
                        pair.contains(&"电池")
                            && pair.contains(&"液冷板")
                            && r["cooccurrence_count"] == 24
                    },
                    cx,
                )
                .await
            }
            Lesson::Institutions => {
                self.manual_table(lesson, "institution_keyword_cooccurrence", cx)
                    .await?;
                self.manual_row(
                    "清源生态研究院 2022 年",
                    |r| {
                        r["keyword"] == "雨水花园"
                            && r["institution"] == "清源生态研究院"
                            && r["year"] == 2022
                            && r["cooccurrence_count"] == 1
                    },
                    cx,
                )
                .await
            }
        }
    }

    async fn manual_table(&self, lesson: Lesson, key: &str, cx: &mut AsyncApp) -> Result<()> {
        let index = self
            .update(cx, |s, _, _| {
                s.result_choices().iter().position(|&k| k == key)
            })?
            .with_context(|| format!("the result picker did not offer {key}"))?;
        let frame = lesson.frame(&format!("pick-{key}"));
        self.manual_popup("result-picker", index, Some(&frame), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.key == key && s.query.is_empty())?,
            "the result picker did not open a fresh {key} table"
        );
        if lesson == Lesson::Institutions {
            // Fill the focused text control, leaving filtering to the normal observer.
            // A click back into the filtered grid preserves the search, unlike Esc.
            let word = if key == "keyword_result" {
                "R01"
            } else {
                "雨水花园"
            };
            self.key("ctrl-f", cx)?;
            self.update(cx, |s, w, cx| -> Result<()> {
                ensure!(
                    s.search.focus_handle(cx).is_focused(w),
                    "Ctrl+F did not focus the table search"
                );
                s.search
                    .update(cx, |input, cx| input.set_value(word, w, cx));
                Ok(())
            })??;
            self.frame(&lesson.frame(&format!("search-{key}")), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s.query == word
                    && !s.grid.items.visible.is_empty()
                    && s.grid.items.visible.len() < s.record_count()
                    && (word != "R01"
                        || s.grid.items.visible.iter().all(|&i| s.cell(i, "doc_id")
                            == "R01"
                            && s.cell(i, "scope") == "doc")))?,
                "searching for {word} did not narrow {key}"
            );
            capture::checked_click(self.h, "result-first-row", 0, (24., 16.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.query == word
                    && s.grid.items.selected == s.grid.items.visible.first().copied())?,
                "clicking the first filtered row lost the search in {key}"
            );
        }
        Ok(())
    }

    async fn manual_row(
        &self,
        label: &str,
        matches: impl Fn(&Value) -> bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let position = self
            .update(cx, |s, _, _| {
                s.grid
                    .items
                    .visible
                    .iter()
                    .position(|&i| s.record(i).is_some_and(|r| matches(&r)))
            })?
            .with_context(|| format!("missing visible example for {label}"))?;
        self.key("home", cx)?;
        for _ in 0..position {
            self.key("down", cx)?;
        }
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.selected().is_some_and(|r| matches(&r)))?,
            "keyboard navigation did not select {label}"
        );
        Ok(())
    }

    pub(super) async fn manual_evidence(&self, lesson: Lesson, cx: &mut AsyncApp) -> Result<()> {
        if lesson == Lesson::Institutions {
            // The institution total itself has no document. Look up the source
            // on the separate keyword table, avoiding its project-level row.
            self.manual_table(lesson, "keyword_result", cx).await?;
            self.manual_row(
                "雨水花园 · R01",
                |r| {
                    r["scope"] == "doc"
                        && r["doc_id"] == "R01"
                        && r["keyword"] == "雨水花园"
                        && r["rank"] == 7
                },
                cx,
            )
            .await?;
            self.frame(&lesson.frame("document-r01"), cx).await?;
        }
        self.key("ctrl-e", cx)?;
        self.ready(cx).await?;
        self.follow_visit(cx).await?;
        let first = self.update(cx, |s, _, _| s.coach_instruction())?;
        match lesson {
            Lesson::Transport => ensure!(
                first.contains("T01 命中 2 次"),
                "missing initial document note: {first}"
            ),
            Lesson::Patents => ensure!(
                first.contains("P01 有 ") && first.contains("个命中窗口，窗口宽度为 5 个词"),
                "missing patent evidence: {first}"
            ),
            Lesson::Institutions => {
                ensure!(
                    first.contains("在 R01 中，这个词排第 7"),
                    "missing R01 rank: {first}"
                );
                return Ok(());
            }
        }
        self.key("end", cx)?;
        self.frame(&lesson.frame("last-evidence"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |reader| {
                    let doc = &reader.data.documents[reader.doc];
                    let note = s.coach_instruction();
                    let hits = doc.positions.len();
                    let expected = if lesson == Lesson::Transport {
                        format!("{} 命中 {hits} 次", doc.id)
                    } else {
                        format!("{} 有 {hits} 个命中窗口", doc.id)
                    };
                    reader.doc + 1 == reader.data.documents.len()
                        && first != note
                        && note.contains(&expected)
                }
            ))?,
            "the lesson note did not follow the new document"
        );
        self.key("home", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach_instruction() == first)?,
            "Home did not return to the first matching document"
        );
        Ok(())
    }
}
