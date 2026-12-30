//! Additional workshops use the same user-selected CSV path as --coach-paths.
//! Verification needs the real offline BGE bundle and sample Wasm plugin.
use super::*;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

const EVIDENCE: &str = "从词项追到原文并提交复核";
const CORPUS: &str = "保存并重用语料视图";
const SETTINGS: &str = "查看资源与插件权限";
const SEMANTIC: &str = "校验模型并接入语义分析";
const EXPERIMENT: &str = "只改一个参数做对照";
const BGE: &str = "bge-small-zh-v1.5";

impl Host {
    pub(in crate::replay) async fn coach_labs(&self, cx: &mut AsyncApp) -> Result<()> {
        // The export contains the full table. Personal practice finishes on
        // a filtered row, and the next workshop must follow that selection.
        let (project, run, first) = self.personal_project(cx).await?;
        let term = self
            .update(cx, |s, _, _| s.selected().map(|row| string(&row["term"])))?
            .context("missing the filtered row at the end of personal practice")?;
        ensure!(
            !term.is_empty() && term != first,
            "export unexpectedly reset the filtered selection"
        );
        let saved = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        self.evidence_exercise(&run, &term, cx).await?;
        self.corpus_exercise(cx).await?;
        self.settings_exercise(cx).await?;
        self.semantic_exercise(&saved, cx).await?;
        self.experiment_exercise(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.pid() == project
                && s.ws.corpus.len() == 18
                && !s.graph.dirty
                && s.graph.draft == saved
                && s.ws.workflow() == Some(&saved)
                && s.open_reviews() == 1
                && s.ws.wasm_plugins.is_empty()
                && s.project().is_some_and(|p| p.corpus_views.len() == 1
                    && p.run_history.len() == 3
                    && p.run_history[0]["run_id"] == run))?,
            "a workshop lost the original analysis, saved workflow, view or pending review"
        );
        self.path_progress(
            &project,
            &[EVIDENCE, CORPUS, SETTINGS, SEMANTIC, EXPERIMENT],
            "coach-labs.json",
            cx,
        )
    }

    async fn evidence_exercise(&self, run: &str, term: &str, cx: &mut AsyncApp) -> Result<()> {
        self.choose_workshop(EVIDENCE, "evidence", Page::Results, cx)
            .await?;
        self.path_action(2, "review-evidence", cx).await?;
        let document = self.update(cx, |s, _, _| -> Result<_> {
            let row = s.selected().context("no frequency selected")?;
            let reader = s
                .analysis
                .evidence
                .as_ref()
                .context("missing concordance")?;
            let data = &reader.data;
            ensure!(
                data.run_id.as_deref() == Some(run)
                    && data.result_key == TABLE
                    && data.target.term == term
                    && row["tf"] == data.occurrences
                    && row["df"] == data.documents.len(),
                "the review lost the original term or run"
            );
            let hit = data
                .documents
                .get(reader.doc)
                .context("missing matching document")?;
            Ok([hit.title.clone(), hit.id.clone(), hit.original.clone()])
        })??;
        self.path_action(3, "review-original", cx).await?;
        self.expect_dialog("原始文档", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .map(|item| &item.value)
                .eq(document.iter())))?,
            "opening the full text changed the document or passage"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.acknowledge_stop(cx).await?;
        self.path_action(4, "review-back-to-row", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.is_none()
                && s.selected().is_some_and(|r| r["term"] == term))?,
            "closing evidence lost the selected row"
        );
        self.path_action(4, "review-request", cx).await?;
        self.expect_dialog("新建复核", cx)?;
        let reason = format!("请核对文档 {} 中的原词", document[1]);
        self.enter("kind", "dictionary_patch", cx)?;
        self.enter("reason", &reason, cx)?;
        self.submit(cx).await?;
        self.expect_dialog("词条修订", cx)?;
        ensure!(
            self.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .and_then(|e| e.line_input("source_term"))
                .is_some_and(|v| v.read(cx).value().as_str() == term)
                && s.open_reviews() == 0)?,
            "the review did not start with the selected term"
        );
        self.submit(cx).await?;
        self.path_action(5, "review-queued", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Reviews
                && s.project().is_some_and(|p| p.review_tasks.len() == 1
                    && p.review_tasks[0]["status"] == "open"
                    && p.review_tasks[0]["description"] == reason
                    && p.review_tasks[0]["target_ref"]["run_id"] == run
                    && p.review_tasks[0]["target_ref"]["result_key"] == TABLE
                    && p.review_tasks[0]["payload"]["source_term"] == term
                    && p.dictionary_set
                        .collections
                        .values()
                        .all(|g| g.tables.is_empty())))?,
            "the proposal was applied prematurely or lost its provenance"
        );
        self.path_action(6, "review-details", cx).await?;
        self.expect_dialog("复核队列 · 详细信息", cx)?;
        self.finish_path(cx).await
    }

    async fn corpus_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (724., 501.), cx).await?;
        self.choose_workshop(CORPUS, "view", Page::Corpus, cx)
            .await?;
        self.path_action(2, "compact-view-all", cx).await?;
        self.path_action(2, "compact-view-filter", cx).await?;
        self.expect_dialog("保存语料视图", cx)?;
        self.enter("name", "2018 年轨道交通", cx)?;
        self.enter("year", "2018", cx)?;
        self.submit(cx).await?;
        let id = self.update(cx, |s, _, _| -> Result<_> {
            let project = s.project().context("lost project after saving the view")?;
            let [view] = project.corpus_views.as_slice() else {
                anyhow::bail!("expected one view")
            };
            ensure!(
                view["name"] == "2018 年轨道交通"
                    && view["filter_spec"]["year"] == "2018"
                    && rows(&view["doc_ids"]).len() == 18,
                "fixed scope or year filter not saved"
            );
            Ok(field(view, "id").to_owned())
        })??;
        self.path_action(3, "compact-view-created", cx).await?;
        self.path_action(3, "compact-view-picker", cx).await?;
        capture::checked_click(self.h, "sheet-options", 1, (24., 16.), cx)?;
        self.ready(cx).await?;
        self.path_action(4, "compact-view-selected", cx).await?;
        let selected = self.update(cx, |s, _, _| -> Result<_> {
            let visible = &s.grid.items.visible;
            ensure!(
                !id.is_empty()
                    && s.import.scope.view() == Some(id.as_str())
                    && visible.len() == 6
                    && visible.iter().all(|i| s.ws.corpus[*i]["year"] == 2018
                        && field(&s.ws.corpus[*i], "doc_id").starts_with("NOTE-T"))
                    && s.ws.corpus.len() == 18
                    && s.ws.workflow() == Some(&s.graph.draft),
                "the view must show the six transport excerpts while retaining all 18 inputs"
            );
            Ok(s.selected().context("missing view selection")?.into_owned())
        })??;
        self.path_action(5, "compact-view-document", cx).await?;
        self.expect_dialog("文档信息", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|editor| [
                "doc_id", "title", "raw_text"
            ]
            .into_iter()
            .all(|key| editor
                .form
                .fields
                .iter()
                .any(|item| item.value == field(&selected, key)))))?,
            "view details do not show the selected document"
        );
        self.finish_path(cx).await
    }

    async fn settings_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        self.choose_workshop(SETTINGS, "resources", Page::Settings, cx)
            .await?;
        self.path_action(2, "compact-offline-guide", cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let guide = s.guide.as_ref().context("missing offline guide")?;
            guide
                .input
                .update(cx, |v, cx| v.set_value("给系统留多少内存", w, cx));
            Ok(())
        })??;
        self.frame("paths-compact-guide-resources", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .guide
                .as_ref()
                .and_then(|g| g.title())
                .is_some_and(|title| title.contains("内存")))?,
            "offline help did not find the memory chapter"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.acknowledge_stop(cx).await?;
        self.path_action(3, "compact-monitor", cx).await?;
        for _ in 0..200 {
            if self.update(cx, |s, _, _| s.monitor.sampled())? {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(30))
                .await;
        }
        ensure!(
            self.update(cx, |s, _, _| s.monitor.sampled())?,
            "monitor never observed memory usage"
        );
        self.frame("paths-compact-monitor-samples", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.acknowledge_stop(cx).await?;
        self.path_action(4, "plugin-permissions", cx).await?;
        self.expect_dialog("确认安装插件", cx)?;
        let (path, digest) = self
            .update(cx, |s, _, _| {
                let items = &s.editor.as_ref()?.form.fields;
                Some((
                    items.iter().find(|i| i.label == "来源")?.value.clone(),
                    items
                        .iter()
                        .find(|i| i.label.contains("SHA-256"))?
                        .value
                        .clone(),
                ))
            })?
            .context("missing plugin source or digest")?;
        let bytes = fs::read(&path)?;
        let mut expected = String::with_capacity(64);
        for byte in Sha256::digest(bytes) {
            write!(expected, "{byte:02x}")?;
        }
        ensure!(
            (path.ends_with("term-share.wasm") || path.ends_with("term_share.wasm"))
                && digest.trim_start_matches("sha256:") == expected,
            "the sample plugin and reported checksum do not match"
        );
        self.finish_path(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.wasm_plugins.is_empty())?,
            "cancelling the plugin review installed an extension"
        );
        Ok(())
    }

    async fn semantic_exercise(&self, saved: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        self.choose_workshop(SEMANTIC, "semantic", Page::Models, cx)
            .await?;
        self.path_action(2, "model-inventory", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.bundled_model(BGE)
                && s.model_state(BGE) == textflow_models::State::Ready)?,
            "the packaged Chinese embedding model is not ready offline"
        );
        self.path_action(3, "model-verified", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.models.verified(BGE) && s.editor.is_none())?,
            "the bundled model did not pass its integrity check"
        );
        self.path_action(3, "semantic-template", cx).await?;
        self.expect_dialog("语义分析", cx)?;
        self.submit(cx).await?;
        self.expect_dialog("主题地图 · 设置", cx)?;
        self.frame("paths-semantic-defaults", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                [("model", BGE), ("backend", "rten"), ("csv", "false")]
                    .into_iter()
                    .all(|(k, v)| e.form.fields.iter().any(|f| f.key == k && f.value == v))
            }))?,
            "topic map did not select the ready model and local CPU backend"
        );
        self.submit(cx).await?;
        self.path_action(4, "semantic-draft", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                let graph = &s.graph.draft;
                s.graph.dirty
                    && s.ws.workflow() == Some(saved)
                    && graph.nodes.len() == saved.nodes.len() + 4
                    && graph.edges.len() == saved.edges.len() + 4
                    && [
                        "semantic_embedding",
                        "semantic_clusters",
                        "semantic_topics",
                        "semantic_projection",
                    ]
                    .iter()
                    .all(|kind| {
                        graph
                            .nodes
                            .iter()
                            .any(|n| n.node_type == *kind && !n.bypassed())
                    })
            })?,
            "semantic template did not produce four linked draft nodes"
        );
        self.path_action(5, "semantic-preflight", cx).await?;
        self.expect_dialog("原生工作流检查通过", cx)?;
        self.finish_path(cx).await?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.graph.dirty
                && s.graph.draft == *saved
                && s.project().is_some_and(|p| p.run_history.len() == 1))?,
            "the preflight ran or saved a model, or the original graph could not be restored"
        );
        Ok(())
    }

    async fn experiment_exercise(&self, cx: &mut AsyncApp) -> Result<()> {
        self.choose_workshop(EXPERIMENT, "experiment", Page::Experiments, cx)
            .await?;
        let node = self
            .update(cx, |s, _, _| {
                s.graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == "filter_terms")
                    .map(|n| n.node_id.clone())
            })?
            .context("missing term filter")?;
        self.path_action(1, "experiment-new", cx).await?;
        self.expect_dialog("新建对照实验", cx)?;
        self.enter("name", "词频门槛对照", cx)?;
        self.enter("param", &format!("{node}\nmin_term_frequency"), cx)?;
        self.submit(cx).await?;
        self.expect_dialog("设置取值", cx)?;
        self.enter("values", "3", cx)?;
        self.submit(cx).await?;
        self.path_action(2, "experiment-saved", cx).await?;
        let experiment = self.update(cx, |s, _, _| -> Result<_> {
            let p = s.project().context("no experiment project")?;
            let [spec] = p.experiment_specs.as_slice() else {
                anyhow::bail!("expected one experiment")
            };
            let matrix = rows(&spec["variant_matrix"]);
            ensure!(
                matrix.len() == 2
                    && matrix[0]["node_overrides"] == json!({})
                    && matrix[1]["node_overrides"][&node]["min_term_frequency"] == 3
                    && p.run_history.len() == 1,
                "saving the experiment must preserve the baseline and change just one parameter"
            );
            Ok(field(spec, "experiment_id").to_owned())
        })??;
        self.path_action(2, "experiment-confirm", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.confirm.active()
                && s.busy.is_none()
                && s.project().is_some_and(|p| p.run_history.len() == 1))?,
            "experiment started before confirmation"
        );
        capture::checked_click(self.h, "dialog-actions", 1, (24., 16.), cx)?;
        self.frame("paths-experiment-result", cx).await?;
        let pair = self.update(cx, |s, _, _| -> Result<_> {
            let p = s.project().context("experiment lost its project")?;
            let [_, base, trial] = p.run_history.as_slice() else {
                anyhow::bail!("expected exactly two new runs")
            };
            let count = |run: &Value| {
                rows(&run["artifacts"])
                    .iter()
                    .find(|a| a["kind"] == "table" && a["result_key"] == TABLE)
                    .and_then(|a| a["row_count"].as_u64())
            };
            ensure!(
                !experiment.is_empty()
                    && [base, trial]
                        .into_iter()
                        .all(|r| r["experiment_id"] == experiment
                            && r["status"] == "completed"
                            && r["processed_document_count"] == 18)
                    && base["variant_label"] != trial["variant_label"]
                    && count(base)
                        .zip(count(trial))
                        .is_some_and(|(a, b)| a > b && b > 0)
                    && p.result_counts
                        .get(TABLE)
                        .is_some_and(|n| Some(*n as u64) == count(trial)),
                "raising the frequency threshold did not produce a smaller archived result"
            );
            Ok(format!(
                "{}\n{}",
                field(base, "run_id"),
                field(trial, "run_id")
            ))
        })??;
        self.path_action(3, "experiment-runs", cx).await?;
        self.path_action(3, "experiment-picker", cx).await?;
        self.expect_dialog("对比两次运行", cx)?;
        self.submit(cx).await?;
        self.frame("paths-experiment-comparison", cx).await?;
        self.expect_dialog("运行对比", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.value == pair)))?,
            "comparison did not select both confirmed experiment runs"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.path_action(4, "experiment-complete", cx).await?;
        self.finish_path(cx).await
    }
}
