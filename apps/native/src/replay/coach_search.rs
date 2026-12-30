//! Search live tasks and parameters. Verify both useful actions and cases
//! where the coach must wait for confirmation or preserve the user's work.
use super::*;
use crate::coach::{Subject, Track};
mod choices;
mod index;

fn shortcut_open(s: &Studio, key: &str, cx: &App) -> bool {
    match key {
        "f1" => s.guide.is_some() && !s.practice_visible(),
        "f2" => !s.practice_visible() && s.find.as_ref().is_some_and(|f| f.in_orb()),
        "ctrl-p" => s.find.as_ref().is_some_and(|f| !f.in_orb()),
        "ctrl-n" => {
            super::coach::blank_form(s)
                && s.practice_target().is_none()
                && s.editor
                    .as_ref()
                    .and_then(|e| e.guide_value("name", cx))
                    .as_deref()
                    == Some("")
        }
        _ => false,
    }
}

impl Host {
    pub(super) async fn coach_search(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.open_reference(cx).await?;
        let catalog = self.update(cx, |s, _, _| s.check_coach_index())??;
        fs::write(
            self.output.join("coach-index.json"),
            serde_json::to_vec_pretty(&catalog)?,
        )?;
        let misses = catalog
            .iter()
            .filter(|v| v["rank"] != 1)
            .collect::<Vec<_>>();
        ensure!(misses.is_empty(), "F2 missed exact entries: {misses:?}");
        self.beginner_questions(cx).await?;
        self.cancel_search_tasks(cx).await?;
        self.search_settings(cx).await?;
        self.abandon_manual_start(cx).await?;
        self.start_protected_example(cx).await?;
        self.search_dependent_parameter(cx).await?;
        self.guard_example_graph(cx).await?;
        self.search_number(cx).await?;
        self.search_choices(cx).await
    }

