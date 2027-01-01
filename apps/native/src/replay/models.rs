use super::*;
use textflow_models::{BUNDLED_DIR, State, model};

impl Host {
    async fn model_action_clearance(&self, bundled: bool, cx: &mut AsyncApp) -> Result<()> {
        let small = model("bge-small-zh-v1.5-int8")?;
        let mut controls = vec![("model-actions", 0), ("model-actions", 1)];
        if !bundled {
            controls.push(("model-actions", 2));
        } else if self.update(cx, |s, _, _| s.models.verified(&small.id))? {
            self.key("f5", cx)?;
            self.ready(cx).await?;
        }
        for dimensions in [
            (724., 501.),
            (720., 500.),
            (760., 548.),
            (800., 600.),
            (960., 540.),
            (980., 560.),
            (1024., 640.),
            (1024., 768.),
            (1280., 720.),
            (1440., 900.),
            (1280., 800.),
        ] {
            capture::resize(self.h, dimensions, cx).await?;
            self.ready(cx).await?;
            self.assistant_clear(false, &controls, cx)?;
            if bundled {
                ensure!(!self.update(cx, |s, _, _| s.models.verified(&small.id))?);
                capture::checked_click(self.h, "model-actions", 1, (12., 12.), cx)?;
                self.ready(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.models.verified(&small.id)
                        && s.notice.failure().is_none())?,
                    "verification click did not reach the model at {dimensions:?}"
                );
                self.assistant_clear(false, &controls, cx)?;
                self.key("f5", cx)?;
                self.ready(cx).await?;
            }
            if dimensions.0 == 724. || dimensions.0 == 980. {
                capture::checked_click(self.h, "coach-open", 0, (24., 24.), cx)?;
                self.frame(&format!("model-help-{}", dimensions.0), cx)
                    .await?;
                self.assistant_clear(true, &controls, cx)?;
                self.coach_card_button("coach-hide", cx)?;
                self.ready(cx).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn models(&self, cx: &mut AsyncApp) -> Result<()> {
        let small = model("bge-small-zh-v1.5-int8")?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, _, _| s.notice.clear())?;
        self.ready(cx).await?;
        self.click("models-open", 0, cx)?;
        self.frame("models", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.page == Page::Models)?,
            "model center did not open"
        );
        let bundled = self.update(cx, |s, _, _| s.bundled_model(&small.id))?;
        let voice = textflow_models::SPEECH_ID;
        self.update(cx, |s, _, cx| {
            s.models.filter = crate::models::Filter::Speech;
            reset(&s.scroll);
            cx.notify();
        })?;
        self.frame("model-speech", cx).await?;
        if bundled {
            ensure!(
                self.update(cx, |s, _, _| s.model_state(voice) == State::Ready
                    && s.bundled_model(voice))?
            );
            capture::checked_click(self.h, "speech-model-actions", 1, (12., 12.), cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.models.verified(voice))?,
                "speech model verification failed"
            );
            for (id, marker) in [
                (textflow_models::KOKORO_ID, "kokoro-actions"),
                (textflow_models::KOKORO_V1_ID, "kokoro-v1-actions"),
            ] {
                ensure!(self.update(cx, |s, _, _| s.bundled_model(id)
                    && s.model_state(id) == State::Ready)?);
                capture::checked_click(self.h, marker, 1, (12., 12.), cx)?;
                for _ in 0..100 {
                    self.ready(cx).await?;
                    if self.update(cx, |s, _, _| s.models.verified(id))? {
                        break;
                    }
                }
                ensure!(
                    self.update(cx, |s, _, _| s.models.verified(id))?,
                    "Kokoro verification failed {id}"
                );
            }
        }
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-model-speech", cx).await?;
        self.update(cx, |s, _, cx| {
            s.models.filter = crate::models::Filter::All;
            reset(&s.scroll);
            cx.notify();
        })?;
        self.model_action_clearance(bundled, cx).await?;
        if bundled {
            ensure!(
                self.update(cx, |s, _, cx| s.model_state(&small.id) == State::Ready
                    && cx
                        .global::<capture::Preview>()
                        .rects
                        .get("model-actions")
                        .map(Vec::len)
                        == Some(2))?,
                "the bundled model must be ready with just details and verification actions"
            );
            self.click("model-actions", 0, cx)?;
            self.frame("model-bundled", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| {
                    e.form.title == small.name
                        && e.form.fields.iter().any(|f| {
                            f.label.contains("只读")
                                && f.value.contains(BUNDLED_DIR)
                                && f.value.contains(&small.id)
                        })
                }))?,
                "the bundled model does not show its read-only source"
            );
        } else {
            self.click("model-actions", 2, cx)?;
            self.frame("model-install", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.form.title.contains(&small.name)))?,
                "download preview missing"
            );
        }
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none())?,
            "preview not cancelled"
        );
        if bundled {
            self.click("model-actions", 1, cx)?;
            self.frame("model-bundled-verified", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.bundled_model(&small.id)
                    && s.model_state(&small.id) == State::Ready
                    && s.models.verified(&small.id)
                    && !s.confirm.active()
                    && s.notice.failure().is_none())?,
                "could not verify the read-only bundled model"
            );
        }
        self.key("f1", cx)?;
        self.frame("model-help", cx).await?;
        let title = self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title))?;
        ensure!(
            title == Some("安装与管理本地模型"),
            "model help not available: {title:?}"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        // Selecting a folder is inert until confirmation. Root changes must
        // propagate to the independent worker and survive a new process.
        let workspace = engine::default_workspace()?;
        let isolated = workspace.join("models");
        if !textflow_models::has_override() {
            ensure!(
                workspace.starts_with(std::env::temp_dir())
                    && self.update(cx, |s, _, _| s.model_root() == isolated)?,
                "replay must not touch a user's saved model settings"
            );
            let alternate = workspace.join("另一个模型库");
            fs::create_dir(&alternate)?;
            self.update(cx, |s, w, cx| {
                s.review_model_root(Some(alternate.clone()), w, cx)
            })?;
            self.ready(cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                textflow_models::default_root()? == isolated,
                "selection applied before confirmation"
            );
            self.update(cx, |s, w, cx| {
                s.review_model_root(Some(alternate.clone()), w, cx)
            })?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_root() == alternate
                    && s.bundled_model(&small.id) == bundled)?
                    && textflow_models::default_root()? == alternate,
                "saved directory was not activated"
            );
            self.update(cx, |s, w, cx| s.review_model_root(None, w, cx))?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_root() == isolated
                    && s.bundled_model(&small.id) == bundled)?
                    && textflow_models::default_root()? == isolated
                    && !isolated.join(&small.id).exists()
                    && fs::read_dir(&alternate)?.next().is_none(),
                "default directory was not restored"
            );
        }
        if let Some(source) =
            std::env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").filter(|e| !e.is_empty())
        {
            ensure!(
                textflow_models::default_root()? == isolated
                    && self.update(cx, |s, _, _| s.model_root() == isolated)?,
                "offline replay requires a fresh private workspace without a model directory override"
            );
            let mut source = PathBuf::from(source);
            if source.is_dir() {
                source.push("config.json");
            }
            // The fixture can also simulate a user copy kept on upgrade.
            self.update(cx, |s, w, cx| {
                s.review_model(small, Some(source.clone()), w, cx)
            })?;
            self.submit(cx).await?;
            self.frame("model-ready", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready
                    && !s.bundled_model(&small.id))?,
                "offline installation did not take precedence"
            );
            self.click("model-actions", 2, cx)?;
            self.frame("model-verified", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready
                    && s.models.verified(&small.id))?,
                "installed bytes failed verification"
            );
            self.click("model-actions", 1, cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.confirm.active())?,
                "remove prompt missing"
            );
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready
                    && !s.bundled_model(&small.id)
                    && !s.confirm.active())?,
                "remove was not cancelled"
            );
            self.click("model-actions", 1, cx)?;
            self.ready(cx).await?;
            self.key("right", cx)?;
            self.key("enter", cx)?;
            self.frame("model-removed", cx).await?;
            ensure!(
                !isolated.join(&small.id).exists()
                    && self.update(cx, |s, _, _| s.bundled_model(&small.id) == bundled
                        && s.model_state(&small.id)
                            == if bundled {
                                State::Ready
                            } else {
                                State::Missing
                            })?,
                "removing the user copy did not restore the original model source"
            );
            if !bundled {
                // Keep an offline model for the semantic workflow that follows.
                self.update(cx, |s, w, cx| s.review_model(small, Some(source), w, cx))?;
                self.submit(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready)?,
                    "could not restore the offline test model"
                );
            }
        }
        self.update(cx, |s, _, _| s.notice.clear())?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-models", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        Ok(())
    }
}
