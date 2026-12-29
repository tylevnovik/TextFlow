use super::*;
use textflow_core::semantic::Backend;
use textflow_models::{State, Task, catalog};
mod classification;

impl Host {
    pub(super) async fn semantic(&self, cx: &mut AsyncApp) -> Result<()> {
        // A separate project keeps both the migration replay and teaching
        // samples intact. This uses the same importer as a dropped file.
        let previous = self.update(cx, |s, w, cx| {
            s.go(Page::Projects, w, cx);
            s.project().map(|p| p.id.clone())
        })?;
        self.ready(cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "语义探索 · 城市知识网络", cx)?;
        self.select_starter(cx).await?;
        self.submit(cx).await?;
        let path = self.output.join("语义分析测试.csv");
        fs::write(&path, include_str!("../../../../fixtures/native-smoke.csv"))?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Corpus, w, cx);
            s.preview_sources(
                vec![path],
                s.project().unwrap().import_template.clone(),
                w,
                cx,
            )
        })??;
        self.frame("semantic-import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.plan(0)["kept"] == 18)?,
            "semantic test mapping did not retain all 18 records"
        );
        self.click("confirm-import", 0, cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            ensure!(s.ws.corpus.len() == 18, "semantic test corpus not imported");
            s.notice.clear();
            s.go(Page::Workflow, w, cx);
            Ok(())
        })??;
        self.ready(cx).await?;
        self.click("semantic-tools", 0, cx)?;
        self.frame("semantic-presets", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-semantic-presets", cx).await?;
        self.submit(cx).await?;
        // Exercise the shipping defaults with no extra installation. In the
        // unbundled fixture retain the dedicated INT8 CPU regression.
        let (selected, bundled) = self.update(cx, |s, _, _| {
            let model = catalog()
                .iter()
                .find(|m| m.task == Task::Embedding && s.model_state(&m.id) == State::Ready);
            (model, model.is_some_and(|m| s.bundled_model(&m.id)))
        })?;
        let loaded = selected.is_some();
        let backend = if std::env::var("TEXTFLOW_TEST_VULKAN").as_deref() == Ok("1") {
            ensure!(loaded, "Vulkan replay requires a local embedding model");
            capture::resize(self.h, (1280., 800.), cx).await?;
            self.ready(cx).await?;
            self.manual_pick(
                "backend",
                |id, label| id == Backend::SpecializedGpu.name() && label.contains("Vulkan"),
                Some("semantic-engine-menu"),
                cx,
            )
            .await?;
            let tip = self
                .update(cx, |s, _, _| s.editor.as_ref()?.orb_explain("backend"))?
                .context("assistant cannot explain the selected engine")?;
            ensure!(
                tip.1.contains("FP16") && tip.1.contains("FP32"),
                "missing GPU guidance"
            );
            capture::resize(self.h, (724., 501.), cx).await?;
            Backend::SpecializedGpu
        } else if loaded && !bundled {
            self.enter("backend", "specialized", cx)?;
            Backend::Specialized
        } else {
            Backend::Rten
        };
        if let Some(m) = selected {
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .fields
                    .iter()
                    .any(|f| f.key == "model" && f.value == m.id)))?,
                "the wizard did not select the available embedding model"
            );
        }
        self.frame("compact-semantic-settings", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame("semantic-settings", cx).await?;
        self.enter("csv", "true", cx)?;
        self.submit(cx).await?;
        if !loaded {
            self.frame("semantic-missing", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title.contains("安装模型")))?,
                "missing-model prompt not shown"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
        }
        self.update(cx, |s, _, _| -> Result<()> {
            ensure!(
                s.graph.dirty && s.graph.incremental,
                "semantic edit was not staged"
            );
            let info = textflow_core::inspect_workflow(&s.graph.draft)
                .map_err(|e| anyhow::anyhow!(e.message))?;
            ensure!(info.models.len() == 1, "map must share one model");
            s.notice.clear();
            Ok(())
        })??;
        self.frame("semantic-graph", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-semantic-graph", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        if !loaded {
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "工作流缺少模型")
                    && s.project().unwrap().run_history.is_empty())?,
                "unexpected implicit download or run"
            );
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Models && s.graph.dirty)?,
                "missing model lost the draft"
            );
            self.update(cx, |s, _, _| s.graph.history(false))?;
            ensure!(
                self.update(cx, |s, _, _| !s.graph.dirty)?,
                "template undo was not atomic"
            );
        } else if let Some(m) = selected {
            self.update(cx, |s, w, cx| -> Result<()> {
                ensure!(
                    s.page == Page::Results && !s.graph.dirty,
                    "map run failed: {:?} {:?}",
                    s.notice.failure(),
                    s.editor.as_ref().map(|e| &e.form.title)
                );
                let p = s.project().context("semantic project missing")?;
                let details = &p.latest().context("semantic run missing")?["execution_plan"]
                    ["operations"]["semantic_embedding"]["details"];
                let first = &details["batches"][0];
                ensure!(
                    details["backend"] == backend.name()
                        && first["model"] == m.id
                        && first["activation_quantization"] == backend.precision(&m.id, &m.precision).1
                        && first["inferred"] == 18
                        && first["engine"]
                            .as_str()
                            .is_some_and(|engine| backend.accepts_model(engine, &m.id, &m.precision)),
                    "unexpected inference settings: {}",
                    clip(&details.to_string(), 512)
                );
                if backend.specialized_gpu() {
                    let engine = first["engine"].as_str().context("no device kernel recorded")?;
                    ensure!(
                        first["precision"].as_str() == backend.gpu_precision(engine)
                            && first["gpu_profile"].is_string()
                            && first["cache_engine"] == engine,
                        "Vulkan audit does not match the actual kernel"
                    );
                    if std::env::var("TEXTFLOW_GPU_FORCE_TILED").as_deref() == Ok("1") {
                        ensure!(first["precision"] == "fp32", "forced FP32 was ignored");
                    }
                }
                for key in [
                    "semantic_embedding",
                    "semantic_clusters",
                    "semantic_topics",
                    "semantic_projection",
                ] {
                    ensure!(
                        p.result_counts.get(key) == Some(&18),
                        "{key} missing: {:?}",
                        p.result_counts
                    );
                }
                ensure!(
                    p.result_keys().contains(&"semantic_projection"),
                    "map missing from result picker"
                );
                s.notice.clear();
                s.choose_result("semantic_projection".into(), w, cx);
                Ok(())
            })??;
            self.frame("semantic-map", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.record_count() == 18
                    && s.analysis.plot_size() > 1)?,
                "semantic map did not render"
            );
            capture::resize(self.h, (724., 501.), cx).await?;
            self.frame("compact-semantic-map", cx).await?;
            capture::resize(self.h, (1280., 800.), cx).await?;
            self.update(cx, |s, w, cx| {
                s.go(Page::Workflow, w, cx);
                s.semantic_picker(w, cx);
            })?;
            self.enter("preset", "search", cx)?;
            self.submit(cx).await?;
            let compare = !backend.specialized_gpu();
            let queries = if compare {
                "城市交通换乘与线路优化\n怎样缩短上班路程"
            } else {
                "城市交通换乘与线路优化"
            };
            self.enter("query", queries, cx)?;
            for selected in [false, true] {
                self.enter("hybrid", if selected { "true" } else { "false" }, cx)?;
                ensure!(
                    self.update(cx, |s, _, _| {
                        let visible = s.editor.as_ref().unwrap().visible_keys();
                        [
                            "bm25_k1",
                            "bm25_b",
                            "rrf_constant",
                            "semantic_weight",
                            "lexical_weight",
                        ]
                        .iter()
                        .all(|key| visible.contains(key) == selected)
                    })?,
                    "hybrid tuning fields did not follow the switch"
                );
            }
            let (vector, text) = self.update(cx, |s, _, _| -> Result<_> {
                let nodes = s.graph.draft.semantic_inputs(workflow::Preset::Search);
                let id = |embedding| {
                    nodes
                        .iter()
                        .find(|n| (n.node_type == "semantic_embedding") == embedding)
                        .map(|n| n.node_id.clone())
                        .context("expected both new and reusable vector sources")
                };
                Ok((id(true)?, id(false)?))
            })??;
            for (source, reuse) in [(text, false), (vector, true)] {
                self.enter("source", &source, cx)?;
                ensure!(
                    self.update(cx, |s, _, _| {
                        let keys = s.editor.as_ref().unwrap().visible_keys();
                        ["unit", "model", "backend", "top_k"]
                            .iter()
                            .all(|k| keys.contains(k) != reuse)
                    })?,
                    "irrelevant vector controls visible or required settings hidden"
                );
            }
            for selected in [true, false] {
                self.enter("rerank", if selected { "true" } else { "false" }, cx)?;
                ensure!(
                    self.update(cx, |s, _, _| s
                        .editor
                        .as_ref()
                        .unwrap()
                        .visible_keys()
                        .contains(&"rerank_limit")
                        == selected)?,
                    "rerank limit did not follow switch"
                );
            }
            self.frame("semantic-search", cx).await?;
            self.submit(cx).await?;
            self.key("f5", cx)?;
            self.ready(cx).await?;
            self.update(cx, |s, w, cx| -> Result<()> {
                let project = s.project().unwrap();
                ensure!(
                    project.run_history.len() == 2
                        && project
                            .result_counts
                            .get("semantic_search")
                            .is_some_and(|&n| n > 0),
                    "search failed: {:?}",
                    s.notice.failure()
                );
                let run = project.latest().unwrap();
                let ops = &run["execution_plan"]["operations"];
                ensure!(
                    s.graph
                        .draft
                        .nodes
                        .iter()
                        .filter(|n| n.node_type == "semantic_embedding")
                        .count()
                        == 1,
                    "projection not reused"
                );
                ensure!(
                    ops["semantic_embedding"]["details"]["backend"] == backend.name()
                        && ops["semantic_embedding"]["details"]["batches"][0]["cache_hits"] == 18,
                    "missing cached vectors: {}",
                    clip(&ops["semantic_embedding"].to_string(), 512)
                );
                if backend.specialized_gpu() {
                    let batches = &ops["semantic_embedding"]["details"]["batches"];
                    ensure!(
                        batches[0]["engine"].is_null()
                            && batches[0]["cache_engine"] == batches[1]["engine"]
                            && batches[0]["gpu_profile"] == batches[1]["gpu_profile"]
                            && batches[1]["inferred"] == 1,
                        "cached documents or search used the wrong GPU engine"
                    );
                }
                s.notice.clear();
                s.choose_result("semantic_search".into(), w, cx);
                Ok(())
            })??;
            self.frame("semantic-ranking", cx).await?;
            if compare {
                self.update(cx, |s, w, cx| -> Result<()> {
                    ensure!(
                        s.cell(0, "search_method") == "bm25_rrf",
                        "expected combined lexical and semantic ranks"
                    );
                    ensure!(
                        s.result_columns()
                            .iter()
                            .any(|(key, label, _)| key == "score" && label == "排名融合分"),
                        "missing fused score heading"
                    );
                    s.choose_result("semantic_search__2".into(), w, cx);
                    Ok(())
                })??;
                self.frame("semantic-fallback", cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.cell(0, "fallback_reason").is_string()
                        && s.result_columns()
                            .iter()
                            .any(|(key, label, _)| key == "score" && label == "余弦相似度"))?,
                    "missing fallback explanation"
                );
                self.click("retrieval-details", 0, cx)?;
                self.frame("semantic-ranked-queries", cx).await?;
                capture::resize(self.h, (724., 501.), cx).await?;
                self.update(cx, |s, _, _| -> Result<()> {
                    let editor = s.editor.as_ref().context("query comparison did not open")?;
                    let fields = &editor.form.fields;
                    ensure!(
                        fields.iter().any(|item| item.value.contains("回退")
                            && item.value.contains("排名融合分")
                            && item.value.contains('\t')),
                        "missing paired ranking"
                    );
                    editor.scroll_to(430.);
                    Ok(())
                })??;
                self.frame("compact-semantic-ranked-queries", cx).await?;
                self.key("escape", cx)?;
                self.frame("compact-semantic-fallback", cx).await?;
                capture::resize(self.h, (1280., 800.), cx).await?;
            }
            ensure!(
                self.update(cx, |s, _, _| s.record_count() > 0)?,
                "search table not displayed"
            );
        }
        self.phrase_ranking(loaded, cx).await?;
        if self.update(cx, |s, _, _| s.model_state("minilm-xnli") == State::Ready)? {
            self.classification_review(cx).await?;
        }
        if let Some(id) = previous {
            self.update(cx, |s, w, cx| {
                s.send(Op::OpenProject, json!({"project_id":id}), w, cx)
            })?;
            self.ready(cx).await?;
        }
        Ok(())
    }

    fn check_mmr(
        &self,
        enabled: bool,
        weight: &str,
        focused: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.update(cx, |s, w, cx| -> Result<()> {
            let editor = s
                .editor
                .as_ref()
                .context("keyword form closed during MMR replay")?;
            let toggle = editor
                .form
                .fields
                .iter()
                .find(|item| item.key == "mmr")
                .context("missing MMR switch")?;
            ensure!(
                toggle.value == enabled.to_string(),
                "MMR switch expected {enabled}, got {}",
                toggle.value
            );
            ensure!(
                editor.visible_keys().contains(&"mmr_lambda") == enabled,
                "MMR weight must follow the switch"
            );
            let input = editor
                .line_input("mmr_lambda")
                .context("missing MMR weight field")?;
            ensure!(
                !focused || input.focus_handle(cx).is_focused(w),
                "click did not focus the MMR weight field"
            );
            let actual = input.read(cx).value().to_string();
            ensure!(
                actual == weight,
                "MMR weight expected {weight}, got {actual:?}"
            );
            Ok(())
        })?
    }

    fn edit_mmr(&self, cx: &mut AsyncApp) -> Result<()> {
        self.check_mmr(false, "0.7", false, cx)?;
        capture::checked_click(self.h, "form-switch-mmr", 0, (12., 12.), cx)?;
        self.check_mmr(true, "0.7", false, cx)?;
        capture::checked_click(self.h, "form-input-mmr_lambda", 0, (24., 16.), cx)?;
        self.check_mmr(true, "0.7", true, cx)?;
        self.key(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        )?;
        // Route printable keys through GPUI's focused text handler. A raw
        // key-down alone does not produce the platform's text input event.
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| -> Result<()> {
                for key in ["0", ".", "6", "5"] {
                    ensure!(
                        w.dispatch_keystroke(Keystroke::parse(key)?, cx),
                        "MMR weight field did not consume key {key:?}"
                    );
                    w.draw(cx).clear(cx);
                }
                Ok(())
            })
        })??;
        self.check_mmr(true, "0.65", true, cx)?;
        for enabled in [false, true] {
            capture::checked_click(self.h, "form-switch-mmr", 0, (12., 12.), cx)?;
            self.check_mmr(enabled, "0.65", false, cx)?;
        }
        Ok(())
    }

    async fn phrase_ranking(&self, loaded: bool, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.semantic_picker(w, cx);
        })?;
        self.enter("preset", "phrases", cx)?;
        self.submit(cx).await?;
        self.enter("keyword_method", "embedrank", cx)?;
        self.enter("candidate_limit", "24", cx)?;
        self.enter("keyword_k", "4", cx)?;
        self.update(cx, |s, _, _| s.editor.as_ref().unwrap().scroll_to(250.))?;
        self.edit_mmr(cx)?;
        self.frame("semantic-keyword-settings", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.update(cx, |s, _, _| s.editor.as_ref().unwrap().scroll_to(510.))?;
        self.frame("compact-semantic-keywords", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        if !loaded {
            self.key("escape", cx)?;
            return self.ready(cx).await;
        }
        self.submit(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let cfg = &s
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == "semantic_keywords")
                .context("missing keyword node")?
                .config;
            ensure!(
                cfg["keyword_method"] == "embedrank"
                    && cfg["mmr"] == true
                    && cfg["mmr_lambda"] == 0.65
                    && cfg["keyword_k"] == 4
                    && cfg["candidate_limit"] == 24,
                "keyword settings lost"
            );
            Ok(())
        })??;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let project = s.project().context("semantic project missing")?;
            ensure!(
                project.run_history.len() == 3
                    && project
                        .result_counts
                        .get("semantic_keywords")
                        .is_some_and(|&n| n > 0 && n <= 72),
                "semantic keyword run failed: {:?}",
                s.notice.failure()
            );
            let run = project.latest().unwrap();
            let ops = &run["execution_plan"]["operations"];
            let info = &ops["semantic_embedding"]["details"]["analysis"]["keywords"];
            ensure!(
                info["method"] == "embedrank" && info["mmr"] == true && info["mmr_lambda"] == 0.65,
                "incorrect audit for EmbedRank"
            );
            s.notice.clear();
            s.choose_result("semantic_keywords".into(), w, cx);
            Ok(())
        })??;
        self.frame("semantic-keyword-results", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.data()[0]["mmr_score"].is_number()
                && s.data()[0]["max_similarity"] == 0.0)?,
            "MMR result columns not visible"
        );
        ensure!(
            self.update(cx, |s, _, _| s.data().iter().all(|row| {
                let term = row["term"].as_str().unwrap_or_default();
                !["交通轨道交通", "网络城市", "通勤时间公共", "研究城市交通"]
                    .iter()
                    .any(|bad| term.contains(*bad))
            }))?,
            "EmbedRank created a phrase across a deleted connector or sentence boundary"
        );
        capture::resize(self.h, (724., 501.), cx).await?;
        // Select an actual multi-token candidate. Its rank may change when
        // the model or candidate filter changes, while the span must not.
        self.update(cx, |s, _, cx| -> Result<()> {
            let index = s
                .data()
                .iter()
                .position(|r| {
                    r["doc_id"] == "A01"
                        && matches!(
                            r["term"].as_str(),
                            Some(
                                "换乘网络"
                                    | "城市通勤时间"
                                    | "通勤时间"
                                    | "客流数据"
                                    | "站点布局"
                                    | "公共交通线路密度"
                                    | "城市通勤"
                            )
                        )
                })
                .context("no multi-token term from the A01 body")?;
            let at = s
                .grid
                .items
                .position(index)
                .context("semantic phrase is not on the result grid")?;
            s.grid.items.select_at(at);
            cx.notify();
            Ok(())
        })??;
        self.frame("compact-semantic-keyword-results", cx).await?;
        self.key("ctrl-e", cx)?;
        self.frame("compact-semantic-phrase-evidence", cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            let evidence = &s
                .analysis
                .evidence
                .as_ref()
                .context("no semantic concordance")?
                .data;
            let doc = evidence.documents.first().context("no phrase document")?;
            let at = doc.positions[0];
            ensure!(
                doc.id == "A01"
                    && evidence.documents.len() == 1
                    && doc.hit_end(at) > at + 1
                    && !doc.snippet(0, None, 180).highlights.is_empty(),
                "multi-token phrase did not resolve to the source span"
            );
            Ok(())
        })??;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.frame("semantic-phrase-evidence", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        Ok(())
    }
}
