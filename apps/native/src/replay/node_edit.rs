//! Real, isolated parameter and navigator interactions. Never save the
//! synthetic catalog graph into the teaching project.
use super::*;

impl Host {
    fn fixture_node(&self, kind: &str, cx: &mut AsyncApp) -> Result<String> {
        self.update(cx, |s, w, cx| -> Result<String> {
            let mut graph = Workflow::default();
            let def =
                s.ws.definition(kind)
                    .with_context(|| format!("missing catalog node {kind}"))?;
            let id = graph.add_for_corpus(def, Default::default(), &s.ws.corpus);
            s.graph.load(Some(&graph), true);
            s.graph.center(&id);
            s.edit_node(w, cx);
            Ok(id)
        })?
    }

    fn config(&self, cx: &mut AsyncApp) -> Result<Value> {
        self.update(cx, |s, _, _| {
            s.graph
                .draft
                .node(&s.graph.selected)
                .map(|n| n.config.clone())
                .context("no selected node")
        })?
    }

    pub(super) async fn list_ready(&self, cx: &mut AsyncApp) -> Result<usize> {
        for _ in 0..120 {
            self.ready(cx).await?;
            if let Some(n) = self.update(cx, |s, _, _| {
                s.editor.as_ref().and_then(Editor::choice_count)
            })? {
                return Ok(n);
            }
        }
        anyhow::bail!("candidate list did not appear")
    }

