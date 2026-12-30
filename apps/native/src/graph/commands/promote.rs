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
            || self.analysis.loading.is_some()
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
    pub(crate) fn can_reuse_result(&self) -> bool {
        self.grid.job.is_none() && self.promotion_source().is_some()
    }
    pub(crate) fn reuse_result(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(a) = self.promotion_source() else {
            return;
        };
        let id = field(a, "artifact_id").to_owned();
        let key = &self.analysis.key;
        let title = self.result_title(key);
        let total = a["row_count"].as_u64().unwrap_or_default() as usize;
        let subsets = self
            .result_subsets(key, total as u64)
            .limited(views::HISTORY_ROW_LIMIT);
        let mut scopes = vec![("full".into(), format!("完整归档表 · {total} 行"))];
        subsets.extend(&mut scopes);
        let mut choices = vec![(String::new(), "选择接下来要做的事".into())];
        choices.extend(views::reuse_kinds().map(|(k, t)| (k.into(), t.into())));
        let usage = Item::pick("kind", "怎样复用", "", choices).required();
        let range = Item::pick(
            "range",
            "使用哪些记录",
            if subsets.indices("marked").is_ok() {
                "marked"
            } else {
                "full"
            },
            scopes,
        )
        .hint("可复用原表或最多 1 万行的选集。保留原始行号，整表解压后最多 32 MiB。");
        let origin = self.graph.draft.workflow_id.clone();
        let form = Form::new(
            "复用分析结果",
            vec![
                Item::note("输入表", format!("{title} · {id}")),
                usage,
                range,
            ],
        )
        .detail("制图沿用原表数值。筛词或回选后重新统计，比例会按新范围计算。接下来请核对列名。")
        .commit("添加到画布", move |s, values, w, cx| {
            coach::editable(s)?;
            ensure!(
                s.graph.draft.workflow_id == origin
                    && s.promotion_source().is_some_and(|a| a["artifact_id"] == id),
                "结果或工作流已经切换，请重新选择"
            );
            let selection = match field(&values, "range") {
                "full" => None,
                scope => Some(subsets.indices(scope)?),
            };
            let change = s.graph.draft.branch_from_artifact(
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
                "已接入「{title}」。{}Ctrl+Z 撤销整组。",
                change.guidance
            ));
            s.edit_node(w, cx);
            Ok(())
        });
        self.orb_yield_to_figure(w, cx);
        self.show(form, w, cx)
    }
}
