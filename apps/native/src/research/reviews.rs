use super::*;
use anyhow::ensure;
use dictionary::{dictionary_label, needs_target};
use shell::Confirm;

const TYPES: [&str; 5] = [
    "keyword_merge",
    "dictionary_patch",
    "institution_merge",
    "cluster_rename",
    "document_patch",
];
const DOCUMENT_FIELDS: [&str; 7] = [
    "title",
    "raw_text",
    "author",
    "source",
    "institution",
    "keyword_field",
    "category_or_tag",
];

fn proposal(kind: &str, mut v: Value) -> anyhow::Result<Value> {
    match kind {
        "keyword_merge" => {
            ensure!(
                v["source_term"] != v["target_term"],
                "合并前后的关键词需不同"
            );
            v["dictionary_kind"] = json!("standard_terms");
        }
        "dictionary_patch" => {
            let dict = field(&v, "dictionary_kind");
            if needs_target(dict) {
                ensure!(
                    !field(&v, "target_term").trim().is_empty(),
                    "此词表需要填写目标词"
                )
            }
        }
        "cluster_rename" => {}
        "institution_merge" => {
            let names = field(&v, "source_values")
                .lines()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .collect::<Vec<_>>();
            ensure!(!names.is_empty(), "至少填写一个机构原名");
            v["source_values"] = json!(names);
        }
        "document_patch" => {
            let key = field(&v, "field");
            ensure!(DOCUMENT_FIELDS.contains(&key), "请选择文档字段");
            v = json!({"doc_id":v["doc_id"],"document_patch":{(key):v["replacement"]}})
        }
        _ => anyhow::bail!("不支持此复核类型"),
    }
    Ok(v)
}
fn change_summary(kind: &str, patch: &Value) -> String {
    match kind {
        "semantic_stance" | "semantic_sentiment" | "semantic_zero_shot" => format!(
            "{} · 模型首选 {} {:.4} · 分差 {:.4} · {}",
            field(patch, "doc_id"),
            field(patch, "model_label"),
            patch["model_score"].as_f64().unwrap_or_default(),
            patch["score_margin"].as_f64().unwrap_or_default(),
            field(patch, "claim")
        ),
        "dictionary_patch"
            if field(patch, "target_term").is_empty() && patch.get("source_term").is_some() =>
        {
            format!(
                "在{}中添加「{}」",
                dictionary_label(field(patch, "dictionary_kind")),
                field(patch, "source_term")
            )
        }
        "keyword_merge" | "dictionary_patch" if patch.get("source_term").is_some() => format!(
            "{}    {}  →  {}",
            dictionary_label(field(patch, "dictionary_kind")),
            field(patch, "source_term"),
            field(patch, "target_term")
        ),
        "cluster_rename" => format!(
            "分组 {}  →  {}",
            string(&patch["cluster_id"]),
            field(patch, "label")
        ),
        "document_patch" => format!(
            "文档 {}\n{}",
            field(patch, "doc_id"),
            pretty(&patch["document_patch"])
        ),
        "institution_merge" => format!(
            "{}  →  {}",
            display(&patch["source_values"]),
            field(patch, "canonical_institution")
        ),
        _ => pretty(patch),
    }
}

