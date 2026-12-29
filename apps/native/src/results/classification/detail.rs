//! The evidence dialog and the review editor share one immutable snapshot.
use super::*;
use std::{collections::BTreeSet, sync::Arc};

fn scores(v: &Value) -> String {
    rows(v)
        .iter()
        .map(|pair| {
            format!(
                "{} {:.5}",
                pair[0].as_str().unwrap_or(""),
                pair[1].as_f64().unwrap_or(0.)
            )
        })
        .collect::<Vec<_>>()
        .join("　")
}

fn window_text(data: &Value, i: usize) -> String {
    let e = &data["windows"][i];
    let mut text = format!(
        "第 {}–{} 字 · {} 字 · 权重 {:.2}%\n{}",
        e["first"],
        e["last"],
        e["chars"],
        e["weight"].as_f64().unwrap_or_default() * 100.,
        field(e, "text")
    );
    let labels = rows(&data["scores"]);
    if let Some(label) = e["label"].as_str()
        && label != field(&data["summary"], "model_label")
    {
        text.push_str(&format!("\n本窗倾向「{label}」，与全文首选不同。"));
    }
    for (key, heading) in [("scores", "各项得分"), ("logits", "汇总前原始分")] {
        if let Some(numbers) = e[key].as_array() {
            let line = labels
                .iter()
                .zip(numbers)
                .map(|(pair, n)| {
                    format!(
                        "{} {:.5}",
                        pair[0].as_str().unwrap_or_default(),
                        n.as_f64().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("　");
            text.push_str(&format!("\n{heading}　{line}"));
        }
    }
    text
}

fn conditional(name: &str, label: &str, text: impl Into<String>) -> Item {
    let mut info = Item::note(label, text);
    info.key = name.into();
    info
}

fn visible(items: &[Item], key: &str) -> bool {
    let value = |name: &str| {
        items
            .iter()
            .find(|i| i.key == name)
            .map(|i| i.value.as_str())
            .unwrap_or_default()
    };
    if let Some(i) = key.strip_prefix("evidence_window_") {
        return value("window_index") == i;
    }
    match key {
        "human_label" | "reason" => value("review_action") == "record",
        "jump" => value("review_action") == "jump",
        "original" => value("show_original") == "true",
        _ => true,
    }
}

fn group(data: &Value, index: usize) -> Vec<usize> {
    let entries = rows(&data["windows"]);
    let n = entries.len();
    let mut ids = BTreeSet::new();
    // Keep rendering bounded. Always offer the first and last window plus
    // the two strongest stance clues and a small group near the requested one.
    ids.extend(0..n.min(1));
    ids.extend(index.saturating_sub(2)..n.min(index.saturating_add(6)));
    if n > 0 {
        ids.insert(n - 1);
    }
    ids.extend(
        rows(&data["peaks"])
            .iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .filter(|&i| i < n),
    );
    ids.into_iter().collect()
}

fn evidence(data: &Value, index: usize) -> Vec<Item> {
    let s = &data["summary"];
    let units = match field(data, "classification_unit") {
        "sentence" => "逐句",
        "paragraph" => "按段",
        "document" => "全文",
        _ => "旧版记录",
    };
    let mut description = format!(
        "模型首选 {} {:.5} · 前两名差 {:.5}\n{}",
        field(s, "model_label"),
        s["model_score"].as_f64().unwrap_or_default(),
        s["score_margin"].as_f64().unwrap_or_default(),
        scores(&data["scores"])
    );
    if !field(s, "withheld_reason").is_empty() {
        description.push_str(&format!("\n{}。", field(s, "withheld_reason")));
    }
    if data["min_confidence"].is_number() {
        description.push_str(&format!(
            "\n本次最低置信度 {} · 最低分差 {}",
            data["min_confidence"].as_f64().unwrap_or_default() as f32,
            data["min_margin"].as_f64().unwrap_or_default() as f32
        ));
    }
    let mut items = vec![];
    if let Some(claim) = s["claim"].as_str() {
        items.push(Item::note("目标观点", claim));
    }
    items.push(Item::note(
        &format!("原判 · {}", field(s, "decision")),
        description,
    ));
    let windows = rows(&data["windows"]);
    let count = windows.len();
    let source = format!(
        "{} · {} 字 · {units}",
        field(data, "input_note"),
        data["input_chars"]
    );
    if count == 0 {
        items.push(Item::note("原文快照", field(data, "raw_text")));
        items.push(Item::note(
            "旧版运行",
            "本次仅保留全文结论，未保存逐窗分数。请重新运行以核对每一窗。",
        ));
    } else if count == 1 {
        items.push(Item::note(&source, window_text(data, 0)));
    } else {
        let ids = group(data, index);
        let divergent = windows
            .iter()
            .filter(|w| w["label"] != s["model_label"])
            .count();
        let options = ids
            .iter()
            .map(|&i| {
                let e = &windows[i];
                let number = if i + 1 == count {
                    format!("末窗 {}", i + 1)
                } else {
                    format!("第 {} 窗", i + 1)
                };
                (
                    i.to_string(),
                    format!(
                        "{number} · {} {:.3}",
                        clip(field(e, "label"), 10),
                        e["top_score"].as_f64().unwrap_or_default()
                    ),
                )
            })
            .collect();
        let method = if data["review_type"] == "semantic_zero_shot" {
            "按字数加权平均各类原始蕴含分，再归一化。"
        } else {
            "按字数加权平均各窗得分。"
        };
        let more = if ids.len() < count {
            "可在「下一步」中指定其他窗口。"
        } else {
            ""
        };
        let divergence = if divergent == 0 {
            String::new()
        } else {
            format!("{divergent} 窗与全文首选不同。")
        };
        items.push(
            Item::pick(
                "window_index",
                &format!("定位窗口 · 共 {count} 窗"),
                index.to_string(),
                options,
            )
            .hint(format!(
                "{source}。{method}{divergence}字序从 1 起，按模型输入定位。{more}"
            )),
        );
        for i in ids {
            items.push(conditional(
                &format!("evidence_window_{i}"),
                "本窗原文和分数",
                window_text(data, i),
            ));
        }
        if let Some(note) = data["peak_note"].as_str() {
            items.push(Item::note("重点核对", note));
        }
    }
    if count > 0 && (data["input_differs"] == true || count > 1) {
        items.push(Item::flag(
            "show_original",
            "对照本次运行保存的完整正文",
            false,
        ));
        items.push(conditional("original", "原文快照", field(data, "raw_text")));
    }
    items
}

fn choices(data: &Value) -> Vec<(String, String)> {
    let mut items = vec![(String::new(), "请选择人工结论".to_owned())];
    for label in rows(&data["summary"]["choices"])
        .iter()
        .filter_map(Value::as_str)
        .chain(["无关", "存疑"])
    {
        if !items.iter().any(|(k, _)| k == label) {
            items.push((label.to_owned(), clip(label, 25)));
        }
    }
    items
}

fn decision_fields(data: &Value, index: usize, items: &mut Vec<Item>) {
    let task = &data["task"];
    let done = task["status"] == "resolved";
    let mut actions = vec![("close".to_owned(), "仅查看并关闭".to_owned())];
    if task.is_null() {
        actions.push(("enqueue".into(), "只加入复核队列".into()));
    }
    actions.push((
        "record".into(),
        if done {
            "更正人工核定"
        } else {
            "现在人工核定"
        }
        .into(),
    ));
    let n = rows(&data["windows"]).len();
    if group(data, index).len() < n {
        actions.push(("jump".into(), "指定其他窗口".into()));
    }
    actions.push(("export".into(), "导出该次整表复核".into()));
    let default = if done {
        "close"
    } else if !task.is_null() {
        "record"
    } else if data["review_requested"] == true {
        "enqueue"
    } else {
        "close"
    };
    if done {
        let mut history = rows(&task["prior_resolutions"])
            .iter()
            .chain([&task["resolution"]])
            .map(|a| {
                format!(
                    "{} · {}　{}",
                    timestamp(field(a, "resolved_at")),
                    if a["decision"] == "reject" {
                        "未采纳"
                    } else {
                        field(a, "human_label")
                    },
                    field(a, "reason")
                )
            })
            .collect::<Vec<_>>();
        history.reverse();
        items.push(Item::note("历次人工核定 · 最新在前", history.join("\n")));
    }
    items.push(Item::pick("review_action", "下一步", default, actions));
    items.push(Item::pick("human_label", "人工结论", "", choices(data)).required());
    items.push(
        Item::line("reason", "核定理由", "")
            .multi(76.)
            .required()
            .hint("请写出原文依据，最多 2000 字。更正时会保留此前核定。"),
    );
    items.push(
        Item::line("jump", "窗口编号", (index + 1).to_string())
            .number(Some(&json!({"min":1,"max":n.max(1),"step":1})), &json!(1))
            .required(),
    );
}

impl Studio {
    pub(super) fn classification_detail(
        &mut self,
        data: Arc<Value>,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = evidence(&data, index);
        decision_fields(&data, index, &mut items);
        let reference = &data["target_ref"];
        items.push(Item::note(
            "记录来源",
            format!(
                "{} · {}\n{} · {}",
                field(reference, "doc_id"),
                field(&data, "title"),
                field(reference, "run_id"),
                field(reference, "result_key")
            ),
        ));
        let label = research::review_label(field(&data, "review_type"));
        self.show(Form::new(format!("{label} · {}",clip(field(reference,"doc_id"),24)),items)
            .detail("分数只代表模型判断，高分也可能误判。人工结论单独保存，原文和原判均保留。")
            .show_fields_when(visible)
            .commit("执行所选操作",move|s,v,w,cx|{
                let t=&data["target_ref"];
                let q=&data["task"];
                let mut task=json!({"target_ref":t,"review_type":data["review_type"],"selection":"single"});
                match field(&v,"review_action"){
                    "record"=>{
                        let reason=field(&v,"reason").trim();
                        ensure!(!reason.is_empty()&&reason.chars().count()<=2000,"请填写 1 至 2000 字的核定理由");
                        let answer=json!({"decision":"resolve","human_label":v["human_label"],"reason":reason});
                        if q.is_null(){
                            task["resolution"]=answer;
                            s.send(Op::CreateReviewTask,json!({"task":task}),w,cx);
                        }else{
                            s.send(Op::ResolveReviewTask,json!({"review_id":q["review_id"],"expected_resolved_at":q["resolved_at"],"resolution":answer}),w,cx);
                        }
                    }
                    "jump"=>{
                        let i=field(&v,"jump").trim().parse::<usize>().context("请填写窗口编号")?;
                        ensure!((1..=rows(&data["windows"]).len()).contains(&i),"请填写范围内的窗口编号");
                        s.classification_detail(data.clone(),i-1,w,cx);
                    }
                    "enqueue"=>s.send(Op::CreateReviewTask,json!({"task":task}),w,cx),
                    "export"=>s.send(Op::ExportProject,json!({"human_review":true,"target_ref":t}),w,cx),
                    _=>{}
                }
                Ok(())
            }),w,cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{choices, evidence, group, visible};
    use serde_json::{Value, json};
    #[test]
    fn last_and_strongest_windows_can_be_read_without_losing_the_document_label() {
        let mut data = json!({"summary":{"choices":["支持","未表明","反对"],"model_label":"未表明","model_score":0.95,"score_margin":0.9,"decision":"未表明"},
            "scores":[["支持",0.04],["未表明",0.95],["反对",0.01]],"peaks":[45,90],"classification_unit":"sentence","input_note":"导入正文"});
        let mut windows = vec![
            json!({"text":"背景。","first":1,"last":3,"chars":3,"weight":0.01,"label":"未表明","top_score":0.9,"scores":[0.06,0.9,0.04]});
            100
        ];
        windows[99]["text"] = "赞同。".into();
        windows[99]["label"] = "支持".into();
        data["windows"] = Value::Array(windows);
        let group = group(&data, 0);
        assert!(group.len() <= 12 && group.contains(&45) && group.contains(&99));
        let mut items = evidence(&data, 0);
        assert!(!visible(&items, "evidence_window_99"));
        items
            .iter_mut()
            .find(|i| i.key == "window_index")
            .unwrap()
            .value = "99".into();
        assert!(visible(&items, "evidence_window_99"));
        assert!(items.iter().any(|i| i.key == "evidence_window_99"
            && i.value.contains("赞同。")
            && i.value.contains("与全文首选不同")));
        assert_eq!(choices(&data).len(), 6);
        assert_eq!(items[0].label, "原判 · 未表明");
    }
}
