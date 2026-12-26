use super::*;
use textflow_models::{State, model};

impl Host {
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
        self.click("model-download", 0, cx)?;
        self.frame("model-install", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s
                .editor
                .as_ref()
                .is_some_and(|e| e.form.title.contains(&small.name)))?,
            "download preview missing"
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none())?,
            "preview not cancelled"
        );
        self.key("f1", cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.guide.as_ref().and_then(guide::Guide::title)
                == Some("安装与管理本地模型"))?,
            "model help not available"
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
                self.update(cx, |s, _, _| s.model_root() == alternate)?
                    && textflow_models::default_root()? == alternate,
                "saved directory was not activated"
            );
            self.update(cx, |s, w, cx| s.review_model_root(None, w, cx))?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_root() == isolated)?
                    && textflow_models::default_root()? == isolated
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
            self.update(cx, |s, w, cx| s.review_model(small, Some(source), w, cx))?;
            self.submit(cx).await?;
            self.frame("model-ready", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready)?,
                "offline installation missing"
            );
            self.update(cx, |s, w, cx| s.verify_model(small, w, cx))?;
            self.frame("model-verified", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready)?,
                "installed bytes failed verification"
            );
            self.update(cx, |s, w, cx| s.remove_model(small, w, cx))?;
            self.ready(cx).await?;
            self.key("escape", cx)?;
            self.ready(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.model_state(&small.id) == State::Ready)?,
                "remove was not cancelled"
            );
        }
        self.update(cx, |s, _, _| s.notice.clear())?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-models", cx).await?;
        capture::resize(self.h, (1280., 800.), cx).await?;
        Ok(())
    }
}
