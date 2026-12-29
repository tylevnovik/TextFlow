//! Model-assisted review belongs to the originating run, even when opened
//! later from the review queue. Bulk actions are computed on the worker from
//! the entire archive, independently of the viewport and its search filter.
use super::*;
use anyhow::{Context as _, Result, ensure};
use textflow_core::semantic::classification_column;

mod detail;

/// Legacy results have no withheld_reason column. A zero-shot user may
/// have named a normal category 待确认 without enabling a threshold.
pub(crate) fn classification_pending<'a>(column: &str, cell: impl Fn(&str) -> &'a Value) -> bool {
    if cell(column) != "待确认" {
        return false;
    }
    if let Some(reason) = cell("withheld_reason").as_str() {
        return !reason.is_empty();
    }
    column != "label"
        || !cell("label_scores")
            .as_str()
            .and_then(|s| serde_json::from_str::<Vec<(String, f32)>>(s).ok())
            .is_some_and(|pairs| pairs.iter().any(|(label, _)| label == "待确认"))
}

fn probability(values: &Value, key: &str) -> Result<f32> {
    let x = field(values, key)
        .trim()
        .parse::<f32>()
        .context("请输入 0 至 1 之间的小数")?;
    ensure!((0.0..=1.0).contains(&x), "得分和分差均须在 0 至 1 之间");
    Ok(x)
}

fn score_field(key: &str, label: &str, initial: f32, help: &str) -> Item {
    Item::line(key, label, initial.to_string())
        .number(Some(&json!({"min":0,"max":1,"step":0.01})), &json!(initial))
        .hint(help)
        .required()
}

fn preview_summary(summary: &Value, selection: &str) -> Vec<Item> {
    let examples = rows(&summary["examples"])
        .iter()
        .filter_map(Value::as_str)
        .map(|s| clip(s, 20))
        .collect::<Vec<_>>();
    let n = summary["selected"].as_u64().unwrap_or_default();
    let known = summary["queued"].as_u64().unwrap_or_default();
    let mut items = vec![Item::note(
        "整张原表",
        format!(
            "共 {} 篇，原有 {} 篇待确认。本次选中 {n} 篇，其中已送审 {known} 篇，将新增 {} 条任务。",
            summary["count"],
            summary["pending"],
            n.saturating_sub(known)
        ),
    )];
    if selection == "preview" {
        let labels = summary["distribution"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(label, n)| format!("{label} {n}"))
            .collect::<Vec<_>>()
            .join("　");
        items.push(Item::note("试算分布",format!(
            "最高分低于 {} 或前两名分差低于 {} 时送审。\n{labels}\n与原表相比，{} 篇的待确认状态会变化。",
            summary["min_confidence"].as_f64().unwrap_or_default() as f32,summary["min_margin"].as_f64().unwrap_or_default() as f32,summary["changed"])));
    }
    if !examples.is_empty() {
        items.push(Item::note("选中文档示例", examples.join("、")));
    }
    items
}

impl Studio {
    /// A new classifier may be the fourteenth table in a starter workflow.
    /// Use the selected producer, not the first matching operator by name.
    pub(crate) fn focus_classifier_output(&mut self) {
        if self.page != Page::Workflow {
            return;
        }
        let Some(pr) = self.project() else { return };
        let Some(run) = pr.latest() else { return };
        if let Some(key) = rows(&run["artifacts"]).iter().find_map(|a| {
            let key = field(a, "result_key");
            (a["kind"] == "table"
                && a["node_id"] == self.graph.selected
                && classification_column(result_base(key)).is_some()
                && pr.result_counts.get(key).is_some_and(|&n| n > 0))
            .then(|| key.to_owned())
        }) {
            self.analysis.key = key;
        }
    }

    pub(crate) fn is_classification(&self) -> bool {
        self.page == Page::Results
            && self.analysis.quick.is_none()
            && self.analysis.comparison.is_none()
            && classification_column(result_base(&self.analysis.key)).is_some()
    }
    pub(crate) fn classification_selected(&self) -> bool {
        self.is_classification()
            || self.page == Page::Reviews
                && self.grid.items.selected.is_some_and(|i| {
                    self.cell(i, "review_type")
                        .as_str()
                        .is_some_and(|kind| classification_column(kind).is_some())
                })
    }

