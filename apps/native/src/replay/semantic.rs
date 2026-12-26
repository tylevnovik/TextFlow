use super::*;
impl Host {
    pub(super) async fn semantic(&self, cx: &mut AsyncApp) -> Result<()> {
        let loaded = std::env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").is_some_and(|s| !s.is_empty());
        // A separate project keeps both the migration replay and teaching
        // samples intact. This uses the same importer as a dropped file.
        let previous = self.update(cx, |s, w, cx| {
            s.go(Page::Projects, w, cx);
            s.project().map(|p| p.id.clone())
        })?;
        self.ready(cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "语义探索 · 城市知识网络", cx)?;
        self.submit(cx).await?;
        let path = self.output.join("语义分析测试.csv");
        fs::write(&path, include_str!("../../../../fixtures/native-smoke.csv"))?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Corpus, w, cx);
            s.import.paths = vec![path];
            s.inspect(w, cx)
        })?;
        self.ready(cx).await?;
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
        } else {
            self.update(cx, |s, w, cx| -> Result<()> {
                ensure!(
                    s.page == Page::Results && !s.graph.dirty,
                    "map run failed: {:?} {:?}",
                    s.notice.failure(),
                    s.editor.as_ref().map(|e| &e.form.title)
                );
                let p = s.project().context("semantic project missing")?;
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
            self.enter("query", "城市交通换乘与线路优化", cx)?;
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
                    ops["semantic_embedding"]["details"]["batches"][0]["cache_hits"] == 18,
                    "missing cached vectors: {}",
                    clip(&ops["semantic_embedding"].to_string(), 512)
                );
                s.notice.clear();
                s.choose_result("semantic_search".into(), w, cx);
                Ok(())
            })??;
            self.frame("semantic-ranking", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.record_count() > 0)?,
                "search table not displayed"
            );
        }
        if let Some(id) = previous {
            self.update(cx, |s, w, cx| {
                s.send(Op::OpenProject, json!({"project_id":id}), w, cx)
            })?;
            self.ready(cx).await?;
        }
        Ok(())
    }
}
