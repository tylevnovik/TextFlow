//! The document route starts with a deliberate run choice. It never uses
//! the live document as evidence for the contents of an older analysis.
use super::*;

fn available(run: &Value) -> bool {
    matches!(field(run, "status"), "completed" | "partial")
        && run["processed_document_count"]
            .as_u64()
            .is_some_and(|n| n > 0)
}
fn title(step: &Value) -> String {
    let key = field(step, "key");
    let title = results::result_name(key);
    let label = field(step, "label");
    if label.is_empty() || label == title {
        title.to_string()
    } else {
        format!("{label} · {title}")
    }
}
fn status(step: &Value) -> [String; 2] {
    let incomplete = step["incomplete"] == true;
    let n = step["selected"].as_u64().unwrap_or_default();
    let label = match (incomplete, n) {
        (true, 0) => "未能核实".to_string(),
        (true, _) => format!("至少 {n} 行"),
        (false, 0) => "无对应行".to_string(),
        (false, _) => format!("对应 {n} 行"),
    };
    [
        title(step),
        format!(
            "{label} · 全表 {} 行\n{}",
            step["total"],
            field(step, "reason")
        ),
    ]
}

impl Studio {
    pub(in crate::research::evidence) fn can_trace_document(&self) -> bool {
        self.page == Page::Corpus
            && !self.import.active
            && self.grid.items.selected.is_some()
            && self.grid.job.is_none()
            && self
                .project()
                .is_some_and(|p| p.run_history.iter().rev().any(available))
    }
    pub(in crate::research::evidence) fn choose_document_run(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.selected() else {
            return;
        };
        let id = field(&doc, "doc_id").to_owned();
        let text = format!("{}\n编号  {id}", clip(field(&doc, "title"), 116));
        let runs = self
            .project()
            .into_iter()
            .flat_map(|p| p.run_history.iter().enumerate().rev())
            .filter(|(_, r)| available(r))
            .map(|(i, r)| {
                let state = if r["status"] == "partial" {
                    " · 部分完成"
                } else {
                    ""
                };
                (
                    field(r, "run_id").to_owned(),
                    format!(
                        "{} · {} 篇{state}",
                        run_name(r, i),
                        r["processed_document_count"]
                    ),
                )
            })
            .collect::<Vec<_>>();
        let Some((latest, _)) = runs.first().cloned() else {
            return;
        };
        self.show(
            Form::new(
                "查看文档去向",
                vec![
                    Item::note("当前文档", text),
                    Item::pick("origin_run", "要核对的运行", &latest, runs)
                        .expandable()
                        .hint("按编号查找当时保存的文档。如果后来改过内容，请以当时的正文为准。"),
                ],
            )
            .detail("查看这篇文档参与了哪些结果，也能核对未入组的原因。不会重新分析。")
            .commit("查看结果", move |s, v, w, cx| {
                s.send(
                    Op::TraceEvidence,
                    json!({"run_id":v["origin_run"],"doc_id":id,"mode":"downstream"}),
                    w,
                    cx,
                );
                Ok(())
            }),
            w,
            cx,
        );
    }
    pub(in crate::research::evidence) fn document_results(
        &mut self,
        mut v: Value,
        query: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rid = field(&query, "run_id").to_owned();
        let doc = field(&query, "doc_id");
        let label = self
            .project()
            .and_then(|p| {
                p.run_history
                    .iter()
                    .enumerate()
                    .find(|(_, r)| r["run_id"] == rid)
            })
            .map_or_else(|| rid.clone(), |(i, r)| run_name(r, i));
        if v["in_scope"] != true {
            self.show(Form::new("这次运行未包含该文档",vec![
                Item::note("运行与文档编号",format!("{label}\n{doc}")),
                Item::note("如何核对","本次归档的语料里没有这个编号。可换一次运行，或检查当时的语料范围和导入时间。")
            ]),w,cx);
            return;
        }
        let data = v["steps"].take();
        let mut matched = vec![];
        let mut absent = vec![];
        let mut uncertain = vec![];
        let mut choices = vec![("close".to_owned(), "查看完毕".to_owned())];
        for (i, step) in rows(&data).iter().enumerate() {
            if step["selected"].as_u64().unwrap_or(0) > 0 {
                let n = rows(&step["indices"]).len();
                let range = if step["selected"] == n {
                    format!("{n} 行")
                } else {
                    format!("前 {n} 行")
                };
                choices.push((i.to_string(), format!("{} · {range}", title(step))));
                if n == 1
                    && matches!(
                        result_base(field(step, "key")),
                        "filtered_documents" | "text_documents"
                    )
                {
                    choices.push((
                        format!("changes-{i}"),
                        format!("对照处理前后 · {}", title(step)),
                    ));
                }
                matched.push(status(step));
            } else if step["incomplete"] == true {
                uncertain.push(status(step));
            } else {
                absent.push(status(step));
            }
        }
        let subtitle = format!(
            "{} 张表有关联 · {} 张表无对应行 · {} 张表无法核实",
            matched.len(),
            absent.len(),
            uncertain.len()
        );
        let title = field(&v, "title");
        let snippet = field(&v, "snippet");
        let mut text = format!("{label} · {doc}\n{}", clip(title, 116));
        if !snippet.is_empty() && title != snippet {
            text.push_str(&format!("\n{}", clip(snippet, 160)));
        }
        let mut fields = vec![Item::note("运行时的文档", text)];
        if choices.len() > 1 {
            fields.push(
                Item::pick("go", "查看关联行或处理前后", "close", choices)
                    .expandable()
                    .hint("选表查看关联行，或按当时的设置复算处理步骤。选择后点「确定」。"),
            );
        }
        for (heading, info) in [
            ("可核对的结果", matched),
            ("无对应行", absent),
            ("尚不能逐篇核对", uncertain),
        ] {
            if !info.is_empty() {
                fields.push(Item::paired_note(heading, info));
            }
        }
        self.show(Form::new("文档去向",fields).detail(subtitle)
            .commit("确定",move |s,value,w,cx|{
                if let Some(i)=field(&value,"go").strip_prefix("changes-"){
                    let step=&data[i.parse::<usize>()?];
                    s.send(Op::TraceEvidence,json!({"run_id":rid,"result_key":step["key"],"artifact_id":step["artifact_id"],"indices":step["indices"],"mode":"versions"}),w,cx);
                }else if let Ok(i)=field(&value,"go").parse::<usize>(){
                    let step=&data[i];
                    s.send(Op::TraceEvidence,json!({"run_id":rid,"result_key":step["key"],"artifact_id":step["artifact_id"],"indices":step["indices"],"mode":"selected"}),w,cx);
                }
                Ok(())
            }),w,cx);
    }
}
#[cfg(test)]
mod tests {
    use super::{available, status};
    use serde_json::json;
    #[test]
    fn missing_mapping_is_distinct_from_not_participating() {
        let mut step =
            json!({"key":"frequency_table","total":19,"selected":0,"reason":"no members"});
        assert!(status(&step)[1].contains("无对应行"));
        step["incomplete"] = true.into();
        assert!(status(&step)[1].contains("未能核实"));
        step["selected"] = 2.into();
        assert!(status(&step)[1].contains("至少 2 行"));
        assert!(available(
            &json!({"status":"partial","processed_document_count":240})
        ));
        assert!(!available(
            &json!({"status":"completed","processed_document_count":0})
        ));
    }
}
