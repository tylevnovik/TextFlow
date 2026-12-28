//! Audit the row and its explanation before acknowledging it. These fixtures
//! contain two independent counts, and a document-level keyword in lesson 3.
use super::*;

impl Walk<'_> {
    pub(super) async fn results(&mut self, cx: &mut AsyncApp) -> Result<()> {
        match self.step {
            13 => {
                self.press(control("result-picker"), cx).await?;
                self.host.update(cx, |s, _, _| -> Result<()> {
                    let row = s
                        .selected()
                        .context("no selected row on the lesson result table")?;
                    let caption = s.practice_caption().context("no explanation for the row")?;
                    let expected = match self.lesson {
                        Lesson::Transport => {
                            s.analysis.key == "frequency_table"
                                && row["term"] == "轨道交通"
                                && row["tf"] == 17
                                && row["df"] == 13
                                && caption.contains("17 次")
                                && caption.contains("13 篇")
                        }
                        Lesson::Patents => {
                            let pair = [field(&row, "term_a"), field(&row, "term_b")];
                            s.analysis.key == "cooccurrence_table"
                                && pair.contains(&"电池")
                                && pair.contains(&"液冷板")
                                && row["cooccurrence_count"] == 24
                                && caption.contains("电池")
                                && caption.contains("24 个窗口")
                        }
                        Lesson::Institutions => {
                            s.analysis.key == "institution_keyword_cooccurrence"
                                && row["keyword"] == "雨水花园"
                                && row["institution"] == "清源生态研究院"
                                && row["year"] == 2022
                                && row["cooccurrence_count"] == 1
                                && caption.contains("清源生态研究院")
                                && caption.contains("2022")
                        }
                    };
                    ensure!(
                        s.page == Page::Results
                            && expected
                            && caption.contains(self.lesson.dictionary().1),
                        "wrong result or explanation: {row:?}, {caption}"
                    );
                    Ok(())
                })??;
                self.press(Subject::Reading, cx).await
            }
            14 => self.evidence(cx).await,
            17 => self.comparison(cx).await,
            18 => self.export(cx).await,
            _ => unreachable!(),
        }
    }

    async fn evidence(&mut self, cx: &mut AsyncApp) -> Result<()> {
        if self.lesson == Lesson::Institutions {
            self.press(control("result-picker"), cx).await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.analysis.key == "keyword_result"
                        && s.selected().is_some_and(|r| r["scope"] == "doc"
                            && r["doc_id"] == "R01"
                            && r["keyword"] == "雨水花园"
                            && r["rank"] == 7))?,
                "the institution total did not resolve to R01's seventh-ranked keyword"
            );
        }
        self.press(control("read-evidence"), cx).await?;
        let caption = self
            .host
            .update(cx, |s, _, _| s.practice_caption())?
            .context("missing evidence caption")?;
        let correct = match self.lesson {
            Lesson::Transport => caption.contains("T01 命中 2 次"),
            Lesson::Patents => {
                caption.contains("P01 有 ") && caption.contains("个命中窗口，窗口宽度为 5 个词")
            }
            Lesson::Institutions => caption.contains("在 R01 中，这个词排第 7"),
        };
        ensure!(
            correct,
            "the prompt did not explain the evidence: {caption}"
        );
        // End normally changes the document. A guided example must keep
        // the learner on the highlighted document until the next target.
        if self.lesson != Lesson::Institutions {
            self.host.key("end", cx)?;
            self.host.ready(cx).await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.practice_caption().as_ref()
                        == Some(&caption)
                        && s.analysis
                            .evidence
                            .as_ref()
                            .is_some_and(|e| e.doc == 0 && e.data.documents.len() > 1))?,
                "End navigated away from the example document during the locked step"
            );
        }
        Ok(())
    }

    async fn comparison(&mut self, cx: &mut AsyncApp) -> Result<()> {
        self.press(Subject::Page(Page::History), cx).await?;
        self.press(control("compare"), cx).await?;
        self.host.update(cx, |s, _, _| -> Result<()> {
            let e = s.editor.as_ref().context("missing comparison form")?;
            let runs = &s.project().context("missing project")?.run_history;
            ensure!(
                e.form.title == "对比两次运行" && runs.len() == 2,
                "expected the comparison of two runs"
            );
            for (i, key) in ["left_run_id", "right_run_id"].iter().enumerate() {
                let id = field(&runs[i], "run_id");
                ensure!(
                    !id.is_empty() && e.form.fields.iter().any(|f| f.key == *key && f.value == id),
                    "{key} did not identify run {}",
                    i + 1
                );
            }
            Ok(())
        })??;
        self.commit(cx).await?;
        let caption = self
            .host
            .update(cx, |s, _, _| s.practice_caption())?
            .context("missing comparison caption")?;
        ensure!(
            match self.lesson {
                Lesson::Transport => caption.contains("仍出现 17 次，覆盖 13 篇"),
                Lesson::Patents => caption.contains("从 24 次变为 8 次"),
                Lesson::Institutions =>
                    caption.contains("从 8 行变为 0 行") && caption.contains("R01 原排第 7"),
            },
            "wrong lesson comparison: {caption}"
        );
        Ok(())
    }

    async fn export(&mut self, cx: &mut AsyncApp) -> Result<()> {
        self.press(Subject::Page(Page::Results), cx).await?;
        self.press(control("export"), cx).await?;
        let verify = |cx: &mut AsyncApp| {
            self.host.update(cx, |s, _, _| -> Result<()> {
                let e = s.editor.as_ref().context("missing export form")?;
                ensure!(e.form.title == "导出本次运行", "unexpected export source");
                let flag = |key: &str| {
                    e.form
                        .fields
                        .iter()
                        .find(|f| f.key == key)
                        .map(|f| f.value.as_str())
                };
                for key in ["xlsx", "csv", "png", "html"] {
                    ensure!(flag(key) == Some("true"), "missing export option {key}");
                }
                ensure!(
                    flag("from_snapshot") == Some("true")
                        || (flag("from_snapshot").is_none()
                            && flag("include_audit") == Some("false")
                            && s.project()
                                .is_some_and(|p| rows(&p.results["report_files"]).is_empty())),
                    "the practice export should regenerate from the saved run"
                );
                Ok(())
            })?
        };
        verify(cx)?;
        if self.lesson == Lesson::Transport {
            // This is a real checkbox but it is not this step's lighted target.
            capture::checked_click(self.host.h, "form-switch-png", 0, (12., 12.), cx)?;
            self.host.ready(cx).await?;
            verify(cx)?;
        }
        self.commit(cx).await
    }
}
