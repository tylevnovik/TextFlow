//! Start from a disposable copy of the bundled teaching project. Exercise
//! both models via the same node editor, saved runs and comparison dialog.
use super::*;

impl Host {
    pub(super) async fn topic_history(&self, cx: &mut AsyncApp) -> Result<()> {
        capture::resize(self.h, (1280., 800.), cx).await?;
        self.open_reference(cx).await?;
        let id = self
            .update(cx, |s, _, _| {
                s.graph
                    .draft
                    .nodes
                    .iter()
                    .find(|n| n.node_type == "topic_modeling")
                    .map(|n| n.node_id.clone())
            })?
            .context("the teaching project needs a topic model")?;
        for (index, method) in ["nmf", "lda"].into_iter().enumerate() {
            let k = 3 + index;
            self.key("ctrl-5", cx)?;
            self.ready(cx).await?;
            self.update(cx, |s, w, cx| {
                s.graph.center(&id);
                w.focus(&s.focus, cx);
                cx.notify();
            })?;
            self.frame(&format!("topic-{method}-canvas"), cx).await?;
            self.key("enter", cx)?;
            self.ready(cx).await?;
            self.enter("topic_algorithm", method, cx)?;
            self.enter("topic_model_k", &k.to_string(), cx)?;
            self.enter("topic_stability_runs", "2", cx)?;
            self.enter("topic_quality_terms", "4", cx)?;
            self.enter("topic_label_rules", "#0=重点核对", cx)?;
            self.update(cx, |s, _, cx| {
                s.editor.as_ref().unwrap().scroll_to(850.);
                cx.notify();
            })?;
            self.frame(&format!("topic-{method}-settings"), cx).await?;
            self.submit(cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.graph.dirty
                    && s.editor.is_none()
                    && s.graph
                        .draft
                        .node(&id)
                        .is_some_and(|node| node.config["topic_stability_runs"] == 2))?,
                "topic controls did not reach the draft"
            );
            self.key("f5", cx)?;
            self.ready(cx).await?;
            self.update(cx, |s, w, cx| -> Result<()> {
                ensure!(
                    s.project().context("missing project")?.run_history.len() == index + 1,
                    "{method}: unexpected run count, {:?}",
                    s.notice.failure()
                );
                s.choose_result("topic_summary_table".into(), w, cx);
                Ok(())
            })??;
            self.frame(&format!("topic-{method}-summary"), cx).await?;
            self.update(cx, |s, _, _| -> Result<()> {
                ensure!(
                    s.record_count() == k
                        && (0..k).all(|i| {
                            s.cell(i, "topic_stability_runs") == 2
                                && s.cell(i, "topic_stability").is_number()
                                && s.cell(i, "topic_coherence_npmi").is_number()
                                && s.cell(i, "topic_diversity").is_number()
                        })
                        && (0..k).any(|i| s.cell(i, "topic_label") == "重点核对"),
                    "{method} summary is missing quality or labels, {} rows",
                    s.record_count()
                );
                Ok(())
            })??;
            self.update(cx, |s, w, cx| {
                s.choose_result("document_topic_table".into(), w, cx)
            })?;
            self.frame(&format!("topic-{method}-documents"), cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.record_count() > 0
                    && s.cell(0, "topic_margin").is_number()
                    && s.cell(0, "year_assigned_documents")
                        .as_u64()
                        .is_some_and(|n| n > 0))?,
                "document topic evidence is incomplete"
            );
        }
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        self.update(cx, |s, w, cx| {
            s.send(Op::OpenProject, json!({"project_id":project}), w, cx)
        })?;
        self.ready(cx).await?;
        self.key("ctrl-7", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| s.compare_form(w, cx))?;
        self.frame("topic-compare-form", cx).await?;
        self.submit(cx).await?;
        self.frame("topic-pairs", cx).await?;
        let report = self.update(cx, |s, _, _| -> Result<_> {
            let form = &s
                .editor
                .as_ref()
                .context("missing history comparison")?
                .form;
            ensure!(
                form.title == "运行对比"
                    && form.fields.iter().any(|f| f.label.starts_with("主题对齐"))
                    && form
                        .fields
                        .iter()
                        .any(|f| f.label.starts_with("主题和代表词"))
                    && form.fields.iter().any(|f| f.label.starts_with("年度篇数")
                        && f.value.contains("分母")
                        && f.value.contains("重点核对")),
                "archived topic pairs or annual denominators missing"
            );
            Ok(form
                .fields
                .iter()
                .filter(|f| f.label.starts_with("主题对齐") || f.label.starts_with("年度篇数"))
                .map(|f| json!({"label":f.label,"detail":f.value}))
                .collect::<Vec<_>>())
        })??;
        fs::write(
            self.output.join("topic-history.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        for (mode, size) in [("wide", (1280., 800.)), ("compact", (724., 501.))] {
            capture::resize(self.h, size, cx).await?;
            let years = if mode == "compact" { 900. } else { 710. };
            for (label, offset) in [("pairs", 155.), ("years", years)] {
                self.update(cx, |s, _, cx| {
                    s.editor.as_ref().unwrap().scroll_to(offset);
                    cx.notify();
                })?;
                self.frame(&format!("{mode}-topic-{label}"), cx).await?;
            }
        }
        self.key("escape", cx)?;
        self.ready(cx).await?;
        ensure!(self.update(cx, |s, _, _| s.editor.is_none()
            && !s.graph.dirty
            && s.project().is_some_and(|p| p.run_history.len() == 2))?);
        Ok(())
    }
}