    async fn unchanged(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        let before = self.config(cx)?;
        self.submit(cx)
            .await
            .with_context(|| format!("{name} could not apply unmodified controls"))?;
        let after = self.config(cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none() && !s.graph.dirty)? && after == before,
            "{name}: untouched parameters changed from {before} to {after}"
        );
        Ok(())
    }

    async fn catalog_editors(&self, cx: &mut AsyncApp) -> Result<()> {
        let keys = self.update(cx, |s, _, _| {
            s.ws.node_definitions
                .iter()
                .map(|def| def.kind.clone())
                .collect::<Vec<_>>()
        })?;
        let mut checks = String::from("node,parameters,visible\n");
        let mut destinations =
            String::from("node,node_title,parameter,parameter_label,target,target_label,status\n");
        let mut missing = Vec::new();
        for kind in &keys {
            self.fixture_node(kind, cx)?;
            let (title, params, shown, before) = self.update(cx, |s, _, _| {
                let e = s.editor.as_ref().unwrap();
                let def = s.ws.definition(kind).unwrap();
                let params = def
                    .params
                    .iter()
                    .map(|p| (p.param_id.clone(), p.label.clone()))
                    .collect::<Vec<_>>();
                (
                    def.title.clone(),
                    params,
                    e.visible_keys().len(),
                    s.graph.draft.clone(),
                )
            })?;
            ensure!(shown > 0, "empty node editor: {kind}");
            checks.push_str(&format!("{kind},{},{shown}\n", params.len()));
            if matches!(
                kind.as_str(),
                "tokenize"
                    | "sample_corpus"
                    | "save_wav"
                    | "save_xlsx"
                    | "filter_by_metadata"
                    | "semantic_embedding"
                    | "topic_modeling"
                    | "keyword_extraction"
                    | "group_compare"
                    | "similarity_analysis"
            ) {
                self.frame(&format!("controls-{kind}"), cx).await?;
            }
            // Keep the original unmarked screenshots above. Exercise each
            // real editor field without changing its prerequisites or values.
            for (id, label) in params {
                let result = self.locate_parameter(&id, cx).await;
                let (target, target_label, status) = match result {
                    Ok((key, name, dependency, read_only)) => {
                        let status = if dependency {
                            "依赖"
                        } else if read_only {
                            if kind == "dictionary_input" && id == "resource_id" {
                                self.frame("controls-dictionary-source", cx).await?;
                            }
                            "只读"
                        } else if key == id {
                            "直接"
                        } else {
                            "组合"
                        };
                        (key, name, status)
                    }
                    Err(error) => {
                        missing.push(format!("{kind}.{id}: {error:#}"));
                        (String::new(), String::new(), "未找到")
                    }
                };
                let fields = [
                    kind.as_str(),
                    &title,
                    &id,
                    &label,
                    &target,
                    &target_label,
                    status,
                ];
                destinations.push_str(
                    &fields
                        .map(|value| format!("\"{}\"", value.replace('"', "\"\"")))
                        .join(","),
                );
                destinations.push('\n');
                ensure!(
                    self.update(cx, |s, _, _| s.graph.draft == before && !s.graph.dirty)?,
                    "locating {kind}.{id} changed the workflow"
                );
            }
            self.unchanged(kind, cx).await?;
        }
        fs::write(self.output.join("node-editors.csv"), checks)?;
        fs::write(self.output.join("node-coach.csv"), destinations)?;
        ensure!(
            missing.is_empty(),
            "unreachable parameters: {}",
            missing.join(", ")
        );
        ensure!(keys.len() >= 63, "incomplete node catalog");
        Ok(())
    }

    async fn locate_parameter(
        &self,
        id: &str,
        cx: &mut AsyncApp,
    ) -> Result<(String, String, bool, bool)> {
        ensure!(
            self.update(cx, |s, w, cx| s.coach_field(id, w, cx))?,
            "no form mapping"
        );
        self.ready(cx).await?;
        let destination = self
            .update(cx, |s, w, cx| {
                let (field, dependency) = s.editor.as_ref()?.coach_destination(w, cx)?;
                Some((
                    field.key.clone(),
                    field.label.clone(),
                    dependency,
                    matches!(field.kind, crate::forms::Kind::Info),
                ))
            })?
            .context("destination is hidden or not focused")?;
        self.visible_target(&format!("form-coach-{}", destination.0), 0, cx)?;
        Ok(destination)
    }

    async fn parameter_behavior(&self, cx: &mut AsyncApp) -> Result<()> {
        self.fixture_node("similarity_analysis", cx)?;
        self.ready(cx).await?;
        self.click("form-add-min_similarity", 0, cx)?;
        self.submit(cx).await?;
        ensure!(
            self.config(cx)?["min_similarity"] == json!(0.21),
            "decimal step did not reach graph"
        );
        self.update(cx, |s, w, cx| s.edit_node(w, cx))?;
        self.ready(cx).await?;
        self.click("node-details", 0, cx)?;
        self.enter("_label", "筛选相近论文", cx)?;
        self.frame("controls-details", cx).await?;
        self.click("node-settings", 0, cx)?;
        self.ready(cx).await?;
        self.click("node-defaults", 0, cx)?;
        self.submit(cx).await?;
        ensure!(
            self.config(cx)?["min_similarity"] == json!(0.2)
                && self.update(cx, |s, _, _| s.graph.draft.nodes[0].label == "筛选相近论文")?,
            "reset did not keep the edited name and restore the default threshold"
        );

        self.fixture_node("keyword_extraction", cx)?;
        self.enter("keyword_method", "textrank", cx)?;
        ensure!(
            self.update(cx, |s, _, _| !s
                .editor
                .as_ref()
                .unwrap()
                .visible_keys()
                .contains(&"rank_window"))?,
            "advanced fields leaked"
        );
        self.frame("controls-basic", cx).await?;
        self.click("node-tier-advanced", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s
                .editor
                .as_ref()
                .unwrap()
                .visible_keys()
                .contains(&"rank_iterations"))?,
            "expert fields leaked"
        );
        self.click("node-tier-expert", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .unwrap()
                .visible_keys()
                .contains(&"rank_iterations"))?,
            "expert settings missing"
        );
        self.frame("controls-expert", cx).await?;
        self.click("node-tier-advanced", 0, cx)?;
        self.ready(cx).await?;
        self.frame("controls-textrank", cx).await?;
        self.key("f1", cx)?;
        self.frame("controls-parameter-help", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some() && s.guide.is_some())?,
            "missing contextual help"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.enter("rank_window", "1", cx)?;
        self.click("form-submit", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.error.is_some())
                && !s.graph.dirty)?,
            "invalid window accepted"
        );
        self.enter("rank_window", "6", cx)?;
        self.enter("keyword_method", "yake", cx)?;
        self.frame("controls-yake", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let keys = s.editor.as_ref().unwrap().visible_keys();
                keys.contains(&"yake_max_words") && !keys.contains(&"rank_window")
            })?,
            "YAKE controls are not scoped to the selected algorithm"
        );
        self.enter("keyword_method", "textrank", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.config(cx)?["rank_window"] == 6,
            "switching algorithms lost an edited parameter"
        );

        self.fixture_node("filter_terms", cx)?;
        self.enter("min_token_length", "5", cx)?;
        self.enter("max_token_length", "3", cx)?;
        self.ready(cx).await?;
        self.click("form-submit", 0, cx)?;
        self.frame("controls-length-warning", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .error
                .as_deref()
                .is_some_and(|msg| msg.contains("最大词长")))
                && !s.graph.dirty)?,
            "contradictory token lengths accepted"
        );
        self.enter("max_token_length", "0", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.config(cx)?["min_token_length"] == 5,
            "token length correction lost"
        );

        self.fixture_node("sample_corpus", cx)?;
        self.enter("_sample_by", "ratio", cx)?;
        self.enter("sample_ratio", "0.25", cx)?;
        self.enter("sample_mode", "systematic", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.config(cx)?["sample_ratio"] == json!(0.25),
            "lost sample ratio"
        );
        self.update(cx, |s, w, cx| s.edit_node(w, cx))?;
        self.enter("_sample_by", "size", cx)?;
        self.enter("sample_size", "32", cx)?;
        self.submit(cx).await?;
        let cfg = self.config(cx)?;
        ensure!(
            cfg["sample_ratio"].is_null()
                && cfg["sample_size"] == 32
                && cfg.get("_sample_by").is_none(),
            "stale sample ratio overrides size"
        );
        Ok(())
    }
    async fn project_choices(&self, cx: &mut AsyncApp) -> Result<()> {
        self.fixture_node("corpus_input", cx)?;
        self.enter("mode", "filtered_subset", cx)?;
        self.frame("controls-corpus-filter", cx).await?;
        self.click("form-choose-year_from", 0, cx)?;
        ensure!(self.list_ready(cx).await? > 1, "missing project years");
        self.frame("controls-years", cx).await?;
        self.click("choice-row-0", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .unwrap()
                .line_input("year_from")
                .is_some_and(|input| !input.read(cx).value().is_empty()))?,
            "year was not transferred to the input"
        );
        self.enter("mode", "selected_documents", cx)?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-scope", cx).await?;
        self.click("form-choose-selected_doc_ids", 0, cx)?;
        let n = self.list_ready(cx).await?;
        ensure!(n > 200, "expected bundled project titles, got {n}");
        self.click("choice-row-0", 0, cx)?;
        self.ready(cx).await?;
        self.click("choice-row-1", 0, cx)?;
        self.frame("compact-documents", cx).await?;
        self.click("choice-confirm", 0, cx)?;
        self.frame("compact-selected", cx).await?;
        self.click("form-choose-selected_doc_ids", 0, cx)?;
        self.list_ready(cx).await?;
        self.click("choice-row-2", 0, cx)?;
        self.key("escape", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_some() && !s.chooser_active())?,
            "Escape closed the underlying node"
        );
        self.submit(cx).await?;
        let cfg = self.config(cx)?;
        ensure!(
            rows(&cfg["selected_doc_ids"]).len() == 2 && cfg["year_from"].is_null(),
            "cancel or hidden fields leaked into scope: {cfg}"
        );
        capture::resize(self.h, (1280., 800.), cx).await?;
        for kind in ["filter_by_metadata", "conditional_router"] {
            self.fixture_node(kind, cx)?;
            self.enter("field", "year", cx)?;
            self.enter("operator", "gte", cx)?;
            self.ready(cx).await?;
            self.click("form-choose-values", 0, cx)?;
            ensure!(self.list_ready(cx).await? > 1, "no project years in {kind}");
            self.click("choice-row-0", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| !s.chooser_active())?,
                "numeric operand should be picked in one click"
            );
            if kind == "filter_by_metadata" {
                self.click("form-table-_additional_conditions-add", 0, cx)?;
                self.frame("controls-add-condition", cx).await?;
                self.click("form-table-_additional_conditions-remove-0", 0, cx)?;
                self.ready(cx).await?;
            }
            self.submit(cx).await?;
            let values = self.config(cx)?["values"].clone();
            ensure!(
                rows(&values).len() == 1
                    && values[0].as_str().is_some_and(|s| s.parse::<i32>().is_ok()),
                "{kind} kept a stale source after switching to years: {values}"
            );
        }
        self.fixture_node("select_dictionary_tables", cx)?;
        self.ready(cx).await?;
        self.click("form-choose-selected_table_ids", 0, cx)?;
        ensure!(self.list_ready(cx).await? > 3, "dictionary choices missing");
        self.frame("controls-dictionaries", cx).await?;
        self.key("escape", cx)?;
        self.unchanged("dictionary checklist", cx).await?;
        Ok(())
    }

    async fn table_controls(&self, cx: &mut AsyncApp) -> Result<()> {
        self.fixture_node("split_corpus", cx)?;
        self.ready(cx).await?;
        self.click("form-table-splits-add", 0, cx)?;
        self.frame("controls-split", cx).await?;
        self.click("form-submit", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.error.is_some()))?,
            "missing split name accepted"
        );
        self.click("form-table-splits-remove-2", 0, cx)?;
        self.unchanged("split add and remove", cx).await?;
        self.fixture_node("overlay_dictionary_rules", cx)?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-rules", cx).await?;
        self.click("form-table-overlay_rows-add", 0, cx)?;
        self.frame("compact-rules-add", cx).await?;
        self.key("escape", cx)?;
        self.fixture_node("keyword_extraction", cx)?;
        self.enter("keyword_method", "textrank", cx)?;
        self.frame("compact-basic", cx).await?;
        self.click("node-tier-expert", 0, cx)?;
        self.frame("compact-expert", cx).await?;
        self.click("node-tier-basic", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s
                .editor
                .as_ref()
                .unwrap()
                .visible_keys()
                .contains(&"rank_iterations"))?,
            "compact disclosure did not reset"
        );
        self.key("escape", cx)?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        Ok(())
    }

    pub(super) async fn node_editors(&self, cx: &mut AsyncApp) -> Result<()> {
        let workflow = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.ready(cx).await?;
        let (_, map, _, _) = self.update(cx, |s, _, _| s.graph.probe())?;
        self.gesture(map.center(), map.center(), cx)?;
        let camera = self.update(cx, |s, _, _| s.graph.probe().3)?;
        self.gesture(map.center(), map.center() + point(px(10.), px(5.)), cx)?;
        self.frame("compact-minimap", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.probe().3 != camera && !s.graph.dirty)?,
            "compact navigation failed"
        );
        capture::resize(self.h, (1280., 800.), cx).await?;
        for node in &workflow.nodes {
            self.update(cx, |s, w, cx| {
                s.graph.center(&node.node_id);
                s.edit_node(w, cx);
            })?;
            self.unchanged(&format!("loaded {}", node.node_type), cx)
                .await?;
        }
        self.catalog_editors(cx).await?;
        self.parameter_behavior(cx).await?;
        self.project_choices(cx).await?;
        self.table_controls(cx).await?;
        self.update(cx, |s, _, _| s.graph.load(Some(&workflow), true))?;
        Ok(())
    }
}
