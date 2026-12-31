//! Click the painted GPUI port circles. Use a fresh project, never the
//! teaching graphs. Only fixture placement skips the normal editor controls.
use super::*;

impl Host {
    async fn port_pair(
        &self,
        empty: &Workflow,
        left: &str,
        right: &str,
        cx: &mut AsyncApp,
    ) -> Result<(String, String)> {
        let pair = self.update(cx, |s, w, cx| -> Result<_> {
            let mut g = empty.clone();
            let mut add = |kind: &str, x: f32| -> Result<_> {
                Ok(g.add_for_corpus(
                    s.ws.definition(kind).context("missing node definition")?,
                    workflow::Position { x, y: 100. },
                    &s.ws.corpus,
                ))
            };
            let a = add(left, 100.)?;
            let b = add(right, 560.)?;
            // Undoing the first connection must return to a clean pair. Save
            // that starting point so Ctrl+S later checks a real stored graph.
            let patch = s
                .project()
                .context("missing port project")?
                .workflow_patch(&g);
            s.graph.load(Some(&g), true);
            s.send(Op::SaveProject, patch, w, cx);
            s.graph.map_hidden = false;
            w.focus(&s.focus, cx);
            cx.notify();
            Ok((a, b))
        })??;
        cx.update(|cx| cx.global_mut::<capture::Preview>().rects.clear());
        self.ready(cx).await?;
        Ok(pair)
    }

    pub(super) async fn pin(
        &self,
        id: &str,
        side: &str,
        index: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let name = format!("pin-{id}-{side}-{index}");
        capture::checked_click(self.h, &name, 0, (1., 1.), cx)
            .with_context(|| format!("cannot click {name}"))?;
        self.ready(cx).await
    }

