//! Start each workshop replay with a real import and one saved analysis.
use super::{introduction::notes, *};
mod labs;

const HISTORY: &str = "查执行计划与历史产物";
const QUICK: &str = "快速统计一组文档";
const DICTIONARY: &str = "补充项目停用词";
const TABLE: &str = "frequency_table";
const STOPWORD: &str = "管理";

impl Host {
    async fn personal_project(&self, cx: &mut AsyncApp) -> Result<(String, String, String)> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        // An ordinary project can enter the same route from the corpus. The
        // example-to-personal handoff is covered by the introduction replay.
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.expect_dialog("新建项目", cx)?;
        self.enter("name", "我的研究记录", cx)?;
        self.submit(cx).await?;
        self.frame("paths-empty-project", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.can_use_my_files()
                && s.ws.corpus.is_empty()
                && s.graph.draft.nodes.is_empty()
                && s.import.paths.is_empty()
                && s.project().is_some_and(|p| p.name == "我的研究记录"
                    && p.source_files.is_empty()
                    && p.run_history.is_empty()))?,
            "the personal project has preloaded data or no entry point"
        );
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.personal_import(cx).await?;
        let (run, term) = self.personal_results(cx).await?;
        self.personal_export(&run, &term, cx).await?;
        Ok((project, run, term))
    }

    pub(super) async fn coach_paths(&self, cx: &mut AsyncApp) -> Result<()> {
        let (project, run, term) = self.personal_project(cx).await?;
        self.history_exercise(cx).await?;
        self.quick_exercise(cx).await?;
        self.dictionary_exercise(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.ws.corpus.len() == 18
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft)
                && s.project().is_some_and(|p| p.source_files.len() == 1
                    && p.run_history.len() == 1
                    && p.run_history[0]["run_id"] == run
                    && p.results[TABLE][0]["term"] == term))?,
            "a workshop replaced the saved workflow, inputs or formal results"
        );
        self.path_progress(
            &project,
            &[HISTORY, QUICK, DICTIONARY],
            "coach-paths.json",
            cx,
        )
    }

    fn path_progress(
        &self,
        project: &str,
        workshops: &[&str],
        filename: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let completed = self.update(cx, |s, _, _| {
            s.coach_paths()
                .into_iter()
                .filter_map(|(path, status)| (status == "已完成").then_some(path.title()))
                .collect::<Vec<_>>()
        })?;
        ensure!(
            completed.contains(&"分析我自己的资料")
                && workshops.iter().all(|title| completed.contains(title)),
            "switching exercises lost progress: {completed:?}"
        );
        let progress = serde_json::to_value(preferences::load().lessons.get(project))?;
        let text = progress.to_string();
        ensure!(
            rows(&progress["tracks"]).len() == workshops.len() + 1
                && !text.contains("自选语料.csv")
                && !text.contains(notes::TITLE)
                && !text.contains(notes::BODY)
                && !text.contains("NOTE-T01"),
            "practice progress is incomplete or contains private import data"
        );
        fs::write(
            self.output.join(filename),
            serde_json::to_vec_pretty(&progress)?,
        )?;
        Ok(())
    }

    async fn follow_sidebar(&self, label: &str, cx: &mut AsyncApp) -> Result<()> {
        let Some(page) = self.update(cx, |s, _, _| s.workshop_navigation())? else {
            return Ok(());
        };
        let step = self.update(cx, |s, _, _| s.coach.step_number())?;
        self.frame(&format!("paths-entry-{label}"), cx).await?;
        ensure!(
            self.visible_target("coach-do", 0, cx).is_err()
                && self.visible_target("coach-locate", 0, cx).is_err()
                && self.update(cx, |s, _, _| s.coach_points_to(page) && s.editor.is_none())?,
            "{label} can bypass the actual sidebar button"
        );
        self.press_tour_target(crate::coach::Subject::Page(page), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.step_number() == step
                && s.page == page
                && s.editor.is_none()
                && s.files.is_none())?,
            "{label} opened another control when navigating"
        );
        self.frame(&format!("paths-page-{label}"), cx).await
    }

    /// Read-only dialogs use the unmodified application while they are
    /// open. The Next control becomes available after dismissing them.
    async fn acknowledge_stop(&self, cx: &mut AsyncApp) -> Result<()> {
        ensure!(self.update(cx, |s, _, _| s.workshop_ready() == Some(true))?);
        self.coach_card_button("coach-do", cx)?;
        self.ready(cx).await
    }

    async fn workshop_control(&self, label: &str, cx: &mut AsyncApp) -> Result<()> {
        ensure!(
            self.visible_target("coach-do", 0, cx).is_err(),
            "{label}: shortcut replaced an ordinary control"
        );
        let id = self
            .update(cx, |s, _, _| s.coach_target())?
            .with_context(|| format!("{label}: no workbench target"))?;
        if self.update(cx, |s, _, _| s.orb_control_bounds(id).is_none())?
            && self.visible_target("coach-locate", 0, cx).is_ok()
        {
            self.coach_card_button("coach-locate", cx)?;
            self.ready(cx).await?;
        }
        self.frame(&format!("paths-control-{label}"), cx).await?;
        match id {
            "guide-open" => self.key("f1", cx)?,
            "settings-monitor" => self.key("ctrl-shift-m", cx)?,
            "check-workflow" => self.key("ctrl-k", cx)?,
            _ => self
                .press_tour_target(crate::coach::Subject::Control(id.into()), cx)
                .await
                .with_context(|| format!("{label}: click the normal {id} control"))?,
        }
        self.ready(cx).await?;
        Ok(())
    }

    async fn path_action(&self, step: usize, label: &str, cx: &mut AsyncApp) -> Result<()> {
        self.follow_sidebar(label, cx).await?;
        let mut expected = step;
        match self.update(cx, |s, _, _| s.workshop_ready())? {
            None => self.coach_card_button("coach-do", cx)?,
            Some(true) => self.acknowledge_stop(cx).await?,
            Some(false) => {
                self.workshop_control(label, cx).await?;
                if self.update(cx, |s, _, _| s.workshop_ready() == Some(true))? {
                    if self.update(cx, |s, _, _| {
                        s.editor.is_some() || s.guide.is_some() || s.monitor.panel.is_some()
                    })? {
                        expected -= 1;
                    } else {
                        self.frame(&format!("paths-observed-{label}"), cx).await?;
                        self.acknowledge_stop(cx).await?;
                    }
                }
            }
        }
        self.frame(&format!("paths-{label}"), cx).await?;
        self.coach_step(expected, cx)
            .await
            .with_context(|| format!("after {label}"))?;
        ensure!(
            self.update(cx, |s, _, _| s.coach.lesson()
                && s.coach.active_course().is_none()
                && !s.practice_visible())?,
            "{label} switched to an example or autoplay"
        );
        Ok(())
    }

    fn expect_dialog(&self, title: &str, cx: &mut AsyncApp) -> Result<()> {
        let actual = self.update(cx, |s, _, _| {
            s.editor.as_ref().map(|e| e.form.title.clone())
        })?;
        ensure!(
            actual.as_deref() == Some(title),
            "expected {title}, saw {actual:?}"
        );
        Ok(())
    }

    async fn finish_path(&self, cx: &mut AsyncApp) -> Result<()> {
        if self.update(cx, |s, _, _| s.editor.is_some())? {
            self.key("escape", cx)?;
            self.ready(cx).await?;
        }
        if self.update(cx, |s, _, _| s.workshop_ready() == Some(true))? {
            self.acknowledge_stop(cx).await?;
        }
        capture::checked_click(self.h, "coach-do", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.coach.visible() && s.editor.is_none())?,
            "the completion button did not close the current path"
        );
        Ok(())
    }

    async fn personal_import(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::checked_click(self.h, "coach-personal", 0, (24., 16.), cx)?;
        self.coach_step(1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.accepts_files()
                && !s.import.active
                && s.import.paths.is_empty()
                && s.coach_instruction().contains("「选择文件」")
                && s.coach_target() == Some("import")
                && s.coach.active_course().is_none())?,
            "personal mode should wait for the user's files"
        );
        let file = self.output.join("自选语料.csv");
        notes::write(&file)?;
        let position = point(px(680.), px(424.));
        for cancel in [true, false] {
            capture::file_drop(
                self.h,
                FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(vec![file.clone()].into()),
                },
                cx,
            )?;
            capture::file_drop(self.h, FileDropEvent::Pending { position }, cx)?;
            if !cancel {
                capture::save_frame(self.h, self.output.join("paths-user-drop.png"), cx)?;
            }
            capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
            self.coach_step(2, cx).await?;
            if cancel {
                self.path_action(3, "user-review-before-cancel", cx).await?;
                capture::checked_click(self.h, "back-corpus", 0, (12., 12.), cx)?;
                self.frame("paths-user-preview-cancelled", cx).await?;
                self.coach_step(1, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| !s.import.active
                        && s.import.paths.is_empty()
                        && s.ws.corpus.is_empty()
                        && s.project().is_some_and(|p| p.source_files.is_empty()))?,
                    "cancelling a reviewed preview imported data or retained staged files"
                );
            }
        }
        self.frame("paths-user-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.paths == [file.clone()]
                && notes::preview(&s.import.preview)
                && s.ws.corpus.is_empty())?,
            "the user's file did not stop at preview"
        );
        self.coach_step(2, cx).await?;
        self.frame("paths-user-map", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("paths-compact-user-review", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let text = s.coach_instruction();
                s.editor.is_none()
                    && s.ws.corpus.is_empty()
                    && [
                        notes::TITLE,
                        "第三条 城市",
                        "title → text",
                        "title → abstract",
                    ]
                    .into_iter()
                    .all(|part| text.contains(part))
            })?,
            "the overlay must show real text and columns without a second mapping form"
        );
        self.path_action(3, "compact-user-confirm", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.ws.corpus.is_empty()
                && s.project().is_some_and(|p| p.source_files.is_empty()))?,
            "approving the mapping also imported the file"
        );
        capture::checked_click(self.h, "confirm-import", 0, (16., 12.), cx)?;
        self.frame("paths-compact-user-import", cx).await?;
        self.coach_step(4, cx).await?;
        let imported = self.update(cx, |s, _, _| s.ws.clone())?;
        notes::check_import(&imported, &file)?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.graph.draft.nodes.is_empty())?,
            "the personal import did not end in an empty workflow"
        );
        Ok(())
    }

    async fn personal_nodes(&self, kinds: &[&str], cx: &mut AsyncApp) -> Result<()> {
        if self.update(cx, |s, _, _| s.graph.tree_hidden)? {
            capture::checked_click(self.h, "workflow-objects", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
        }
        for &kind in kinds {
            let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            capture::checked_click(self.h, "add-node", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
            self.library_pick(kind, &format!("paths-picker-{kind}"), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == before)?,
                "browsing the node library edited the workflow before submission"
            );
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.nodes.len()
                    == before.nodes.len() + 1
                    && s.graph.draft.nodes.iter().any(|n| n.node_type == kind)
                    && s.graph.draft.edges == before.edges)?,
                "expected one new {kind} and no automatic connections"
            );
        }
        Ok(())
    }

    async fn personal_links(&self, cx: &mut AsyncApp) -> Result<()> {
        for (from, to) in [
            ("corpus_input", "clean_text"),
            ("clean_text", "normalize_text"),
            ("normalize_text", "tokenize"),
            ("tokenize", "apply_dictionary_rules"),
            ("apply_dictionary_rules", "filter_terms"),
            ("filter_terms", "frequency_statistics"),
            ("frequency_statistics", "save_csv"),
            ("dictionary_input", "apply_dictionary_rules"),
        ] {
            let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            let node = |kind: &str| {
                before
                    .nodes
                    .iter()
                    .find(|n| n.node_type == kind)
                    .with_context(|| format!("missing {kind}"))
            };
            let a = node(from)?;
            let b = node(to)?;
            if self.update(cx, |s, _, _| s.graph.selected != a.node_id)? {
                let row = format!("tree-{}", a.node_id);
                capture::checked_click(self.h, &row, 0, (16., 14.), cx)?;
                self.ready(cx).await?;
            }
            capture::checked_click(self.h, "connect", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
            let choose = self.update(cx, |s, _, _| -> Result<_> {
                let pair = s
                    .editor
                    .as_ref()
                    .context("missing link form")?
                    .form
                    .fields
                    .iter()
                    .find(|f| f.key == "pair")
                    .context("missing link options")?;
                ensure!(s.graph.selected == a.node_id && s.graph.draft == before);
                Ok(pair.value.is_empty())
            })??;
            if choose {
                let dest = format!("→ {} · ", b.label);
                self.manual_pick("pair", |_, title| title.contains(&dest), None, cx)
                    .await?;
            }
            self.frame(&format!("paths-link-{from}"), cx).await?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.edges.len()
                    == before.edges.len() + 1
                    && s.graph
                        .draft
                        .edges
                        .iter()
                        .any(|e| e.from_node == a.node_id && e.to_node == b.node_id))?,
                "wanted exactly one connection {from} → {to}"
            );
        }
        Ok(())
    }

    async fn personal_results(&self, cx: &mut AsyncApp) -> Result<(String, String)> {
        self.key("ctrl-5", cx)?;
        self.ready(cx).await?;
        self.personal_nodes(&["corpus_input", "dictionary_input"], cx)
            .await?;
        self.frame("paths-compact-user-inputs", cx).await?;
        self.coach_step(5, cx).await?;
        self.key("ctrl-s", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.dirty
                && s.graph.draft.nodes.len() == 2
                && s.ws.workflow() == Some(&s.graph.draft))?,
            "early Ctrl+S did not save the two input nodes"
        );
        self.frame("compact-user-saved-inputs", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        // Leave the coach, add a real node, then resume without duplicating it.
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        self.coach_collapsed(cx)?;
        self.personal_nodes(&["clean_text"], cx).await?;
        capture::checked_click(self.h, "coach-open", 0, (26., 26.), cx)?;
        self.ready(cx).await?;
        if !self.update(cx, |s, _, _| s.coach.lesson())? {
            self.coach_card_button("coach-resume", cx)?;
        }
        self.coach_step(5, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.dirty
                && s.graph.draft.nodes.len() == 3
                && s.coach_instruction().contains("统一正文写法"))?,
            "resuming the personal lesson ignored an independent edit"
        );
        self.personal_nodes(
            &[
                "normalize_text",
                "tokenize",
                "apply_dictionary_rules",
                "filter_terms",
            ],
            cx,
        )
        .await?;
        self.frame("paths-user-preprocess", cx).await?;
        self.coach_step(6, cx).await?;
        self.personal_nodes(&["frequency_statistics", "save_csv"], cx)
            .await?;
        self.frame("paths-user-analyze", cx).await?;
        self.coach_step(7, cx).await?;
        self.key("ctrl-z", cx)?;
        self.coach_step(6, cx).await?;
        self.key("ctrl-y", cx)?;
        self.coach_step(7, cx).await?;
        self.personal_links(cx).await?;
        self.frame("paths-user-wire", cx).await?;
        self.coach_step(8, cx).await?;
        self.key("l", cx)?;
        self.frame("paths-user-layout", cx).await?;
        self.coach_step(9, cx).await?;
        self.key("ctrl-s", cx)?;
        self.frame("paths-user-save", cx).await?;
        self.coach_step(10, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.nodes.len() == 9
                && s.graph.draft.edges.len() == 8
                && !s.graph.dirty
                && s.ws.workflow() == Some(&s.graph.draft))?,
            "the saved personal workflow should contain the nine manual nodes and eight connections"
        );
        self.key("f5", cx)?;
        self.frame("paths-user-run", cx).await?;
        self.coach_step(11, cx).await?;
        if let Some(index) = self.update(cx, |s, _, _| {
            (s.analysis.key != TABLE)
                .then(|| s.result_choices().iter().position(|&v| v == TABLE))
                .flatten()
        })? {
            capture::checked_click(self.h, "result-picker", 0, (24., 14.), cx)?;
            self.ready(cx).await?;
            self.key("home", cx)?;
            for _ in 0..index {
                self.key("down", cx)?;
            }
            self.key("enter", cx)?;
        }
        self.frame("paths-user-first-row", cx).await?;
        let (run, first) = self.update(cx, |s, _, _| -> Result<_> {
            let p = s.project().context("missing personal project")?;
            let r = p.latest().context("missing personal run")?;
            let first = &p.results[TABLE][0];
            ensure!(
                p.run_history.len() == 1
                    && r["status"] == "completed"
                    && r["processed_document_count"] == 18
                    && s.page == Page::Results
                    && s.analysis.quick.is_none()
                    && s.analysis.key == TABLE
                    && notes::first_frequency(first)
                    && s.selected().is_some_and(|v| v["term"] == first["term"]),
                "the selected frequency row does not belong to this run"
            );
            Ok((field(r, "run_id").to_owned(), first.clone()))
        })??;
        self.update(cx, |s, w, cx| {
            s.search.update(cx, |q, cx| q.set_value(notes::TERM, w, cx))
        })?;
        self.frame("paths-user-filtered", cx).await?;
        let selected = self
            .update(cx, |s, _, _| s.selected().map(|r| r.into_owned()))?
            .context("no filtered row")?;
        ensure!(
            selected["term"] == notes::TERM
                && selected["term"] != first["term"]
                && self.update(cx, |s, _, _| s
                    .coach_instruction()
                    .contains(field(&selected, "term")))?,
            "the assistant still describes the unfiltered first row"
        );
        self.key("ctrl-e", cx)?;
        self.frame("paths-user-evidence", cx).await?;
        self.coach_step(12, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |reader| {
                    let data = &reader.data;
                    data.run_id.as_deref() == Some(run.as_str())
                        && data.result_key == TABLE
                        && selected["term"] == data.target.term
                        && selected["tf"] == data.occurrences
                        && selected["df"] == data.documents.len()
                        && notes::evidence(data, &s.ws.corpus)
                }
            ))?,
            "the evidence does not explain the selected frequency and document counts"
        );
        Ok((run, field(&first, "term").to_owned()))
    }

    async fn personal_export_form(&self, frame: &str, cx: &mut AsyncApp) -> Result<()> {
        let highlight = self.visible_target("orb-highlight", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.orb_control_bounds("export")
                == Some(highlight))?,
            "the coach did not point to the ordinary export button"
        );
        capture::checked_click(self.h, "orb-highlight", 0, (16., 12.), cx)?;
        self.frame(frame, cx).await?;
        self.coach_step(13, cx).await
    }

    async fn personal_export(&self, run: &str, term: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("escape", cx)?;
        self.coach_step(13, cx).await?;
        self.personal_export_form("paths-user-export-options", cx)
            .await?;
        self.expect_dialog("导出本次运行", cx)?;
        self.key("escape", cx)?;
        self.coach_step(13, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none() && s.export.is_none())?,
            "closing the export form produced an export"
        );
        self.personal_export_form("paths-user-export-retry", cx)
            .await?;
        self.expect_dialog("导出本次运行", cx)?;
        for key in ["xlsx", "csv", "png", "html"] {
            let enabled = self
                .update(cx, |s, _, _| {
                    s.editor
                        .as_ref()?
                        .form
                        .fields
                        .iter()
                        .find(|item| item.key == key)
                        .map(|item| item.value == "true")
                })?
                .with_context(|| format!("missing {key} checkbox"))?;
            if enabled != (key == "csv") {
                capture::checked_click(self.h, &format!("form-switch-{key}"), 0, (12., 12.), cx)?;
                self.ready(cx).await?;
            }
        }
        self.frame("paths-user-csv-only", cx).await?;
        self.submit(cx).await?;
        self.frame("paths-user-export-receipt", cx).await?;
        let export = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("no export receipt")?;
        let files = rows(&export["files"]);
        ensure!(
            export["run_id"] == run
                && rows(&export["missing_formats"]).is_empty()
                && !files.is_empty()
                && files.iter().all(|f| field(f, "path").ends_with(".csv")
                    && std::path::Path::new(field(f, "path")).is_file()),
            "export did not honor the user's CSV-only selection"
        );
        let table = PathBuf::from(field(&export, "export_dir")).join("frequency_table.csv");
        let csv = fs::read_to_string(table)?;
        ensure!(
            csv.lines()
                .nth(1)
                .is_some_and(|line| line.starts_with(&format!("{term},33,12,")))
                && csv.lines().any(|line| line.starts_with("乘客,7,4,")),
            "the exported CSV must include the first and inspected terms with their exact counts"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.frame("paths-user-complete", cx).await?;
        self.coach_step(14, cx).await?;
        self.finish_path(cx).await
    }

    async fn choose_workshop(
        &self,
        query: &'static str,
        label: &str,
        page: Page,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.key("f2", cx)?;
        self.ready(cx).await?;
        capture::checked_click(self.h, "coach-search-scope", 4, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let finder = s.find.as_ref().context("missing exercise finder")?;
            finder
                .input
                .update(cx, |input, cx| input.set_value(query, w, cx));
            Ok(())
        })??;
        self.frame(&format!("paths-find-{label}"), cx).await?;
        let origin = self.update(cx, |s, _, _| s.page)?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == origin && s.editor.is_none())?,
            "choosing {label} changed pages before the user clicked the sidebar"
        );
        self.follow_sidebar(label, cx).await?;
        self.frame(&format!("paths-start-{label}"), cx).await?;
        self.coach_step(1, cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none()
                && s.coach.lesson()
                && s.coach.active_course().is_none()
                && s.page == page)?,
            "searching for {query} did not start this practice"
        );
        Ok(())
    }

    async fn history_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        self.choose_workshop(HISTORY, "history", Page::History, cx)
            .await?;
        for (next, label, tab) in [
            (2, "execution-plan", 5),
            (3, "node-records", 1),
            (4, "artifacts", 3),
        ] {
            self.path_action(next, label, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::History
                    && s.history.index == 0
                    && s.history.tab == tab
                    && (if tab == 5 {
                        s.project().and_then(Project::latest).is_some_and(|run| {
                            // A single analysis does not require a fused group.
                            let plan = &run["execution_plan"];
                            let batches = rows(&plan["batches"]);
                            plan["document_count"] == s.ws.corpus.len()
                                && s.graph.draft.nodes.iter().all(|node| {
                                    batches.iter().any(|batch| {
                                        rows(batch).iter().any(|id| id == &node.node_id)
                                    })
                                })
                        })
                    } else {
                        !s.grid.items.visible.is_empty()
                    }))?,
                "saved run has no data for {label}"
            );
        }
        let artifact = self
            .update(cx, |s, _, _| s.selected().map(|r| r.into_owned()))?
            .context("no archived item selected")?;
        self.path_action(5, "artifact-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.history.tab == 4
                && !s.history.artifact_id.is_empty()
                && artifact["artifact_id"] == s.history.artifact_id
                && artifact["preview_rows"]
                    .as_u64()
                    .is_some_and(|n| s.record_count() == n.min(60) as usize))?,
            "the preview did not match the selected archive"
        );
        self.finish_path(cx).await
    }

    async fn quick_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (724., 501.), cx).await?;
        self.choose_workshop(QUICK, "quick", Page::Corpus, cx)
            .await?;
        self.path_action(2, "compact-quick-all", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.visible.len() == 18
                && s.query.is_empty())?,
            "the exercise did not select all documents"
        );
        self.path_action(2, "compact-quick-options", cx).await?;
        self.expect_dialog("快速统计 · 18 篇", cx)?;
        self.enter("min_term_frequency", "2", cx)?;
        self.submit(cx).await?;
        self.frame("paths-compact-quick-result", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Results
                && s.analysis.key == TABLE
                && s.analysis
                    .quick
                    .as_ref()
                    .is_some_and(|v| v["document_count"] == 18
                        && v["options"]["min_term_frequency"] == 2
                        && rows(&v["results"][TABLE])
                            .iter()
                            .any(|row| row["term"] == STOPWORD
                                && row["tf"] == 20
                                && row["df"] == 18)
                        && rows(&v["results"][TABLE])
                            .iter()
                            .all(|row| row["tf"].as_u64().is_some_and(|n| n >= 2)))
                && s.project().is_some_and(|p| p.run_history.len() == 1))?,
            "quick statistics ignored the filter or appended a formal run"
        );
        self.quick_chart(cx).await?;
        self.path_action(3, "compact-quick-ready", cx).await?;
        self.path_action(4, "compact-quick-details", cx).await?;
        self.expect_dialog("统计详情", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.value.contains("18 篇文档"))
                && e.form.fields.iter().any(|f| f.value.contains("最低词频 2"))))?,
            "quick statistics did not explain the actual scope and filter"
        );
        self.finish_path(cx).await?;
        capture::checked_click(self.h, "quick-actions", 0, (24., 16.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.analysis.quick.is_none())?,
            "returning from quick statistics did not release the temporary result"
        );
        Ok(())
    }

    // A short window has room for either view. A chart selection must
    // return to the corresponding table record, even for a reordered chart.
    async fn quick_chart(&self, cx: &mut AsyncApp) -> Result<()> {
        let (index, term) = self.update(cx, |s, _, _| -> Result<_> {
            ensure!(
                s.compact && !s.showing_chart(),
                "the compact quick result should open with a usable table"
            );
            let mut ranks = s
                .grid
                .items
                .visible
                .iter()
                .map(|&i| {
                    (
                        std::cmp::Reverse(s.cell(i, "tf").as_u64().unwrap_or_default()),
                        string(s.cell(i, "term")),
                        i,
                    )
                })
                .collect::<Vec<_>>();
            ranks.sort();
            let (_, term, index) = ranks.get(1).context("no second frequency rank")?;
            ensure!(
                !term.is_empty() && s.grid.items.selected != Some(*index),
                "the second bar must lead to a different term"
            );
            Ok((*index, term.clone()))
        })??;
        capture::checked_click(self.h, "chart-switch", 0, (12., 12.), cx)?;
        self.frame("paths-compact-quick-chart", cx).await?;
        self.assistant_clear(
            true,
            &[
                ("orb-reading", 0),
                ("chart-switch", 0),
                ("quick-actions", 1),
            ],
            cx,
        )?;
        ensure!(
            self.update(cx, |s, _, _| s.showing_chart()
                && s.analysis.plot_size() > 1)?,
            "the compact chart switch did not reveal the ranked bars"
        );
        capture::checked_click(self.h, "result-bars", 1, (12., 12.), cx)?;
        self.frame("paths-compact-quick-selected", cx).await?;
        self.assistant_clear(
            true,
            &[
                ("result-selected-row", 0),
                ("chart-switch", 0),
                ("quick-actions", 1),
                ("result-number-columns", 0),
                ("result-number-columns", 1),
                ("result-number-columns", 2),
            ],
            cx,
        )?;
        ensure!(
            self.update(cx, |s, _, _| !s.showing_chart()
                && s.analysis.quick.is_some()
                && s.grid.items.selected == Some(index)
                && s.selected().is_some_and(|row| row["term"] == term))?,
            "clicking the second frequency bar did not return to {term} in the table"
        );
        self.key("ctrl-f", cx)?;
        self.frame("paths-compact-quick-search", cx).await?;
        ensure!(self.update(cx, |s, w, cx| s.search.focus_handle(cx).is_focused(w))?);
        self.assistant_clear(true, &[("grid-search", 0), ("result-selected-row", 0)], cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        Ok(())
    }

    async fn dictionary_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        const SHEET: &str = "法规通用词";
        const NOTE: &str = "18 条摘录都出现，不用于区分主题";
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.choose_workshop(DICTIONARY, "dictionary", Page::Dictionary, cx)
            .await?;
        self.path_action(2, "stopwords", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.dict.kind == "stopwords"
                && s.edit_target().is_none())?,
            "the blank project already had an editable stopword sheet"
        );
        self.path_action(2, "new-sheet", cx).await?;
        self.expect_dialog("新建词表", cx)?;
        self.enter("name", SHEET, cx)?;
        self.submit(cx).await?;
        self.path_action(3, "sheet-created", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.edit_target().is_some_and(|sheet| sheet
                .name
                == SHEET
                && sheet.id == s.dict.table
                && sheet.enabled
                && sheet.entry_count == 0))?,
            "new sheet was not selected or already contained terms"
        );
        self.path_action(3, "new-stopword", cx).await?;
        self.expect_dialog("添加词条", cx)?;
        self.enter("source", STOPWORD, cx)?;
        self.enter("notes", NOTE, cx)?;
        self.submit(cx).await?;
        self.path_action(4, "stopword-saved", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.dict.kind == "stopwords"
                && s.dict.loaded["id"] == s.dict.table
                && rows(&s.dict.loaded["entries"]).len() == 1
                && s.selected().is_some_and(|row| row["source"] == STOPWORD
                    && row["notes"] == NOTE
                    && row["enabled"] == true))?,
            "worksheet did not retain the saved stopword, note and enabled state"
        );
        self.path_action(5, "stopword-details", cx).await?;
        self.expect_dialog("词条详情", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.value == STOPWORD)
                && e.form.fields.iter().any(|f| f.value == NOTE)))?,
            "the entry inspector did not show the saved word and note"
        );
        self.finish_path(cx).await
    }
}
