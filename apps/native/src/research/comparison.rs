//! Human-readable receipt for a verified pair of immutable runs.
mod topics;
use super::*;

fn words(data: &Value) -> String {
    let items = rows(data);
    if items.is_empty() {
        return "无".into();
    }
    items
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("、")
}

fn changes(ws: &Workspace, comparison: &Value) -> String {
    let mut lines = vec![];
    let values = &comparison["workflow_changes"];
    if values.is_null() {
        lines.push("无法核对两次运行的参数快照。".to_owned());
    }
    for v in rows(values) {
        let name = field(v, "label");
        if !field(v, "change").is_empty() {
            lines.push(format!("{name} · {}", field(v, "change")));
        } else {
            let key = field(v, "key");
            let label = ws
                .definition(field(v, "node_type"))
                .and_then(|d| d.parameter(key))
                .map_or(key, |p| p.label.as_str());
            let value = |k: &str| {
                if v[k].is_null() {
                    "未设置".to_owned()
                } else {
                    display(&v[k])
                }
            };
            lines.push(format!(
                "{name} · {label}    {} → {}",
                value("left"),
                value("right")
            ));
        }
    }
    let profile = &comparison["runtime_profile_diff"];
    let scope = &profile["scope"];
    if let (Some(a), Some(b)) = (scope["left"].as_str(), scope["right"].as_str())
        && a != b
    {
        lines.push(format!("执行范围    {a} → {b}"));
    }
    if profile["dictionary_changed"] == true {
        lines.push("词典或规则有变化".into())
    }
    // The request digest covers options as well as documents and rules.
    // A parameter edit alone is not evidence of a changed corpus.
    if lines.is_empty() && profile["request_changed"] == true {
        lines.push("节点参数相同，但统计请求有变化。可核对当时的文档范围、词典及运行设置。".into());
    }
    if lines.is_empty() {
        "已核对参数快照，节点设置相同。".into()
    } else {
        lines.join("\n")
    }
}

fn measurement(r: &Value, n: &str, d: &str, unit: &str) -> String {
    let Some(value) = r[n].as_u64() else {
        return "无可核对的记录".into();
    };
    let Some(total) = r[d].as_u64().filter(|&x| x > 0 && x >= value) else {
        return format!("{value}{unit}（分母未知）");
    };
    format!(
        "{value}/{total}{unit}（{:.2}%）",
        100. * value as f64 / total as f64
    )
}

fn example(row: &Value) -> String {
    let (left, right) = (&row["left"], &row["right"]);
    let share = |r: &Value| measurement(r, "tf", "retained_tokens", " 次");
    let coverage = |r: &Value| measurement(r, "df", "documents_in_scope", " 篇");
    let stable = |key: &str| left[key].is_number() && left[key] == right[key];
    let unchanged = if stable("df") && stable("documents_in_scope") {
        " · 未变"
    } else {
        ""
    };
    let note = if stable("tf")
        && left["retained_tokens"].is_number()
        && right["retained_tokens"].is_number()
        && !stable("retained_tokens")
    {
        "\n词频未变。占比变化来自保留词次总数的变化。"
    } else if left.is_null() || right.is_null() {
        "\n可能未进入结果表或未保存明细。不能据此认定出现了 0 次。"
    } else {
        ""
    };
    format!(
        "保留词次占比    {} → {}\n文档覆盖率    {} → {}{unchanged}{note}",
        share(left),
        share(right),
        coverage(left),
        coverage(right)
    )
}

fn status(v: &Value) -> String {
    let (a, b) = (field(&v["left"], "source"), field(&v["right"], "source"));
    if a == b {
        a.to_owned()
    } else {
        format!("基准 · {a}\n对照 · {b}")
    }
}

fn summary(meta: &Value, top: &Value) -> String {
    if meta["available"] != true {
        let reason = status(meta);
        return if reason == "未计算" {
            reason
        } else {
            format!("不可比\n{reason}")
        };
    }
    let mut lines = vec![];
    let (left, right) = (&meta["left"], &meta["right"]);
    let full = &meta["full_diff"];
    if full.is_object() {
        lines.push(format!(
            "全表    {} → {} 项，新增 {} 项，移出 {} 项",
            left["total"], right["total"], full["added_count"], full["removed_count"]
        ));
    } else {
        lines.push("只有部分榜单，无法判断全表增减。".into());
    }
    lines.push(format!(
        "前 {} 项    实际比较 {} → {} 项，新入 {} 项，移出 {} 项",
        meta["limit"],
        left["shown"],
        right["shown"],
        rows(&top["added"]).len(),
        rows(&top["removed"]).len()
    ));
    lines.push(format!("数据来源    {}", status(meta)));
    lines.join("\n")
}

