//! Follow the labels in the lesson, using the same controls as a learner.
//! The intended order is independent of the coach's automatic graph builder.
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

impl Host {
    pub(super) async fn manual_graph(
        &self,
        lesson: Lesson,
        step: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        match step {
            6 => {
                self.manual_page(5, Page::Workflow, cx).await?;
                self.manual_nodes(lesson, INPUTS, cx).await?;
            }
            7 => self.manual_nodes(lesson, PREPARATION, cx).await?,
            8 => self.manual_nodes(lesson, lesson.outputs(), cx).await?,
            9 => self.manual_connections(lesson, cx).await?,
            10 => capture::checked_click(self.h, "auto-arrange", 0, (12., 12.), cx)?,
            11 => {
                self.key("ctrl-k", cx)?;
                self.frame(&lesson.frame("workflow-check"), cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.graph.dirty
                        && s.editor
                            .as_ref()
                            .is_some_and(|editor| editor.form.title == "原生工作流检查通过"))?,
                    "the manual workflow did not pass preflight"
                );
                self.key("escape", cx)?;
                self.ready(cx).await?;
                self.key("ctrl-s", cx)?;
            }
            12 | 16 => {
                ensure!(
                    self.update(cx, |s, _, _| s.page == Page::Workflow
                        && s.graph.dirty == (step == 16)
                        && s.project()
                            .is_some_and(|p| p.run_history.len() == usize::from(step == 16)))?,
                    "F5 must run the saved baseline once and the edited draft once"
                );
                self.key("f5", cx)?;
            }
            15 => self.manual_threshold(lesson, cx).await?,
            _ => unreachable!(),
        }
        Ok(())
    }

    async fn manual_nodes(&self, lesson: Lesson, kinds: &[&str], cx: &mut AsyncApp) -> Result<()> {
        let frame = lesson.frame("node-picker");
        for kind in kinds {
            let count = self.update(cx, |s, _, _| s.graph.draft.nodes.len())?;
            capture::checked_click(self.h, "add-node", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
            self.follow_visit(cx).await?;
            ensure!(
                self.update(cx, |s, w, cx| s.orb_current_help(w, cx).is_some_and(
                    |hint| hint.contains("节点库") && !hint.contains("加号")
                ))?,
                "an open node library should explain the actual choice"
            );
            self.manual_pick(
                "kind",
                |key, _| key == *kind,
                (*kind == "tokenize").then_some(frame.as_str()),
                cx,
            )
            .await
            .with_context(|| format!("picking {kind}"))?;
            self.submit(cx).await?;
            self.follow_visit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| {
                    let draft = &s.graph.draft;
                    s.graph.dirty
                        && s.editor.is_none()
                        && draft.nodes.len() == count + 1
                        && draft.edges.is_empty()
                        && draft
                            .node(&s.graph.selected)
                            .is_some_and(|n| n.node_type == *kind)
                })?,
                "the node picker did not insert and select {kind}"
            );
        }
        Ok(())
    }

    async fn manual_select_node(&self, kind: &str, cx: &mut AsyncApp) -> Result<()> {
        let (current, target) = self.update(cx, |s, _, _| -> Result<_> {
            let nodes = &s.graph.draft.nodes;
            let current = nodes
                .iter()
                .position(|n| n.node_id == s.graph.selected)
                .context("no selected node for PageUp/PageDown")?;
            let target = nodes
                .iter()
                .position(|n| n.node_type == kind)
                .with_context(|| format!("missing node {kind}"))?;
            Ok((current, target))
        })??;
        for _ in 0..current.abs_diff(target) {
            self.key(
                if current > target {
                    "pageup"
                } else {
                    "pagedown"
                },
                cx,
            )?;
        }
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .graph
                .draft
                .node(&s.graph.selected)
                .is_some_and(|n| n.node_type == kind))?,
            "could not navigate to {kind} using PageUp/PageDown"
        );
        Ok(())
    }

    async fn manual_connections(&self, lesson: Lesson, cx: &mut AsyncApp) -> Result<()> {
        self.manual_page(5, Page::Workflow, cx).await?;
        let frame = lesson.frame("link-picker");
        let path = std::iter::once("corpus_input")
            .chain(PREPARATION.iter().copied())
            .chain(lesson.outputs().iter().copied());
        let pairs = path.clone().zip(path.skip(1)).chain(std::iter::once((
            "dictionary_input",
            "apply_dictionary_rules",
        )));
        for (index, (from, to)) in pairs.enumerate() {
            self.manual_select_node(from, cx).await?;
            let name = self
                .update(cx, |s, _, _| {
                    s.graph
                        .draft
                        .nodes
                        .iter()
                        .find(|n| n.node_type == to)
                        .map(|n| n.label.clone())
                })?
                .with_context(|| format!("missing downstream node {to}"))?;
            capture::checked_click(self.h, "connect", 0, (12., 12.), cx)?;
            self.ready(cx).await?;
            self.follow_visit(cx).await?;
            let target = format!(" → {name} · ");
            ensure!(
                self.update(cx, |s, w, cx| s.orb_current_help(w, cx).is_some_and(
                    |hint| hint.contains("连接") && !hint.contains("点连线")
                ))?,
                "an open port chooser should explain its destination"
            );
            self.manual_pick(
                "pair",
                |_, label| label.contains(&target),
                (index == 0).then_some(frame.as_str()),
                cx,
            )
            .await
            .with_context(|| format!("choosing {from} → {to}"))?;
            self.submit(cx).await?;
            self.follow_visit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| {
                    let draft = &s.graph.draft;
                    draft.edges.len() == index + 1
                        && draft.edges.iter().any(|edge| {
                            draft
                                .node(&edge.from_node)
                                .zip(draft.node(&edge.to_node))
                                .is_some_and(|(a, b)| a.node_type == from && b.node_type == to)
                        })
                })?,
                "missing manual connection {from} → {to}"
            );
        }
        Ok(())
    }

    async fn manual_threshold(&self, lesson: Lesson, cx: &mut AsyncApp) -> Result<()> {
        let (kind, key, original, target) = lesson.change();
        self.manual_page(5, Page::Workflow, cx).await?;
        self.manual_select_node(kind, cx).await?;
        let baseline = self.update(cx, |s, _, _| s.graph.draft.clone())?;
        // Only change the expected copy. The draft must remain unchanged until submit.
        let mut revised = baseline.clone();
        let node = revised
            .nodes
            .iter_mut()
            .find(|n| n.node_type == kind)
            .with_context(|| format!("missing {kind} in the first run"))?;
        ensure!(
            node.config[key] == original,
            "expected {kind}.{key} = {original}"
        );
        node.config[key] = json!(target);
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.follow_visit(cx).await?;
        let increment = target > original;
        let button = format!("form-{}-{key}", if increment { "add" } else { "sub" });
        for delta in 1..=original.abs_diff(target) {
            let value = if increment {
                original + delta
            } else {
                original - delta
            };
            capture::checked_click(self.h, &button, 0, (10., 10.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, cx| s.graph.draft == baseline
                    && s.editor
                        .as_ref()
                        .and_then(|editor| editor.line_input(key))
                        .is_some_and(|input| input
                            .read(cx)
                            .value()
                            .as_str()
                            .parse::<u64>()
                            == Ok(value)))?,
                "the {key} stepper did not reach {value}"
            );
        }
        self.frame(&lesson.frame("threshold-form"), cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.graph.dirty
                && s.graph.draft == revised
                && s.ws.workflow() == Some(&baseline))?,
            "applying {key} changed more than the draft parameter"
        );
        Ok(())
    }
}
