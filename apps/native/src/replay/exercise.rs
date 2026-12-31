use super::*;
use capture::Pointer;

mod volume;

impl Host {
    pub(super) async fn saved_network(&self, cx: &mut AsyncApp) -> Result<()> {
        let (center, neighbors, run) = self.update(cx, |s, _, _| {
            let center = s
                .selected()
                .map(|r| string(&r[if s.analysis.flip { "term_b" } else { "term_a" }]))
                .unwrap_or_default();
            let neighbors = s.chart_choices().map(|(i, _)| i).collect::<Vec<_>>();
            let run = s
                .project()
                .and_then(Project::latest)
                .map(|v| string(&v["run_id"]))
                .unwrap_or_default();
            (center, neighbors, run)
        })?;
        ensure!(
            !center.is_empty() && !neighbors.is_empty() && !run.is_empty(),
            "missing chart source"
        );
        self.click("save-current-chart", 0, cx)?;
        self.frame("network-saved", cx).await?;
        let reply = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("missing current chart receipt")?;
        ensure!(
            reply["chart_export"] == true && reply["run_id"] == run,
            "report export substituted for the current chart"
        );
        let dir = PathBuf::from(field(&reply, "export_dir"));
        let data: Value = serde_json::from_slice(&fs::read(dir.join("当前图.json"))?)?;
        let graph = &data["view"]["plot"];
        let limit = graph["limit"].as_u64().context("missing graph capacity")? as usize;
        let saved = rows(&graph["links"])
            .iter()
            .map(|v| v["index"].as_u64().map(|x| x as usize))
            .collect::<Option<Vec<_>>>();
        ensure!(
            graph["kind"] == "network"
                && graph["center"] == center
                && data["source"]["run_id"] == run
                && saved.as_deref() == Some(&neighbors[..limit.min(neighbors.len())])
                && fs::read_to_string(dir.join("当前图.svg"))?.contains(&center)
                && fs::read(dir.join("当前图.png"))?.starts_with(b"\x89PNG\r\n\x1a\n"),
            "saved network missed the center, current order, or visible links"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        Ok(())
    }

    pub(super) fn gesture(
        &self,
        start: Point<Pixels>,
        end: Point<Pixels>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                for (e, at) in [
                    (Pointer::Move, start),
                    (Pointer::Down, start),
                    (Pointer::Drag, end),
                    (Pointer::Up, end),
                ] {
                    e.dispatch(at, w, cx);
                    w.draw(cx).clear(cx);
                }
            })
        })
    }
    pub(super) fn enter(&self, key: &str, value: &str, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.editor
                .as_mut()
                .context("editor not open")?
                .fill(key, value.to_string(), w, cx)
        })?
    }
    pub(super) async fn submit(&self, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        self.click("form-submit", 0, cx)?;
        self.ready(cx).await?;
        if let Some(err) = self.update(cx, |s, _, _| {
            s.editor.as_ref().and_then(|e| e.error.clone())
        })? {
            anyhow::bail!("submission failed: {err}")
        }
        Ok(())
    }
    pub(super) async fn graph_gestures(&self, cx: &mut AsyncApp) -> Result<()> {
        let (stage, map, center, cam) = self.update(cx, |s, _, _| s.graph.probe())?;
        ensure!(
            f32::from(stage.size.width) > 340. && f32::from(map.size.height) > 50.,
            "canvas or minimap missing"
        );
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        if !original.nodes.is_empty() && stage.contains(&center) {
            self.gesture(center, center + point(px(38.), px(41.)), cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.dirty && s.graph.draft != original)?,
                "node drag failed"
            );
            self.key("ctrl-z", cx)?;
            ensure!(
                self.update(cx, |s, _, _| !s.graph.dirty && s.graph.draft == original)?,
                "undo failed"
            );
            self.key("ctrl-y", cx)?;
            ensure!(self.update(cx, |s, _, _| s.graph.dirty)?, "redo failed");
            self.key("ctrl-z", cx)?;
        }
        let empty = stage.origin + point(px(112.), stage.size.height - px(92.));
        self.gesture(empty, empty + point(px(45.), px(-12.)), cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.probe().3 != cam && !s.graph.dirty)?,
            "pan did not move the viewport"
        );
        self.gesture(map.center(), map.center(), cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original && !s.graph.dirty)?,
            "camera changed graph"
        );
        self.frame("map", cx).await?;
        let start = self.update(cx, |s, _, _| s.graph.probe().3)?;
        self.gesture(map.center(), map.center() + point(px(18.), px(4.)), cx)?;
        let dragged = self.update(cx, |s, _, _| s.graph.probe().3)?;
        ensure!(
            dragged[0] < start[0] - 20. && dragged[1] < start[1] && dragged[2] == start[2],
            "minimap drag failed {start:?} {dragged:?}"
        );
        self.frame("map-drag", cx).await?;
        let wheel = |cx: &mut AsyncApp, shift: bool, control: bool, dy: f32| {
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    let position = map.center();
                    Pointer::Move.dispatch(position, w, cx);
                    w.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position,
                            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                            modifiers: Modifiers {
                                shift,
                                control,
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                })
            })
        };
        wheel(cx, false, false, -24.)?;
        let vertical = self.update(cx, |s, _, _| s.graph.probe().3)?;
        ensure!(
            vertical[1] < dragged[1] && vertical[0] == dragged[0] && vertical[2] == dragged[2],
            "minimap wheel must pan, not change zoom"
        );
        wheel(cx, true, false, -24.)?;
        let horizontal = self.update(cx, |s, _, _| s.graph.probe().3)?;
        ensure!(
            horizontal[0] < vertical[0]
                && horizontal[1] == vertical[1]
                && horizontal[2] == vertical[2],
            "Shift+wheel did not pan horizontally"
        );
        wheel(cx, false, true, 32.)?;
        let moved = self.update(cx, |s, _, _| s.graph.probe().3)?;
        ensure!(moved[2] > horizontal[2], "Ctrl+wheel did not zoom in");
        let handle = map.origin + point(px(78.), px(6.));
        let delta = point(px(-54.), px(-70.));
        self.gesture(handle, handle + delta, cx)?;
        let (_, shifted, _, after) = self.update(cx, |s, _, _| s.graph.probe())?;
        ensure!(
            shifted.origin.x < map.origin.x - px(50.)
                && shifted.origin.y < map.origin.y - px(65.)
                && moved == after,
            "map handle failed to move the panel"
        );
        self.frame("map-moved", cx).await?;
        self.gesture(handle + delta, handle, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original && !s.graph.dirty)?,
            "navigator edits must stay transient"
        );
        Ok(())
    }

    async fn quick_statistics(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click("destinations", 3, cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.search
                .update(cx, |input, cx| input.set_value("数据", w, cx))
        })?;
        self.ready(cx).await?;
        let count = self.update(cx, |s, _, _| s.grid.items.visible.len())?;
        ensure!(
            (1..18).contains(&count),
            "corpus query did not filter records"
        );
        self.click("quick", 0, cx)?;
        self.enter("keyword_method", "yake", cx)?;
        self.enter("yake_include_title", "true", cx)?;
        self.enter("yake_include_keywords", "true", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let editor = s.editor.as_ref().unwrap();
                editor.scroll_to(330.);
                let keys = editor.visible_keys();
                [
                    "yake_include_title",
                    "yake_include_keywords",
                    "yake_max_words",
                    "_kw_body",
                    "_kw_title",
                    "_kw_keywords",
                    "top_k_per_doc",
                    "top_k_project",
                    "project_scoring",
                    "project_min_docs",
                ]
                .iter()
                .all(|key| keys.contains(key))
                    && !keys.contains(&"rank_window")
            })?,
            "YAKE quick form is missing its active inputs or source preview"
        );
        self.frame("quick-yake-sources", cx).await?;
        self.enter("yake_include_title", "false", cx)?;
        self.enter("yake_include_keywords", "false", cx)?;
        ensure!(
            self.update(cx, |s, _, _| {
                let editor = s.editor.as_ref().unwrap();
                editor.scroll_to(0.);
                let keys = editor.visible_keys();
                keys.contains(&"_kw_body")
                    && !keys.contains(&"_kw_title")
                    && !keys.contains(&"_kw_keywords")
            })?,
            "YAKE preview kept disabled sources"
        );
        self.enter("keyword_method", "positionrank", cx)?;
        self.enter("similarity_method", "dice", cx)?;
        self.enter("min_similarity", "0.01", cx)?;
        self.frame("quick-form", cx).await?;
        self.enter("cooccurrence_window", "0", cx)?;
        self.click("form-submit", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.error.is_some()))?,
            "bad threshold accepted"
        );
        self.enter("cooccurrence_window", "5", cx)?;
        self.submit(cx).await?;
        self.frame("quick-results", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(
                |m| m["document_count"] == count
                    && m["engine"] == "textflow-compute"
                    && m["keyword_label"] == "PositionRank"
                    && m["options"]["similarity_method"] == "dice"
                    && m["result_counts"]["topic_summary_table"] == 0
                    && m["results"]["similarity_table"][0]["similarity_method"] == "dice"
                    && m["enabled_rules"].as_u64().unwrap_or(0) > 0
            ) && s.page == Page::Results
                && s.analysis.key == "frequency_table"
                && s.project().unwrap().run_history.is_empty())?,
            "quick mode did not analyze the current selection"
        );
        self.click("read-evidence", 0, cx)?;
        self.frame("quick-context", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |v| v.data.run_id.is_none()
                    && !v.data.documents.is_empty()
                    && v.data.documents.len() <= count
            ))?,
            "quick concordance did not honor the document selection"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        for (key, label) in [
            ("keyword_result", "quick-keywords"),
            ("clustering_result", "rapid-clusters"),
            ("document_group_summary", "rapid-document-groups"),
            ("institution_group_summary", "rapid-institution-groups"),
            ("similarity_table", "similarity"),
        ] {
            self.update(cx, |s, w, cx| s.choose_result(key.into(), w, cx))?;
            self.frame(label, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.analysis.key == key && !s.data().is_empty())?,
                "missing rapid output {key}"
            );
            if key == "keyword_result" {
                self.key("ctrl-e", cx)?;
                self.frame("quick-keyword-context", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                        |view| view.data.occurrences > 0
                            && view.data.documents.len() == 1
                            && view.data.run_id.is_none()
                    ))?,
                    "quick keyword could not be located in its source"
                );
                self.key("escape", cx)?;
                self.ready(cx).await?;
            }
        }
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-similarity", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| {
            s.choose_result("term_document_table".into(), w, cx)
        })?;
        self.ready(cx).await?;
        ensure!(
            self.update(
                cx,
                |s, _, _| s.analysis.quick.as_ref().unwrap()["result_counts"]["term_document_table"]
                    == s.data().len()
                    && s.data().len() > 50
            )?,
            "automatic table loading incomplete"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-quick", cx).await?;
        self.click("quick-actions", 1, cx)?;
        self.frame("compact-quick-export-form", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .title
                == "导出快速统计"
                && e.form.detail.contains("预计 1 个文件")
                && e.form
                    .fields
                    .iter()
                    .any(|f| f.key == "scope" && f.value == "current")))?,
            "quick export must preview the scope before writing"
        );
        self.submit(cx).await?;
        self.frame("quick-export-current", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref().is_some_and(|e| rows(
                &e["files"]
            )
            .len()
                == 1
                && e["tables"][0]["rows"].as_u64().is_some_and(|n| n > 50)
                && PathBuf::from(field(e, "export_dir"))
                    .join("term_document_table.csv")
                    .is_file()))?,
            "quick export did not restrict output to the complete current table"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.click("quick-actions", 1, cx)?;
        self.ready(cx).await?;
        self.enter("scope", "full", cx)?;
        for key in ["xlsx", "html", "png", "json"] {
            self.enter(key, "true", cx)?;
        }
        self.frame("quick-export-form", cx).await?;
        self.submit(cx).await?;
        self.frame("quick-export", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref().is_some_and(|e| {
                let dir = PathBuf::from(field(e, "export_dir"));
                [
                    "report.json",
                    "audit_table.csv",
                    "filtered_documents.csv",
                    "tables.xlsx",
                    "report.html",
                ]
                .iter()
                .all(|p| dir.join(p).is_file())
            }))?,
            "missing native report"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.click("quick-resume", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.key == "keyword_method" && f.value == "positionrank")))?,
            "quick adjustment lost the keyword method"
        );
        self.enter("min_term_frequency", "2", cx)?;
        if count > 3 {
            self.enter("preview_three", "true", cx)?;
            self.submit(cx).await?;
            self.frame("compact-quick-trial", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(
                    |m| m["document_count"] == 3
                        && rows(&m["all_doc_ids"]).len() == count
                        && rows(&m["doc_ids"]) == &rows(&m["all_doc_ids"])[..3]
                        && rows(&m["stage_previews"]).len() == 3
                ) && s.editor.is_none()
                    && s.page == Page::Results)?,
                "trial did not keep a separate full selection"
            );
            self.ready(cx).await?;
            self.press_tour_target(crate::coach::Subject::Control("quick-trace".into()), cx)
                .await?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.confirm == "统计全部"))?,
                "open the trace to inspect before running on all documents"
            );
        }
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(
                |m| m["options"]["min_term_frequency"] == 2
                    && m["document_count"] == count
                    && m["form_values"]["preview_three"] == false
            ))?,
            "quick adjustment read result rows instead of the original corpus"
        );
        self.click("quick-resume", 1, cx)?;
        self.frame("compact-quick-draft", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.quick.is_some() && !s.graph.dirty)?,
            "cancelling conversion changed the graph or lost the temporary result"
        );
        self.click("quick-actions", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.query == "数据"
                && s.grid.items.visible.len() == count
                && s.analysis.quick.is_none()
                && s.project().unwrap().run_history.is_empty())?,
            "corpus filter not restored"
        );
        self.frame("scope-source", cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        self.click("corpus-to-flow", 0, cx)?;
        self.frame("scope-confirm", cx).await?;
        self.click("form-submit", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Workflow
                && s.graph.dirty
                && s.graph.draft.node(&s.graph.selected).is_some_and(|n| n
                    .node_type
                    == "corpus_input"
                    && n.config["mode"] == "selected_documents"
                    && rows(&n.config["selected_doc_ids"]).len() == count))?,
            "scope did not reach the input node"
        );
        self.key("ctrl-k", cx)?;
        self.frame("scope-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.label.contains("手动选择")
                    && f.value.contains(&format!("{count} / 18 篇")))))?,
            "preflight disagrees with corpus selection"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original
                && !s.graph.dirty
                && s.project().unwrap().run_history.is_empty())?,
            "draft scope was not reversible"
        );
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        self.quick_returns(&original, cx).await?;
        Ok(())
    }
    async fn quick_returns(&self, original: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.click("destinations", 3, cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.search
                .update(cx, |input, cx| input.set_value("数据", w, cx))
        })?;
        self.ready(cx).await?;
        self.update(cx, |s, _, cx| s.sort_grid_column("doc_id", cx))?;
        self.ready(cx).await?;
        let (indices, sort, ids) = self.update(cx, |s, _, _| {
            (
                s.grid.items.visible.clone(),
                s.grid.items.sort.clone(),
                s.grid
                    .items
                    .visible
                    .iter()
                    .map(|&i| s.ws.corpus[i]["doc_id"].clone())
                    .collect::<Vec<_>>(),
            )
        })?;
        ensure!(
            sort.is_some() && !indices.is_empty() && indices.len() < 18,
            "missing sorted corpus fixture"
        );
        for exit in ["sidebar", "shortcut", "draft"] {
            self.click("quick", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(|f| f.key == "min_term_frequency" && f.value == "2")))?,
                "{exit} lost the last successful settings"
            );
            if exit == "sidebar" {
                // Edit before hiding, so retaining only previously submitted
                // settings would lose the new value on the next run.
                self.enter("rank_window", "7", cx)?;
                self.enter("keywords", "false", cx)?;
            } else if exit == "shortcut" {
                self.enter("keywords", "true", cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                        ["yake_include_title", "yake_include_keywords"]
                            .iter()
                            .all(|&key| {
                                e.form
                                    .fields
                                    .iter()
                                    .any(|f| f.key == key && f.value == "false")
                            })
                    }))?,
                    "keyword source choices were lost across the trial and full retry"
                );
            }
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .analysis
                    .quick
                    .as_ref()
                    .is_some_and(|m| rows(&m["doc_ids"]) == ids))?,
                "{exit} lost document order"
            );
            ensure!(
                self.update(cx, |s, _, _| s.analysis.quick.as_ref().is_some_and(|m| {
                    if exit == "sidebar" {
                        m["options"]["keywords"] == false
                            && m["form_values"].get("rank_window").is_none()
                            && m.get("inactive_controls").is_none()
                    } else {
                        m["options"]["keyword_method"] == "positionrank"
                            && m["options"]["tuning"]["rank_window"] == 7
                    }
                }))?,
                "{exit} leaked or discarded the hidden keyword controls"
            );
            match exit {
                "sidebar" => self.click("destinations", 3, cx)?,
                "shortcut" => self.key("ctrl-3", cx)?,
                _ => {
                    self.click("quick-resume", 1, cx)?;
                    self.submit(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.page == Page::Workflow
                            && s.graph.dirty
                            && s.graph.draft.workflow_id != original.workflow_id
                            && s.graph
                                .draft
                                .nodes
                                .iter()
                                .any(|n| n.node_type == "corpus_input"
                                    && rows(&n.config["selected_doc_ids"]) == ids)
                            && s.graph
                                .draft
                                .nodes
                                .iter()
                                .any(|n| n.node_type == "keyword_extraction"
                                    && n.config["keyword_method"] == "positionrank"
                                    && n.config["rank_window"] == 7)
                            && s.graph
                                .draft
                                .nodes
                                .iter()
                                .any(|n| n.node_type == "filter_terms"
                                    && n.config["min_term_frequency"] == 2))?,
                        "quick conversion did not make a separate scoped draft"
                    );
                    self.key("ctrl-k", cx)?;
                    self.frame("quick-draft-check", cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                            .form
                            .fields
                            .iter()
                            .any(|f| f.value.contains(&format!("{} / 18 篇", indices.len())))
                            && e.form
                                .fields
                                .iter()
                                .any(|f| f.label.contains("差异") && f.value.contains("1 → 2"))))?,
                        "draft check omitted the filter or differences"
                    );
                    self.key("escape", cx)?;
                    self.ready(cx).await?;
                    self.key("ctrl-z", cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| !s.graph.dirty && &s.graph.draft == original)?,
                        "quick conversion did not undo atomically"
                    );
                    break;
                }
            }
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Corpus
                    && s.query == "数据"
                    && s.grid.items.sort == sort
                    && s.grid.items.visible == indices
                    && s.analysis.quick.is_none())?,
                "{exit} did not restore query, order and scope"
            );
        }
        Ok(())
    }
    pub(super) async fn audit_views(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click("destinations", 8, cx)?;
        self.frame("history", cx).await?;
        if self.update(cx, |s, _, _| {
            s.project().is_some_and(|p| p.latest().is_some())
        })? {
            self.click("history-tabs", 4, cx)?;
            self.frame("execution-plan", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.history.tab == 5)?,
                "plan tab failed"
            );
            capture::resize(self.h, (724., 501.), cx).await?;
            self.frame("compact-plan", cx).await?;
            if self.update(cx, |s, _, _| {
                s.project()
                    .and_then(|p| p.latest())
                    .is_some_and(|r| r["execution_plan"]["io"]["input_ms"].is_number())
            })? {
                self.click("plan-time", 0, cx)?;
                self.frame("timings", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_some())?,
                    "stage details did not open"
                );
                self.key("escape", cx)?;
                self.ready(cx).await?;
            }
            if let Some(index) = self.update(cx, |s, _, _| {
                let run = s.project()?.latest()?;
                rows(&run["node_runs"])
                    .iter()
                    .position(|n| n["fusion_group"].is_number())
            })? {
                self.update(cx, |s, w, cx| s.node_detail(index, w, cx))?;
                self.frame("fused-node", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.editor.is_some())?,
                    "missing execution details"
                );
                self.key("escape", cx)?;
            }
            capture::resize(self.h, (1280., 800.), cx).await?;
            self.ready(cx).await?;
            for (i, name) in [(1, "nodes"), (2, "logs"), (3, "artifacts")] {
                self.click("history-tabs", i, cx)?;
                self.frame(name, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.history.tab == i)?,
                    "wrong history tab"
                );
            }
            if self.update(cx, |s, _, _| s.selected().is_some())? {
                self.key("enter", cx)?;
                self.frame("artifact-preview", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.history.tab == 4)?,
                    "no artifact loaded"
                );
            }
        }
        self.click("destinations", 9, cx)?;
        self.frame("reviews", cx).await?;
        self.update(cx, |s, w, cx| s.new_review(w, cx))?;
        self.frame("review-form", cx).await?;
        self.key("escape", cx)?;
        self.click("destinations", 10, cx)?;
        self.frame("experiments", cx).await?;
        self.update(cx, |s, w, cx| s.new_experiment(w, cx))?;
        self.frame("experiment-form", cx).await?;
        self.key("escape", cx)?;
        self.key("ctrl-b", cx)?;
        self.frame("collapse", cx).await?;
        self.key("ctrl-b", cx)?;
        self.key("ctrl-2", cx)?;
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                appearance::set_material(Surface::Solid, w, cx);
                appearance::set_motion(Motion::Full, w, cx)
            })
        })?;
        self.frame("solid", cx).await?;
        // The rest of the exercise clicks through consecutive modal steps.
        // Restore the deterministic mode after testing the motion toggle.
        // A release build can finish a review while the confirmation layer
        // still consumes pointer events during its exit transition.
        self.update(cx, |_, w, cx| {
            appearance::set_motion(Motion::Reduced, w, cx)
        })?;
        Ok(())
    }
    // F5 starts a background inspection before dispatching the workflow.
    // Wait for the actual worker so both the stop and restart checks exercise
    // the running state, without waiting for the job to finish.
    async fn await_active_run(&self, cx: &mut AsyncApp) -> Result<()> {
        let mut armed = false;
        for _ in 0..250 {
            cx.background_executor()
                .timer(Duration::from_millis(8))
                .await;
            if cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    if !self.view.read(cx).control.is_running() {
                        return false;
                    }
                    w.refresh();
                    w.draw(cx).clear(cx);
                    true
                })
            })? {
                armed = true;
                break;
            }
        }
        ensure!(armed, "native run never offered cancellation");
        Ok(())
    }
    async fn stop_current(&self, cx: &mut AsyncApp) -> Result<()> {
        self.await_active_run(cx).await?;
        self.click("stop-run", 0, cx)?;
        self.ready(cx).await?;
        Ok(())
    }
    async fn teaching_overview(&self, cx: &mut AsyncApp) -> Result<()> {
        self.frame("first-home", cx).await?;
        let (key, value, count) = self
            .update(cx, |s, _, _| {
                let (key, top) = s.ws.corpus.top_sources();
                top.first().map(|(name, n)| (key, name.clone(), *n))
            })?
            .context("missing teaching metadata")?;
        self.click("top-terms", 0, cx)?;
        self.frame("first-group", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Corpus
                && s.grid.items.visible.len() == count
                && s.query.is_empty()
                && s.grid
                    .items
                    .visible
                    .iter()
                    .all(|&i| s.ws.corpus[i][key] == value))?,
            "overview did not open the exact document group"
        );
        self.click("destinations", 2, cx)?;
        self.ready(cx).await?;
        self.click("overview-sections", 4, cx)?;
        self.frame("first-check", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Workflow
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "原生工作流检查通过"))?,
            "first analysis check failed"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.click("destinations", 2, cx)?;
        self.ready(cx).await
    }

    async fn review_missing_year(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Corpus, w, cx);
            s.edit_document(None, w, cx);
        })?;
        self.enter("title", "码头和城市的联系", cx)?;
        self.enter("raw_text", "这条记录的年份需要从原始资料补全。", cx)?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| {
            s.notice.clear();
            s.go(Page::Overview, w, cx)
        })?;
        self.frame("coverage", cx).await?;
        self.click("coverage", 1, cx)?;
        self.frame("missing-year", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.scope
                == corpus::Scope::Missing("year")
                && s.page == Page::Corpus
                && s.grid.items.visible == [0])?,
            "missing year filter failed"
        );
        self.update(cx, |s, w, cx| s.edit_document(Some(0), w, cx))?;
        self.enter("year", "2024", cx)?;
        self.submit(cx).await?;
        self.frame("year-fixed", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.scope
                == corpus::Scope::Missing("year")
                && s.grid.items.visible.is_empty()
                && s.ws.corpus.len() == 1
                && s.ws.corpus[0]["year"] == 2024)?,
            "repair did not preserve the filter and clear the issue"
        );
        self.update(cx, |s, w, cx| {
            s.import.scope = corpus::Scope::All;
            s.send(
                Op::DeleteCorpusDocument,
                json!({"doc_id":s.ws.corpus[0]["doc_id"]}),
                w,
                cx,
            )
        })?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.notice.clear();
            s.go(Page::Overview, w, cx);
        })?;
        self.ready(cx).await
    }

    pub(super) async fn populate(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        self.teaching_overview(cx).await?;
        self.key("ctrl-n", cx)?;
        self.frame("new-project", cx).await?;
        self.click("form-submit", 0, cx)?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.error.is_some()))?,
            "empty title accepted"
        );
        self.enter("name", "城市与知识流动", cx)?;
        self.enter("description", "观察不同年份的研究主题与机构合作。", cx)?;
        self.select_starter(cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .project()
                .is_some_and(|p| p.name == "城市与知识流动")
                && s.ws.corpus.is_empty())?,
            "create project or empty state failed"
        );
        self.frame("empty", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-empty", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        self.review_missing_year(cx).await?;
        let path = self.output.join("研究记录.csv");
        fs::write(&path, include_str!("../../../../fixtures/native-smoke.csv"))?;
        let position = point(px(680.), px(424.));
        let enter = |paths: Vec<PathBuf>, cx: &mut AsyncApp| -> Result<()> {
            capture::file_drop(
                self.h,
                FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(paths.into()),
                },
                cx,
            )?;
            capture::file_drop(self.h, FileDropEvent::Pending { position }, cx)
        };
        let idle = |cx: &mut AsyncApp| {
            self.update(cx, |s, _, _| {
                s.import.paths.is_empty() && !s.import.active && s.busy.is_none()
            })
        };
        enter(vec![path.clone()], cx)?;
        capture::save_frame(self.h, self.output.join("drag.png"), cx)?;
        capture::file_drop(self.h, FileDropEvent::Exited, cx)?;
        ensure!(idle(cx)?, "drag exit changed the draft");
        enter(vec![path.clone()], cx)?;
        let away = point(px(22.), px(420.));
        capture::file_drop(self.h, FileDropEvent::Pending { position: away }, cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position: away }, cx)?;
        ensure!(idle(cx)?, "release on navigation opened an import");
        enter(vec![path.clone(), self.output.join("未知.bin")], cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        ensure!(idle(cx)?, "file selection was partially accepted");
        // A substantial stream keeps the operation interruptible even in a
        // release build. Submit through a real drop and press both buttons.
        self.update(cx, |s, _, _| s.notice.clear())?;
        let batch = self.output.join("批量记录.csv");
        {
            use std::io::{BufWriter, Write};
            let mut data = BufWriter::new(fs::File::create(&batch)?);
            writeln!(data, "id,title,text")?;
            for i in 0..36000 {
                writeln!(
                    data,
                    "I{i},第{i}篇,将取消的批次中用于验证事务回滚与界面恢复的记录{i}"
                )?;
            }
            data.flush()?;
        }
        enter(vec![batch], cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.preview["samples"][0]["count"] == 36000)?,
            "large preview was not displayed"
        );
        if self.update(cx, |s, _, _| {
            s.import.preview["samples"][0]["reader"].is_object()
        })? {
            self.click("confirm-import", 0, cx)?;
            self.stop_current(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.import.confirmation().is_ok()
                    && s.ws.corpus.is_empty()
                    && s.project().unwrap().source_files.is_empty())?,
                "cancelled import was applied or the draft was lost"
            );
            self.frame("stopped-import", cx).await?;
        }
        self.click("back-corpus", 0, cx)?;
        self.ready(cx).await?;
        ensure!(idle(cx)?, "discarded preview still holds paths");
        self.update(cx, |s, _, _| s.notice.clear())?;
        enter(vec![path.clone()], cx)?;
        capture::file_drop(self.h, FileDropEvent::Submit { position }, cx)?;
        self.frame("import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.paths == [path.clone()]
                && s.ws.corpus.is_empty())?,
            "drop must leave a preview, not import"
        );
        self.key("ctrl-i", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active && !s.accepts_files())?,
            "unconfirmed mapping lost"
        );
        self.update(cx, |s, _, _| s.notice.clear())?;
        if self.update(cx, |s, _, _| {
            s.import.preview["samples"][0]["reader"].is_object()
        })? {
            self.click("source-options", 0, cx)?;
            self.frame("read-options", cx).await?;
            self.enter("header_row", "50", cx)?;
            self.submit(cx).await?;
            self.frame("read-error", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.import.confirmation().is_err()
                    && s.ws.corpus.is_empty())?,
                "invalid header was accepted"
            );
            capture::resize(self.h, (724., 501.), cx).await?;
            self.frame("compact-read-error", cx).await?;
            self.click("confirm-import", 0, cx)?;
            self.frame("compact-options", cx).await?;
            self.enter("header_row", "1", cx)?;
            self.submit(cx).await?;
            self.frame("compact-import", cx).await?;
            let ball = self.visible_target("coach-open", 0, cx)?;
            for name in ["source-options", "confirm-import", "orb-reading"] {
                let area = self.visible_target(name, 0, cx)?;
                ensure!(
                    area.intersect(&ball).is_empty(),
                    "compact import: floating assistant {ball:?} obscures {name} {area:?}"
                );
            }
            ensure!(
                self.update(cx, |s, _, _| s
                    .import
                    .confirmation()
                    .is_ok_and(|p| p["previewed"] == true
                        && p["readers"][0]["options"]["delimiter"] == "comma"))?,
                "preview settings lost"
            );
            capture::resize(self.h, (1280., 800.), cx).await?;
            self.ready(cx).await?;
        }
        self.update(cx, |s, w, cx| s.map_form(w, cx))?;
        self.frame("mapping", cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active)?,
            "preview not active"
        );
        self.click("confirm-import", 0, cx)?;
        self.frame("imported", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.len() == 18)?,
            "import did not produce all documents"
        );
        self.click("destinations", 4, cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| s.edit_entry(None, w, cx))?;
        self.enter("source", "本文", cx)?;
        self.enter("notes", "样例中反复出现的行文用语", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.data().iter().any(|r| r["source"] == "本文"))?,
            "dictionary edit failed"
        );
        let (choice, before) = self.update(cx, |s, _, _| {
            let old = (s.dict.kind.clone(), s.dict.table.clone());
            let big = s
                .project()
                .unwrap()
                .dictionary_set
                .collections
                .iter()
                .flat_map(|(key, info)| {
                    info.tables
                        .iter()
                        .map(move |t| (key.clone(), t.id.clone(), t.entry_count))
                })
                .max_by_key(|v| v.2);
            (big, old)
        })?;
        let (kind, table, total) = choice.context("expected a built-in dictionary")?;
        ensure!(total >= 4096, "large dictionary fixture not found");
        self.update(cx, |s, w, cx| s.switch_dictionary(kind, table, w, cx))?;
        self.ready(cx).await?;
        let needle = self
            .update(cx, |s, _, _| {
                (s.data().len() == total && s.grid.items.visible.len() == total)
                    .then(|| field(&s.data()[total / 3], "source").to_owned())
            })?
            .context("background projection missing rows")?;
        for term in ["__no_matches__", "", needle.as_str()] {
            self.update(cx, |s, w, cx| {
                s.search
                    .update(cx, |state, cx| state.set_value(term.to_owned(), w, cx))
            })?;
        }
        self.frame("dictionary-search", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.query == needle
                && s.grid.items.visible.contains(&(total / 3))
                && s.grid.items.visible.len() < total)?,
            "stale search result replaced the final query"
        );
        self.update(cx, |s, w, cx| {
            s.switch_dictionary(before.0, before.1, w, cx)
        })?;
        self.ready(cx).await?;
        self.quick_statistics(cx).await?;
        self.click("destinations", 5, cx)?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.stop_current(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .project()
                .is_some_and(|p| p.latest().is_none())
                && s.node_progress.is_empty())?,
            "cancelled run was published"
        );
        self.frame("stopped", cx).await?;
        ensure!(
            self.update(cx, |s, w, _| s.focus.is_focused(w))?,
            "workflow focus was not restored after stop"
        );
        self.key("f5", cx)?;
        self.await_active_run(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.busy == Some(Op::RunWorkflow))?,
            "F5 was lost after stopping"
        );
        self.key("ctrl-shift-m", cx)?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let panel = s
                .monitor
                .panel
                .as_ref()
                .context("No monitor during analysis")?;
            panel.input.update(cx, |input, cx| {
                input.set_value("1.5", w, cx);
                input.focus(w, cx);
            });
            Ok(())
        })??;
        for _ in 0..250 {
            if self.update(cx, |s, _, _| s.monitor.sampled_run() || s.busy.is_none())? {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(36))
                .await;
        }
        ensure!(
            self.update(cx, |s, _, _| s.monitor.sampled_run())?,
            "Missing job budget in monitor"
        );
        cx.update(|cx| self.h.update(cx, |_, w, cx| w.draw(cx).clear(cx)))?;
        capture::save_frame(self.h, self.output.join("resource-active.png"), cx)?;
        self.frame("resource-finished", cx).await?;
        ensure!(
            self.update(cx, |s, w, cx| s.monitor.panel.as_ref().is_some_and(|p| {
                p.input.focus_handle(cx).is_focused(w) && p.input.read(cx).value().as_str() == "1.5"
            }) && s.prefs.reserve_mib.is_none())?,
            "Finishing a run must preserve the focused reserve draft without applying it"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, _| s.page == Page::Results
                && s.monitor.panel.is_none()
                && s.focus.is_focused(w)
                && s.project().is_some_and(|p| p.latest().is_some()))?,
            "Closing the monitor must return focus to the completed workflow results"
        );
        ensure!(
            self.update(cx, |s, _, _| s
                .project()
                .and_then(|p| p.latest())
                .is_some_and(|r| rows(&r["execution_plan"]["groups"]).iter().any(
                    |g| g["backend"] == "rust" && rows(&g["node_ids"]).len() == 4
                )))?,
            "default workflow did not use all four Rust projections"
        );
        self.update(cx, |s, w, cx| s.go(Page::Overview, w, cx))?;
        Ok(())
    }

    pub(super) async fn roundtrip(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Results, w, cx);
            s.export_form(w, cx)
        })?;
        self.submit(cx).await?;
        self.frame("exported", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref().is_some_and(|e| {
                let files = rows(&e["files"]);
                ["csv", "xlsx", "html", "png"].iter().all(|fmt| {
                    files.iter().any(|f| {
                        field(f, "path").ends_with(fmt)
                            && std::path::Path::new(field(f, "path")).is_file()
                    })
                })
            }))?,
            "missing export file"
        );
        self.key("escape", cx)?;
        self.update(cx, |s, w, cx| s.new_review(w, cx))?;
        self.enter("kind", "dictionary_patch", cx)?;
        self.submit(cx).await?;
        self.enter("source_term", "城市交通", cx)?;
        self.submit(cx).await?;
        self.frame("queued", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.open_reviews() == 1)?,
            "review task missing"
        );
        self.update(cx, |s, w, cx| s.resolve(true, w, cx))?;
        self.frame("decision", cx).await?;
        self.click("dialog-actions", 1, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.open_reviews() == 0)?,
            "review was not applied"
        );
        self.update(cx, |s, w, cx| {
            s.go(Page::Experiments, w, cx);
            s.new_experiment(w, cx)
        })?;
        self.enter("name", "最小词长比较", cx)?;
        self.submit(cx).await?;
        self.frame("experiment-values", cx).await?;
        self.enter("values", "3", cx)?;
        self.submit(cx).await?;
        self.frame("matrix", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .project()
                .is_some_and(|p| p.experiment_specs.len() == 1))?,
            "experiment was not saved"
        );
        self.update(cx, |s, w, cx| s.execute_experiment(w, cx))?;
        self.ready(cx).await?;
        self.click("dialog-actions", 1, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .project()
                .is_some_and(|p| p.run_history.len() == 3))?,
            "experiment count mismatch"
        );
        self.update(cx, |s, w, cx| {
            s.go(Page::History, w, cx);
            s.compare_form(w, cx)
        })?;
        self.submit(cx).await?;
        self.frame("compare", cx).await?;
        self.key("escape", cx)?;
        self.update(cx, |s, w, cx| {
            s.history.index = 0;
            s.run_tab(3, w, cx);
        })?;
        self.frame("old-artifacts", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.selected().is_some_and(
                |row| row["run_id"] == s.project().unwrap().run_history[0]["run_id"]
            ))?,
            "missing first run artifacts after experiment"
        );
        self.key("enter", cx)?;
        self.frame("old-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.history.tab == 4 && !s.data().is_empty())?,
            "missing first run artifact preview"
        );
        self.update(cx, |s, w, cx| s.export_history(w, cx))?;
        self.frame("archive-form", cx).await?;
        self.submit(cx).await?;
        self.frame("archive-export", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref().is_some_and(
                |e| e["from_snapshot"] == true
                    && e["run_id"] == s.project().unwrap().run_history[0]["run_id"]
                    && rows(&e["missing_formats"]).is_empty()
                    && PathBuf::from(field(e, "export_dir"))
                        .join("frequency_table.csv")
                        .is_file()
            ))?,
            "cannot export first run after experiment"
        );
        self.key("escape", cx)?;
        self.workflow_conflict(cx).await
    }

    async fn workflow_conflict(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.workflow_settings(w, cx);
        })?;
        self.enter("title", "本窗口的修改", cx)?;
        self.submit(cx).await?;
        let (pid, draft, runs) = self.update(cx, |s, _, _| {
            (
                s.pid().to_owned(),
                s.graph.draft.clone(),
                s.project().unwrap().run_history.len(),
            )
        })?;
        ensure!(draft.name == "本窗口的修改", "draft rename failed");

        let mut other = engine::Session::new(Config::detect()?);
        let project = other
            .execute(Op::LoadWorkspace, &json!({}), |_| {})?
            .workspace
            .unwrap()
            .current_project
            .context("missing peer project")?;
        ensure!(project.id == pid, "wrong peer project");
        let mut theirs = project.workflow().context("missing peer graph")?.clone();
        theirs.name = "另一窗口已保存的修改".into();
        other.execute(Op::SaveProject, &project.workflow_patch(&theirs), |_| {})?;
        drop(other);

        for (size, key, label) in [
            ((1280., 800.), "f5", "workflow-conflict"),
            ((724., 501.), "ctrl-s", "compact-workflow-conflict"),
        ] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.update(cx, |s, w, cx| w.focus(&s.focus, cx))?;
            self.key(key, cx)?;
            let error = self.ready(cx).await.err().context("stale save succeeded")?;
            ensure!(error.to_string().contains("工作流保存冲突"), "{error:#}");
            ensure!(
                self.update(cx, |s, _, _| s.graph.dirty
                    && !s.graph.saving
                    && s.graph.draft == draft
                    && s.busy.is_none())?,
                "conflict lost the draft"
            );
            capture::save_frame(self.h, self.output.join(format!("{label}.png")), cx)?;
            // ready() treats any outstanding command error as a replay
            // failure. Consume just the expected one before the next action.
            self.update(cx, |s, _, cx| {
                s.error = None;
                cx.notify();
            })?;
        }

        self.update(cx, |s, w, cx| s.workflow_settings(w, cx))?;
        self.enter("clone", "true", cx)?;
        self.enter("title", "保留本窗口草稿", cx)?;
        self.submit(cx).await?;
        self.frame("compact-workflow-copy", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let p = s.project().unwrap();
                !s.graph.dirty
                    && p.workflow_definitions.contains(&theirs)
                    && p.active_workflow_id != theirs.workflow_id
                    && s.graph.draft.name == "保留本窗口草稿"
                    && s.graph.draft.nodes == draft.nodes
                    && s.graph.draft.edges == draft.edges
                    && p.run_history.len() == runs
            })?,
            "conflict overwrote the original, lost the copy, or resumed F5"
        );
        capture::resize(self.h, (1280., 800.), cx).await?;
        Ok(())
    }
}
impl Host {
    /// Size the storage and sorting exercise independently of the examples.
    /// Branch comparisons still use the original reference graph and corpus.
    pub(super) async fn large_table(&self, cx: &mut AsyncApp) -> Result<()> {
        let (prev, documents, runs, next) = self.update(cx, |s, _, _| {
            (
                s.pid().to_owned(),
                s.ws.corpus.len(),
                s.project().map(|p| p.run_history.len()),
                s.ws.recent_projects
                    .iter()
                    .filter(|p| p.id != s.pid() && overview::tutorial::summary(p).is_some())
                    .max_by_key(|p| p.document_count)
                    .map(|p| p.id.clone()),
            )
        })?;
        let next = next.context("missing teaching project")?;
        self.volume_project(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        let key = "term_document_table";
        let total = self.update(cx, |s, _, _| {
            s.project()
                .and_then(|p| p.result_counts.get(key).copied())
                .unwrap_or(0)
        })?;
        ensure!(
            total > 12_000,
            "insufficient term-document rows in the stress project ({total})"
        );
        self.update(cx, |s, w, cx| s.choose_result(key.to_owned(), w, cx))?;
        self.frame("large-preview", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.record_count() == 50)?,
            "unexpected preview"
        );
        self.update(cx, |s, w, cx| {
            s.send(Op::LoadResult, json!({"key":key}), w, cx)
        })?;
        self.frame("large-results", cx).await?;
        let query = self
            .update(cx, |s, _, _| {
                (s.record_count() == total
                    && s.grid.items.visible.len() == total
                    && s.analysis.full.as_ref()?.packed().is_some()
                    && s.analysis.plot_size() > 1)
                    .then(|| string(s.cell(total - 1, "doc_id")))
            })?
            .context("columnar load or plot failed")?;
        ensure!(!query.is_empty(), "missing document identifier");
        self.update(cx, |s, w, cx| s.choose_columns(w, cx))?;
        self.frame("columns", cx).await?;
        for k in ["source", "year"] {
            self.enter(k, "false", cx)?
        }
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| {
            s.grid.items.sort_by("term");
            s.search
                .update(cx, |state, cx| state.set_value(query.clone(), w, cx))
        })?;
        self.frame("large-search", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.query == query
                && s.grid.items.visible.contains(&(total - 1))
                && s.grid.items.visible.len() < total
                && !s.analysis.columns.contains(&"year".to_owned())
                && s.selected().is_some_and(|r| r["doc_id"] == query)
                && s.grid
                    .items
                    .visible
                    .windows(2)
                    .all(
                        |p| s.cell(p[0], "term").as_str() >= s.cell(p[1], "term").as_str()
                    ))?,
            "filtered rows not stable"
        );
        self.update(cx, |s, w, cx| s.activate_row(w, cx))?;
        self.frame("large-detail", cx).await?;
        self.key("escape", cx)?;
        let artifact = self
            .update(cx, |s, _, _| {
                s.project()?
                    .artifact_records
                    .iter()
                    .find(|a| a["row_count"] == total)
                    .map(|a| a["artifact_id"].clone())
            })?
            .context("missing saved term document table")?;
        self.update(cx, |s, w, cx| {
            s.send(
                Op::LoadArtifactPayload,
                json!({"artifact_id":artifact}),
                w,
                cx,
            )
        })?;
        self.frame("large-history", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::History
                && s.history.tab == 4
                && s.history.artifact.packed().is_some()
                && s.record_count() == total
                && s.grid.items.visible.len() == total
                && s.cell(total - 1, "doc_id") == query.as_str())?,
            "packed history failed"
        );
        // Repeated input would invalidate the minimum-frequency comparison
        // in parallel_text. Return to the untouched reference project first.
        self.update(cx, |s, w, cx| {
            s.send(Op::OpenProject, json!({"project_id":next}), w, cx)
        })?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == next)?,
            "reference project did not reopen"
        );
        self.key("f5", cx)?;
        self.ready(cx).await?;
        self.parallel_nodes(cx).await?;
        self.update(cx, |s, w, cx| {
            s.send(Op::OpenProject, json!({"project_id":prev}), w, cx)
        })?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == prev
                && s.ws.corpus.len() == documents
                && s.project().map(|p| p.run_history.len()) == runs)?,
            "the volume and branch exercises did not restore the original project"
        );
        Ok(())
    }
}
impl Host {
    pub(super) async fn concordance(&self, cx: &mut AsyncApp) -> Result<()> {
        let (selection, doc_count, freq) = self.update(cx, |s, _, _| {
            let row = s.selected().unwrap();
            (
                s.grid.items.selected,
                row["df"].as_u64().unwrap_or_default() as usize,
                row["tf"].as_u64().unwrap_or_default() as usize,
            )
        })?;
        self.click("read-evidence", 0, cx)?;
        self.frame("context", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |view| view.data.run_id.is_some()
                    && view.data.documents.len() == doc_count
                    && view.data.occurrences == freq
                    && view.doc == 0
                    && view.occurrence == 0
            ))?,
            "keyword in context did not match the result row"
        );
        self.key("right", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .analysis
                .evidence
                .as_ref()
                .is_some_and(|v| v.occurrence > 0 || v.doc == 1))?,
            "next occurrence failed"
        );
        self.key("left", cx)?;
        self.key("down", cx)?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-context", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .analysis
                .evidence
                .as_ref()
                .is_some_and(|v| v.doc == 1))?,
            "next document failed"
        );
        self.key("enter", cx)?;
        self.frame("context-source", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some())?,
            "source not shown"
        );
        self.key("escape", cx)?;
        self.update(cx, |s, w, cx| s.export_evidence(w, cx))?;
        self.frame("context-export", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.export.as_ref().is_some_and(|v| v["rows"]
                == freq
                && std::path::Path::new(field(&v["files"][0], "path")).is_file()))?,
            "context export missing"
        );
        self.key("escape", cx)?;
        self.key("escape", cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.analysis.evidence.is_none()
                && s.grid.items.selected == selection)?,
            "return from context lost selection"
        );
        Ok(())
    }
}
impl Host {
    pub(super) async fn find_objects(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| s.go(Page::Corpus, w, cx))?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.search
                .update(cx, |input, cx| input.set_value("数据", w, cx));
            w.focus(&s.focus, cx);
        })?;
        self.ready(cx).await?;
        self.key("ctrl-p", cx)?;
        self.frame("find", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_some())?,
            "Ctrl+P not active"
        );
        self.key("up", cx)?;
        self.key("down", cx)?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, w, _| s.find.is_none()
                && s.page == Page::Corpus
                && s.query == "数据"
                && s.focus.is_focused(w))?,
            "finder did not restore the active page"
        );
        let text = |q: &str, cx: &mut AsyncApp| -> Result<()> {
            self.key("ctrl-p", cx)?;
            self.update(cx, |s, w, cx| {
                let find = s.find.as_ref().context("missing finder")?;
                find.input
                    .update(cx, |input, cx| input.set_value(q.to_owned(), w, cx));
                Ok(())
            })?
        };
        text("页面", cx)?;
        self.ready(cx).await?;
        self.key("down", cx)?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none() && s.page == Page::Overview)?,
            "finder arrow navigation failed"
        );
        text("结果 词频", cx)?;
        self.frame("find-results", cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.find.is_none()
                && s.page == Page::Results
                && s.analysis.key == "frequency_table")?,
            "result jump failed"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        text("节点 frequency_statistics", cx)?;
        self.frame("compact-find", cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Workflow
                && s.graph
                    .draft
                    .node(&s.graph.selected)
                    .is_some_and(|n| n.node_type == "frequency_statistics"))?,
            "node jump failed"
        );
        text("词表 stopwords", cx)?;
        self.ready(cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Dictionary
                && s.dict.kind == "stopwords"
                && s.dict.loaded["id"] == s.dict.table)?,
            "dictionary jump failed"
        );
        text("耗时", cx)?;
        self.ready(cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::History && s.history.tab == 5)?,
            "recent plan jump failed"
        );
        Ok(())
    }
}
impl Host {
    // The branch walkthrough captures these tables immediately after a run.
    // Dismiss transient receipts before capturing the bottom rows and shortcuts.
    fn dismiss_receipt(&self, cx: &mut AsyncApp) -> Result<()> {
        if let Some(message) = self.update(cx, |s, _, _| s.notice.failure().map(str::to_owned))? {
            anyhow::bail!("{message}");
        }
        self.update(cx, |s, _, _| s.notice.clear())
    }