impl Studio {
    pub fn new_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_classification() {
            self.submit_classification(w, cx);
            return;
        }
        let from_result = self.page == Page::Results;
        let result = if from_result {
            self.selected().as_deref().cloned().unwrap_or_default()
        } else {
            Value::Null
        };
        let initial = if result.get("institution").is_some() {
            "institution_merge"
        } else if result.get("cluster_id").is_some() {
            "cluster_rename"
        } else if result.get("source_term").is_some() {
            "dictionary_patch"
        } else {
            "keyword_merge"
        };
        let options = TYPES
            .iter()
            .map(|k| (k.to_string(), review_label(k).to_owned()))
            .collect();
        self.show(
            Form::new(
                "新建复核",
                vec![
                    Item::pick("kind", "修订类型", initial, options),
                    Item::line("reason", "修订依据（可选）", "").multi(82.),
                ],
            )
            .detail("先记录修改建议，复核通过后再写回。要核定立场、情感或分类，请在对应结果表选中一行后提交复核。")
            .with_role(forms::FormRole::Review)
            .commit("填写建议", move |s, v, w, cx| {
                s.propose_review(field(&v, "kind"), field(&v, "reason"), &result, w, cx);
                Ok(())
            }),
            w,
            cx,
        )
    }
    fn propose_review(
        &mut self,
        kind: &str,
        reason: &str,
        row: &Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = Vec::new();
        let term = ["keyword", "term", "term_a", "source_term"]
            .iter()
            .find_map(|k| row[k].as_str())
            .unwrap_or("");
        match kind {
            "keyword_merge" | "dictionary_patch" => {
                if kind == "dictionary_patch" {
                    let choices = model::DICTIONARIES
                        .iter()
                        .filter(|k| **k != "regex_rules")
                        .map(|k| (k.to_string(), dictionary_label(k).to_owned()))
                        .collect();
                    items.push(Item::pick(
                        "dictionary_kind",
                        "词表类型",
                        "custom_lexicon",
                        choices,
                    ));
                }
                items.push(Item::line("source_term", "原词", term).required());
                let target = Item::line("target_term", "目标词", "");
                items.push(if kind == "keyword_merge" {
                    target.required().hint("通过后添加到项目的标准词表。")
                } else {
                    target.hint("同义词、近义词和标准词需填写。停用词等可留空。")
                });
            }
            "cluster_rename" => {
                items.push(
                    Item::line("cluster_id", "分组编号", string(&row["cluster_id"])).required(),
                );
                items.push(Item::line("label", "新名称", field(row, "topic_label")).required());
            }
            "institution_merge" => {
                items.push(
                    Item::line("source_values", "机构原名", field(row, "institution"))
                        .multi(102.)
                        .required()
                        .hint("每行填写一个完整名称，将更新所有精确匹配的文档。"),
                );
                items.push(Item::line("canonical_institution", "统一名称", "").required());
            }
            _ => {
                items.push(
                    Item::line("doc_id", "文档编号", field(row, "doc_id"))
                        .required()
                        .hint("可从语料库的全部字段中复制。"),
                );
                items.push(Item::pick(
                    "field",
                    "更改字段",
                    "title",
                    DOCUMENT_FIELDS
                        .iter()
                        .map(|k| (k.to_string(), results::column_name(k).into()))
                        .collect(),
                ));
                items.push(
                    Item::line("replacement", "修订内容", field(row, "title"))
                        .required()
                        .multi(95.),
                );
            }
        }
        let reference = if self.page == Page::Results {
            json!({"run_id":self.project().and_then(Project::latest).map(|r|&r["run_id"]),"result_key":self.analysis.key})
        } else {
            json!({})
        };
        let kind = kind.to_owned();
        let reason = reason.to_owned();
        let form = Form::new(review_label(&kind), items);
        let form = if matches!(kind.as_str(), "keyword_merge" | "dictionary_patch") {
            form.with_role(forms::FormRole::ReviewTerms)
        } else {
            form
        };
        self.show(form.commit("加入队列",move|s,v,w,cx|{
            let patch=proposal(&kind,v)?;
            if kind=="document_patch"{ensure!(s.ws.corpus.iter().any(|r|r["doc_id"]==patch["doc_id"]),"找不到这篇文档")}
            if kind=="institution_merge"{ensure!(s.ws.corpus.iter().any(|r|rows(&patch["source_values"]).contains(&r["institution"])),"当前语料没有精确匹配的机构")}
            let title=if kind=="dictionary_patch"{format!("{} · {}",dictionary_label(field(&patch,"dictionary_kind")),field(&patch,"source_term"))}else{String::new()};
            s.send(Op::CreateReviewTask,json!({"task":{"title":title,"review_type":kind,"description":reason,"payload":patch,"target_ref":reference}}),w,cx);
            Ok(())
        }),w,cx)
    }
    pub fn resolve(&mut self, accept: bool, w: &mut Window, cx: &mut Context<Self>) {
        if accept && self.classification_selected() {
            self.show_classification(w, cx);
            return;
        }
        let active = self.selected();
        let Some(r) = active.as_deref().filter(|t| t["status"] == "open") else {
            return;
        };
        let label = if accept { "应用修改" } else { "不采纳" };
        let proposal = change_summary(field(r, "review_type"), &r["payload"]);
        let detail = if accept {
            format!(
                "{}\n将写回项目。语料和词表的修改需重新运行后才会反映到分析结果。",
                clip(&proposal, 175)
            )
        } else {
            "关闭此任务并记录决定，项目中的文档、词表和结果将保持原样。".to_owned()
        };
        self.ask(Question::new(if accept{"确认应用修改？"}else{"确认不采纳？"},detail,label),
            Confirm::Submit(Op::ResolveReviewTask,json!({"review_id":r["review_id"],"resolution":{"decision":if accept{"resolve"}else{"reject"}}})),w,cx)
    }

    pub(crate) fn review_columns(wide: bool) -> grid::Columns {
        let mut cols = grid::columns(&[
            ("title", "建议", 39.),
            ("review_type", "类型", 17.),
            ("status", "状态", 14.),
            ("updated_at", "更新时间", 24.),
        ]);
        if wide {
            cols.insert(2, ("description".into(), "修订依据".into(), 22.))
        }
        cols
    }

    pub fn reviews(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(pr) = self.project() else {
            return div();
        };
        if pr.review_tasks.is_empty() {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .child(div().child(blank(
                    Icon::ClipboardCheck,
                    "没有待复核的建议",
                    "复核队列保存修改建议、处理决定和写回记录。",
                    p,
                )))
                .child(
                    self.orb_region(
                        button(
                            "review-results",
                            Icon::ChartColumn,
                            "查看分析结果",
                            false,
                            cx,
                        )
                        .relative()
                        .on_click(cx.listener(|s, _, w, cx| s.go(Page::Results, w, cx))),
                        "reviews-start",
                    ),
                );
        }
        let wide = self.panel_width > 806.;
        let toolbar = row()
            .gap(px(11.))
            .flex_shrink_0()
            .child(self.search_row(p))
            .child(badge(format!("{} 项待复核", self.open_reviews()), teal(p)))
            .child(
                link(
                    "open-only",
                    if self.history.open_only {
                        "显示全部"
                    } else {
                        "只看待复核"
                    },
                    p,
                )
                .guided(self, p)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.history.open_only = !s.history.open_only;
                    s.rebuild_grid(cx);
                    cx.notify()
                })),
            )
            .child(
                mini("show-review", Icon::Info, "完整记录", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.activate_row(w, cx))),
            );
        let mut body = col()
            .flex_1()
            .min_h_0()
            .p(px(if wide { 19. } else { 13. }))
            .gap(px(13.))
            .child(self.orb_region(toolbar.relative(), "reviews-filter"));
        let cols = Self::review_columns(wide);
        body = body.child(self.grid_view(cols, p, cx));
        if let Some(r) = self.selected().as_deref() {
            let open = r["status"] == "open";
            let classification = self.classification_selected();
            let rejected = r["resolution"]["decision"] == "reject";
            body = body.child(
                paper(p)
                    .bg(rgb(wash(p)))
                    .flex_shrink_0()
                    .p(px(13.))
                    .gap(px(8.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(tag_icon(Icon::ClipboardCheck, teal(p), 29.))
                            .child(
                                bold(
                                    clip(field(r, "title"), if wide { 29 } else { 13 }),
                                    14.,
                                    ink(p),
                                )
                                .truncate(),
                            )
                            .child(gap())
                            .when(classification, |d| {
                                d.child(
                                    button(
                                        "review-classification",
                                        Icon::BookOpen,
                                        if open {
                                            "查看原文并核定"
                                        } else {
                                            "核定记录与更正"
                                        },
                                        true,
                                        cx,
                                    )
                                    .guided(self, p)
                                    .on_click(
                                        cx.listener(|s, _, w, cx| s.show_classification(w, cx)),
                                    ),
                                )
                            })
                            .when(open && !classification, |d| {
                                d.child(
                                    button("reject-review", Icon::X, "不采纳", false, cx)
                                        .guided(self, p)
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.resolve(false, w, cx)),
                                        ),
                                )
                                .child(
                                    button("accept-review", Icon::Check, "应用修改", true, cx)
                                        .guided(self, p)
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.resolve(true, w, cx)),
                                        ),
                                )
                            })
                            .when(!open && !classification, |d| {
                                d.child(badge(
                                    if rejected { "未采纳" } else { "已应用" },
                                    if rejected { muted(p) } else { teal(p) },
                                ))
                            }),
                    )
                    .child(
                        text(
                            if classification && !open {
                                format!(
                                    "模型首选 {} · 人工核定 {} · {}",
                                    field(&r["payload"], "model_label"),
                                    field(&r["resolution"], "human_label"),
                                    clip(field(&r["resolution"], "reason"), 80)
                                )
                            } else {
                                change_summary(field(r, "review_type"), &r["payload"])
                                    .replace('\n', " ")
                            },
                            13.,
                            ink(p),
                        )
                        .truncate(),
                    )
                    .when(!field(r, "description").is_empty(), |d| {
                        d.child(tiny(field(r, "description").to_owned(), p))
                    })
                    .map(|d| self.orb_region(d.relative(), "reviews-detail")),
            );
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::proposal;
    use serde_json::json;
    #[test]
    fn explicit_patch_fields_only() {
        assert!(proposal("document_patch", json!({"field":"doc_id"})).is_err());
        let update = proposal(
            "document_patch",
            json!({"doc_id":"d","field":"title","replacement":"校正"}),
        )
        .unwrap();
        assert_eq!(
            update,
            json!({"doc_id":"d","document_patch":{"title":"校正"}})
        );
        assert!(
            proposal(
                "dictionary_patch",
                json!({"dictionary_kind":"standard_terms","target_term":""})
            )
            .is_err()
        );
        let p = proposal(
            "institution_merge",
            json!({"source_values":"华南大学\n华南大学, 第一学院"}),
        )
        .unwrap();
        assert_eq!(p["source_values"][1], "华南大学, 第一学院");
    }
}