    pub(super) async fn port_connections(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "端口与连接回放", cx)?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| s.go(Page::Workflow, w, cx))?;
        self.ready(cx).await?;
        let empty = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(empty.nodes.is_empty() && empty.edges.is_empty());
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            self.component_cards(prefix, &empty, cx).await?;
            self.component_versions(prefix, cx).await?;
            self.dictionary_paths(prefix, &empty, cx).await?;
            let (source, consumer) = self
                .port_pair(&empty, "build_network", "graph_metrics", cx)
                .await?;
            self.frame(&format!("{prefix}-sockets"), cx).await?;
            let before = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            self.click("node-output", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .title
                    .ends_with("节点检查")
                    && e.form.fields.iter().any(|f| f.label == "流程尚未就绪")))?,
                "draft inspector unavailable"
            );
            self.frame(&format!("{prefix}-draft-inspector"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.editor.is_none()
                && s.graph.draft == before
                && !s.graph.dirty)?);
            // Preserve menu access and ensure that cancelling it does not edit anything.
            self.click("connect", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_some())?,
                "legacy menu unavailable"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.pin(&source, "out", 1, cx).await?;
            self.key("ctrl-3", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Corpus
                    && s.graph.pending_link().is_none())?,
                "leaving the canvas kept the pending wire"
            );
            self.key("ctrl-5", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.page == Page::Workflow
                && !s.graph.dirty
                && s.graph.pending_link().is_none())?);
            self.pin(&source, "out", 1, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.pending_link() == Some(1)
                    && !s.graph.dirty)?,
                "{prefix}: expected only the edge input to light up"
            );
            self.frame(&format!("{prefix}-selected"), cx).await?;
            self.pin(&consumer, "in", 0, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| !s.graph.dirty
                    && s.graph.pending_link() == Some(1))?,
                "wrong input changed or lost the connection"
            );
            self.key("escape", cx)?;
            ensure!(self.update(cx, |s, _, _| s.graph.pending_link().is_none()
                && !s.graph.dirty)?);
            self.pin(&source, "out", 0, cx).await?;
            self.pin(&consumer, "in", 0, cx).await?;
            self.pin(&consumer, "in", 1, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.pending_link() == Some(1))?,
                "reverse selection ignored the input"
            );
            self.frame(&format!("{prefix}-reverse"), cx).await?;
            self.pin(&source, "out", 1, cx).await?;
            let paired = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            ensure!(
                paired.edges.len() == 2
                    && paired
                        .edges
                        .iter()
                        .zip(["graph_node_table", "graph_edge_table"])
                        .all(|(edge, port)| edge.from_node == source
                            && edge.to_node == consumer
                            && edge.from_port == port
                            && edge.to_port == format!("{port}_in")),
                "{prefix}: wrong socket pair: {:?}",
                paired.edges
            );
            self.frame(&format!("{prefix}-paired"), cx).await?;
            self.key("shift-f1", cx)?;
            self.ready(cx).await?;
            self.pin(&consumer, "in", 1, cx).await?;
            self.frame(&format!("{prefix}-port-help"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft == paired
                    && s.graph.pending_link().is_none()
                    && s.orb_readout()
                        .is_some_and(|(_, text)| text.contains("边表输入")
                            && !text.contains("节点表输入")
                            && text.contains("构建网络")))?,
                "inspection should explain only the selected edge table input without editing it"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.key("ctrl-z", cx)?;
            ensure!(self.update(cx, |s, _, _| s.graph.draft.edges.len() == 1)?);
            self.key("ctrl-y", cx)?;
            ensure!(self.update(cx, |s, _, _| s.graph.draft == paired)?);
            // Restore the same second edge via the original connection menu.
            // A new edge ID is fine. The four saved endpoint IDs must match.
            self.key("ctrl-z", cx)?;
            self.ready(cx).await?;
            self.pin(&source, "out", 1, cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            self.click("connect", 0, cx)?;
            self.frame(&format!("{prefix}-menu"), cx).await?;
            self.submit(cx).await?;
            let via_menu = self.update(cx, |s, _, _| s.graph.draft.clone())?;
            ensure!(
                via_menu.edges.len() == paired.edges.len()
                    && via_menu
                        .edges
                        .iter()
                        .zip(&paired.edges)
                        .all(|(a, b)| a.from_node == b.from_node
                            && a.from_port == b.from_port
                            && a.to_node == b.to_node
                            && a.to_port == b.to_port),
                "{prefix}: the original connection menu disagrees with the pins"
            );
            let paired = via_menu;
            self.pin(&consumer, "in", 1, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.pending_link() == Some(0))?,
                "occupied input advertised a target"
            );
            self.pin(&consumer, "in", 1, cx).await?;
            ensure!(self.update(cx, |s, _, _| s.graph.pending_link().is_none()
                && s.graph.draft == paired)?);
            self.key("-", cx)?;
            self.ready(cx).await?;
            self.frame(&format!("{prefix}-zoom"), cx).await?;
            self.pin(&source, "out", 1, cx).await?;
            self.key("escape", cx)?;
            self.key("ctrl-s", cx)?;
            self.ready(cx).await?;
            let pid = self.update(cx, |s, _, _| s.pid().to_string())?;
            self.update(cx, |s, w, cx| {
                s.send(Op::OpenProject, json!({"project_id":pid}), w, cx)
            })?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .ws
                    .workflow()
                    .is_some_and(|g| g.edges == paired.edges)
                    && !s.graph.dirty
                    && s.graph.pending_link().is_none())?,
                "saved port ids changed across a reopen"
            );
            self.update(cx, |s, w, cx| s.go(Page::Workflow, w, cx))?;
            self.ready(cx).await?;
            let (router, _) = self
                .port_pair(&empty, "conditional_router", "join_results", cx)
                .await?;
            self.frame(&format!("{prefix}-five-outputs"), cx).await?;
            for i in 0..5 {
                self.pin(&router, "out", i, cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.graph.pending_link().is_some())?,
                    "missing output {i}"
                );
                self.key("escape", cx)?;
            }
            let (src, dst) = self
                .port_pair(&empty, "corpus_input", "frequency_statistics", cx)
                .await?;
            self.pin(&src, "out", 0, cx).await?;
            self.pin(&dst, "in", 0, cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.is_some() && !s.graph.dirty)?,
                "adapter must be confirmed before editing"
            );
            self.frame(&format!("{prefix}-bridge"), cx).await?;
            self.submit(cx).await?;
            ensure!(self.update(cx, |s, _, _| {
                s.graph.draft.edges.len() == 2
                    && s.graph
                        .draft
                        .nodes
                        .iter()
                        .filter(|n| n.node_type == "tokenize")
                        .count()
                        == 1
            })?);
            self.key("ctrl-z", cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.nodes.len() == 2
                    && s.graph.draft.edges.is_empty()
                    && !s.graph.dirty)?,
                "adapter not undone as one edit"
            );
            self.port_pair(&empty, "table_input", "map_terms", cx)
                .await?;
            // Hold the background lane so cancellation and late completion
            // are deterministic, even on a very fast machine.
            let gate = self.update(cx, |s, _, _| s.graph.inspections.clone())?;
            let hold = gate.try_lock_arc().context("busy preflight lane")?;
            self.key("f5", cx)?;
            ensure!(self.update(cx, |s, _, _| s.graph.checking.is_some())?);
            self.key("escape", cx)?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.checking.is_none()
                    && s.graph.draft.edges.is_empty())?,
                "cancelled preflight must not install a wire"
            );
            self.key("f5", cx)?;
            self.update(cx, |s, _, cx| {
                s.graph.start_edit();
                s.graph.draft.name.push_str(" v2");
                s.graph.history(false);
                cx.notify();
            })?;
            drop(hold);
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.checking.is_none()
                    && s.editor.is_none()
                    && s.busy.is_none()
                    && s.graph.draft.edges.is_empty()
                    && !s.graph.dirty)?,
                "old check survived an undo"
            );
            self.key("ctrl-k", cx)?;
            self.frame(&format!("{prefix}-wire-preview"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.edges.is_empty()
                    && s.editor
                        .as_ref()
                        .is_some_and(|e| e.form.title == "检查缺少的连线"))?,
                "inspection edited a draft"
            );
            self.submit(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.graph.draft.edges.len() == 1
                && s.graph.draft.edges[0].reason().is_some())?);
            self.key("ctrl-z", cx)?;
            self.ready(cx).await?;
            ensure!(self.update(cx, |s, _, _| s.graph.draft.edges.is_empty()
                && !s.graph.dirty)?);
            self.update(cx, |s, w, cx| {
                let mut g = s.graph.draft.clone();
                g.add(
                    s.ws.definition("table_input").unwrap(),
                    workflow::Position { x: 100., y: 384. },
                );
                s.graph.load(Some(&g), true);
                w.focus(&s.focus, cx);
                cx.notify();
            })?;
            self.ready(cx).await?;
            self.key("f5", cx)?;
            self.frame(&format!("{prefix}-wire-choose"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.edges.is_empty()
                    && s.editor
                        .as_ref()
                        .is_some_and(|e| e.form.title == "选择输入来源"))?,
                "ambiguous input was not offered"
            );
            self.click("form-submit", 0, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.edges.is_empty()
                    && s.editor.as_ref().is_some_and(|e| e.error.is_some()))?,
                "input without selection accepted"
            );
            self.enter("wire", "1", cx)?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.draft.edges.len() == 1
                    && s.graph.draft.edges[0].from_node
                        == s.graph.draft.nodes[2].node_id)?,
                "chosen table ignored"
            );
        }
        self.table_figures(&empty, cx).await
    }

    async fn component_cards(
        &self,
        prefix: &str,
        empty: &Workflow,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.graph.load(Some(empty), true);
            s.graph.tree_hidden = false;
            w.focus(&s.focus, cx);
            cx.notify();
        })?;
        self.ready(cx).await?;
        self.click("component-manager", 0, cx)?;
        self.frame(&format!("{prefix}-components"), cx).await?;
        self.submit(cx).await?;
        let original = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            original.nodes.len() == 6
                && original.edges.len() == 5
                && original.components().len() == 1,
            "preset did not insert a real graph"
        );
        self.frame(&format!("{prefix}-folded"), cx).await?;
        let center = self
            .visible_target("component-card-component-1", 0, cx)?
            .center();
        self.gesture(center, center + point(px(30.), px(15.)), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .graph
                .draft
                .nodes
                .iter()
                .zip(&original.nodes)
                .all(|(a, b)| a.position != b.position))?,
            "fold drag did not move all members"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == original)?,
            "drag did not undo atomically"
        );
        let center = self
            .visible_target("component-card-component-1", 0, cx)?
            .center();
        cx.update(|cx| {
            self.h.update(cx, |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position: center,
                        click_count: 2,
                        ..Default::default()
                    }),
                    cx,
                );
                capture::Pointer::Up.dispatch(center, w, cx);
            })
        })?;
        self.frame(&format!("{prefix}-expanded"), cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none()
                && s.graph.draft == original)?,
            "disclosure mutated graph"
        );
        self.click("component-toggle", 0, cx)?;
        self.ready(cx).await?;
        self.visible_target("component-card-component-1", 0, cx)?;
        self.click(&format!("tree-{}", original.nodes[1].node_id), 0, cx)?;
        self.frame(&format!("{prefix}-expanded-selection"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.selected == original.nodes[1].node_id
                && s.graph.draft == original)?
        );
        self.key("ctrl-g", cx)?;
        self.ready(cx).await?;
        self.enter("action", "ungroup", cx)?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.components().is_empty()
                && s.graph.draft.edges == original.edges)?
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.graph.draft == original)?);
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == *empty && !s.graph.dirty)?,
            "insertion did not undo atomically"
        );
        Ok(())
    }

    async fn table_figures(&self, empty: &Workflow, cx: &mut AsyncApp) -> Result<()> {
        // Real counts from the versioned audit. The first three columns have no embedded commas.
        let mut counts = std::collections::BTreeMap::new();
        for line in include_str!("../../../../docs/node-audit/mapping.csv")
            .lines()
            .skip(1)
        {
            let domain = line.split(',').nth(2).context("missing domain")?;
            *counts.entry(domain).or_insert(0_usize) += 1;
        }
        ensure!(counts.values().sum::<usize>() == 63);
        let csv = counts.iter().fold(
            String::from("分区,节点数,规模"),
            |mut text, (name, n)| {
                text.push_str(&format!(
                    "\n{name},{n},{}",
                    if *n >= 5 {
                        "至少五项"
                    } else {
                        "少于五项"
                    }
                ));
                text
            },
        );
        let (source, mapping) = self.update(cx, |s, w, cx| -> Result<_> {
            let mut g = empty.clone();
            let mut add = |k: &str, x: f32, y: f32| {
                g.add(s.ws.definition(k).unwrap(), workflow::Position { x, y })
            };
            let src = add("table_input", 100., 200.);
            let map = add("map_terms", 430., 200.);
            let cloud = add("word_cloud", 760., 100.);
            let rank = add("ranking_chart", 760., 380.);
            let report = add("save_html_report", 1090., 200.);
            g.node_mut(&cloud).unwrap().config["cloud_seed"] = 177.into();
            g.node_mut(&cloud).unwrap().config["cloud_scale"] = "root".into();
            g.node_mut(&cloud).unwrap().config["figure_width_mm"] = 170.into();
            g.node_mut(&rank).unwrap().config["rank_ascending"] = true.into();
            g.node_mut(&rank).unwrap().config["font_family"] = "serif".into();
            g.node_mut(&rank).unwrap().config["figure_width_mm"] = 85.into();
            for id in [&cloud, &rank] {
                g.node_mut(id).unwrap().config["view_title"] = "原有节点按目标分区统计".into();
            }
            for (a, out, b, input) in [
                (&src, "source_rows", &map, "table_in"),
                (&map, "weighted_terms", &cloud, "terms_in"),
                // F5 should materialize the only compatible ranking input.
                (&cloud, "term_cloud", &report, "report_in"),
                (&rank, "term_ranking", &report, "report_in"),
            ] {
                g.connect(a, out, b, input, &s.ws.port_compatibility)?;
            }
            s.graph.load_draft(&g, s.ws.workflow().unwrap());
            s.graph.center(&src);
            w.focus(&s.focus, cx);
            cx.notify();
            Ok((src, map))
        })??;
        self.ready(cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.enter("table_text", &csv, cx)?;
        self.frame("compact-table-parameters", cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .graph
                .draft
                .node(&source)
                .is_some_and(|n| n.config["table_text"] == csv))?,
            "pasted table changed"
        );
        self.update(cx, |s, w, cx| {
            s.graph.center(&mapping);
            w.focus(&s.focus, cx);
            cx.notify();
        })?;
        self.ready(cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.enter("term_field", "分区", cx)?;
        self.enter("weight_field", "节点数", cx)?;
        self.frame("compact-map-columns", cx).await?;
        let orb = self.visible_target("coach-open", 0, cx)?;
        for button in [
            "form-choose-term_field",
            "form-choose-weight_field",
            "form-input-term_field",
            "form-input-weight_field",
        ] {
            let area = self.visible_target(button, 0, cx)?;
            ensure!(
                !orb.intersects(&area),
                "orb {orb:?} overlaps {button} {area:?}"
            );
        }
        self.click("node-tier-advanced", 0, cx)?;
        self.ready(cx).await?;
        self.enter("term_group_field", "规模", cx)?;
        self.frame("compact-map-group", cx).await?;
        self.submit(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft.edges.len() == 5
                && s.graph.draft.edges.iter().any(|e| e.reason().is_some()))?,
            "F5 did not materialize the missing wire"
        );
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.ready(cx).await?;
            for key in ["term_cloud", "term_ranking"] {
                self.update(cx, |s, w, cx| -> Result<()> {
                    ensure!(
                        s.project().is_some_and(|p| p.run_history.len() == 1),
                        "table run failed, {:?}",
                        s.notice.failure()
                    );
                    s.choose_result(key.into(), w, cx);
                    if !s.showing_chart() {
                        s.toggle_chart();
                    }
                    Ok(())
                })??;
                self.ready(cx).await?;
                self.update(cx, |s, _, _| -> Result<()> {
                    ensure!(
                        s.analysis.plot_size() > 0 && s.analysis.plot_size() == s.record_count(),
                        "missing {key} preview"
                    );
                    Ok(())
                })??;
                self.frame(&format!("{prefix}-{key}"), cx).await?;
                if key == "term_cloud" {
                    self.click("figure-hit-1", 0, cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.grid.items.selected == Some(1))?,
                        "word did not select the second source row"
                    );
                    self.click("trace-record", 0, cx)?;
                    self.ready(cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                            .form
                            .fields
                            .iter()
                            .any(|f| f.label == "按原始行号回查" && f.value.contains("词云图"))))?,
                        "missing trace"
                    );
                    self.frame(&format!("{prefix}-figure-contribution"), cx)
                        .await?;
                    if prefix == "compact" {
                        self.enter("action", "pin", cx)?;
                        self.submit(cx).await?;
                        ensure!(
                            self.update(cx, |s, _, _| s.project().is_some_and(|p| p
                                .table_sources
                                .iter()
                                .any(|v| v["format"] == "evidence" && v["row_count"] == 1)))?,
                            "pin was not stored"
                        );
                    } else {
                        self.key("escape", cx)?;
                        self.ready(cx).await?;
                    }
                }
            }
        }
        self.click("save-current-chart", 0, cx)?;
        self.ready(cx).await?;
        let receipt = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("missing ranking chart receipt")?;
        ensure!(
            receipt["chart_export"] == true,
            "unexpected chart receipt {receipt}"
        );
        let dir = PathBuf::from(field(&receipt, "export_dir"));
        let saved: Value = serde_json::from_slice(&fs::read(dir.join("当前图.json"))?)?;
        let png = fs::read(dir.join("当前图.png"))?;
        let svg = fs::read_to_string(dir.join("当前图.svg"))?;
        ensure!(
            saved["view"]["plot"]["kind"] == "mapped"
                && saved["view"]["key"] == "term_ranking"
                && rows(&saved["view"]["plot"]["rows"])
                    .iter()
                    .all(|row| textflow_core::figure::page_width(row) == 85)
                && png.starts_with(b"\x89PNG\r\n\x1a\n")
                && png[16..20] == 1071u32.to_be_bytes()
                && svg.contains("统计")
                && svg.contains("按权重升序")
                && svg.contains("少于五项")
                && svg.contains("至少五项")
                && svg.contains("SimSun")
                && svg.contains("85mm"),
            "ranking lost the physical page or font"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.graph.center(&mapping);
            w.focus(&s.focus, cx);
            cx.notify();
        })?;
        self.ready(cx).await?;
        self.click("node-output", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|editor| editor
                .form
                .fields
                .iter()
                .any(|f| f.key == "port_artifact")
                && editor
                    .form
                    .fields
                    .iter()
                    .any(|f| f.label == "正在查看历史记录")))?,
            "mapping inspector must expose both its input and output"
        );
        self.frame("compact-table-inspector", cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::History
                && s.history.tab == 4
                && s.can_profile())?,
            "inspector must open the actual saved table"
        );
        self.frame("compact-inspected-table", cx).await?;
        self.click("profile-artifact", 0, cx)?;
        self.ready(cx).await?;
        self.enter("profile_column", "weight", cx)?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|v| v.value.contains("仅计 13 个数值"))))?,
            "archived weight column missing"
        );
        self.frame("compact-archived-profile", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Workflow, w, cx);
            s.graph.center(&source);
            w.focus(&s.focus, cx);
            s.edit_node(w, cx)
        })?;
        self.ready(cx).await?;
        self.enter("table_text", &csv.replacen("统计", "计数", 1), cx)?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| {
            s.graph.center(&mapping);
            w.focus(&s.focus, cx);
            cx.notify();
        })?;
        self.ready(cx).await?;
        self.click("node-output", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.label.contains("与当时相比"))))?,
            "same-length upstream edits must be visible"
        );
        self.frame("compact-edited-upstream", cx).await?;
        self.key("escape", cx)?;
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| {
            s.go(Page::History, w, cx);
            // The inspector intentionally leaves the last artifact open.
            s.run_tab(0, w, cx);
        })?;
        for (prefix, size) in [("desktop", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            self.frame(&format!("{prefix}-history-receipts"), cx)
                .await?;
            capture::checked_click(self.h, "run-attempts", 0, (8., 8.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                    .form
                    .title
                    == "尝试记录与检查点"
                    && e.form.fields.iter().any(|f| f.label.starts_with("已完成"))))?,
                "history receipt not available"
            );
            self.frame(&format!("{prefix}-run-attempts"), cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
        }
        Ok(())
    }
}

