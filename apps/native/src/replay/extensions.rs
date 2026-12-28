//! Exercise the real forms, worker queue and persisted graph in a private
//! workspace. Only the OS file picker is replaced by a fixture path.
use super::*;

impl Host {
    pub(super) async fn extensions(&self, cx: &mut AsyncApp) -> Result<()> {
        let old = self.output.join("archive.tfproj");
        fs::create_dir_all(old.join("metadata"))?;
        let manifest = old.join("project.json");
        let source = serde_json::to_vec(&json!({
            "id":"old","name":"城市数据研究","schema_version":"1.0.0",
            "dictionary_set":{"sheets":{"stopwords":{"kind":"stopwords","entries":[{"source":"因此"}]}}},
            "pipeline":{"name":"旧版流程","analysis":{"top_n":25}}
        }))?;
        fs::write(&manifest, &source)?;
        fs::write(
            old.join("metadata/corpus.json"),
            serde_json::to_vec(&json!([
                {"doc_id":"old-1","raw_text":"城市数据 开放研究 城市数据 数据治理 urban research public access","year":2020},
                {"doc_id":"old-2","raw_text":"城市研究 数据治理 公共空间 urban research open governance","year":2021},
                {"doc_id":"old-3","raw_text":"城市交通 数据治理 开放研究 公共服务 open data public transport","year":2022}
            ]))?,
        )?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Projects, w, cx);
            s.notice.clear();
            s.review_migration(manifest.clone(), w, cx)
        })?;
        self.frame("migration", cx).await?;
        self.submit(cx).await?;
        self.frame("migration-report", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.len() == 3
                && s.editor
                    .as_ref()
                    .is_some_and(|e| e.form.title == "迁移副本已创建")
                && s.graph.draft.native_profile())?
                && fs::read(&manifest)? == source,
            "legacy migration failed"
        );
        self.key("escape", cx)?;
        // Recreate an unmarked legacy draft in memory only. Declining F5
        // must preserve the draft, the migrated project and its source.
        let saved = self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            let before = s.graph.draft.clone();
            if let Some(meta) = s
                .graph
                .draft
                .meta
                .get_mut("meta")
                .and_then(Value::as_object_mut)
            {
                meta.remove("execution_profile");
            }
            s.graph.dirty = true;
            before
        })?;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.frame("legacy-run-confirm", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active()
                && s.graph.dirty
                && s.busy.is_none())?,
            "the draft was saved or executed without confirmation"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            ensure!(
                !s.confirm.active()
                    && s.graph.dirty
                    && !s.graph.draft.native_profile()
                    && s.ws.workflow() == Some(&saved)
                    && s.busy.is_none(),
                "declining a run changed the saved workflow or the active draft"
            );
            s.graph.draft = saved;
            s.graph.dirty = false;
            Ok(())
        })??;
        ensure!(
            fs::read(&manifest)? == source,
            "the migration source changed"
        );
        self.update(cx, |s, w, cx| {
            s.go(Page::Settings, w, cx);
            s.inspect_example(w, cx)
        })?;
        self.frame("plugin-review", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.wasm_plugins.is_empty()
                && s.editor.is_some())?,
            "unconfirmed plugin activated"
        );
        self.submit(cx).await?;
        let kind = self.update(cx, |s, _, _| -> Result<String> {
            ensure!(
                s.ws.wasm_plugins.len() == 1 && s.ws.wasm_plugins[0]["enabled"] == true,
                "missing plugin"
            );
            s.scroll.set_offset(point(px(0.), px(-310.)));
            s.notice.clear();
            let id = format!("wasm_{}", field(&s.ws.wasm_plugins[0], "sha256"));
            ensure!(
                s.ws.definition(&id).is_some(),
                "no definition: {:?}",
                s.ws.index_warnings
            );
            Ok(id)
        })??;
        self.frame("plugin-settings", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.update(cx, |s, _, _| s.scroll.set_offset(point(px(0.), px(-464.))))?;
        self.frame("compact-plugin", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.add_node(w, cx)
        })?;
        self.library_pick(&kind, "plugin-node-library", cx).await?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| s.edit_node(w, cx))?;
        self.enter("min_tf", "1", cx)?;
        self.frame("plugin-options", cx).await?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let graph = &mut s.graph.draft;
            let find = |kind: &str| {
                graph
                    .nodes
                    .iter()
                    .find(|n| n.node_type == kind)
                    .map(|n| n.node_id.clone())
                    .with_context(|| format!("missing {kind}"))
            };
            let freq = find("frequency_statistics")?;
            let kw = find("keyword_extraction")?;
            let wasm = find(&kind)?;
            let sink = find("save_csv")?;
            ensure!(
                graph.node(&wasm).unwrap().config["min_tf"] == 1,
                "min_tf not applied"
            );
            graph.connect(
                &freq,
                "frequency_table",
                &wasm,
                "table_in",
                &s.ws.port_compatibility,
            )?;
            graph.connect(
                &wasm,
                "wasm_table",
                &sink,
                "table_in",
                &s.ws.port_compatibility,
            )?;
            s.graph.center(&kw);
            s.edit_node(w, cx);
            Ok(())
        })??;
        self.enter("keyword_method", "yake", cx)?;
        self.frame("yake-selection", cx).await?;
        self.click("form-select-keyword_method", 0, cx)?;
        self.frame("keyword-methods", cx).await?;
        self.key("end", cx)?;
        self.key("up", cx)?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.key == "keyword_method" && f.value == "nc_value")))?,
            "expected NC-Value from the picker"
        );
        self.frame("keyword-choice", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.update(cx, |s, _, _| s.editor.as_ref().unwrap().scroll_to(0.))?;
        self.frame("compact-keyword-choice", cx).await?;
        self.click("form-select-keyword_method", 0, cx)?;
        self.frame("compact-keyword-methods", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.submit(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            ensure!(
                s.page == Page::Results && !s.graph.dirty,
                "plugin run failed: {:?} {:?}",
                s.editor.as_ref().map(|e| &e.form.title),
                s.notice.failure()
            );
            let p = s.project().unwrap();
            ensure!(
                p.result_counts.get("wasm_table").is_some_and(|&n| n > 0),
                "missing wasm_table: {:?}",
                p.result_counts
            );
            ensure!(
                s.result_title("wasm_table").contains("词频占比"),
                "plugin title missing"
            );
            ensure!(
                p.workflow()
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|n| n.node_type == "keyword_extraction"
                        && n.config["keyword_method"] == "nc_value"),
                "NC-Value not saved"
            );
            let run = p.latest().context("missing keyword run")?;
            ensure!(run["execution_plan"]["operations"]["keyword_extraction"]["details"]["keyword_method"] == "nc_value",
                "saved run does not identify NC-Value");
            s.choose_result("wasm_table".to_owned(), w, cx);
            s.notice.clear();
            Ok(())
        })??;
        self.frame("plugin-result", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.record_count() > 0)?,
            "empty plugin table view"
        );
        Ok(())
    }
}