    async fn beginner_questions(&self, cx: &mut AsyncApp) -> Result<()> {
        use crate::coach::language::cases;
        capture::checked_click(self.h, "destinations", 3, (24., 16.), cx)?;
        self.ready(cx).await?;
        let original = self.update(cx, |s, _, _| (s.graph.draft.clone(), s.ws.clone(), s.page))?;
        let mut report = Vec::new();
        self.key("f1", cx)?;
        self.ready(cx).await?;
        for (topic, question) in cases() {
            self.update(cx, |s, w, cx| -> Result<()> {
                let guide = s.guide.as_ref().context("missing field manual")?;
                guide
                    .input
                    .update(cx, |i, cx| i.set_value(question.to_owned(), w, cx));
                Ok(())
            })??;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title))?
                    == Some(topic.reference().0),
                "F1 routed {question} to the wrong chapter"
            );
        }
        self.frame("beginner-f1", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "coach-open", 0, (16., 16.), cx)?;
        self.ready(cx).await?;
        for (topic, question) in cases() {
            self.ask_orb(question, true, cx).await?;
            let (_, reply) = self
                .update(cx, |s, _, _| s.orb_readout())?
                .with_context(|| format!("no reply for {question}"))?;
            ensure!(
                !reply.is_empty() && !reply.contains("试问「"),
                "generic fallback for {question}"
            );
            report.push(json!({"question":question, "manual":topic.reference().0, "answer":reply}));
        }
        self.frame("beginner-orb", cx).await?;
        self.ask_orb("有词频表怎么做词云？", true, cx).await?;
        let (_, reply) = self
            .update(cx, |s, _, _| s.orb_readout())?
            .context("missing figure answer")?;
        ensure!(
            ["映射词项与权重", "tf", "df", "排行图"]
                .iter()
                .all(|text| reply.contains(text)),
            "figure explanation misses the meaning of the selected weight: {reply}"
        );
        self.frame("beginner-term-cloud", cx).await?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        for ((topic, question), row) in cases().zip(&mut report) {
            let (count, top) = self.search_choice(question, 0, cx).await?;
            let expected = self.update(cx, |s, _, _| topic.on(s))?;
            let actual = self.update(cx, |s, _, _| s.coach.current_goal().cloned())?;
            ensure!(
                count > 0 && top.as_ref() == Some(&expected) && actual.is_some(),
                "F2 routed {question} to {top:?}, expected {expected:?}"
            );
            row["candidates"] = json!(count);
            row["first"] = json!(format!("{expected:?}"));
            row["next"] = json!(format!("{actual:?}"));
        }
        self.frame("beginner-f2", cx).await?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original.0
                && std::sync::Arc::ptr_eq(&s.ws, &original.1)
                && s.page == original.2
                && s.editor.is_none()
                && !s.confirm.active())?,
            "questions changed data or executed commands"
        );
        fs::write(
            self.output.join("beginner-questions.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        // Complete actual tasks from natural queries, including a different
        // save target once the workspace contains temporary statistics.
        self.do_task("怎么统计出现最多的词", cx).await?;
        self.submit(cx).await?;
        self.frame("beginner-quick", cx).await?;
        ensure!(self.update(cx, |s, _, _| s.page == Page::Results
            && s.analysis.quick.is_some()
            && s.analysis.key == "frequency_table"
            && !s.grid.items.visible.is_empty())?);
        let (total, term, tf, df) = self
            .update(cx, |s, _, _| {
                let total =
                    s.analysis.quick.as_ref()?["result_counts"]["frequency_table"].as_u64()?;
                let i = *s.grid.items.visible.first()?;
                Some((
                    total,
                    s.cell(i, "term").as_str()?.to_owned(),
                    s.cell(i, "tf").as_u64()?,
                    s.cell(i, "df").as_u64()?,
                ))
            })?
            .context("missing visible frequency counts before quick export")?;
        self.do_task("怎么把现在的结果存下来", cx).await?;
        self.frame("beginner-export-confirm", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.is_some()
                && s.export.is_none()
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "导出快速统计"
                        && e.form.detail.contains("预计 1 个文件")
                        && e.form
                            .fields
                            .iter()
                            .any(|f| f.key == "scope" && f.value == "current")))?,
            "asking to save should preview only the current table and wait for confirmation"
        );
        self.submit(cx).await?;
        self.frame("beginner-export-quick", cx).await?;
        let receipt = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("missing export receipt")?;
        let dir = PathBuf::from(field(&receipt, "export_dir"));
        let mut csv = csv::Reader::from_path(dir.join("frequency_table.csv"))?;
        let mut count = 0;
        let mut found = false;
        for row in csv.deserialize::<std::collections::HashMap<String, String>>() {
            let row = row?;
            count += 1;
            found |= row.get("term") == Some(&term)
                && row.get("tf").and_then(|v| v.parse().ok()) == Some(tf)
                && row.get("df").and_then(|v| v.parse().ok()) == Some(df);
        }
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.is_some())?
                && rows(&receipt["files"]).len() == 1
                && !dir.join("report.json").exists()
                && found
                && count == total,
            "natural save should deliver the whole frequency table and no unrelated data"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.do_task("怎么把快速统计保存成工作流", cx).await?;
        self.frame("beginner-quick-draft", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title == "转为流程草稿")
                && s.page == Page::Results
                && s.analysis.quick.is_some()
                && s.graph.draft == original.0)?,
            "the draft question must open the conversion preview without applying edits"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.page == Page::Results
                && s.analysis.quick.is_some()
                && s.graph.draft == original.0)?,
            "cancelling conversion changed the draft or lost the temporary result"
        );
        capture::checked_click(self.h, "quick-actions", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        Ok(())
    }

    async fn search_choice(
        &self,
        text: &str,
        scope: usize,
        cx: &mut AsyncApp,
    ) -> Result<(usize, Option<crate::coach::Goal>)> {
        let candidates = self.select_search_result(text, scope, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.visible() && s.editor.is_none())?,
            "choosing {text} should open guidance before taking action"
        );
        Ok(candidates)
    }

    // A new project starts at the entry point. Its caller verifies the
    // highlighted button, form and cancellation as separate interactions.
    async fn select_search_result(
        &self,
        text: &str,
        scope: usize,
        cx: &mut AsyncApp,
    ) -> Result<(usize, Option<crate::coach::Goal>)> {
        self.key("f2", cx)?;
        self.ready(cx).await?;
        if !self.update(cx, |s, _, _| s.find.is_some())? {
            self.frame("search-missing-index", cx).await?;
            let state = self.update(cx, |s, w, _| {
                (
                    s.page,
                    s.graph.draft.nodes.len(),
                    s.coach.visible(),
                    s.focus.is_focused(w),
                    s.confirm.active(),
                    s.editor.as_ref().map(|e| e.form.title.clone()),
                )
            })?;
            anyhow::bail!(
                "F2 did not open for {text}; page, nodes, guide, main focus, confirm, editor = {state:?}"
            );
        }
        if scope != 0 {
            if let Err(err) =
                capture::checked_click(self.h, "coach-search-scope", scope, (24., 16.), cx)
            {
                self.frame("search-missing-scope", cx).await?;
                return Err(err).with_context(|| format!("choosing scope {scope} for {text}"));
            }
            self.ready(cx).await?;
        }
        self.update(cx, |s, w, cx| -> Result<()> {
            let f = s.find.as_ref().context("missing F2 task index")?;
            f.input
                .update(cx, |v, cx| v.set_value(text.to_owned(), w, cx));
            Ok(())
        })??;
        self.ready(cx).await?;
        if matches!(text, "请问如何添加切词节点？" | "tokenize ngram_max") {
            self.frame(&format!("search-scope-{scope}"), cx).await?;
        }
        let candidates = self
            .update(cx, |s, _, _| s.find.as_ref().map(|f| f.coach_candidates()))?
            .context("missing F2 candidates")?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none() && !s.confirm.active())?,
            "choosing {text} left the finder open or triggered a confirmation"
        );
        Ok(candidates)
    }

    async fn search_click(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.ready(cx).await
    }

    pub(super) async fn do_task(&self, text: &'static str, cx: &mut AsyncApp) -> Result<()> {
        self.search_choice(text, 0, cx).await?;
        self.search_click(cx)
            .await
            .with_context(|| format!("running {text}"))
    }

    async fn reject_task(&self, text: &'static str, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let (id, docs, sources) = self.update(cx, |s, _, _| {
            (
                s.pid().to_owned(),
                s.ws.corpus.as_slice().to_vec(),
                s.project().map(|p| p.source_files.clone()),
            )
        })?;
        self.do_task(text, cx).await?;
        self.frame(&format!("search-cancel-{name}"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active()
                && s.busy.is_none()
                && s.pid() == id
                && s.ws.corpus.as_slice() == docs.as_slice())?,
            "{text} did not stop at the confirmation"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.confirm.active()
                && s.busy.is_none()
                && s.pid() == id
                && s.ws.corpus.as_slice() == docs.as_slice()
                && s.project().map(|p| &p.source_files) == sources.as_ref())?,
            "cancelling {text} changed the corpus or sources"
        );
        Ok(())
    }

    async fn cancel_search_tasks(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "destinations", 3, (24., 16.), cx)?;
        self.ready(cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && !s.ws.corpus.is_empty()
                && s.selected().is_some())?,
            "an existing document must be selected"
        );
        self.reject_task("确认是否删除选中文档", "document", cx)
            .await?;
        let file = self.output.join("暂不追加.csv");
        fs::write(
            &file,
            include_bytes!("../../../../fixtures/native-smoke.csv"),
        )?;
        let position = point(px(650.), px(445.));
        capture::file_drop(
            self.h,
            FileDropEvent::Entered {
                position,
                paths: ExternalPaths(vec![file.clone()].into()),
            },
            cx,
        )?;
        capture::file_drop(self.h, FileDropEvent::Pending { position }, cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        self.ready(cx).await?;
        // The NTRS template requires a source URL. A generic CSV must first
        // be repaired in the preview, even when the user requests import via F2.
        ensure!(
            self.update(cx, |s, _, _| s.import.blocked_file() == Some(0))?,
            "the incompatible template should block the append and offer a mapping"
        );
        self.frame("search-append-unmapped", cx).await?;
        capture::checked_click(self.h, "import-suggest", 0, (12., 9.), cx)?;
        self.ready(cx).await?;
        // Suggestions may map known columns but must never silently waive a
        // project requirement. Only the user can omit the unavailable URL.
        let source = self
            .update(cx, |s, _, _| {
                let mappings = textflow_core::ingest::mapping_slots(&s.import.template);
                let source = mappings
                    .iter()
                    .position(|r| r["source_field"] == "source_url" && r["required"] == true);
                let repaired = mappings
                    .iter()
                    .any(|r| r["target_field"] == "doc_id" && r["source_field"] == "id");
                source.filter(|_| {
                    s.import.active
                        && s.import.blocked_file() == Some(0)
                        && !s.confirm.active()
                        && repaired
                })
            })?
            .context("a suggested mapping must repair the ID without bypassing the required URL")?;
        self.frame("search-required-metadata", cx).await?;
        capture::checked_click(self.h, "mapping", 0, (12., 9.), cx)?;
        self.ready(cx).await?;
        self.enter(&format!("source-{source}"), "", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.blocked_file().is_none()
                && s.import.active
                && !s.confirm.active()
                && s.project().is_some_and(|p| {
                    rows(&p.import_template["field_mappings"])
                        .iter()
                        .any(|r| r["source_field"] == "source_url" && r["required"] == true)
                }))?,
            "the corrected preview must not commit the append or change the saved template"
        );
        let request = self.update(cx, |s, _, _| s.import.confirmation())??;
        self.reject_task("确认导入预览中的文件", "append", cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.paths == [file.clone()]
                && s.import.confirmation().is_ok_and(|v| v == request))?,
            "declining to mix data should preserve the preview"
        );
        self.do_task("取消导入预览", cx).await?;
        self.frame("search-confirm-discard", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "放弃当前预览？"))?,
            "the coach discarded the preview without asking"
        );
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.import.paths.is_empty()
                && s.page == Page::Corpus
                && s.pid() == project)?,
            "cancelling the preview should discard only the import draft"
        );
        self.reject_task("确认是否删除当前项目", "project", cx)
            .await
    }

    async fn search_settings(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (724., 501.), cx).await?;
        let before = self.update(cx, |s, _, _| {
            (s.prefs.mode, s.prefs.threads, s.prefs.inference_backend)
        })?;
        self.search_choice("在哪儿切换运算引擎啊", 0, cx).await?;
        self.frame("compact-search-engine-direct", cx).await?;
        let marker = self.visible_target("coach-setting-inference-backend", 0, cx)?;
        let picker = self.visible_target("inference-backend", 0, cx)?;
        ensure!(
            marker.contains(&picker.center())
                && self.update(cx, |s, _, _| s.page == Page::Settings
                    && s.coach_target() == Some("inference-backend")
                    && s.prefs.inference_backend == before.2)?,
            "the engine question in F2 did not lead directly to the settings picker"
        );
        self.do_task("查看键盘快捷键", cx).await?;
        for (text, target) in [
            ("请问如何更改界面主题？", "themes"),
            ("设置本机计算线程数", "thread-limit"),
            ("运算引擎", "inference-backend"),
            ("查看键盘快捷键", "shortcuts"),
        ] {
            // Start at the opposite end of the actual settings viewport.
            self.update(cx, |s, w, _| {
                if target == "shortcuts" {
                    s.scroll.set_offset(point(px(0.), px(0.)));
                } else {
                    s.scroll.scroll_to_bottom();
                }
                w.refresh();
            })?;
            self.ready(cx).await?;
            let old = self.update(cx, |s, _, _| s.scroll.offset().y)?;
            self.search_choice(text, 0, cx).await?;
            // A short alias must also locate the picker from the other end
            // of the settings page. Repeating the action cannot change it.
            let action = if target == "inference-backend" {
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.coach_target() == Some(target)
                        && s.scroll.offset().y != old
                        && s.prefs.inference_backend == before.2)?,
                    "F2 did not locate the default engine directly for {text}"
                );
                "coach-do"
            } else {
                "coach-locate"
            };
            capture::checked_click(self.h, action, 0, (24., 16.), cx)?;
            self.ready(cx).await?;
            self.frame(&format!("compact-search-setting-{target}"), cx)
                .await?;
            let marker = self.visible_target(&format!("coach-setting-{target}"), 0, cx)?;
            if target == "inference-backend" {
                let picker = self.visible_target(target, 0, cx)?;
                ensure!(marker.contains(&picker.center()), "wrong inference picker");
            }
            ensure!(
                self.update(cx, |s, _, _| {
                    let viewport = s.scroll.bounds();
                    s.page == Page::Settings
                        && s.coach_target() == Some(target)
                        && s.scroll.offset().y != old
                        && marker.top() >= viewport.top() - px(1.)
                        && marker.bottom() <= viewport.bottom() + px(1.)
                        && (s.prefs.mode, s.prefs.threads, s.prefs.inference_backend) == before
                        && s.editor.is_none()
                })?,
                "locating {text} did not scroll the real control into view"
            );
        }
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame("search-shortcuts-wide", cx).await?;
        self.visible_target("coach-setting-shortcuts", 0, cx)?;
        Ok(())
    }

    async fn resume_example(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| !s.practice_visible() && s.has_example_track())?,
            "expected the original example to be available in F2"
        );
        self.search_choice(Track::Example.title(), 4, cx).await?;
        self.coach_step(step, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible()
                && s.coach.active_course() == Some(0))?,
            "the task finder did not resume the original lesson"
        );
        Ok(())
    }

    async fn abandon_manual_start(&self, cx: &mut AsyncApp) -> Result<()> {
        let ws = self.update(cx, |s, _, _| s.ws.clone())?;
        let unchanged = |s: &Studio| {
            std::sync::Arc::ptr_eq(&s.ws, &ws) && !s.has_example_track() && !s.confirm.active()
        };
        for key in ["f1", "f2"] {
            self.do_task("从空白开始练习", cx).await?;
            self.manual_choices(cx).await?;
            self.coach_card_button("coach-start", cx)?;
            self.ready(cx).await?;
            if self.update(cx, |s, _, _| s.page != Page::Projects)? {
                self.practice_press(cx).await?;
            }
            let target = Some(Subject::Control("create".into()));
            self.frame(&format!("search-start-{key}-pending"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| unchanged(s)
                    && s.page == Page::Projects
                    && s.practice_target() == target
                    && s.editor.is_none())?,
                "selecting a manual exercise created a project or failed to show its first prompt"
            );

            // Esc only leaves the temporary help surface. Closing the orb
            // from that same surface also cancels the pending exercise.
            for dismiss in [false, true] {
                self.key(key, cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, cx| unchanged(s) && shortcut_open(s, key, cx))?,
                    "{key} did not take precedence over the pending project prompt"
                );
                if !dismiss {
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| unchanged(s)
                            && s.practice_target() == target
                            && s.guide.is_none()
                            && s.find.is_none()
                            && s.editor.is_none())?,
                        "Esc after {key} lost the pending project prompt"
                    );
                    continue;
                }
                self.frame(&format!("search-start-{key}"), cx).await?;
                if key == "f1" {
                    capture::checked_click(self.h, "coach-open", 0, (26., 26.), cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.guide.is_some())?,
                        "collapsing the orb also dismissed the manual"
                    );
                    self.key("escape", cx)?;
                } else {
                    self.coach_card_button("coach-hide", cx)?;
                }
            }
            self.ready(cx).await?;
            self.coach_collapsed(cx)?;
            ensure!(
                self.update(cx, |s, _, _| unchanged(s)
                    && !s.practice_visible()
                    && s.guide.is_none()
                    && s.find.is_none()
                    && s.editor.is_none())?,
                "dismissing the orb from {key} restarted a pending exercise"
            );
            self.key("ctrl-n", cx)?;
            self.frame(&format!("search-start-{key}-ordinary-project"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, cx| unchanged(s)
                    && !s.practice_visible()
                    && shortcut_open(s, "ctrl-n", cx))?,
                "Ctrl+N inherited the exercise dismissed from {key}"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.coach_collapsed(cx)?;
            ensure!(
                self.update(cx, |s, _, _| unchanged(s)
                    && !s.practice_visible()
                    && s.editor.is_none())?,
                "cancelling an ordinary project after {key} changed the workspace"
            );
        }
        Ok(())
    }

    async fn check_practice_shortcuts(&self, step: usize, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible())?,
            "expected practice guidance before testing shortcuts at step {step}"
        );
        let (ws, page, graph, dirty, target) = self.update(cx, |s, _, _| {
            (
                s.ws.clone(),
                s.page,
                s.graph.draft.clone(),
                s.graph.dirty,
                s.practice_target(),
            )
        })?;
        let unchanged = |s: &Studio| {
            s.coach.step_number() == step
                && !s.confirm.active()
                && s.page == page
                && std::sync::Arc::ptr_eq(&s.ws, &ws)
                && s.graph.draft == graph
                && s.graph.dirty == dirty
        };
        // Each shortcut opens its regular surface. Esc belongs to that
        // surface first, even with an unsaved graph behind the guide.
        for key in ["f1", "f2", "ctrl-p", "ctrl-n"] {
            self.key(key, cx)?;
            if step == 4 {
                self.frame(&format!("search-practice-{key}"), cx).await?;
            } else {
                self.ready(cx).await?;
            }
            ensure!(
                self.update(cx, |s, _, cx| unchanged(s) && shortcut_open(s, key, cx))?,
                "{key} did not open its regular UI over the unchanged project at step {step}"
            );
            self.key("escape", cx)?;
            self.coach_step(step, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| unchanged(s)
                    && s.practice_visible()
                    && s.coach.active_course() == Some(0)
                    && s.practice_target() == target
                    && s.guide.is_none()
                    && s.find.is_none()
                    && s.editor.is_none())?,
                "Esc after {key} did not return to the same guidance and draft at step {step}"
            );
        }
        Ok(())
    }

    async fn leave_search_example(&self, escape: bool, cx: &mut AsyncApp) -> Result<()> {
        let (ws, draft, dirty, step) = self.update(cx, |s, _, _| {
            (
                s.ws.clone(),
                s.graph.draft.clone(),
                s.graph.dirty,
                s.coach.step_number(),
            )
        })?;
        self.visible_target("practice-exit", 0, cx)?;
        if escape {
            self.key("escape", cx)?;
        } else {
            capture::checked_click(self.h, "practice-exit", 0, (12., 12.), cx)?;
        }
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.practice_visible()
                && s.has_example_track()
                && s.coach.step_number() == step
                && s.find.is_none()
                && s.editor.is_none()
                && !s.confirm.active()
                && std::sync::Arc::ptr_eq(&s.ws, &ws)
                && s.graph.draft == draft
                && s.graph.dirty == dirty)?,
            "exiting example step {step} lost the bookmark or changed project data"
        );
        Ok(())
    }

    async fn preview_other_file(
        &self,
        directory: &std::path::Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        // Choosing another CSV is valid in the workbench. Keep its real
        // preview until the user explicitly returns to the corpus.
        let other = directory.join("batteries.csv");
        let index = self
            .update(cx, |s, _, _| s.files.as_ref()?.file_index(&other))?
            .context("missing batteries.csv")?;
        let target = self.update(cx, |s, _, _| s.practice_target())?;
        capture::checked_click(self.h, &format!("file-entry-{index}"), 0, (16., 12.), cx)?;
        self.coach_step(1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.picked(&other))
                && s.practice_target() == target
                && !s.import.active)?,
            "the guide blocked a different CSV or treated it as the requested source"
        );
        self.key("enter", cx)?;
        self.frame("search-other-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.files.is_none()
                && s.import.paths.as_slice() == std::slice::from_ref(&other)
                && s.coach_preview_ready(1)
                && s.coach.step_number() == 1
                && s.practice_target()
                    == Some(Subject::Control("back-corpus".into()))
                && s.practice_caption()
                    .is_some_and(|text| text.contains("transport.csv")))?,
            "the other preview should stay open and identify the source needed for practice"
        );
        self.practice_press(cx).await?;
        self.coach_step(1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_target()
                == Some(Subject::Control("import".into()))
                && !s.import.active
                && s.import.paths.is_empty()
                && s.ws.corpus.is_empty()
                && s.project().is_some_and(|p| p.source_files.is_empty()))?,
            "returning to the corpus after the other preview changed the project or the step"
        );
        self.practice_press(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_target() == target
                && s.files
                    .as_ref()
                    .is_some_and(|b| b.at(directory) && !b.picked(&other)))?,
            "reopening the picker did not return to the original source prompt"
        );
        Ok(())
    }

    async fn handoff_file_selection(&self, cx: &mut AsyncApp) -> Result<()> {
        let directory = crate::files::examples().context("missing example data directory")?;
        let csv = directory.join("transport.csv");
        self.coach_step(1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.practice_target() == Some(Subject::Control("import".into()))
                && s.files.is_none()
                && !s.import.active)?,
            "practice did not start at the normal empty corpus"
        );
        self.practice_press(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.files.is_some())?,
            "the import button did not open a file picker"
        );
        self.key("escape", cx)?;
        self.frame("search-file-picker-cancelled", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible()
                && s.coach.step_number() == 1
                && s.practice_target() == Some(Subject::Control("import".into()))
                && s.files.is_none()
                && !s.import.active
                && s.import.paths.is_empty()
                && s.ws.corpus.is_empty())?,
            "cancelling the file picker left the practice or advanced without a source"
        );
        self.key("ctrl-i", cx)?;
        self.coach_step(1, cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let browser = s
                .files
                .as_ref()
                .context("import did not open the browser")?;
            let place = browser
                .place_index(&directory)
                .context("missing examples shortcut")?;
            ensure!(
                !browser.at(&directory)
                    && !s.import.active
                    && s.practice_target()
                        == Some(Subject::Control(format!("file-place-{place}").into())),
                "the file browser bypassed the choice of folder"
            );
            Ok(())
        })??;
        self.practice_press(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let browser = s
                .files
                .as_ref()
                .context("choosing a folder closed the browser")?;
            let index = browser.file_index(&csv).context("missing transport.csv")?;
            ensure!(
                browser.at(&directory)
                    && !browser.picked(&csv)
                    && s.practice_target()
                        == Some(Subject::Control(format!("file-entry-{index}").into())),
                "choosing the folder must not select a file"
            );
            Ok(())
        })??;
        self.preview_other_file(&directory, cx).await?;
        self.practice_press(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.picked(&csv))
                && !s.import.active
                && s.practice_target()
                    == Some(Subject::Control("file-accept".into())))?,
            "choosing a CSV must wait for the Open button"
        );
        self.leave_search_example(false, cx).await?;
        self.frame("search-file-selection-paused", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .files
                .as_ref()
                .is_some_and(|b| b.at(&directory) && b.picked(&csv))
                && !s.import.active
                && s.ws.corpus.is_empty())?,
            "dismissing the guide lost the pending file selection or silently opened it"
        );
        capture::checked_click(self.h, "file-accept", 0, (24., 14.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.practice_visible()
                && s.files.is_none()
                && s.import.paths.as_slice() == std::slice::from_ref(&csv)
                && s.coach_preview_ready(0)
                && !s.coach_map_ready(0)
                && s.ws.corpus.is_empty())?,
            "ordinary Open did not produce an unmodified import preview"
        );
        self.resume_example(2, cx).await
    }

    async fn start_protected_example(&self, cx: &mut AsyncApp) -> Result<()> {
        self.do_task("从空白开始练习", cx).await?;
        self.practice_start("交通词频与项目保护", cx).await?;
        self.handoff_file_selection(cx).await?;
        for step in 2..=3 {
            self.practice_step(step, cx).await?;
        }
        self.coach_step(4, cx).await?;
        self.check_practice_shortcuts(4, cx).await?;
        self.leave_search_example(true, cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            self.update(cx, |s, _, _| s.coach_imported(0)
                && s.graph.draft.nodes.is_empty()
                && s.coach_paths().iter().any(|(track, hint)| *track
                    == Track::Personal
                    && hint == "在新项目开始"))?,
            "the imported teaching data was offered as personal input"
        );
        self.select_search_result("分析我自己的资料", 4, cx).await?;
        self.frame("search-protect-example", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.lesson()
                && s.coach.step_number() == 4)?,
            "an example with an empty workflow was reassigned to the personal path"
        );
        self.click_project_entry(cx).await?;
        self.frame("search-separate-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.coach_imported(0)
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "新建项目"))?,
            "the personal path should offer a separate blank project"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.coach_imported(0)
                && s.coach.step_number() == 4
                && s.graph.draft.nodes.is_empty()
                && !s.graph.dirty
                && s.editor.is_none())?,
            "cancelling the new project changed the protected sample"
        );
        self.resume_example(4, cx).await?;
        for step in 4..=5 {
            self.practice_step(step, cx).await?;
        }
        self.coach_step(6, cx).await?;
        self.leave_search_example(false, cx).await?;
        // The all-tasks shortcut is separate from selecting the example in
        // the courses tab. Both must restore the same protected step.
        self.search_choice("继续当前练习", 0, cx).await?;
        self.coach_step(6, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.practice_visible()
                && s.coach.active_course() == Some(0)
                && s.pid() == project
                && s.graph.draft.nodes.is_empty()
                && !s.graph.dirty)?,
            "the resume shortcut did not return to the original blank workflow"
        );
        self.leave_search_example(true, cx).await
    }

    async fn search_dependent_parameter(&self, cx: &mut AsyncApp) -> Result<()> {
        let empty = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        self.search_choice("请问如何添加切词节点？", 2, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == empty && !s.graph.dirty)?,
            "choosing a search result modified the workflow"
        );
        self.search_click(cx).await?;
        let initial = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            initial.nodes.len() == 1
                && initial.nodes[0].node_type == "tokenize"
                && initial.nodes[0].config["enable_ngrams"] == false,
            "the Chinese request did not add a default tokenizer"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        self.search_choice("tokenize ngram_max", 3, cx).await?;
        capture::checked_click(self.h, "coach-locate", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.frame("compact-search-conditional-option", cx).await?;
        let enclosing = self.visible_target("form-coach-enable_ngrams", 0, cx)?;
        let checkbox = self.visible_target("form-switch-enable_ngrams", 0, cx)?;
        ensure!(
            enclosing.contains(&checkbox.center())
                && self.update(cx, |s, _, _| s.graph.draft == initial
                    && s.editor.as_ref().is_some_and(|e| !e
                        .visible_keys()
                        .contains(&"ngram_max")
                        && e.form
                            .fields
                            .iter()
                            .any(|i| i.key == "enable_ngrams" && i.value == "false")))?,
            "locating a hidden parameter must first point to its disabled dependency"
        );
        capture::checked_click(self.h, "form-switch-enable_ngrams", 0, (12., 12.), cx)?;
        self.ready(cx).await?;
        self.frame("compact-search-conditional-field", cx).await?;
        let field = self.visible_target("form-coach-ngram_max", 0, cx)?;
        ensure!(
            field.contains(&self.visible_target("form-input-ngram_max", 0, cx)?.center())
                && self.update(cx, |s, w, cx| s
                    .editor
                    .as_ref()
                    .and_then(|e| e.line_input("ngram_max"))
                    .is_some_and(|input| input.focus_handle(cx).is_focused(w)
                        && input.read(cx).value().as_str() == "2"))?,
            "enabling n-grams did not focus the requested field"
        );
        capture::checked_click(self.h, "form-add-ngram_max", 0, (10., 10.), cx)?;
        self.submit(cx).await?;
        let changed = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            changed.nodes.len() == 1
                && changed.nodes[0].node_id == initial.nodes[0].node_id
                && changed.nodes[0].config["enable_ngrams"] == true
                && changed.nodes[0].config["ngram_max"] == 3,
            "the editor changed a different node or did not apply the stepper"
        );
        self.do_task("撤销上一步流程编辑", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == initial)?,
            "F2 undo lost the node"
        );
        self.do_task("重做流程编辑", cx).await?;
        self.frame("compact-search-redo", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == changed)?,
            "F2 redo lost the edit"
        );
        self.key("ctrl-z", cx)?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == empty && !s.graph.dirty)?,
            "the task finder did not leave ordinary undo history"
        );
        Ok(())
    }

    async fn refuse_graph_change(
        &self,
        label: &str,
        reason: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let (before, saved, dirty) = self.update(cx, |s, _, _| {
            (
                s.graph.draft.clone(),
                s.ws.workflow().cloned(),
                s.graph.dirty,
            )
        })?;
        self.resume_example(6, cx).await?;
        self.frame(&format!("search-protected-{label}"), cx).await?;
        let caption = self.update(cx, |s, _, _| s.practice_caption())?;
        ensure!(
            caption.as_deref().is_some_and(|text| text.contains(reason)),
            "resuming the {label} workflow should explain {reason}, got {caption:?}"
        );
        self.check_practice_shortcuts(6, cx).await?;
        self.coach_step(6, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach_imported(0)
                && s.coach.active_course() == Some(0)
                && s.graph.draft == before
                && s.ws.workflow() == saved.as_ref()
                && s.graph.dirty == dirty
                && s.editor.is_none()
                && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "the lesson edited or ran the {label} workflow"
        );
        self.leave_search_example(false, cx).await
    }

    async fn guard_example_graph(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        // This term appears only in the description of baseline_years.
        self.do_task("紧邻", cx).await?;
        self.frame("search-description-match", cx).await?;
        self.visible_target("form-coach-baseline_years", 0, cx)?;
        ensure!(
            self.update(cx, |s, w, cx| s.graph.draft.nodes.len() == 1
                && s.graph.draft.nodes[0].node_type == "technology_indicators"
                && s.editor
                    .as_ref()
                    .and_then(|e| e.line_input("baseline_years"))
                    .is_some_and(|input| input.focus_handle(cx).is_focused(w)
                        && input.read(cx).value().as_str() == "5"))?,
            "a description search did not add and focus the technology indicator parameter"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.refuse_graph_change("unrelated-node", "不在本课流程", cx)
            .await?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        for count in 0..2 {
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.nodes.len() == count
                    && s.editor.is_none())?,
                "expected {count} inputs before adding the next one"
            );
            self.search_choice("添加语料输入", 2, cx).await?;
            self.search_click(cx).await?;
        }
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.nodes.len() == 2
                && s.graph
                    .draft
                    .nodes
                    .iter()
                    .all(|n| n.node_type == "corpus_input"))?,
            "expected two independent corpus inputs"
        );
        self.refuse_graph_change("duplicate-node", "类型或编号重复", cx)
            .await?;
        self.key("ctrl-z", cx)?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            original.nodes.is_empty(),
            "undo did not restore the original workflow"
        );
        self.do_task("设置或复制工作流", cx).await?;
        capture::checked_click(self.h, "form-switch-clone", 0, (12., 12.), cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.workflow_id
                != original.workflow_id
                && !s.graph.dirty
                && s.project()
                    .is_some_and(|p| p.workflow_definitions.len() == 2
                        && p.workflow_definitions.contains(&original)))?,
            "the workflow copy did not preserve its source"
        );
        self.refuse_graph_change("workflow-copy", "原工作流", cx)
            .await
    }

    // Work on the empty copy left by the safeguard check. Adding a node is
    // undoable immediately. Its proposed parameter must await a separate Apply.
    async fn search_number(&self, cx: &mut AsyncApp) -> Result<()> {
        const QUERY: &str = "请把最小词频设置为 3";
        const FIELD: &str = "min_term_frequency";
        let saved = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(saved.nodes.is_empty(), "expected an empty workflow copy");
        let mut original = None;
        for (button, expected, frame) in [
            ("coach-do", "3", "search-number-add"),
            ("coach-locate", "1", "search-number-locate"),
            ("coach-do", "3", "search-number-apply"),
        ] {
            self.search_choice(QUERY, 0, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft
                    == *original.as_ref().unwrap_or(&saved))?,
                "choosing the numerical request changed the graph"
            );
            capture::checked_click(self.h, button, 0, (24., 16.), cx)?;
            self.frame(frame, cx).await?;
            let marker = self.visible_target("form-coach-min_term_frequency", 0, cx)?;
            let input = self.visible_target("form-input-min_term_frequency", 0, cx)?;
            ensure!(
                marker.contains(&input.center())
                    && self.update(cx, |s, w, cx| {
                        let graph = &s.graph.draft;
                        graph.nodes.len() == 1
                            && graph.nodes[0].node_type == "filter_terms"
                            && graph.nodes[0].config[FIELD] == 1
                            && s.ws.workflow() == Some(&saved)
                            && s.editor.as_ref().is_some_and(|editor| {
                                editor.error.is_none()
                                    && editor.line_input(FIELD).is_some_and(|field| {
                                        field.focus_handle(cx).is_focused(w)
                                            && field.read(cx).value().as_str() == expected
                                    })
                            })
                    })?,
                "{button} did not focus the expected value {expected} for {QUERY}"
            );
            if original.is_some() && button == "coach-do" {
                self.submit(cx).await?;
                break;
            }
            if original.is_none() {
                original = Some(self.update(cx, |s, _, _| s.graph.draft.clone())?);
            }
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_none()
                    && Some(&s.graph.draft) == original.as_ref())?,
                "cancelling the proposed value changed the draft"
            );
        }
        let mut applied = original.context("no new filter node")?;
        applied.nodes[0].config[FIELD] = json!(3);
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.graph.dirty
                && s.graph.draft == applied
                && s.ws.workflow() == Some(&saved))?,
            "applying {QUERY} did not change just the requested draft parameter"
        );
        Ok(())
    }
}
