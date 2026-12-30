//! The workbench delegates branch construction to the workflow domain.
//! Offer the actual archive scope separately from the live filtered view.
use super::*;
use textflow_core::views;

impl Studio {
    fn promotion_source(&self) -> Option<&Value> {
        if self.page != Page::Results
            || self.analysis.quick.is_some()
            || self.analysis.comparison.is_some()
            || self.analysis.evidence.is_some()
        {
            return None;
        }
        rows(&self.project()?.latest()?["artifacts"])
            .iter()
            .find(|a| {
                a["kind"] == "table"
                    && a["result_key"] == self.analysis.key
                    && a["row_count"]
                        .as_u64()
                        .is_some_and(|n| (1..=100000).contains(&n))
            })
    }
    pub(crate) fn can_promote_chart(&self) -> bool {
        self.grid.job.is_none() && self.promotion_source().is_some()
    }
    pub(crate) fn promote_chart(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.promotion_source() else {
            return;
        };
        let id = field(a, "artifact_id").to_owned();
        let key = &self.analysis.key;
        let title = self.result_title(key);
        let total = a["row_count"].as_u64().unwrap_or_default() as usize;
        let visible = &self.grid.items.visible;
        let mut scopes = vec![("full".into(), format!("完整归档表 · {total} 行"))];
        let marked = self.analysis.marked_rows();
        if !marked.is_empty() {
            scopes.push((
                "marks".into(),
                format!("只用图中选集 · {} 行", marked.len()),
            ));
        }
        let shown = if (1..=10000).contains(&visible.len())
            && (visible.len() != total || visible.iter().copied().ne(0..total))
        {
            scopes.push((
                "visible".into(),
                format!("按当前显示顺序 · {} 行", visible.len()),
            ));
            Some(visible.to_vec())
        } else {
            None
        };
        let mut choices = vec![(String::new(), "选择图形".into())];
        choices.extend(views::chart_kinds().map(|(k, t)| (k.into(), t.into())));
        let chart = Item::pick("kind", "图表类型", "", choices).required();
        let range = Item::pick(
            "range",
            "使用哪些记录",
            if marked.is_empty() { "full" } else { "marks" },
            scopes,
        )
        .hint("保留原运行编号和原始行号。可见范围最多 1 万行，整表解压后最多 32 MiB。");
        let origin = self.graph.draft.workflow_id.clone();
        let form = Form::new(
            "用结果表制图",
            vec![
                Item::note("输入表", format!("{title} · {id}")),
                chart,
                range,
            ],
        )
        .detail("添加独立分支，接下来可检查列名和权重。确认后回到画布，不会改写原运行。")
        .commit("添加到画布", move |s, values, w, cx| {
            coach::editable(s)?;
            ensure!(
                s.graph.draft.workflow_id == origin
                    && s.promotion_source().is_some_and(|a| a["artifact_id"] == id),
                "结果或工作流已经切换，请重新选择"
            );
            let selection = match field(&values, "range") {
                "marks" => Some(marked.as_slice()),
                "visible" => Some(shown.as_deref().context("此表未提供可见范围")?),
                "full" => None,
                _ => anyhow::bail!("请选择数据范围"),
            };
            let change = s.graph.draft.chart_from_artifact(
                &s.ws,
                &id,
                selection,
                field(&values, "kind"),
                s.graph.insertion_position(),
            )?;
            s.go(Page::Workflow, w, cx);
            s.graph.install_connection(change.draft, &change.mapping);
            s.graph.center(&change.mapping);
            s.notice.done(format!(
                "已接入「{title}」的历史表。请核对映射，Ctrl+Z 可撤销整组。"
            ));
            s.edit_node(w, cx);
            Ok(())
        });
        self.orb_yield_to_figure(w, cx);
        self.show(form, w, cx)
    }
}
