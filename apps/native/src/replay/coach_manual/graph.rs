//! Expected nodes, port pairs and parameter values are deliberately kept
//! separate from the code that decides what the practice will offer.
use super::*;

const INPUTS: &[&str] = &["corpus_input", "dictionary_input"];
const PREPARATION: &[&str] = &[
    "clean_text",
    "normalize_text",
    "tokenize",
    "apply_dictionary_rules",
    "filter_terms",
];

impl Lesson {
    fn outputs(self) -> &'static [&'static str] {
        match self {
            Self::Transport => &["frequency_statistics", "save_csv"],
            Self::Batteries => &["cooccurrence_analysis", "save_csv"],
            Self::Institutions => &[
                "keyword_extraction",
                "institution_keyword_analysis",
                "save_csv",
            ],
        }
    }

    pub(super) fn change(self) -> (&'static str, &'static str, u64, u64) {
        match self {
            Self::Transport => ("filter_terms", "min_term_frequency", 1, 3),
            Self::Batteries => ("cooccurrence_analysis", "cooccurrence_window", 5, 2),
            Self::Institutions => ("keyword_extraction", "top_k_per_doc", 10, 3),
        }
    }
}

impl Walk<'_> {
    pub(super) async fn graph(&mut self, cx: &mut AsyncApp) -> Result<()> {
        match self.step {
            6 => {
                self.press(Subject::Page(Page::Workflow), cx).await?;
                self.nodes(INPUTS, cx).await
            }
            7 => self.nodes(PREPARATION, cx).await,
            8 => self.nodes(self.lesson.outputs(), cx).await,
            9 => self.connections(cx).await,
            10 => self.press(control("auto-arrange"), cx).await,
            11 => {
                self.press(control("check-workflow"), cx).await?;
                ensure!(
                    self.host.update(cx, |s, _, _| s.graph.dirty
                        && s.editor
                            .as_ref()
                            .is_some_and(|e| e.form.title == "原生工作流检查通过"))?,
                    "preflight did not show a successful inspection"
                );
                self.commit(cx).await?;
                ensure!(
                    self.host
                        .update(cx, |s, _, _| s.graph.dirty && s.editor.is_none())?,
                    "closing the inspection should not save the graph"
                );
                self.press(control("save-graph"), cx).await
            }
            12 | 16 => {
                ensure!(
                    self.host.update(cx, |s, _, _| {
                        s.page == Page::Workflow
                            && s.graph.dirty == (self.step == 16)
                            && s.project().is_some_and(|p| {
                                p.run_history.len() == usize::from(self.step == 16)
                            })
                    })?,
                    "expected the baseline first, then the single-parameter draft"
                );
                self.press(control("run"), cx).await
            }
            15 => self.threshold(cx).await,
            _ => unreachable!(),
        }
    }

    async fn nodes(&mut self, kinds: &[&str], cx: &mut AsyncApp) -> Result<()> {
        for &kind in kinds {
            let before = self.host.update(cx, |s, _, _| s.graph.draft.clone())?;
            let entry =
                crate::graph::catalog::entry(kind).context("lesson node has no visible name")?;
            let title = entry.title;
            ensure!(
                self.host.update(cx, |s, _, _| s
                    .practice_caption()
                    .is_some_and(|caption| caption.contains(title)))?,
                "the prompt did not name the upcoming node {title}"
            );
            self.press(control("add-node"), cx).await?;
            let common = self.host.update(cx, |s, _, _| -> Result<_> {
                let e = s.editor.as_ref().context("missing node dialog")?;
                let (group, query, choices, cursor) = e
                    .node_library_snapshot()
                    .context("expected the ordinary node library")?;
                let field = e
                    .form
                    .fields
                    .iter()
                    .find(|f| f.key == "kind")
                    .context("no node choices")?;
                let Kind::Pick(all) = &field.kind else {
                    anyhow::bail!("the node library has no picker")
                };
                let available: std::collections::HashSet<_> =
                    all.iter().map(|(id, _)| id.as_str()).collect();
                ensure!(
                    available.len() == s.ws.node_definitions.len()
                        && s.ws
                            .node_definitions
                            .iter()
                            .all(|d| available.contains(d.kind.as_str())),
                    "the node library omits registered nodes when adding {kind}"
                );
                ensure!(
                    s.page == Page::Workflow
                        && s.graph.draft == before
                        && e.form.title == "添加节点"
                        && group.is_empty()
                        && query.is_empty()
                        && e.line_input("node-search").is_some()
                        && e.line_input("label").is_some()
                        && cursor == 0
                        && choices.len() > 1
                        && choices.len() < all.len()
                        && choices.first() == Some(&field.value),
                    "expected the ordinary home page for {kind}, saw {group}, {choices:?}"
                );
                Ok(choices.iter().any(|id| id == kind))
            })??;
            if !common {
                self.press(control(format!("node-group-{}", entry.group)), cx)
                    .await?;
                ensure!(
                    self.host.update(cx, |s, _, _| {
                        s.graph.draft == before
                            && s.editor
                                .as_ref()
                                .and_then(|e| e.node_library_snapshot())
                                .is_some_and(|(group, query, choices, cursor)| {
                                    group == entry.group
                                        && query.is_empty()
                                        && cursor == 0
                                        && choices.iter().any(|id| id == kind)
                                })
                    })?,
                    "selecting the category for {kind} changed the graph or missed its row"
                );
            }
            // The ordinary library may already have this node selected.
            // Previewing a selection should never require a redundant click.
            if !self.host.update(cx, |s, _, _| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.node_library_selected() == Some(kind))
            })? {
                let row = format!("node-option-{kind}");
                self.host.visible_target(&row, 0, cx)?;
                self.press(control(row), cx).await?;
            }
            self.host
                .visible_target(&format!("node-detail-{kind}"), 0, cx)?;
            ensure!(
                self.host.update(cx, |s, _, _| {
                    s.graph.draft == before
                        && s.editor.as_ref().is_some_and(|e| {
                            e.node_library_selected() == Some(kind)
                                && e.form
                                    .fields
                                    .iter()
                                    .any(|f| f.key == "kind" && f.value == kind)
                        })
                })?,
                "the library must preview {kind} without adding a node"
            );
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.ws.definition(kind).is_some_and(|def| {
                        s.practice_caption()
                            .is_some_and(|text| text.contains(title) && text.contains(&def.title))
                    }))?,
                "confirmation did not link the library name to the visible canvas name of {kind}"
            );
            self.commit(cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| {
                    let flow = &s.graph.draft;
                    s.graph.dirty
                        && s.editor.is_none()
                        && flow.edges.is_empty()
                        && flow.nodes.len() == before.nodes.len() + 1
                        && flow.nodes.starts_with(&before.nodes)
                        && flow
                            .nodes
                            .last()
                            .is_some_and(|n| n.node_type == kind && n.node_id == s.graph.selected)
                })?,
                "did not add exactly one {kind}"
            );
        }
        Ok(())
    }

    async fn select_node(&mut self, id: &str, cx: &mut AsyncApp) -> Result<bool> {
        let (previous, hidden) = self.host.update(cx, |s, _, _| {
            (s.graph.selected.clone(), s.graph.tree_hidden)
        })?;
        if previous == id {
            return Ok(false);
        }
        if hidden {
            self.press(control("workflow-objects"), cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| !s.graph.tree_hidden
                    && s.graph.selected == previous)?,
                "unfolding the list must not change the selection"
            );
        }
        let row = format!("tree-{id}");
        self.host.visible_target(&row, 0, cx)?;
        ensure!(
            self.host.update(cx, |s, _, _| s.graph.selected == previous
                && s.editor.is_none())?,
            "revealing {id} selected it without a click"
        );
        self.press(control(row), cx).await?;
        ensure!(
            self.host
                .update(cx, |s, _, _| s.graph.selected == id && s.editor.is_none())?,
            "the node list did not select {id}"
        );
        Ok(true)
    }

    async fn connections(&mut self, cx: &mut AsyncApp) -> Result<()> {
        let path = std::iter::once("corpus_input")
            .chain(PREPARATION.iter().copied())
            .chain(self.lesson.outputs().iter().copied());
        let pairs = path.clone().zip(path.skip(1)).chain(std::iter::once((
            "dictionary_input",
            "apply_dictionary_rules",
        )));
        for (from, to) in pairs {
            let before = self.host.update(cx, |s, _, _| s.graph.draft.clone())?;
            let a = before
                .nodes
                .iter()
                .find(|n| n.node_type == from)
                .context("missing upstream node")?;
            let b = before
                .nodes
                .iter()
                .find(|n| n.node_type == to)
                .context("missing downstream node")?;
            // Independently derive the unique compatible pair. A caption
            // alone cannot distinguish the two inputs of the rules node.
            let (output, input) = self.host.update(cx, |s, _, _| -> Result<_> {
                let ports = &s.ws.port_compatibility;
                let mut legal = a.outputs.iter().flat_map(|out| {
                    b.inputs
                        .iter()
                        .filter_map(move |input| ports.can_link(out, input).then_some((out, input)))
                });
                let (out, input) = legal.next().context("no compatible ports")?;
                ensure!(legal.next().is_none(), "ambiguous {from} → {to}");
                Ok((out.port_id.clone(), input.port_id.clone()))
            })??;
            for (node, out, port) in [(a, true, &output), (b, false, &input)] {
                // The compact canvas may need the list to locate either end.
                // Recenter only when prompted and check that it made no edit.
                if self.target(cx)? == control("workflow-objects") {
                    self.press(control("workflow-objects"), cx).await?;
                }
                let tree = control(format!("tree-{}", node.node_id));
                if self.target(cx)? == tree {
                    self.press(tree, cx).await?;
                }
                let endpoint = Subject::Port(node.node_id.clone(), out, port.clone());
                ensure!(
                    self.target(cx)? == endpoint
                        && self.host.update(cx, |s, _, _| s.graph.draft == before
                            && s.editor.is_none()
                            && s.practice_caption()
                                .is_some_and(|caption| caption.contains(&a.label)
                                    && caption.contains(&b.label)))?,
                    "expected live {endpoint:?} with both node names, got {:?}",
                    self.target(cx)?
                );
                if self.lesson == Lesson::Transport && from == "corpus_input" && out {
                    // Exercise the standard Esc gesture before completing the
                    // first connection. It must not exit practice or add an edge.
                    capture::checked_click(self.host.h, "practice-hit", 0, (12., 12.), cx)?;
                    self.host.ready(cx).await?;
                    ensure!(self.target(cx)? != endpoint, "source port was not selected");
                    self.host.key("escape", cx)?;
                    self.host.ready(cx).await?;
                    ensure!(
                        self.target(cx)? == endpoint
                            && self.host.update(cx, |s, _, _| {
                                s.graph.draft == before && s.practice_visible()
                            })?,
                        "Esc must cancel just the pending connection"
                    );
                    // Keyboard users can still select an unfiltered connection
                    // from the normal menu, then dismiss it without submitting.
                    let connect = self.host.visible_target("connect", 0, cx)?;
                    let card = self.host.visible_target("coach-panel", 0, cx)?;
                    if !card.contains(&connect.center()) {
                        capture::checked_click(self.host.h, "connect", 0, (12., 12.), cx)?;
                        self.host.ready(cx).await?;
                        ensure!(
                            self.target(cx)? == control("form-select-pair"),
                            "ordinary connection picker not recognized"
                        );
                        let next = before
                            .nodes
                            .iter()
                            .find(|n| n.node_type == "normalize_text")
                            .context("missing alternative")?;
                        ensure!(
                            self.host.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                                e.form.fields.iter().any(|f| f.key == "pair"
                                    && matches!(&f.kind, Kind::Pick(choices) if choices.iter().any(|(_, name)| name.contains(&next.label))))
                            }))?,
                            "the menu no longer offers other compatible destinations"
                        );
                        self.host
                            .manual_pick("pair", |_, name| name.contains(&b.label), None, cx)
                            .await?;
                        ensure!(
                            self.target(cx)? == control("form-commit"),
                            "keyboard selection did not reach the same input"
                        );
                        self.host.key("escape", cx)?;
                        self.host.ready(cx).await?;
                        ensure!(
                            self.target(cx)? == endpoint
                                && self.host.update(cx, |s, _, _| {
                                    s.graph.draft == before && s.editor.is_none()
                                })?,
                            "canceling the menu changed the graph"
                        );
                    }
                }
                self.press(endpoint, cx).await?;
            }
            ensure!(
                self.host.update(cx, |s, _, _| {
                    let flow = &s.graph.draft;
                    s.editor.is_none()
                        && s.graph.selected == b.node_id
                        && flow.nodes == before.nodes
                        && flow.edges.len() == before.edges.len() + 1
                        && flow.edges.starts_with(&before.edges)
                        && flow.edges.last().is_some_and(|e| {
                            e.from_node == a.node_id
                                && e.to_node == b.node_id
                                && e.from_port == output
                                && e.to_port == input
                        })
                })?,
                "incorrect port connection for {from} → {to}"
            );
        }
        Ok(())
    }

    async fn threshold(&mut self, cx: &mut AsyncApp) -> Result<()> {
        self.read_more(cx).await?;
        let (kind, key, initial, trial) = self.lesson.change();
        self.press(Subject::Page(Page::Workflow), cx).await?;
        let baseline = self.host.update(cx, |s, _, _| s.graph.draft.clone())?;
        let mut expected = baseline.clone();
        let node = expected
            .nodes
            .iter_mut()
            .find(|n| n.node_type == kind)
            .with_context(|| format!("missing {kind}"))?;
        ensure!(
            node.config[key] == initial,
            "wrong baseline for {kind}.{key}"
        );
        node.config[key] = json!(trial);
        ensure!(
            self.select_node(&node.node_id, cx).await?,
            "the lesson selected {kind} without a row click"
        );
        self.press(control("edit-node"), cx).await?;
        ensure!(
            self.host.update(cx, |s, _, cx| {
                s.graph.draft == baseline
                    && s.graph.selected == node.node_id
                    && s.editor.as_ref().is_some_and(|e| {
                        e.form.title == node.label
                            && e.form.confirm == "应用修改"
                            && e.exercise_text(key, cx) == Some(initial.to_string())
                    })
            })?,
            "expected the ordinary {kind} editor with {key} still set to {initial}"
        );
        for tab in ["node-settings", "node-tier-advanced", "node-tier-expert"] {
            if self.target(cx)? == control(tab) {
                self.press(control(tab), cx).await?;
            }
        }
        ensure!(
            self.host.update(cx, |s, _, cx| s
                .editor
                .as_ref()
                .is_some_and(|e| e.visible_keys().contains(&key)
                    && e.exercise_text(key, cx) == Some(initial.to_string())))?,
            "expected visible, unmodified {key} before typing"
        );
        self.press(control(format!("form-input-{key}")), cx).await?;
        ensure!(
            self.host.update(cx, |s, _, cx| s.graph.draft == baseline
                && !s.graph.dirty
                && s.graph.selected == node.node_id
                && s.editor.as_ref().and_then(|e| e.exercise_text(key, cx))
                    == Some(trial.to_string()))?,
            "typing {trial} should only change the editor field {key} before confirmation"
        );
        self.commit(cx).await?;
        ensure!(
            self.host.update(cx, |s, _, _| s.graph.dirty
                && s.graph.draft == expected
                && s.ws.workflow() == Some(&baseline))?,
            "applying {key} changed more than one parameter"
        );
        Ok(())
    }
}
