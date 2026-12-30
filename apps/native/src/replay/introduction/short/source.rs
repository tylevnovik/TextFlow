//! Real project, picker and mapping events. The only path assigned here is
//! the initial test directory, so no personal home-directory listing is recorded.
use super::*;

impl Host {
    pub(in crate::replay) async fn click_project_entry(&self, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.is_none() && s.busy.is_none())?,
            "choosing a route must not open a form"
        );
        if self.update(cx, |s, _, _| s.page != Page::Projects)? {
            self.press_tour_target(Subject::Page(Page::Projects), cx)
                .await?;
        }
        self.short_highlight("create", cx)?;
        self.press_tour_target(Subject::Control("create".into()), cx)
            .await?;
        self.initial_project_name("", cx)
    }

    pub(in crate::replay) async fn personal_project_entry(&self, cx: &mut AsyncApp) -> Result<()> {
        self.ready(cx).await?;
        if self.update(cx, |s, _, _| s.page == Page::Projects)? {
            self.click_project_entry(cx).await?;
        } else {
            ensure!(self.update(cx, |s, _, _| s.editor.is_none()
                && s.short_instruction().contains("Ctrl+N"))?);
            self.key("ctrl-n", cx)?;
            self.ready(cx).await?;
        }
        self.name_project("我的资料", cx).await
    }

    pub(super) async fn name_project(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        self.initial_project_name("", cx)?;
        self.assistant_clear(true, &[("form-input-name", 0)], cx)?;
        capture::checked_click(self.h, "form-input-name", 0, (20., 13.), cx)?;
        self.type_value(name, cx).await?;
        self.ready(cx).await?;
        self.initial_project_name(name, cx)
    }

    pub(super) async fn pick_articles(&self, first: bool, cx: &mut AsyncApp) -> Result<()> {
        let dir = crate::files::examples().context("missing examples directory")?;
        let path = dir.join("consumer.csv");
        if first {
            self.update(cx, |s, _, _| {
                s.recent_folder = Some(s.workspace_dir.clone())
            })?;
        }
        self.short_points_to("import", cx)?;
        self.press_tour_target(Subject::Control("import".into()), cx)
            .await?;
        if first {
            let index = self
                .update(cx, |s, _, _| s.files.as_ref()?.place_index(&dir))?
                .context("examples place")?;
            let target = format!("file-place-{index}");
            self.visit_frame("02b-folders", None, cx).await?;
            self.short_highlight(&target, cx)?;
            capture::checked_click(self.h, &target, 0, (16., 16.), cx)?;
            self.ready(cx).await?;
        }
        let index = self
            .update(cx, |s, _, _| s.files.as_ref()?.file_index(&path))?
            .context("consumer.csv in picker")?;
        let target = format!("file-entry-{index}");
        if first {
            self.visit_frame("02c-file", None, cx).await?;
        }
        self.short_highlight(&target, cx)?;
        capture::checked_click(self.h, &target, 0, (19., 13.), cx)?;
        self.ready(cx).await?;
        ensure!(self.update(
            cx,
            |s, _, _| s.files.as_ref().is_some_and(|b| b.picked(&path))
                && !s.import.active
                && s.ws.corpus.is_empty()
        )?);
        if first {
            self.visit_frame("02d-open", Some("file-accept"), cx)
                .await?;
        }
        capture::checked_click(self.h, "file-accept", 0, (16., 14.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| {
                s.files.is_none()
                    && s.import.active
                    && s.ws.corpus.is_empty()
                    && s.import.preview["samples"][0]["examples"][0]["mapped"]["raw_text"]
                        .as_str()
                        .is_some_and(|t| t.starts_with("第一条"))
            })?,
            "the walkthrough must show the real title-plus-text preview before changing the mapping"
        );
        Ok(())
    }

    pub(super) async fn edit_body(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        self.assistant_clear(true, &[("form-input-body", 0)], cx)?;
        capture::checked_click(self.h, "form-input-body", 0, (15., 12.), cx)?;
        self.type_value(name, cx).await?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, cx| {
            s.editor
                .as_ref()
                .and_then(|e| e.guide_value("body", cx))
                .as_deref()
                == Some(name)
                && s.ws.corpus.is_empty()
        })?);
        self.guided_submit(cx)
    }
}