    pub(super) async fn parallel_nodes(&self, cx: &mut AsyncApp) -> Result<()> {
        let select = |s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>| {
            s.go(Page::Workflow, w, cx);
            let id = s
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == "cooccurrence_analysis")
                .unwrap()
                .node_id
                .clone();
            s.graph.center(&id);
            w.focus(&s.focus, cx);
        };
        self.update(cx, select)?;
        self.ready(cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        let camera = self.update(cx, |s, _, _| s.graph.probe().3)?;
        self.click("trace-path", 0, cx)?;
        self.dismiss_receipt(cx)?;
        self.frame("trace", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.tracing()
                && !s.graph.dirty
                && s.graph.draft == original)?,
            "trace changed graph"
        );
        self.key("escape", cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.tracing()
                && s.graph.probe().3 == camera)?,
            "trace lost previous view"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        self.ready(cx).await?;
        self.key("f", cx)?;
        self.frame("compact-trace", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.tracing())?,
            "trace key failed"
        );
        let highlighted = self.update(cx, |s, _, _| s.graph.selected.clone())?;
        self.key("pagedown", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.selected != highlighted
                && s.graph.tracing())?,
            "keyboard did not follow the path"
        );
        self.key("pageup", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.selected == highlighted)?,
            "keyboard did not return to selection"
        );
        self.click("trace-path", 0, cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.tracing()
                && s.graph.draft == original)?,
            "trace did not exit"
        );
        self.click("auto-arrange", 0, cx)?;
        self.frame("arrange", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.dirty
                && s.graph.draft.edges == original.edges
                && s.graph.draft.nodes.len() == original.nodes.len())?,
            "arrangement changed graph topology"
        );
        self.key("f", cx)?;
        self.frame("trace-arranged", cx).await?;
        self.key("escape", cx)?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original && !s.graph.dirty)?,
            "layout undo lost the original"
        );
        self.update(cx, |s, _, _| s.notice.clear())?;
        self.update(cx, select)?;
        self.ready(cx).await?;
        self.key("ctrl-d", cx)?;
        self.ready(cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original
                && s.editor.is_none())?,
            "copy cancellation changed the graph"
        );
        self.update(cx, select)?;
        self.ready(cx).await?;
        self.click("branch-node", 0, cx)?;
        self.enter("_label", "宽窗口对照", cx)?;
        self.enter("cooccurrence_window", "11", cx)?;
        self.frame("branch-params", cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.nodes.len()
                == original.nodes.len() + 1
                && s.graph.dirty
                && s.graph.draft.edges.len() > original.edges.len() + 1)?,
            "branch input or export wiring was lost"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original)?,
            "copy undo failed"
        );
        self.key("ctrl-y", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            let id = s.graph.draft.nodes.last().unwrap().node_id.clone();
            s.graph.center(&id);
            w.focus(&s.focus, cx);
        })?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-branch", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.key("ctrl-k", cx)?;
        self.frame("branch-plan", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        let alias = "cooccurrence_table__2";
        ensure!(
            self.update(cx, |s, _, _| s.result_choices().contains(&alias)
                && s.result_title(alias).contains("11"))?,
            "duplicate result not addressable"
        );
        self.key("ctrl-p", cx)?;
        self.update(cx, |s, w, cx| {
            s.find
                .as_ref()
                .unwrap()
                .input
                .update(cx, |v, cx| v.set_value("结果 宽窗口", w, cx))
        })?;
        self.frame("find-branch", cx).await?;
        self.key("enter", cx)?;
        self.frame("branch-result", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.key == alias
                && s.record_count() > 0
                && s.analysis.chart)?,
            "result selection changed analysis identity"
        );
        self.key("ctrl-e", cx)?;
        self.frame("branch-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.is_some())?,
            "concordance missing for duplicate analysis"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.compare_windows(cx).await?;
        self.parallel_text(cx).await?;
        self.reused_computation(cx).await?;
        Ok(())
    }
}
impl Host {
    async fn reused_computation(&self, cx: &mut AsyncApp) -> Result<()> {
        let original = self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.graph.incremental = true;
            w.focus(&s.focus, cx);
            s.project().unwrap().run_history.len() - 1
        })?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let p = s.project().unwrap();
                p.run_history.len() == original + 2
                    && p.latest().unwrap()["execution_plan"]["result_reuse_source"]
                        == p.run_history[original]["run_id"]
            })?,
            "incremental run did not retain its original computation"
        );
        self.click("destinations", 8, cx)?;
        self.ready(cx).await?;
        self.click("history-tabs", 4, cx)?;
        self.frame("reused-plan", cx).await?;
        self.click("computation-source", 0, cx)?;
        self.frame("computation-source", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.history.index == original
                && s.history.tab == 5)?,
            "source link selected wrong run"
        );
        Ok(())
    }

    fn verify_source_pickers(&self, cx: &mut AsyncApp) -> Result<()> {
        // Use independent probe names and physical ordering. A duplicated ID
        // in the overlay must not be able to validate itself.
        let left = self.visible_target("table-left", 0, cx)?;
        let right = self.visible_target("table-right", 0, cx)?;
        ensure!(
            left.right() <= right.left(),
            "comparison pickers out of order: {left:?}, {right:?}"
        );
        for (name, actual, other) in [("table-left", left, right), ("table-right", right, left)] {
            let marked = self
                .update(cx, |s, _, _| s.orb_control_bounds(name))?
                .with_context(|| format!("missing measurement for {name}"))?;
            ensure!(
                marked.contains(&actual.center()) && !marked.contains(&other.center()),
                "{name} was measured at {marked:?}, expected picker {actual:?}"
            );
        }
        Ok(())
    }

    async fn compare_windows(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click("compare-counts", 0, cx)?;
        self.dismiss_receipt(cx)?;
        self.frame("window-counts", cx).await?;
        self.verify_source_pickers(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.comparison.as_ref().is_some_and(
                |v| {
                    v.meta["summary"]["增加"].as_u64().is_some_and(|n| n > 0)
                        && v.meta["left"] == "cooccurrence_table"
                        && v.meta["right"] == "cooccurrence_table__2"
                        && s.selected()
                            .is_some_and(|r| r["count_delta"].as_i64().is_some_and(|v| v != 0))
                }
            ))?,
            "co-occurrence tables did not align"
        );
        self.click("count-scope", 0, cx)?;
        self.ready(cx).await?;
        self.key("down", cx)?;
        self.key("enter", cx)?;
        self.frame("window-changes", cx).await?;
        let visible = self.update(cx, |s, _, _| s.grid.items.visible.len())?;
        ensure!(
            visible > 0
                && self.update(
                    cx,
                    |s, _, _| s.analysis.comparison.as_ref().unwrap().meta["summary"]["有变化"]
                        == visible
                )?,
            "change filtering failed"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-counts", cx).await?;
        self.verify_source_pickers(cx)?;
        self.key("ctrl-e", cx)?;
        self.frame("compact-counts-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |v| v.data.window == Some(5)
                    && s.selected()
                        .is_some_and(|r| r["left_count"] == v.data.occurrences)
            ))?,
            "context missing in comparison"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| s.count_context(false, w, cx))?;
        self.frame("window-11-context", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |v| v.data.window == Some(11)
                    && s.selected()
                        .is_some_and(|r| r["right_count"] == v.data.occurrences)
            ))?,
            "the wide window was not used"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.ready(cx).await?;
        self.click("export-counts", 0, cx)?;
        self.frame("counts-export", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .export
                .as_ref()
                .is_some_and(|r| r["rows"] == visible))?,
            "export row count differs from filtered rows"
        );
        self.key("escape", cx)?;
        self.key("escape", cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.comparison.is_none()
                && s.analysis.key == "cooccurrence_table__2")?,
            "did not recover original table"
        );
        Ok(())
    }

    async fn parallel_text(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            let id = s
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == "filter_terms")
                .unwrap()
                .node_id
                .clone();
            s.graph.center(&id);
            w.focus(&s.focus, cx);
        })?;
        self.ready(cx).await?;
        self.key("ctrl-d", cx)?;
        self.ready(cx).await?;
        self.enter("_label", "严格过滤", cx)?;
        self.enter("min_term_frequency", "9", cx)?;
        self.frame("route-settings", cx).await?;
        self.submit(cx).await?;
        self.key("ctrl-k", cx)?;
        self.frame("route-plan", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        let alias = "frequency_table__2";
        ensure!(
            self.update(cx, |s, _, _| s.result_choices().contains(&alias)
                && s.result_title(alias).contains("严格过滤")
                && s.result_choices().contains(&"cooccurrence_table__4"))?,
            "missing output from a text or analysis branch"
        );
        self.update(cx, |s, w, cx| s.choose_result(alias.to_string(), w, cx))?;
        self.frame("route-frequency", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.project().is_some_and(|p| p.result_counts
                [alias]
                < p.result_counts["frequency_table"]))?,
            "independent frequency filters ignored"
        );
        self.key("ctrl-d", cx)?;
        self.dismiss_receipt(cx)?;
        self.frame("route-counts", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.comparison.as_ref().is_some_and(
                |v| {
                    v.meta["summary"]["仅左表"].as_u64().is_some_and(|n| n > 0)
                        && v.meta["summary"]["仅右表"] == 0
                        && v.meta["summary"]["增加"] == 0
                        && v.meta["summary"]["减少"] == 0
                }
            ))?,
            "frequency table comparison ignored the minimum frequency"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("ctrl-e", cx)?;
        self.frame("route-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.is_some())?,
            "missing second concordance"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.switch_dictionary("stopwords".into(), String::new(), w, cx)
        })?;
        self.ready(cx).await?;
        self.frame("route-empty-dict", cx).await?;
        self.click("dict-populated", 0, cx)?;
        self.ready(cx).await?;
        self.click("audit-route", 0, cx)?;
        self.frame("route-picker", cx).await?;
        self.key("down", cx)?;
        self.key("enter", cx)?;
        self.frame("route-audit", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.dict.audit_route == 2
                && !rows(&s.dict.loaded["entries"]).is_empty())?,
            "last audit remained on the wrong path or empty"
        );
        Ok(())
    }
}
