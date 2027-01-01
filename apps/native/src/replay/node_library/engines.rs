//! Changing an application default must leave both existing drafts and saved
//! workflows alone. Exercise CPU and Vulkan selection without running a model.
use super::*;
use textflow_core::semantic::Backend;

impl Host {
    pub(super) async fn library_engines(&self, cx: &mut AsyncApp) -> Result<()> {
        for (original, next) in [
            (Backend::Rten, Backend::RtenParallel),
            (Backend::RtenParallel, Backend::SpecializedGpu),
            (Backend::SpecializedGpu, Backend::Rten),
        ] {
            if original != Backend::Rten {
                self.library_project(&format!("节点库 · {}", original.name()), cx)
                    .await?;
            }
            let saved = self.library_map(original, cx).await?;
            self.library_preference(original, next, &saved, cx).await?;

            // Keep the existing embedding in the same workflow to detect
            // retroactive edits, including edits triggered by adding a peer.
            self.library_open(cx).await?;
            self.library_pick(
                "semantic_embedding",
                &format!("library-model-{}", next.name()),
                cx,
            )
            .await?;
            self.submit(cx).await?;
            self.library_added(&saved, "semantic_embedding", cx)?;
            self.library_frame(&format!("library-model-added-{}", next.name()), cx)
                .await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .graph
                    .draft
                    .node(&s.graph.selected)
                    .is_some_and(|n| n.config["backend"] == next.name()))?,
                "new model node did not inherit {next:?}"
            );
            self.library_key("ctrl-z", cx).await?;
            self.library_unchanged(&saved, cx)?;
        }
        self.library_frame("node-library-complete", cx).await
    }

    async fn library_map(&self, engine: Backend, cx: &mut AsyncApp) -> Result<Workflow> {
        let id = engine.name();
        ensure!(
            self.update(cx, |s, _, _| s.prefs.inference_backend.selected().ok()
                == Some(engine)
                && s.graph.draft.nodes.is_empty())?,
            "expected {id} and a blank graph"
        );
        self.library_open(cx).await?;
        self.library_click("node-group-corpus", cx).await?;
        self.library_select("corpus_input", cx).await?;
        self.submit(cx).await?;
        self.library_click("semantic-tools", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .title
                == "语义分析"
                && e.form
                    .fields
                    .iter()
                    .any(|f| f.key == "preset" && f.value == "map")))?,
            "topic map was not offered"
        );
        self.submit(cx).await?;
        self.library_frame(&format!("library-map-default-{id}"), cx)
            .await?;
        let missing = self.update(cx, |s, _, _| -> Result<_> {
            let e = s.editor.as_ref().context("missing map settings")?;
            ensure!(
                e.form.title == "主题地图 · 设置"
                    && e.visible_keys().contains(&"backend")
                    && e.form
                        .fields
                        .iter()
                        .any(|f| f.key == "backend" && f.value == id),
                "new map did not inherit {id}"
            );
            let model = e
                .form
                .fields
                .iter()
                .find(|f| f.key == "model")
                .context("missing model")?;
            Ok(s.model_state(&model.value) != textflow_models::State::Ready)
        })??;
        self.submit(cx).await?;
        if missing {
            // Source-only checkouts may not have the bundled assets. Never
            // click through into model installation in a settings replay.
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title.contains("安装模型")))?,
                "unavailable model was not reported"
            );
            self.library_key("escape", cx).await?;
        }
        ensure!(
            self.update(cx, |s, _, _| {
                let draft = &s.graph.draft;
                s.editor.is_none()
                    && s.graph.dirty
                    && draft.nodes.len() == 6
                    && draft.edges.len() == 5
                    && draft
                        .nodes
                        .iter()
                        .any(|n| n.node_type == "semantic_embedding" && n.config["backend"] == id)
                    && s.ws.workflow().is_some_and(|f| f.nodes.is_empty())
            })?,
            "topic map did not create the expected {id} embedding"
        );
        self.library_key("ctrl-s", cx).await?;
        self.library_frame(&format!("library-map-saved-{id}"), cx)
            .await?;
        let saved = self
            .update(cx, |s, _, _| s.ws.workflow().cloned())?
            .context("no saved workflow")?;
        ensure!(
            saved
                .nodes
                .iter()
                .any(|n| n.node_type == "semantic_embedding" && n.config["backend"] == id),
            "saving lost the selected engine"
        );
        self.library_unchanged(&saved, cx)?;
        Ok(saved)
    }

    async fn library_preference(
        &self,
        old: Backend,
        new: Backend,
        saved: &Workflow,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let compact = new == Backend::Rten;
        if compact {
            capture::resize(self.h, SMALL, cx).await?;
        }
        self.press_tour_target(Subject::Page(Page::Settings), cx)
            .await?;
        self.scroll_to_engine(cx).await?;
        let prefix = match new {
            Backend::Rten => "compact-",
            Backend::SpecializedGpu => "vulkan-",
            _ => "",
        };
        self.library_click("inference-backend", cx).await?;
        self.key("home", cx)?;
        let index = Backend::ALL
            .iter()
            .position(|b| *b == new)
            .context("missing backend")?;
        for _ in 0..index {
            self.key("down", cx)?;
        }
        self.library_frame(&format!("{prefix}library-engine-menu"), cx)
            .await?;
        ensure!(
            self.update(cx, |s, _, _| s.prefs.inference_backend.selected().ok()
                == Some(old))?,
            "moving the menu highlight changed the preference"
        );
        self.library_key("enter", cx).await?;
        self.library_frame(&format!("{prefix}library-engine-selected"), cx)
            .await?;
        ensure!(
            preferences::load().inference_backend.selected().ok() == Some(new)
                && self.update(cx, |s, _, _| s.page == Page::Settings
                    && s.prefs.inference_backend.selected().ok() == Some(new)
                    && s.project().is_some_and(|p| p.run_history.is_empty()))?,
            "choosing {new:?} was not persisted or caused an analysis"
        );
        self.library_unchanged(saved, cx)?;
        if compact {
            capture::resize(self.h, DESKTOP, cx).await?;
        }
        self.press_tour_target(Subject::Page(Page::Workflow), cx)
            .await?;
        self.library_unchanged(saved, cx)
    }

    async fn scroll_to_engine(&self, cx: &mut AsyncApp) -> Result<()> {
        for _ in 0..8 {
            let viewport = self.update(cx, |s, _, _| s.scroll.bounds())?;
            if self
                .visible_target("inference-backend", 0, cx)
                .is_ok_and(|control| {
                    control.top() >= viewport.top() && control.bottom() <= viewport.bottom()
                })
            {
                return Ok(());
            }
            cx.update(|cx| {
                self.h.update(cx, |_, w, cx| {
                    let position = viewport.center();
                    capture::Pointer::Move.dispatch(position, w, cx);
                    w.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position,
                            delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                            ..Default::default()
                        }),
                        cx,
                    );
                    w.draw(cx).clear(cx);
                })
            })?;
            self.ready(cx).await?;
        }
        anyhow::bail!("inference engine picker never entered the settings viewport")
    }
}
