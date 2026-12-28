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
            Self::Patents => &["cooccurrence_analysis", "save_csv"],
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
            Self::Patents => ("cooccurrence_analysis", "cooccurrence_window", 5, 2),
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
            // Even when the requested row has the initial keyboard focus,
            // the learner must click it before the add button is offered.
            let row = format!("node-option-{kind}");
            self.host.visible_target(&row, 0, cx)?;
            self.press(control(row), cx).await?;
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
                "clicking {kind} must select and preview it without adding a node"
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
        let mut saw_choice = false;
        let mut saw_only_option = false;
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
            // The normal link action leaves its destination selected. The
            // first source and the separate dictionary branch need real clicks.
            let picked = self.select_node(&a.node_id, cx).await?;
            ensure!(
                picked == INPUTS.contains(&from),
                "unexpected automatic selection before {from} → {to}"
            );
            ensure!(
                self.host
                    .update(cx, |s, _, _| s.practice_caption().is_some_and(
                        |caption| caption.contains(&a.label) && caption.contains(&b.label)
                    ))?,
                "the prompt omitted a connection endpoint for {from} → {to}"
            );
            self.press(control("connect"), cx).await?;
            // Determine the unique legal ports for this pair from the live
            // schema. Verify both the displayed option and the committed IDs.
            let (output, input, value, multiple) =
                self.host.update(cx, |s, _, _| -> Result<_> {
                    let e = s.editor.as_ref().context("missing link dialog")?;
                    let pair = e
                        .form
                        .fields
                        .iter()
                        .find(|f| f.key == "pair")
                        .context("missing port pair")?;
                    let Kind::Pick(options) = &pair.kind else {
                        anyhow::bail!("link has no picker")
                    };
                    let ports = &s.ws.port_compatibility;
                    let mut legal = a.outputs.iter().flat_map(|out| {
                        b.inputs.iter().filter_map(move |input| {
                            ports.can_link(out, input).then_some((out, input))
                        })
                    });
                    let (out, input) = legal.next().context("no compatible ports")?;
                    let description = format!("{} → {} · {}", out.label, b.label, input.label);
                    let mut matches = options.iter().filter(|(_, text)| text == &description);
                    let (value, _) = matches
                        .next()
                        .with_context(|| format!("no {description} in {options:?}"))?;
                    let multiple = options.len() > 1;
                    ensure!(
                        legal.next().is_none()
                            && matches.next().is_none()
                            && s.graph.draft == before
                            && s.graph.selected == a.node_id
                            && e.form.title.contains(&a.label)
                            && (if multiple {
                                pair.value.is_empty()
                            } else {
                                pair.value == *value
                            }),
                        "expected {from} → {to}, saw {options:?}"
                    );
                    // A second compatible branch must stay available on the
                    // ordinary picker, even when the lesson names another one.
                    let alternate = match from {
                        "corpus_input" => Some("normalize_text"),
                        "clean_text" => Some("tokenize"),
                        "tokenize" => Some("filter_terms"),
                        "normalize_text" | "apply_dictionary_rules" | "keyword_extraction" => {
                            Some("save_csv")
                        }
                        _ => None,
                    };
                    if let Some(kind) = alternate {
                        let other = before
                            .nodes
                            .iter()
                            .find(|n| n.node_type == kind)
                            .context("missing alternative downstream node")?;
                        ensure!(
                            options.iter().any(|(_, text)| text.contains(&other.label)),
                            "ordinary compatible destinations were filtered out: {options:?}"
                        );
                    }
                    Ok((
                        out.port_id.clone(),
                        input.port_id.clone(),
                        value.clone(),
                        multiple,
                    ))
                })??;
            saw_choice |= multiple;
            saw_only_option |= !multiple;
            self.choose("pair", &value, cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| s.graph.draft == before
                    && s.graph.selected == a.node_id
                    && s.editor.is_some())?,
                "choosing the destination committed {from} → {to} before confirmation"
            );
            self.commit(cx).await?;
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
        ensure!(
            saw_choice && saw_only_option,
            "did not exercise both connection picker paths"
        );
        Ok(())
    }

    async fn threshold(&mut self, cx: &mut AsyncApp) -> Result<()> {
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
        if self.target(cx)? == control("node-settings") {
            self.press(control("node-settings"), cx).await?;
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
