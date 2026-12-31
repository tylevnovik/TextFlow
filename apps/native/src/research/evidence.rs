//! The grid keeps the unsorted source record. Both the result page and an
//! archived port use the same worker and the same confirmation form.
use super::*;
mod forward;
mod versions;
use textflow_core::result_base;

// A trace can cross historical runs. Use its actual table ordinal, not the
// current canvas label or the latest project's result title.
fn trace_name(key: &str) -> String {
    let base = result_base(key);
    let title = results::result_name(base);
    if key != base
        && let Some((_, ordinal)) = key.rsplit_once("__")
    {
        format!("{title} · 第 {ordinal} 份")
    } else {
        title.to_owned()
    }
}

fn document_scope(key: &str) -> bool {
    matches!(
        result_base(key),
        "clustering_result" | "document_topic_table" | "term_document_table"
    )
}
fn describe_record(row: &Value) -> String {
    row.as_object()
        .map(|o| {
            o.iter()
                .map(|(name, cell)| format!("{name}  {}", string(cell)))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|| string(row))
}
fn detail(row: &Value, full: bool) -> String {
    let mut text = Vec::new();
    for k in [
        "doc_id",
        "scope_reason",
        "retained_doc_id",
        "retained_input_order",
        "retained_input",
        "removed_input_order",
        "removed_input",
        "criterion",
        "field",
        "title",
        "year",
        "source",
        "target",
        "keyword_source",
        "hit_fields",
        "contribution",
        "kept_tokens",
        "exclusion",
        "alignment",
        "token_ranges",
        "context",
    ] {
        if let Some(v) = row
            .get(k)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
        {
            let label = match k {
                "kept_tokens" => "保留词数",
                "target" => "回查对象",
                "contribution" => "次数",
                "context" => "首处语境",
                "keyword_source" => "首处来源字段",
                "hit_fields" => "各处来源字段",
                "alignment" => "定位方式",
                "token_ranges" => "词序区间",
                "exclusion" => "排除原因",
                _ => results::column_name(k),
            };
            text.push(format!(
                "{label}  {}",
                clip(&string(v), if full { 4096 } else { 160 })
            ));
        }
    }
    let raw = field(row, "raw_text");
    if !raw.is_empty() {
        text.push(format!(
            "原文  {}",
            if full { raw.to_owned() } else { clip(raw, 155) }
        ));
    } else if let Some(record) = row["record"].as_str() {
        let record = serde_json::from_str::<Value>(record)
            .map(|v| describe_record(&v))
            .unwrap_or_else(|_| record.to_owned());
        text.push(if full { record } else { clip(&record, 340) });
    } else if text.is_empty() || row.get("source_table").is_none() {
        let record = describe_record(row);
        text.push(if full { record } else { clip(&record, 340) });
    }
    text.join("\n")
}
impl Studio {
    pub(super) fn trace_origin(&self) -> Option<(&Value, &Value)> {
        let pr = self.project()?;
        match self.page {
            Page::Results
                if self.analysis.quick.is_none()
                    && self.analysis.comparison.is_none()
                    && self.analysis.evidence.is_none() =>
            {
                let run = pr.latest()?;
                let a = rows(&run["artifacts"])
                    .iter()
                    .find(|a| a["kind"] == "table" && a["result_key"] == self.analysis.key)?;
                Some((run, a))
            }
            Page::History if self.history.tab == 4 => {
                let r = pr.run_history.get(self.history.index)?;
                let a = rows(&r["artifacts"]).iter().find(|a| {
                    a["kind"] == "table" && a["artifact_id"] == self.history.artifact_id
                })?;
                Some((r, a))
            }
            _ => None,
        }
    }
    pub(crate) fn trace_button(&self, p: Palette, cx: &Context<Self>) -> impl IntoElement + use<> {
        overview::tutorial::probe(
            "trace-record",
            mini(
                "trace-record",
                Icon::Route,
                if self.page == Page::Corpus {
                    "查看文档去向  Ctrl+Shift+E"
                } else {
                    "追溯来源与固定选集  Ctrl+Shift+E"
                },
                p,
            )
            .guided(self, p)
            .on_click(cx.listener(|s, _, w, cx| s.request_trace(w, cx))),
        )
    }
    pub(crate) fn can_trace(&self) -> bool {
        self.can_trace_document()
            || self.trace_origin().is_some_and(|(_, a)| {
                self.grid.items.selected.is_some() || document_scope(field(a, "result_key"))
            })
    }
    pub(crate) fn request_trace(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.can_trace_document() {
            self.choose_document_run(w, cx);
            return;
        }
        let Some((run, a)) = self.trace_origin() else {
            return;
        };
        let index = self.grid.items.selected;
        let key = field(a, "result_key");
        if index.is_none() && !document_scope(key) {
            self.notice.attention("请先选择一条记录");
            cx.notify();
            return;
        }
        let mut p = json!({"run_id":run["run_id"],"artifact_id":a["artifact_id"],"result_key":key,"index":index,"mode":if index.is_some(){"evidence"}else{"losses"}});
        if self.page == Page::Results {
            let marked = self.analysis.marked_rows();
            if !marked.is_empty() {
                p["indices"] = json!(marked);
                p["mode"] = "selected".into();
            }
        }
        self.orb_yield_to_figure(w, cx);
        self.send(Op::TraceEvidence, p, w, cx);
    }
    fn open_related(&mut self, v: &Value, query: &Value, w: &mut Window, cx: &mut Context<Self>) {
        let target = field(query, "target_key");
        if self.page != Page::Results
            || self.analysis.key != query["result_key"]
            || !self.project().and_then(Project::latest).is_some_and(|r| {
                r["run_id"] == query["run_id"]
                    && rows(&r["artifacts"]).iter().any(|a| {
                        a["artifact_id"] == query["target_artifact"] && a["result_key"] == target
                    })
            })
        {
            self.notice.attention("运行或结果已切换，未更改原选集");
            return;
        }
        let ids = rows(&v["indices"])
            .iter()
            .filter_map(|val| val.as_u64().map(|n| n as usize))
            .collect::<std::collections::BTreeSet<_>>();
        let basis = rows(&v["common"])
            .iter()
            .filter_map(Value::as_str)
            .map(|k| self.result_title(k))
            .collect::<Vec<_>>()
            .join("、");
        if ids.is_empty() {
            self.notice.attention(format!(
                "所选记录在「{}」没有共用的「{basis}」来源行",
                self.result_title(target)
            ));
            cx.notify();
            return;
        }
        let msg = format!(
            "按「{basis}」中的同一来源行，高亮 {} / {} 项",
            ids.len(),
            v["total"]
        );
        self.choose_result(target.to_owned(), w, cx);
        if !self.showing_chart() {
            self.toggle_chart()
        }
        self.analysis.brush = results::charts::Brush::from_indices(ids);
        self.notice.done(msg);
        cx.notify();
    }
    pub(crate) fn trace_detail(&mut self, mut v: Value, w: &mut Window, cx: &mut Context<Self>) {
        if v["project_id"] != self.pid() {
            return;
        }
        let query = v["query"].take();
        let key = field(&query, "result_key");
        let mode = field(&query, "mode");
        if mode == "versions" {
            if let Err(err) = self.document_versions(v, query, w, cx) {
                self.notice.attention(format!("无法显示处理对照 · {err:#}"));
            }
            return;
        }
        if mode == "downstream" {
            self.document_results(v, query, w, cx);
            return;
        }
        if mode == "related" {
            self.open_related(&v, &query, w, cx);
            return;
        }
        let title = match mode {
            "losses" => "未进入结果的文档",
            "selected" => "本表选集",
            "upstream" => "直接上游选集",
            "vertex_rows" => "两端的顶点属性",
            "scale_scope" => "组内有效记录与原文",
            _ => "记录来源与原文",
        };
        let total = v["row_count"].as_u64().unwrap_or_default() as usize;
        let offset = v["offset"].as_u64().unwrap_or_default() as usize;
        let items = rows(&v["rows"]);
        let end = offset + items.len();
        let mut fields = vec![Item::note(
            "原运行",
            format!(
                "{} · {} · {}",
                field(&query, "run_id"),
                trace_name(key),
                field(&query, "artifact_id")
            ),
        )];
        let mut summary = format!("共 {total} 条");
        for (k, label) in [("documents", "篇可核对的文档"), ("occurrences", "次贡献")] {
            if let Some(n) = v[k].as_u64().filter(|n| *n > 0) {
                summary.push_str(&format!(" · {n} {label}"));
            }
        }
        if total > 0 {
            summary.push_str(&format!(
                "\n当前显示第 {} 至 {end} 条。固定会保存全部 {total} 条，压缩后约 {:.1} KiB。",
                offset + 1,
                v["snapshot_bytes"].as_u64().unwrap_or_default() as f64 / 1024.
            ));
        }
        fields.push(Item::note("范围", summary));
        let mut actions: Vec<(String, String)> = vec![("close".into(), "查看完毕".into())];
        if end < total {
            actions.push(("next".into(), "查看下一页".into()));
        }
        if offset > 0 {
            actions.push(("back".into(), "查看上一页".into()));
        }
        if total > 0 {
            actions.push(("pin".into(), format!("将这 {total} 条固定到项目")));
        }
        if matches!(result_base(key), "filtered_documents" | "text_documents")
            && rows(&query["indices"]).len() == 1
        {
            actions.push(("versions".into(), "对照这篇文档的处理前后".into()));
        }
        if mode != "losses" {
            if mode != "evidence" {
                actions.push((
                    "evidence".into(),
                    if mode == "scale_scope" {
                        "返回原值的贡献记录和原文"
                    } else {
                        "查看贡献记录和原文"
                    }
                    .into(),
                ));
            }
            if mode == "evidence" {
                let mut added = std::collections::HashSet::new();
                for step in rows(&v["steps"]) {
                    let id = field(step, "artifact_id");
                    let column = field(step, "scale_field");
                    if !column.is_empty() && added.insert(id) {
                        actions.push((
                            format!("scope-{id}"),
                            format!(
                                "查看「{column}」的组内有效记录 · {}",
                                trace_name(field(step, "key"))
                            ),
                        ));
                    }
                }
            }
            if mode != "selected" {
                actions.push(("selected".into(), "预览本表选集".into()));
            }
            if v["has_vertices"] == true {
                if mode != "vertex_rows" {
                    actions.push(("vertex_rows".into(), "查看两端的顶点属性".into()));
                }
                if mode != "upstream" {
                    actions.push(("upstream".into(), "只查看原网络的边".into()));
                }
            } else if mode != "upstream" && v["has_origins"] == true && v["single_input"] == true {
                actions.push(("upstream".into(), "预览对应的上游行".into()));
            }
            if self.page == Page::Results && self.analysis.key == key {
                for target in self
                    .result_choices()
                    .into_iter()
                    .filter(|&k| k != key && results::charts::mapped(k))
                {
                    actions.push((
                        format!("related-{target}"),
                        format!("在「{}」高亮共同来源", self.result_title(target)),
                    ));
                }
                if !self.analysis.marked_rows().is_empty() {
                    actions.push(("unmark".into(), "清空图中选集".into()));
                }
            }
            if document_scope(key) {
                actions.push(("losses".into(), "查看未进入结果的文档".into()));
            }
        }
        let mut documents = vec![];
        if matches!(mode, "evidence" | "losses" | "scale_scope") {
            for (i, r) in items.iter().enumerate() {
                let id = field(r, "doc_id");
                let run = field(r, "run_id");
                if !id.is_empty()
                    && !run.is_empty()
                    && r.get("raw_text").is_some()
                    && !documents
                        .iter()
                        .any(|p: &Value| p["doc_id"] == id && p["run_id"] == run)
                {
                    actions.push((
                        format!("doc-{}", documents.len()),
                        format!("第 {} 条文档还参与了哪些结果", offset + i + 1),
                    ));
                    documents.push(json!({"mode":"downstream","doc_id":id,"run_id":run}));
                }
            }
        }
        for (i, _) in items.iter().enumerate() {
            actions.push((
                format!("read-{}", offset + i),
                format!("展开第 {} 条", offset + i + 1),
            ));
        }
        fields.push(Item::pick("action", "下一步", "close", actions).hint(
            "固定的记录会出现在「数据表输入」中。固定证据会保留其中的原文，分享项目时请核对。",
        ));
        let stages = rows(&v["steps"])
            .iter()
            .map(|step| {
                let label = trace_name(field(step, "key"));
                let first = rows(&step["examples"])
                    .iter()
                    .map(string)
                    .collect::<Vec<_>>()
                    .join("、");
                let more = if step["selected"].as_u64().unwrap_or_default() > 6 {
                    " 等"
                } else {
                    ""
                };
                [
                    format!("{} · {}", label, field(step, "run_id")),
                    if first.is_empty() {
                        format!("0 / {} 行 · 没有有效记录", step["total"])
                    } else {
                        format!(
                            "{} / {} 行 · 第 {first} 行{more}",
                            step["selected"], step["total"]
                        )
                    },
                ]
            })
            .collect::<Vec<_>>();
        if !stages.is_empty() {
            fields.push(Item::paired_note("按原始行号回查", stages));
        }
        for note in rows(&v["notes"]) {
            fields.push(Item::note("范围提示", string(note)))
        }
        if items.iter().any(|r| r.get("token_ranges").is_some()) {
            fields.push(Item::note("如何读位置","词序区间从 1 开始，包含首尾。语境展示首处匹配，近似定位只能帮助阅读。合并不同词项时，同一篇可能有多条贡献。"));
        }
        for (i, r) in items.iter().enumerate() {
            let label = if r["source_row"].is_number() {
                format!(
                    "第 {} 条 · {} 第 {} 行",
                    offset + i + 1,
                    trace_name(field(r, "source_table")),
                    r["source_row"]
                )
            } else {
                format!("第 {} 条", offset + i + 1)
            };
            fields.push(Item::note(&label, detail(r, items.len() == 1)));
        }
        let sha = v["sha256"].take();
        self.show(
            Form::new(title, fields)
                .detail("使用归档时的数据，筛选和排序不会改变来源编号。")
                .commit("确定", move |s, value, w, cx| {
                    let mut query = query.clone();
                    let action = field(&value, "action");
                    match action {
                        "pin" => {
                            query["sha256"] = sha.clone();
                            s.send(Op::PinEvidence, query, w, cx);
                        }
                        "close" => {}
                        a if a.starts_with("doc-") => {
                            let i = a[4..].parse::<usize>()?;
                            s.send(Op::TraceEvidence, documents[i].clone(), w, cx);
                        }
                        "unmark" => {
                            s.analysis.brush = Default::default();
                            cx.notify();
                        }
                        _ => {
                            match action {
                                a if a.starts_with("scope-") => {
                                    query["mode"] = "scale_scope".into();
                                    query["scope_id"] = a[6..].into();
                                }
                                a if a.starts_with("related-") => {
                                    query["mode"] = "related".into();
                                    query["target_key"] = a[8..].into();
                                }
                                "next" => query["offset"] = end.into(),
                                "back" => query["offset"] = offset.saturating_sub(5).into(),
                                a if a.starts_with("read-") => {
                                    query["offset"] = a[5..].parse::<usize>()?.into();
                                    query["limit"] = 1.into();
                                }
                                _ => query["mode"] = action.into(),
                            }
                            s.send(Op::TraceEvidence, query, w, cx)
                        }
                    }
                    Ok(())
                }),
            w,
            cx,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{detail, document_scope, trace_name};
    use serde_json::json;
    #[test]
    fn summary_and_expanded_record_keep_the_original_scope() {
        let row = json!({"doc_id":"A","target":"term","token_ranges":"[[1,2]]","raw_text":"x".repeat(320),"source_table":"frequency_table"});
        assert!(detail(&row, false).contains("[[1,2]]"));
        assert!(detail(&row, true).contains(&"x".repeat(320)));
        assert_eq!(trace_name("filtered_rows__2"), "筛选数据行 · 第 2 份");
        assert_eq!(
            trace_name("heatmap_plot__3"),
            format!("{} · 第 3 份", trace_name("heatmap_plot"))
        );
        assert!(document_scope("clustering_result__2"));
        assert!(!document_scope("source_rows"));
    }
}