fn moves(meta: &Value) -> String {
    let mut lines = vec![];
    let rank = |v: &Value, side: &str| {
        if let Some(n) = v[side].as_u64() {
            format!("第 {n} 名")
        } else if meta[side]["complete"] == true {
            "未列入结果".into()
        } else {
            "名次未知".into()
        }
    };
    for v in rows(&meta["rank_changes"]) {
        let movement = match v["delta"].as_i64() {
            Some(n) if n > 0 => format!(" · 上升 {n} 位"),
            Some(n) if n < 0 => format!(" · 下降 {} 位", -n),
            Some(_) => " · 名次未变".into(),
            None => String::new(),
        };
        lines.push(format!(
            "{}    {} → {}{movement}",
            field(v, "term"),
            rank(v, "left"),
            rank(v, "right")
        ));
    }
    lines.join("\n")
}

pub(super) fn fields(ws: &Workspace, v: &Value) -> Vec<Item> {
    let number = |key: &str| {
        ws.current_project
            .as_ref()?
            .run_history
            .iter()
            .position(|record| record["run_id"] == v[key])
            .map(|i| i + 1)
    };
    let pair = match (number("left_run_id"), number("right_run_id")) {
        (Some(a), Some(b)) => format!("运行 #{a} → #{b}"),
        _ => "基准 → 对照".to_owned(),
    };
    let mut fields = vec![Item::note(
        &format!("节点与输入变化 · {pair}"),
        changes(ws, v),
    )];
    topics::append(&mut fields, &v["topic_comparison"]);
    let example_row = &v["frequency_comparison"]["example"];
    if example_row.is_object() {
        fields.push(Item::note(
            &format!("词频核对 · {}", field(example_row, "term")),
            example(example_row),
        ));
    }
    let groups = [
        ("frequency_comparison", "top_term_diff", "词频表"),
        ("keyword_comparison", "top_keyword_diff", "项目关键词榜"),
    ];
    for (key, diff, title) in groups {
        fields.push(Item::note(title, summary(&v[key], &v[diff])));
    }
    let clusters = &v["cluster_count_diff"];
    let count = |side: &str| {
        clusters[side].as_u64().map_or_else(
            || string(&clusters[format!("{side}_status")]),
            |n| format!("{n} 组"),
        )
    };
    fields.push(Item::note(
        "关键词聚类数",
        format!("{} → {}", count("left"), count("right")),
    ));
    // Changes in project rank are often the most useful part of the receipt.
    for (key, diff, title) in groups.into_iter().rev() {
        let meta = &v[key];
        if meta["available"] != true {
            continue;
        }
        let top = &v[diff];
        let change = moves(meta);
        if !change.is_empty() {
            fields.push(Item::note(&format!("{title} · 排名变化"), change));
        }
        let mut body = format!(
            "新入前 {} 项    {}\n移出前 {} 项    {}",
            meta["limit"],
            words(&top["added"]),
            meta["limit"],
            words(&top["removed"])
        );
        let full = &meta["full_diff"];
        if full.is_object() {
            body.push_str(&format!("\n全表新增    {}\n全表移出    {}\n全表名单各列前 25 项。统计范围限于已保存的结果表。",words(&full["added"]),words(&full["removed"])));
        }
        fields.push(Item::note(&format!("{title} · 榜单与全表"), body));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::{example, moves, summary};
    use serde_json::{Value, json};
    #[test]
    fn the_same_word_explains_both_denominators_and_project_rank() {
        let sample = json!({"left":{"tf":17,"df":13,"documents_in_scope":18,"retained_tokens":282},
            "right":{"tf":17,"df":13,"documents_in_scope":18,"retained_tokens":108}});
        let text = example(&sample);
        for value in [
            "17/282",
            "6.03%",
            "17/108",
            "15.74%",
            "13/18 篇",
            "未变",
            "词频未变",
        ] {
            assert!(text.contains(value), "{text}");
        }
        let rank = json!({"rank_changes":[{"term":"公共交通","left":16,"right":7,"delta":9}]});
        assert!(moves(&rank).contains("第 16 名 → 第 7 名 · 上升 9 位"));
    }
    #[test]
    fn uncomputed_tables_never_look_empty_or_unavailable() {
        let no = json!({"left":{"source":"未计算"},"right":{"source":"未计算"}});
        assert_eq!(summary(&no, &Value::Null), "未计算");
    }
}
