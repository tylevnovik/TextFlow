//! Follow normal finder, grid, evidence and export controls. The expected row
//! comes from the fixture data, independently of the guide's row resolution.
use super::*;

fn sample(lesson: Lesson, document: bool, row: &Value) -> bool {
    match lesson {
        Lesson::Transport => row["term"] == "轨道交通" && row["tf"] == 17 && row["df"] == 13,
        Lesson::Patents => {
            let pair = [field(row, "term_a"), field(row, "term_b")];
            pair.contains(&"电池") && pair.contains(&"液冷板") && row["cooccurrence_count"] == 24
        }
        Lesson::Institutions if document => {
            row["scope"] == "doc"
                && row["doc_id"] == "R01"
                && row["keyword"] == "雨水花园"
                && row["rank"] == 7
        }
        Lesson::Institutions => {
            row["keyword"] == "雨水花园"
                && row["institution"] == "清源生态研究院"
                && row["year"] == 2022
                && row["cooccurrence_count"] == 1
        }
    }
}

impl Walk<'_> {
    pub(super) async fn results(&mut self, cx: &mut AsyncApp) -> Result<()> {
        match self.step {
            13 => self.result_row(false, cx).await,
            14 => self.evidence(cx).await,
            17 => self.comparison(cx).await,
            18 => self.export(cx).await,
            _ => unreachable!(),
        }
    }

    async fn result_row(&mut self, document: bool, cx: &mut AsyncApp) -> Result<()> {
        let key = match self.lesson {
            Lesson::Transport => "frequency_table",
            Lesson::Patents => "cooccurrence_table",
            Lesson::Institutions if document => "keyword_result",
            Lesson::Institutions => "institution_keyword_cooccurrence",
        };
        if self.host.update(cx, |s, _, _| s.page != Page::Results)? {
            self.press(Subject::Page(Page::Results), cx).await?;
        }
        let current = self.host.update(cx, |s, _, _| s.analysis.key.clone())?;
        if document {
            ensure!(
                current == "institution_keyword_cooccurrence",
                "premature switch to {current}"
            );
        }
        if current != key {
            self.press(control("find-all"), cx).await?;
            ensure!(
                self.host.update(cx, |s, _, cx| {
                    s.analysis.key == current
                        && s.find
                            .as_ref()
                            .is_some_and(|f| !f.in_orb() && f.input.read(cx).value().is_empty())
                        && s.practice_caption()
                            .is_some_and(|text| text.contains(crate::results::result_name(key)))
                })?,
                "expected the ordinary finder with an unfiltered {key} entry"
            );
            self.press(control(format!("find-result-{key}")), cx)
                .await?;
        }
        let index = self.host.update(cx, |s, _, cx| -> Result<_> {
            ensure!(
                s.page == Page::Results
                    && s.find.is_none()
                    && s.analysis.key == key
                    && s.analysis.quick.is_none()
                    && s.analysis.comparison.is_none()
                    && s.analysis.evidence.is_none()
                    && s.query.is_empty()
                    && s.search.read(cx).value().is_empty(),
                "expected unfiltered result table {key}"
            );
            let index = (0..s.record_count())
                .find(|&i| {
                    s.record(i)
                        .is_some_and(|v| sample(self.lesson, document, &v))
                })
                .with_context(|| format!("fixture not found in {key}"))?;
            let caption = s.practice_caption().context("missing row instructions")?;
            let extra = match self.lesson {
                Lesson::Transport => "文档频次",
                Lesson::Patents => "电池",
                Lesson::Institutions if document => "R01",
                Lesson::Institutions => "清源生态研究院",
            };
            ensure!(
                s.grid.items.position(index).is_some()
                    && caption.contains(extra)
                    && caption.contains(self.lesson.dictionary().1),
                "wrong row prompt for {key}[{index}]: {caption}"
            );
            Ok(index)
        })??;
        let id = format!("result-row-{index}");
        let live = self.host.visible_target(&id, 0, cx)?;
        let hit = self.host.visible_target("practice-hit", 0, cx)?;
        ensure!(
            live.contains(&hit.center()),
            "highlight {hit:?} misses {id} at {live:?}"
        );
        self.press(control(id), cx).await?;
        self.host.update(cx, |s, _, _| -> Result<()> {
            let caption = s
                .practice_caption()
                .context("missing explanation after selecting row")?;
            let explained = match self.lesson {
                Lesson::Transport => caption.contains("17 次") && caption.contains("13 篇"),
                Lesson::Patents => caption.contains("电池") && caption.contains("24 个窗口"),
                Lesson::Institutions if document => {
                    caption.contains("R01") && caption.contains("查语境")
                }
                Lesson::Institutions => {
                    caption.contains("清源生态研究院")
                        && caption.contains("2022")
                        && caption.contains("1 篇")
                }
            };
            ensure!(
                s.analysis.key == key
                    && s.grid.items.selected == Some(index)
                    && s.selected()
                        .is_some_and(|v| sample(self.lesson, document, &v))
                    && explained
                    && caption.contains(self.lesson.dictionary().1),
                "wrong selection or explanation for {key}[{index}]: {caption}"
            );
            Ok(())
        })?
    }

    async fn evidence(&mut self, cx: &mut AsyncApp) -> Result<()> {
        if self.lesson == Lesson::Institutions {
            self.result_row(true, cx).await?;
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
        ensure!(
            self.target(cx)? == control("form-commit"),
            "comparison receipt must be read before leaving history"
        );
        self.host.update(cx, |s, _, _| -> Result<()> {
            let e = s.editor.as_ref().context("missing comparison receipt")?;
            let runs = &s
                .project()
                .context("missing project after comparison")?
                .run_history;
            ensure!(runs.len() == 2, "comparison triggered another run");
            let ids = format!(
                "{}\n{}",
                field(&runs[0], "run_id"),
                field(&runs[1], "run_id")
            );
            ensure!(
                e.form.title == "运行对比"
                    && e.form
                        .fields
                        .iter()
                        .any(|f| f.label == "运行编号 · 基准 → 对照" && f.value == ids)
                    && e.form
                        .fields
                        .iter()
                        .any(|f| f.label == "产物记录数" && f.value.contains(" → "))
                    && e.form.fields.iter().all(|f| f.label != "这次改动的影响"),
                "expected the ordinary comparison receipt for {ids}"
            );
            Ok(())
        })??;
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
        const FLAGS: [(&str, &str); 5] = [
            ("xlsx", "XLSX"),
            ("csv", "CSV"),
            ("png", "PNG"),
            ("html", "HTML"),
            ("from_snapshot", "从已保存的数据表重新生成"),
        ];
        // All three workflows produce CSV only. The ordinary form also offers
        // Excel by default. Every further check must require a separate click.
        let host = self.host;
        let verify = |checked: usize, cx: &mut AsyncApp| {
            host.update(cx, |s, _, _| -> Result<()> {
                let e = s.editor.as_ref().context("missing export form")?;
                ensure!(
                    e.form.title == "导出本次运行"
                        && e.form.confirm == "开始导出"
                        && e.form
                            .fields
                            .iter()
                            .any(|i| i.key == "scope" && i.value == "include")
                        && e.form
                            .fields
                            .iter()
                            .any(|i| i.label == "将包含和排除的表" && i.value.contains("行"))
                        && s.export.is_none(),
                    "missing ordinary export form or files were generated prematurely"
                );
                for (i, (key, label)) in FLAGS.into_iter().enumerate() {
                    let item = e
                        .form
                        .fields
                        .iter()
                        .find(|item| item.key == key)
                        .context("missing export choice")?;
                    ensure!(
                        item.key == key
                            && item.label.contains(label)
                            && matches!(item.kind, Kind::Flag)
                            && item.value == if i < checked { "true" } else { "false" },
                        "expected exactly {checked} checked options, got {key} = {}",
                        item.value
                    );
                }
                Ok(())
            })?
        };
        verify(2, cx)?;
        if self.lesson == Lesson::Transport {
            // XLSX is not the highlighted action. Neither an unrelated click
            // nor the submit shortcut may skip the three ordinary toggles.
            capture::checked_click(self.host.h, "form-switch-xlsx", 0, (12., 12.), cx)?;
            self.host.key("ctrl-enter", cx)?;
            self.host.ready(cx).await?;
            verify(2, cx)?;
        }
        for (i, (key, label)) in FLAGS.into_iter().enumerate().skip(2) {
            ensure!(
                self.host.update(cx, |s, _, _| s
                    .practice_caption()
                    .is_some_and(|text| text.contains("勾选") && text.contains(label)))?,
                "missing checkbox instruction for {key}"
            );
            self.press(control(format!("form-switch-{key}")), cx)
                .await?;
            verify(i + 1, cx)?;
        }
        self.commit(cx).await?;
        ensure!(
            self.target(cx)? == control("form-x"),
            "the receipt must close without launching Explorer"
        );
        self.host.update(cx, |s, _, _| -> Result<()> {
            let e = s.editor.as_ref().context("missing export receipt")?;
            let export = s.export.as_ref().context("no completed export")?;
            let runs = &s.project().context("missing exported project")?.run_history;
            let files = rows(&export["files"]);
            ensure!(
                runs.len() == 2
                    && export["run_id"] == runs[1]["run_id"]
                    && export["from_snapshot"] == true
                    && rows(&export["missing_formats"]).is_empty()
                    && e.form.title == format!("导出完成 · {} 个文件", files.len())
                    && e.form.confirm == "打开文件夹",
                "the standard receipt must refer to the second run and offer its folder"
            );
            let note = |label: &str| {
                e.form
                    .fields
                    .iter()
                    .find(|f| f.label == label)
                    .map(|f| f.value.as_str())
            };
            ensure!(
                note("文件夹") == export["export_dir"].as_str(),
                "wrong export directory"
            );
            let names = note("已导出").context("missing list of exported files")?;
            for (format, _) in FLAGS.iter().take(4) {
                let file = files
                    .iter()
                    .find(|v| v["format"] == *format)
                    .with_context(|| format!("missing {format} file"))?;
                let path = std::path::Path::new(field(file, "path"));
                ensure!(
                    path.file_name()
                        .and_then(|v| v.to_str())
                        .is_some_and(|name| names.lines().any(|n| n == name))
                        && path.metadata()?.len() > 0,
                    "missing exported file on disk or receipt: {path:?}"
                );
            }
            Ok(())
        })?
    }
}
