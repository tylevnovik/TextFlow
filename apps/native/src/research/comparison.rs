//! Human-readable receipt for a verified pair of immutable runs.
mod topics;
use super::*;
use crate::forms::FieldRole;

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

/// Use the same receipt for every workflow, including ones without a ranking.
/// A missing output is distinct from a table that was saved with zero rows.
fn artifact_counts(diffs: &Value) -> (String, String) {
    let mut changed = Vec::new();
    let mut stable = Vec::new();
    let mut items = rows(diffs).iter().collect::<Vec<_>>();
    items.sort_by_key(|d| !["left", "right"].iter().any(|k| d[*k]["kind"] == "table"));
    for d in items {
        let count = |side: &str| {
            if d[side].is_null() {
                "未生成".into()
            } else {
                string(&d[format!("{side}_record_count")])
            }
        };
        let both = d["left"].is_object() && d["right"].is_object();
        let delta = d["record_count_delta"].as_i64().filter(|_| both);
        let title = results::result_name(field(d, "step"));
        let export = ["right", "left"]
            .into_iter()
            .map(|side| &d[side])
            .find(|a| a["kind"] == "export" && a["node_id"] == title)
            .map_or("", |_| "导出 · ");
        let line = format!("{export}{title}    {} → {}", count("left"), count("right"));
        match delta {
            Some(0) => stable.push(line),
            Some(n) => changed.push(format!("{line}    ({n:+})")),
            None => changed.push(line),
        }
    }
    if changed.is_empty() {
        return (stable.join("\n"), String::new());
    }
    (changed.join("\n"), stable.join("\n"))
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
    let mut fields = vec![Item::fact(
        FieldRole::RunChanges,
        &format!("节点与输入变化 · {pair}"),
        changes(ws, v),
    )];
    let (counts, unchanged) = artifact_counts(&v["artifact_diffs"]);
    if !counts.is_empty() {
        fields.push(Item::fact(FieldRole::ArtifactCounts, "产物记录数", counts));
    }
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
    let mut skipped = Vec::new();
    for (key, diff, title) in groups {
        let detail = summary(&v[key], &v[diff]);
        if detail == "未计算" {
            skipped.push(title);
        } else {
            fields.push(Item::note(title, detail));
        }
    }
    let clusters = &v["cluster_count_diff"];
    let count = |side: &str| {
        clusters[side].as_u64().map_or_else(
            || string(&clusters[format!("{side}_status")]),
            |n| format!("{n} 组"),
        )
    };
    let (a, b) = (count("left"), count("right"));
    if a == "未计算" && b == "未计算" {
        skipped.push("关键词聚类数");
    } else {
        fields.push(Item::note("关键词聚类数", format!("{a} → {b}")));
    }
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
    if !unchanged.is_empty() {
        fields.push(Item::note("记录数不变的产物", unchanged));
    }
    if !skipped.is_empty() {
        fields.push(Item::note("两次均未计算", skipped.join("、")));
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::{FieldRole, Workspace, example, fields, moves, summary};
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

    #[test]
    fn comparison_prioritizes_changed_tables_without_hiding_unavailable_results() {
        let table = json!({"kind":"table"});
        let receipt = json!({
            "artifact_diffs":[
                {"step":"audit_table","left":table,"right":table,
                  "left_record_count":10,"right_record_count":10,"record_count_delta":0},
                {"step":"similarity_table","left":table,"right":table,
                  "left_record_count":30,"right_record_count":0,"record_count_delta":-30},
                {"step":"term_year_table","left":null,"right":table,
                  "left_record_count":0,"right_record_count":2,"record_count_delta":2}
            ],
            "frequency_comparison":{"left":{"source":"未计算"},"right":{"source":"旧快照"}},
            "keyword_comparison":{"left":{"source":"未计算"},"right":{"source":"未计算"}},
            "cluster_count_diff":{"left_status":"未计算","right_status":"未计算"}
        });
        let items = fields(&Workspace::default(), &receipt);
        assert_eq!(items[0].field_role, FieldRole::RunChanges);
        assert_eq!(items[1].field_role, FieldRole::ArtifactCounts);
        assert_eq!(items[1].label, "产物记录数");
        assert!(items[1].value.starts_with("相似文档    30 → 0    (-30)"));
        assert!(items[1].value.ends_with("未生成 → 2"));
        assert!(
            items
                .iter()
                .any(|i| i.label == "记录数不变的产物"
                    && i.value.contains("规则命中记录    10 → 10"))
        );
        assert!(
            items
                .iter()
                .any(|i| i.label == "词频表" && i.value.contains("旧快照"))
        );
        assert_eq!(items.last().unwrap().value, "项目关键词榜、关键词聚类数");
    }

    #[test]
    fn equal_counts_remain_visible_even_without_deltas() {
        let diffs = json!([{"step":"frequency_table","left":{},"right":{},
            "left_record_count":0,"right_record_count":0,"record_count_delta":0}]);
        let (primary, rest) = super::artifact_counts(&diffs);
        assert_eq!(primary, "词频统计    0 → 0");
        assert!(rest.is_empty());
    }
}