    fn classification_ref(&self) -> Option<Value> {
        if self.page == Page::Reviews {
            return Some(self.selected()?["target_ref"].clone());
        }
        let run = self.project()?.latest()?;
        let doc = self.grid.items.selected.map(|i| self.cell(i, "doc_id"));
        Some(json!({"run_id":run["run_id"],"result_key":self.analysis.key,"doc_id":doc}))
    }

    pub(crate) fn show_classification(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.classification_request(false, w, cx);
    }
    pub(crate) fn submit_classification(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.classification_request(true, w, cx);
    }
    fn classification_request(&mut self, review: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self
            .classification_ref()
            .filter(|t| t["doc_id"].is_string())
        else {
            self.notice
                .attention("请在立场、情感或分类结果表中选中一条记录");
            cx.notify();
            return;
        };
        self.send(
            Op::ListReviewTasks,
            json!({"classification_view":"detail","target_ref":target,"review_requested":review}),
            w,
            cx,
        );
    }

    fn review_params(&mut self, selection: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.classification_ref() else {
            return;
        };
        let request =
            json!({"classification_view":"preview","selection":selection,"target_ref":target});
        if selection == "pending" {
            self.send(Op::ListReviewTasks, request, w, cx);
            return;
        }
        let sample = selection == "sample";
        let current = |key: &str| self.cell(0, key).as_f64().unwrap_or_default() as f32;
        let fields = if sample {
            vec![
                score_field(
                    "min_confidence",
                    "最低模型得分",
                    0.8,
                    "只抽查尚未被模型标为待确认的高分记录。",
                ),
                Item::line("sample_size", "最多抽查篇数", "5")
                    .number(Some(&json!({"min":1,"max":1000,"step":1})), &json!(5))
                    .required(),
            ]
        } else {
            vec![
                score_field(
                    "min_confidence",
                    "最低置信度",
                    current("min_confidence"),
                    "模型最高分低于此值时标为待确认。",
                ),
                score_field(
                    "min_margin",
                    "前两名最低分差",
                    current("min_margin"),
                    "前两名得分接近也值得检查，例如 0.02。设为 0 则不筛选。",
                ),
            ]
        };
        self.show(
            Form::new(if sample { "高分抽查" } else { "试阈值" }, fields)
                .detail(if sample {
                    "高分也可能无关或误判。按文档编号指纹固定抽样，重复送审不会新增已有任务。"
                } else {
                    "直接复用本次运行的整表分数，无需重新推理。试算不改节点和原表。"
                })
                .commit("预览名单", move |s, v, w, cx| {
                    let mut request = request.clone();
                    request["min_confidence"] = json!(probability(&v, "min_confidence")?);
                    if sample {
                        let n = field(&v, "sample_size")
                            .trim()
                            .parse::<usize>()
                            .context("篇数请填整数")?;
                        ensure!((1..=1000).contains(&n), "请填写 1 至 1000 篇");
                        request["sample_size"] = json!(n);
                    } else {
                        request["min_margin"] = json!(probability(&v, "min_margin")?);
                    }
                    s.send(Op::ListReviewTasks, request, w, cx);
                    Ok(())
                }),
            w,
            cx,
        );
    }

    pub(crate) fn review_reply(&mut self, data: Value, w: &mut Window, cx: &mut Context<Self>) {
        if data["classification_view"] == "detail" {
            self.classification_detail(std::sync::Arc::new(data), 0, w, cx);
            return;
        }
        let summary = &data["summary"];
        let mut request = data["request"].clone();
        let selection = field(&request, "selection");
        let name = match selection {
            "sample" => "高分抽查",
            "preview" => "阈值预览",
            _ => "送审全部待确认",
        };
        let mut form = Form::new(name, preview_summary(summary, selection))
            .detail("依据归档整表，包含尚未加载的行，不受当前搜索影响。原预测与人工核定分开保存。");
        if summary["selected"].as_u64().unwrap_or_default() > 0 {
            request["review_type"] =
                json!(result_base(field(&request["target_ref"], "result_key")));
            form = form.commit("加入复核队列", move |s, _, w, cx| {
                s.send(Op::CreateReviewTask, json!({"task":request}), w, cx);
                Ok(())
            });
        }
        self.show(form, w, cx);
    }