impl Host {
    async fn component_action(&self, key: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key("ctrl-g", cx)?;
        self.ready(cx).await?;
        self.enter("action", key, cx)?;
        self.submit(cx).await
    }

    async fn dictionary_paths(
        &self,
        prefix: &str,
        empty: &Workflow,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.update(cx, |s, w, cx| {
            s.graph.load(Some(empty), true);
            w.focus(&s.focus, cx);
            cx.notify();
        })?;
        self.ready(cx).await?;
        self.component_action("rules", cx).await?;
        let first = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            first.components().len() == 1 && first.nodes.len() == 8,
            "incomplete rules preset"
        );
        self.key("ctrl-g", cx)?;
        self.ready(cx).await?;
        self.enter("action", "rules", cx)?;
        self.frame(&format!("{prefix}-rule-recipe"), cx).await?;
        self.submit(cx).await?;
        let both = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            both.nodes.len() == 14 && both.components().len() == 2,
            "rules must share exactly two roots"
        );
        textflow_core::inspect_workflow(&both).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let mut cards = vec![];
        for group in both.components() {
            let bounds = self.visible_target(&format!("component-card-{}", group.id), 0, cx)?;
            ensure!(
                bounds.top() >= px(115.)
                    && bounds.bottom() < px((if prefix == "desktop" { 800. } else { 501. }) - 55.),
                "component partly hidden {prefix} {bounds:?}"
            );
            cards.push(bounds);
        }
        ensure!(!cards[0].intersects(&cards[1]));
        self.frame(&format!("{prefix}-rule-pair"), cx).await?;
        let apply = both
            .nodes
            .iter()
            .find(|n| n.node_type == "apply_dictionary_rules")
            .unwrap()
            .node_id
            .clone();
        self.update(cx, |s, w, cx| {
            s.graph.center(&apply);
            s.edit_node(w, cx)
        })?;
        self.ready(cx).await?;
        let field = "check_rewritten_stopwords";
        ensure!(self.update(cx, |s, _, _| {
            s.editor
                .as_ref()
                .is_some_and(|e| !e.visible_keys().contains(&field))
        })?);
        self.click("node-tier-advanced", 0, cx)?;
        self.ready(cx).await?;
        self.enter("conflict_resolution", "first_match", cx)?;
        self.update(cx, |s, _, _| s.editor.as_ref().unwrap().scroll_to(2000.))?;
        self.ready(cx).await?;
        let switch = "form-switch-check_rewritten_stopwords";
        let area = self.visible_target(switch, 0, cx)?;
        let orb = self.visible_target("coach-open", 0, cx)?;
        ensure!(
            !area.intersects(&orb),
            "help covers the post-rewrite rule switch"
        );
        self.frame(&format!("{prefix}-rule-order"), cx).await?;
        self.click(switch, 0, cx)?;
        self.submit(cx).await?;
        let edited = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        let cfg = &edited.node(&apply).unwrap().config;
        ensure!(
            cfg["conflict_resolution"] == "first_match" && cfg[field] == false,
            "independent rule controls {cfg}"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == both)?,
            "rule edit undo"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == first)?,
            "recipe undo"
        );
        Ok(())
    }

    async fn component_versions(&self, prefix: &str, cx: &mut AsyncApp) -> Result<()> {
        self.component_action("frequencies", cx).await?;
        let (cloud, field) = self.update(cx, |s, _, _| -> Result<_> {
            let flow = &s.graph.draft;
            let part = &flow.components()[0];
            let id = flow
                .nodes
                .iter()
                .find(|n| n.node_type == "word_cloud")
                .context("cloud missing")?
                .node_id
                .clone();
            let i = flow
                .component_fields(&s.ws, part)
                .iter()
                .position(|p| p.node == id && p.key == "view_limit")
                .context("no cloud control")?;
            Ok((id, i.to_string()))
        })??;
        self.component_action("controls", cx).await?;
        self.enter("params", &json!([field]).to_string(), cx)?;
        self.frame(&format!("{prefix}-component-controls"), cx)
            .await?;
        self.submit(cx).await?;
        self.component_action("publish", cx).await?;
        self.enter("name", "高频词与排行", cx)?;
        self.frame(&format!("{prefix}-component-publish"), cx)
            .await?;
        self.submit(cx).await?;
        let first = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            first.components()[0].library.is_some(),
            "missing pinned version"
        );
        self.component_action("tune", cx).await?;
        self.enter("p0", "35", cx)?;
        self.frame(&format!("{prefix}-component-settings"), cx)
            .await?;
        self.submit(cx).await?;
        self.component_action("publish", cx).await?;
        self.submit(cx).await?;
        let second = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            second.components()[0].revision == 2
                && second.node(&cloud).unwrap().config["view_limit"] == 35
        );
        self.component_action("switch", cx).await?;
        self.enter("choice", "1", cx)?;
        self.submit(cx).await?;
        self.frame(&format!("{prefix}-component-changes"), cx)
            .await?;
        ensure!(
            self.visible_target("coach-panel", 0, cx).is_err(),
            "passive help covers the version comparison"
        );
        self.click("coach-open", 0, cx)?;
        self.ready(cx).await?;
        self.visible_target("coach-panel", 0, cx)?;
        self.frame(&format!("{prefix}-component-help"), cx).await?;
        self.click("coach-open", 0, cx)?;
        self.ready(cx).await?;
        self.click("form-switch-keep", 0, cx)?;
        self.frame(&format!("{prefix}-component-retain"), cx)
            .await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == second)?,
            "cancel applied a version"
        );
        self.component_action("switch", cx).await?;
        self.enter("choice", "1", cx)?;
        self.submit(cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == first)?,
            "version switch changed more than the limit"
        );
        self.key("ctrl-z", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.draft == second)?,
            "version undo failed"
        );
        self.component_action("library", cx).await?;
        self.frame(&format!("{prefix}-component-list"), cx).await?;
        self.submit(cx).await?;
        self.submit(cx).await?;
        let graph = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        ensure!(
            graph.nodes.len() == 11
                && graph.components().len() == 2
                && graph.components()[1].controls[0].node != cloud,
            "copy or shared root mismatch"
        );
        self.frame(&format!("{prefix}-component-insert"), cx)
            .await?;
        Ok(())
    }
}
