//! Optional real-model check in its own ordinary project. No model installs.
use super::*;

impl Host {
    pub(super) async fn classification_review(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.update(cx, |s, w, cx| s.go(Page::Projects, w, cx))?;
        self.ready(cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "意见核定与原文追溯", cx)?;
        self.select_starter(cx).await?;
        self.submit(cx).await?;
        let path = self.output.join("意见与长文.csv");
        let tail = "我完全赞同，应当取消停车收费。";
        let context="公示材料列出会场地址、联系人、日期与讨论流程。现场分发纸质资料，每份材料均有编号。工作人员负责现场签到和记录。".repeat(14);
        fs::write(
            &path,
            format!(
                "doc_id,title,text\nE,案例 E,我强烈反对取消停车收费。\nJ,案例 J,这家店位于地铁站旁边，营业时间为九点到十八点。\nY,案例 Y,{context}{tail}\n"
            ),
        )?;
        self.update(cx, |s, w, cx| {
            s.go(Page::Corpus, w, cx);
            s.preview_sources(
                vec![path],
                s.project().unwrap().import_template.clone(),
                w,
                cx,
            )
        })??;
        self.frame("classification-import", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.plan(0)["kept"] == 3)?,
            "classification test mapping did not retain all three records"
        );
        self.click("confirm-import", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.ws.corpus.len() == 3)?,
            "classification corpus not imported"
        );
        self.update(cx, |s, w, cx| {
            s.notice.clear();
            s.go(Page::Workflow, w, cx);
            s.semantic_picker(w, cx);
        })?;
        self.enter("preset", "stance", cx)?;
        self.submit(cx).await?;
        self.enter("claim", "应当取消停车收费。", cx)?;
        self.enter("input_source", "body", cx)?;
        self.enter("classification_unit", "sentence", cx)?;
        self.enter("stance_min_confidence", "0.8", cx)?;
        self.enter("min_margin", "0.02", cx)?;
        self.update(cx, |s, _, _| -> Result<()> {
            let editor = s.editor.as_ref().context("missing stance wizard")?;
            let keys = editor.visible_keys();
            ensure!(
                keys.contains(&"input_preview_body")
                    && !keys.contains(&"input_preview_original")
                    && !keys.contains(&"incremental"),
                "wizard did not follow the actual classifier input"
            );
            editor.scroll_to(400.);
            Ok(())
        })??;
        self.frame("semantic-classifier-input", cx).await?;
        self.submit(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        let (n, window) = self.update(cx, |s, _, cx| -> Result<_> {
            ensure!(
                s.page == Page::Results
                    && s.analysis.key == "semantic_stance"
                    && s.record_count() == 3,
                "F5 did not open the selected classifier"
            );
            let i = s
                .data()
                .iter()
                .position(|v| v["doc_id"] == "Y")
                .context("long document not found")?;
            let window = s
                .cell(i, "windows")
                .as_u64()
                .context("missing window count")?;
            ensure!(window > 3, "per-sentence evidence was not generated");
            let n = s
                .data()
                .iter()
                .filter(|row| row["stance"] == "待确认")
                .count();
            ensure!(
                n > 0 && n < s.record_count(),
                "expected a mix of pending and high scores"
            );
            s.grid.items.select_at(
                s.grid
                    .items
                    .position(i)
                    .context("long document not visible")?,
            );
            s.notice.clear();
            cx.notify();
            Ok((n, window - 1))
        })??;
        self.frame("semantic-classifier-results", cx).await?;
        capture::resize(self.h, (724., 501.), cx).await?;
        self.frame("compact-semantic-classifier-results", cx)
            .await?;
        self.click("review-model-filter", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.visible.len() == n)?,
            "pending filter failed"
        );
        self.click("review-model-filter", 0, cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.grid.items.visible.len() == 3)?,
            "pending filter did not restore all results"
        );
        self.key("ctrl-e", cx)?;
        self.ready(cx).await?;
        self.enter("window_index", &window.to_string(), cx)?;
        self.update(cx, |s, _, _| -> Result<()> {
            let e = s.editor.as_ref().context("missing snapshot reader")?;
            let key = format!("evidence_window_{window}");
            ensure!(
                e.visible_keys().contains(&key.as_str())
                    && e.form
                        .fields
                        .iter()
                        .any(|item| item.key == key && item.value.contains(tail)),
                "last sentence was not reachable in the classification evidence"
            );
            e.scroll_to(410.);
            Ok(())
        })??;
        self.frame("compact-semantic-last-window", cx).await?;
        self.key("escape", cx)?;
        self.ready(cx).await?;
        for pass in 0..2 {
            if pass > 0 {
                capture::resize(self.h, (1280., 800.), cx).await?;
                self.update(cx, |s, w, cx| s.go(Page::Results, w, cx))?;
                self.ready(cx).await?;
            }
            self.click("review-model-pending", 0, cx)?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.page == Page::Reviews
                    && s.open_reviews() == n)?,
                "unexpected review count after batch {}",
                pass + 1
            );
        }
        self.update(cx, |s, _, cx| -> Result<()> {
            let i = s
                .data()
                .iter()
                .position(|v| v["target_ref"]["doc_id"] == "E")
                .context("E not in review queue")?;
            s.grid
                .items
                .select_at(s.grid.items.position(i).context("E not visible")?);
            s.notice.clear();
            cx.notify();
            Ok(())
        })??;
        self.frame("semantic-review-queue", cx).await?;
        self.key("enter", cx)?;
        self.ready(cx).await?;
        self.enter("human_label", "反对", cx)?;
        self.enter("reason", "写明强烈反对。", cx)?;
        self.update(cx, |s, _, _| s.editor.as_ref().unwrap().scroll_to(620.))?;
        self.frame("semantic-review-decision", cx).await?;
        self.submit(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.open_reviews() + 1 == n)?,
            "human decision not retained"
        );
        self.update(cx, |s, w, cx| s.go(Page::Results, w, cx))?;
        self.ready(cx).await?;
        self.click("review-model-export", 0, cx)?;
        self.ready(cx).await?;
        let file = self
            .update(cx, |s, _, _| {
                s.export
                    .as_ref()
                    .map(|v| field(&v["files"][0], "path").to_owned())
            })?
            .context("missing review CSV")?;
        let csv = fs::read_to_string(file)?;
        ensure!(
            csv.contains("human_label")
                && csv.contains("model_label")
                && csv.contains("写明强烈反对。"),
            "review export did not retain both labels"
        );
        self.key("escape", cx)?;
        self.ready(cx).await
    }
}