    pub(crate) fn review_queue_reply(&mut self, v: &Value, w: &mut Window, cx: &mut Context<Self>) {
        self.history.open_only = false;
        self.go(Page::Reviews, w, cx);
        if let Some(slot) = self
            .grid
            .items
            .visible
            .iter()
            .position(|&i| self.cell(i, "review_id") == &v["review_id"])
        {
            self.grid.items.select_at(slot);
            self.grid
                .scroll
                .scroll_to_item(slot, ScrollStrategy::Nearest);
        }
        self.notice.done(format!(
            "新增 {} 条，已有 {} 条。双击查看原文并核定。",
            v["added"], v["duplicates"]
        ));
    }

    pub(super) fn classification_bar(&self, subset: bool, p: Palette, cx: &Context<Self>) -> Div {
        let mut pending = "送审待确认".to_owned();
        if !subset
            && self.record_count() <= 1000
            && let Some(column) = classification_column(result_base(&self.analysis.key))
        {
            let n = (0..self.record_count())
                .filter(|&i| classification_pending(column, |key| self.cell(i, key)))
                .count();
            pending = format!("送审待确认 {n}");
        }
        let queued = self.project().and_then(|pr| {
            let run = pr.latest()?;
            (pr.review_tasks.len() <= 10_000).then(|| {
                pr.review_tasks
                    .iter()
                    .filter(|q| {
                        let t = &q["target_ref"];
                        q["review_type"] == result_base(&self.analysis.key)
                            && t["run_id"] == run["run_id"]
                            && t["result_key"] == self.analysis.key
                    })
                    .count()
            })
        });
        row()
            .gap(px(if self.panel_width > 720. { 15. } else { 9. }))
            .flex_shrink_0()
            .child(
                link("review-model-source", "原文与分窗", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.show_classification(w, cx))),
            )
            .child(overview::tutorial::probe(
                "review-model-filter",
                link(
                    "review-model-filter",
                    if self.grid.pending_only {
                        "显示全部"
                    } else {
                        "只看待确认"
                    },
                    p,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.grid.pending_only = !s.grid.pending_only;
                    s.rebuild_grid(cx);
                    cx.notify();
                })),
            ))
            .child(overview::tutorial::probe(
                "review-model-pending",
                link("review-model-pending", pending, p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.review_params("pending", w, cx))),
            ))
            .child(
                link("review-model-threshold", "试阈值", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.review_params("preview", w, cx))),
            )
            .child(
                link("review-model-sample", "高分抽查", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.review_params("sample", w, cx))),
            )
            .child(overview::tutorial::probe(
                "review-model-export",
                link("review-model-export", "导出复核", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        if let Some(t) = s.classification_ref() {
                            s.send(
                                Op::ExportProject,
                                json!({"human_review":true,"target_ref":t}),
                                w,
                                cx,
                            )
                        }
                    })),
            ))
            .when(self.panel_width > 560., |d| {
                d.when_some(queued, |d, n| d.child(tiny(format!("已送审 {n}"), p)))
            })
            .when(self.panel_width > 845., |d| {
                d.child(gap())
                    .child(tiny("高分也可能误判 · Ctrl+E 核对原文", p))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{classification_pending, preview_summary, probability};
    use serde_json::json;
    #[test]
    fn pending_filter_uses_the_decision_instead_of_title_or_candidate_text() {
        let mut row = json!({"title":"待确认", "label":"教育"});
        assert!(!classification_pending("label", |key| &row[key]));
        row["label"] = json!("待确认");
        assert!(classification_pending("label", |key| &row[key]));
        row["label_scores"] = json!(r#"[["待确认",0.8],["教育",0.2]]"#);
        assert!(!classification_pending("label", |key| &row[key]));
        row["withheld_reason"] = json!("");
        assert!(!classification_pending("label", |key| &row[key]));
    }
    #[test]
    fn threshold_preview_and_validation_are_explicit() {
        let fields = preview_summary(
            &json!({"count":12,"pending":8,"selected":8,"queued":8,
            "changed":0,"distribution":{"反对":1,"待确认":8},"examples":["E"],"min_confidence":0.8,"min_margin":0}),
            "preview",
        );
        assert!(fields[0].value.contains("新增 0 条"));
        assert!(fields[1].value.contains("反对 1"));
        assert_eq!(fields[2].value, "E");
        assert!(probability(&json!({"v":"NaN"}), "v").is_err());
        assert!(probability(&json!({"v":"1.4"}), "v").is_err());
    }
}
