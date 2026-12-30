//! Follow normal finder, grid, evidence and export controls. The expected row
//! comes from the fixture data, independently of the guide's row resolution.
use super::*;

fn adjacent_pair(row: &Value) -> bool {
    row["term_a"] == "动力电池"
        && row["term_b"] == "综合利用"
        && row["cooccurrence_count"] == 6
        && row["document_support"] == 3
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
        let course = self.lesson.practice();
        let key = if document {
            "keyword_result"
        } else {
            course.table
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
                .find(|&i| s.record(i).is_some_and(|v| course.sample(document, &v)))
                .with_context(|| format!("fixture not found in {key}"))?;
            let caption = s.practice_caption().context("missing row instructions")?;
            let extra = match self.lesson {
                Lesson::Transport => "文档频次",
                Lesson::Batteries => "动力电池",
                Lesson::Institutions if document => "R01",
                Lesson::Institutions => course.institution,
            };
            ensure!(
                s.grid.items.position(index).is_some()
                    && caption.contains(extra)
                    && caption.contains(course.phrase),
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
                Lesson::Transport => caption.contains("21 次") && caption.contains("10 条"),
                Lesson::Batteries => {
                    caption.contains("动力电池")
                        && caption.contains("98 个窗口")
                        && caption.contains("18 条")
                }
                Lesson::Institutions if document => {
                    caption.contains("R01") && caption.contains("查语境")
                }
                Lesson::Institutions => {
                    caption.contains("2023 年杭州市人民政府有 2 条")
                        && caption.contains("杭州市人民政府 2 条")
                        && caption.contains("遂宁市人民代表大会常务委员会 3 条")
                        && caption.contains("平凉市人民代表大会常务委员会 4 条")
                }
            };
            ensure!(
                s.analysis.key == key
                    && s.grid.items.selected == Some(index)
                    && s.selected().is_some_and(|v| course.sample(document, &v))
                    && explained
                    && caption.contains(course.phrase),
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
            Lesson::Transport => {
                caption.contains("T08 命中 4 次") && caption.contains("标题有 1 处，条文有 3 处")
            }
            Lesson::Batteries => {
                caption.contains("P01 有 15 个命中窗口，宽度为 5 个词")
                    && caption.contains("第 1 处，隔着「回收」")
            }
            Lesson::Institutions => caption.contains("在 R01 中，这个词排第 1"),
        };
        ensure!(
            correct,
            "the prompt did not explain the evidence: {caption}"
        );
        // Ordinary reader keys stay active. The explanation must follow the
        // document actually shown, including a detour outside the examples.
        if self.lesson != Lesson::Institutions {
            self.host.key("down", cx)?;
            self.host.ready(cx).await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                        |e| {
                            let doc = &e.data.documents[e.doc];
                            let (id, text, hits) = match self.lesson {
                                Lesson::Transport => ("T02", "运营信息统计分析制度", 3),
                                Lesson::Batteries => {
                                    ("P12", "未依法办理废旧动力电池综合利用建设项目", 11)
                                }
                                Lesson::Institutions => unreachable!(),
                            };
                            e.doc == 1
                                && e.occurrence == 0
                                && doc.id == id
                                && doc.original.contains(text)
                                && doc.positions.len() == hits
                                && s.practice_caption().is_some_and(|cue| cue.contains(id))
                        }
                    ))?,
                "Down did not follow the second article and its own hit count"
            );
            self.host.key("end", cx)?;
            self.host.ready(cx).await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                        |e| {
                            e.doc > 0
                                && e.doc + 1 == e.data.documents.len()
                                && e.data.documents[e.doc].id
                                    == if self.lesson == Lesson::Transport {
                                        "T10"
                                    } else {
                                        "P18"
                                    }
                                && s.practice_caption().is_some_and(|changed| {
                                    changed != caption
                                        && changed.contains(&e.data.documents[e.doc].id)
                                })
                        }
                    ))?,
                "End should reach the last document and update the explanation"
            );
            self.host.key("home", cx)?;
            self.host.ready(cx).await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.practice_caption().as_ref()
                        == Some(&caption))?,
                "Home did not restore the first document"
            );
        }
        Ok(())
    }

    pub(super) async fn read_more(&mut self, cx: &mut AsyncApp) -> Result<()> {
        let course = self.lesson.practice();
        // The first three overlapping windows cover the same separated
        // pair in the title. Only the fourth reaches an adjacent pair.
        // The reader sorts by hit count, so T08 precedes the CSV's T01.
        let (title, positions): (&str, &[usize]) = match self.lesson {
            Lesson::Transport => ("《城市轨道交通运营管理规定》第三十九条", &[1, 10]),
            Lesson::Batteries => (course.title, &[1, 2, 3, 10]),
            Lesson::Institutions => (course.title, &[1]),
        };
        for (hit, &offset) in positions.iter().enumerate() {
            if hit > 0 {
                self.press(control("occurrence-after"), cx).await?;
            }
            self.host.update(cx, |s, _, _| -> Result<()> {
                let e = s
                    .analysis
                    .evidence
                    .as_ref()
                    .context("reader closed too early")?;
                let doc = &e.data.documents[e.doc];
                let cue = s.practice_caption().context("no explanation in reader")?;
                ensure!(
                    e.doc == 0
                        && e.occurrence == hit
                        && doc.positions.get(hit) == Some(&offset)
                        && doc.title == title
                        && s.ws.corpus.iter().any(|row| row["doc_id"] == doc.id
                            && row["title"] == title
                            && row["raw_text"] == doc.original)
                        && cue.contains(&doc.id),
                    "wrong article or token offset at hit {}: {cue}",
                    hit + 1
                );
                let tokens = &doc.tokens[offset..doc.hit_end(offset)];
                let explained = match self.lesson {
                    Lesson::Transport => {
                        tokens == ["轨道交通"] && (hit == 0 || cue.contains("标题和条文一起统计"))
                    }
                    Lesson::Batteries if hit < 3 => {
                        tokens
                            .windows(3)
                            .any(|w| w == ["动力电池", "回收", "综合利用"])
                            && cue.contains(&format!("第 {} 处，隔着「回收」", hit + 1))
                    }
                    Lesson::Batteries => {
                        tokens.windows(2).any(|w| w == ["动力电池", "综合利用"])
                            && cue.contains("第 4 处")
                            && cue.contains("相邻")
                    }
                    Lesson::Institutions => {
                        tokens == ["海绵城市"]
                            && doc.positions.len() == 4
                            && cue.contains("R01")
                            && cue.contains("第 1")
                    }
                };
                ensure!(explained, "wrong explanation for {tokens:?}: {cue}");
                Ok(())
            })??;
        }
        ensure!(
            self.target(cx)? == Subject::Page(Page::Workflow),
            "the evidence should now lead back to the workflow"
        );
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
            let course = self.lesson.practice();
            let [old, new] = course.sizes;
            let expected = format!(
                "{}    {old} → {new}",
                crate::results::result_name(course.table)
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
                        .take(3)
                        .any(|f| f.label == "产物记录数" && f.value.contains(&expected))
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
            self.lesson.practice().comparison(&caption),
            "wrong lesson comparison: {caption}"
        );
        Ok(())
    }

    async fn export(&mut self, cx: &mut AsyncApp) -> Result<()> {
        self.press(Subject::Page(Page::Results), cx).await?;
        let course = self.lesson.practice();
        let (key, count) = (course.table, course.sizes[1]);
        let current = self.host.update(cx, |s, _, _| s.analysis.key.clone())?;
        if current != key {
            if current == "keyword_result" && self.lesson == Lesson::Institutions {
                let caption = self
                    .host
                    .update(cx, |s, _, _| s.practice_caption())?
                    .context("missing explanation for switching back to institutions")?;
                ensure!(
                    caption.contains("95 行")
                        && caption.contains("单篇 54 行")
                        && caption.contains("项目 41 行")
                        && caption.contains("机构与关键词"),
                    "the current and intended table must be distinguished: {caption}"
                );
            }
            self.press(control("find-all"), cx).await?;
            self.press(control(format!("find-result-{key}")), cx)
                .await?;
        }
        ensure!(
            self.host.update(cx, |s, _, _| s.analysis.key == key
                && s.practice_caption().is_some_and(|caption| caption
                    .contains(crate::results::result_name(key))
                    && caption.contains(&format!("{count} 行"))))?,
            "expected the second run's analysis table {key} ({count} rows)"
        );
        if self.lesson == Lesson::Batteries {
            // Follow the optional shortcut on the selected pair. Neither
            // reading the second run nor returning should consume the export.
            let slot = self
                .host
                .update(cx, |s, _, _| {
                    s.grid
                        .items
                        .visible
                        .iter()
                        .position(|&i| s.record(i).is_some_and(|v| adjacent_pair(&v)))
                })?
                .context("the narrower window lost the adjacent pair")?;
            self.host.key("home", cx)?;
            for _ in 0..slot {
                self.host.key("down", cx)?;
            }
            self.host.ready(cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| s
                    .selected()
                    .is_some_and(|v| adjacent_pair(&v)))?,
                "keyboard navigation missed the adjacent pair at slot {slot}"
            );
            self.host.key("ctrl-e", cx)?;
            self.host.ready(cx).await?;
            self.host
                .frame("compact-manual-batteries-review", cx)
                .await?;
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                        |e| e.data.window == Some(2)
                            && e.data.occurrences == 6
                            && e.data.documents.len() == 3
                            && e.data.documents[0].id == "P01"
                            && e.data.documents[0].positions == [13, 19, 34]
                            && s.practice_caption()
                                .is_some_and(|note| note.contains("相邻")
                                    && note.contains("3 条材料里还有 6 个命中窗口"))
                            && s.coach.step_number() == 18
                    ))?,
                "missing evidence for the narrower window"
            );
            self.host.key("escape", cx)?;
            self.host.ready(cx).await?;
            ensure!(
                self.target(cx)? == control("export"),
                "Esc should return to the table"
            );
        }
        self.press(control("export"), cx).await?;
        let host = self.host;
        let verify = |scope: &str, excel: bool, cx: &mut AsyncApp| {
            host.update(cx, |s, _, _| -> Result<()> {
                let e = s.editor.as_ref().context("missing export form")?;
                let fields = &e.form.fields;
                let picker = fields.iter().find(|i| i.key == "scope").context("missing scope")?;
                ensure!(
                    e.form.title == "导出本次运行"
                        && e.form.confirm == "开始导出" && picker.value == scope
                        && matches!(&picker.kind, Kind::Pick(items)
                            if items.get(1).is_some_and(|(k, label)| k == "current" && label == "仅当前表"))
                        && fields.iter().any(|i| i.label == "将包含和排除的表" && i.value.contains("行"))
                        && s.export.is_none(),
                    "expected the ordinary export form at scope {scope}"
                );
                for (key, checked) in [("xlsx", excel), ("csv", true), ("png", false), ("html", false)] {
                    ensure!(fields.iter().any(|f| f.key == key && matches!(f.kind, Kind::Flag)
                        && f.value == checked.to_string()), "expected {key} = {checked}");
                }
                Ok(())
            })?
        };
        // Use the normal picker and switches. Keep just the selected table as
        // CSV, so the independent project can repeat the exact same export.
        verify("include", true, cx)?;
        self.press(control("form-select-scope"), cx).await?;
        verify("current", true, cx)?;
        self.press(control("form-switch-xlsx"), cx).await?;
        verify("current", false, cx)?;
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
                    && export["scope"] == "current"
                    && export["current_table"] == key
                    && rows(&export["tables"]).len() == 1
                    && export["tables"][0]["key"] == key
                    && export["tables"][0]["rows"] == count
                    && files.len() == 1
                    && files[0]["format"] == "csv"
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
            let path = std::path::Path::new(field(&files[0], "path"));
            ensure!(
                names == format!("{key}.csv")
                    && path.file_name().and_then(|v| v.to_str()) == Some(names),
                "wrong filename for {key}: {path:?} / {names}"
            );
            let data = std::fs::read_to_string(path)?;
            // These three fixed tables have short, single-line values.
            ensure!(
                data.lines().count() == count + 1
                    && match self.lesson {
                        Lesson::Transport =>
                            data.contains("轨道交通,21,10,") && !data.contains("安全可靠"),
                        Lesson::Batteries => data.contains("动力电池,综合利用,6,3,window,"),
                        Lesson::Institutions =>
                            data.contains("杭州市人民政府,海绵城市,2,2.0,full,2023,")
                                && data.contains(
                                    "平凉市人民代表大会常务委员会,海绵城市,2,2.0,full,2023,"
                                )
                                && !data.contains("遂宁市人民代表大会常务委员会,海绵城市,")
                                && data.matches(",海绵城市,").count() == 2,
                    },
                "wrong contents in {path:?}"
            );
            ensure!(
                s.practice_caption()
                    .is_some_and(|v| v.contains(&format!("{count} 行已导出为 CSV"))),
                "the guide should acknowledge just the table that was written"
            );
            Ok(())
        })?
    }
}
