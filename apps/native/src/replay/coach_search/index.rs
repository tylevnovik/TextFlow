//! Follow every directory entry via F2 in a real window, including actions
//! that must stop for user input. Only reversible edits and view changes run.
use super::*;
use crate::coach::{Goal, tasks::TASKS};

impl Host {
    pub(in crate::replay) async fn audit_coach_catalog(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1440., 900.), cx).await?;
        self.update(cx, |_, w, cx| {
            appearance::set_mode(Mode::Dark, w, cx);
            appearance::set_material(Surface::Glass, w, cx);
        })?;
        self.frame("dark-welcome", cx).await?;
        self.open_reference(cx).await?;
        self.key("f2", cx)?;
        self.frame("dark-index", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-dark-index", cx).await?;
        self.key("escape", cx)?;
        capture::resize(self.h, (1440., 900.), cx).await?;
        self.ready(cx).await?;
        let (project, graph, docs, runs, nodes) = self.update(cx, |s, _, _| {
            (
                s.pid().to_owned(),
                s.graph.draft.clone(),
                s.ws.corpus.len(),
                s.project().unwrap().run_history.len(),
                s.ws.node_definitions
                    .iter()
                    .map(|def| (def.kind.clone(), format!("添加{}", def.title)))
                    .collect::<Vec<_>>(),
            )
        })?;
        let mut report = Vec::new();
        for &task in TASKS {
            self.search_choice(task.title(), 0, cx)
                .await
                .with_context(|| format!("{task:?}"))?;
            ensure!(
                self.update(cx, |s, _, _| s.coach.current_goal()
                    == Some(&Goal::Action(task)))?,
                "wrong action for {task:?}"
            );
            capture::checked_click(self.h, "coach-locate", 0, (20., 12.), cx)?;
            self.ready(cx).await?;
            if let Some(chapter) = task.guide_topic() {
                ensure!(
                    self.update(cx, |s, _, _| s.guide.as_ref().and_then(|g| g.title())
                        == Some(chapter))?,
                    "wrong guide for {task:?}"
                );
                self.key("escape", cx)?;
                self.ready(cx).await?;
            } else {
                let actual = self.update(cx, |s, _, _| s.page)?;
                ensure!(actual == task.page(), "{task:?} opened {actual:?}");
            }
            let entry = self.update(cx, |s, _, _| {
                json!({"id":format!("{task:?}"),"title":task.title(),"page":s.page.label(),
                    "chapter":task.guide_topic(),"prerequisite":task.blocked(s),
                    "control":s.coach_target()})
            })?;
            if matches!(
                task,
                crate::coach::tasks::Task::PickBar | crate::coach::tasks::Task::FlipCenter
            ) {
                self.frame(&format!("index-{task:?}"), cx).await?;
            }
            ensure!(
                self.update(cx, |s, _, _| s.pid() == project
                    && s.graph.draft == graph
                    && s.ws.corpus.len() == docs
                    && s.project().is_some_and(|p| p.run_history.len() == runs)
                    && !s.graph.dirty
                    && !s.confirm.active()
                    && s.editor.is_none()
                    && s.guide.is_none())?,
                "navigation left a dialog open or changed the reference for {task:?}"
            );
            report.push(entry);
            if report.len() % 20 == 0 {
                println!("Located {} tasks", report.len());
            }
        }
        fs::write(
            self.output.join("coach-locations.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        let mut additions = Vec::new();
        for (kind, title) in nodes {
            self.search_choice(&title, 0, cx).await?;
            self.search_click(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| {
                    let current = &s.graph.draft;
                    current.nodes.len() == graph.nodes.len() + 1
                        && s.graph.dirty
                        && current
                            .node(&s.graph.selected)
                            .is_some_and(|n| n.node_type == kind)
                        && s.ws.workflow() == Some(&graph)
                })?,
                "add {kind} did not create the selected draft node"
            );
            self.key("ctrl-z", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| {
                    s.graph.draft == graph && !s.graph.dirty && s.ws.workflow() == Some(&graph)
                })?,
                "undo {kind} did not restore the workflow"
            );
            additions.push(json!({"kind":kind,"query":title,"added":true,"undone":true}));
        }
        fs::write(
            self.output.join("coach-additions.json"),
            serde_json::to_vec_pretty(&additions)?,
        )?;
        self.frame("index-restored", cx).await?;
        // A locator must not consume a toggle. In particular, visiting a
        // collapsed tree must not expand it and then immediately close it.
        self.search_choice(crate::coach::tasks::Task::NodeList.title(), 0, cx)
            .await?;
        self.search_click(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.graph.tree_hidden)?);
        capture::checked_click(self.h, "coach-locate", 0, (20., 12.), cx)?;
        self.frame("index-tree-toggle", cx).await?;
        ensure!(self.update(cx, |s, _, _| s.graph.tree_hidden
            && s.coach_target() == Some("workflow-objects"))?);
        self.search_click(cx).await?;
        ensure!(self.update(cx, |s, _, _| !s.graph.tree_hidden)?);

        let missing = self
            .update(cx, |s, _, _| {
                let node = s.ws.node_definitions.iter().find(|d| {
                    !d.params.is_empty()
                        && !s.graph.draft.nodes.iter().any(|n| n.node_type == d.kind)
                })?;
                Some(format!("{} {}", node.title, node.params[0].label))
            })?
            .context("need a parameter from a node outside the reference")?;
        self.search_choice(&missing, 0, cx).await?;
        capture::checked_click(self.h, "coach-locate", 0, (20., 12.), cx)?;
        self.frame("index-add-first", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.coach_target() == Some("add-node")
                && s.editor.is_none()
                && s.graph.draft == graph)?
        );
        Ok(())
    }
}
