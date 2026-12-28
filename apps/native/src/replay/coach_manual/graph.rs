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

    fn change(self) -> (&'static str, &'static str, u64, u64) {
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
            let title = crate::graph::catalog::entry(kind)
                .context("lesson node has no visible name")?
                .title;
            ensure!(
                self.host.update(cx, |s, _, _| s
                    .practice_caption()
                    .is_some_and(|caption| caption.contains(title)))?,
                "the prompt did not name the upcoming node {title}"
            );
            self.press(control("add-node"), cx).await?;
            self.host
                .visible_target(&format!("node-option-{kind}"), 0, cx)?;
            self.host.update(cx, |s, _, _| -> Result<()> {
                let e = s.editor.as_ref().context("missing node dialog")?;
                let (_, query, choices, cursor, locked) = e
                    .node_library_snapshot()
                    .context("expected a locked node library")?;
                ensure!(
                    s.page == Page::Workflow
                        && s.graph.draft == before
                        && e.form.title == "添加节点"
                        && locked
                        && query.is_empty()
                        && e.line_input("node-search").is_none()
                        && cursor == 0
                        && choices.len() == 1
                        && choices[0] == kind
                        && e.form
                            .fields
                            .iter()
                            .any(|f| f.key == "kind" && f.value == kind),
                    "expected only {kind}, saw {choices:?}"
                );
                Ok(())
            })??;
            self.commit(cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| {
                    let flow = &s.graph.draft;
                    s.graph.dirty
                        && s.editor.is_none()
                        && flow.edges.is_empty()
                        && flow.nodes.len() == before.nodes.len() + 1
                        && flow.nodes.starts_with(&before.nodes)
                        && flow.nodes.last().is_some_and(|n| n.node_type == kind)
                })?,
                "did not add exactly one {kind}"
            );
        }
        Ok(())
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
            let (output, input) = self.host.update(cx, |s, _, _| -> Result<_> {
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
                    b.inputs
                        .iter()
                        .filter_map(move |input| ports.can_link(out, input).then_some((out, input)))
                });
                let (out, input) = legal.next().context("no compatible ports")?;
                let description = format!("{} → {} · {}", out.label, b.label, input.label);
                ensure!(
                    legal.next().is_none()
                        && s.graph.draft == before
                        && s.graph.selected == a.node_id
                        && e.form.title.contains(&a.label)
                        && options.len() == 1
                        && options[0].0 == pair.value
                        && options[0].1 == description,
                    "expected {from} → {to}, saw {options:?}"
                );
                Ok((out.port_id.clone(), input.port_id.clone()))
            })??;
            self.commit(cx).await?;
            ensure!(
                self.host.update(cx, |s, _, _| {
                    let flow = &s.graph.draft;
                    flow.nodes == before.nodes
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
        self.press(control("edit-node"), cx).await?;
        self.prefill(key, &trial.to_string(), cx)?;
        ensure!(
            self.host.update(cx, |s, _, _| s.graph.draft == baseline
                && s.graph.selected == node.node_id)?,
            "the editor targeted the wrong node or wrote the draft before confirmation"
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
