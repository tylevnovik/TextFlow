//! Cross-run topic alignment uses archived representative words and primary
//! document assignments, independent of the word ranking cutoff.
use super::*;

fn branch(value: &Value) -> String {
    if value["available"] != true {
        return field(value, "status").to_owned();
    }
    let mut parts = Vec::new();
    if let Some(route) = value["route"].as_u64() {
        parts.push(format!("路径 {route}"));
    }
    if let Some(method) = value["algorithm"].as_str() {
        parts.push(method.to_ascii_uppercase());
    }
    parts.push(format!("{} 个主题有代表词", value["topic_count"]));
    if let Some(n) = value["document_count"].as_u64() {
        parts.push(format!("{n} 篇有主主题"));
    }
    if let Some(n) = value["undated"].as_u64().filter(|&n| n > 0) {
        parts.push(format!("其中 {n} 篇缺年份"));
    }
    if value["has_years"] != true {
        parts.push(field(value, "year_status").to_owned());
    }
    parts.join(" · ")
}

fn title(v: &Value) -> String {
    let (a, b) = (field(&v["left"], "label"), field(&v["right"], "label"));
    match (a.is_empty(), b.is_empty()) {
        (true, true) => "主题建模".into(),
        (true, false) => b.to_owned(),
        _ if b.is_empty() || a == b => a.to_owned(),
        _ => format!("{a} → {b}"),
    }
}

fn summary(v: &Value) -> String {
    let mut lines = vec![
        format!("基准    {}", branch(&v["left"])),
        format!("对照    {}", branch(&v["right"])),
    ];
    if let Some(matched) = v["matched"].as_u64() {
        let unmatched = |key: &str| {
            v[key]["topic_count"]
                .as_u64()
                .unwrap_or_default()
                .saturating_sub(matched)
        };
        lines.push(format!(
            "对齐 {matched} 对，基准未匹配 {} 个，对照未匹配 {} 个。",
            unmatched("left"),
            unmatched("right")
        ));
        lines.push("两轮都锁定的同名主题优先配对，锁定的不同名称分开。其余按代表词相似度一对一配对，使总分最高。未匹配只说明本次没有找到对应主题。".to_owned());
        lines.push(
            "相似度（Jaccard）= 共有词数 ÷ 两边合并去重后的词数。使用归档中的全部代表词。"
                .to_owned(),
        );
    } else {
        lines.push("两轮需要有同一主题建模节点的代表词归档，才能比较主题。".to_owned());
    }
    if !field(v, "node_id").is_empty() {
        lines.push(format!("节点编号    {}", field(v, "node_id")));
    }
    lines.join("\n")
}

fn label(v: &Value) -> String {
    let Some(name) = v["topic_label"].as_str() else {
        return "未匹配".to_owned();
    };
    v["topic_id"]
        .as_u64()
        .map_or_else(|| name.to_owned(), |n| format!("{name}（编号 {n}）"))
}

fn cell(v: &Value) -> String {
    let name = label(v);
    if v.is_null() {
        return name;
    }
    let lock = if v["label_locked"] == true {
        " · 已锁定"
    } else {
        ""
    };
    let count = v["document_count"]
        .as_u64()
        .map_or_else(String::new, |n| format!(" · {n} 篇"));
    let total = v["term_count"]
        .as_u64()
        .filter(|&n| n > 5)
        .map_or_else(String::new, |n| format!("（共 {n} 个）"));
    format!(
        "{name}{lock}{count}\n代表词{total}    {}",
        words(&v["terms"])
    )
}

fn alignment(pair: &Value) -> [String; 2] {
    let mut b = cell(&pair["right"]);
    if let Some(s) = pair["similarity"].as_f64() {
        let reason = if pair["basis"] == "locked" {
            "同名锁定"
        } else {
            "按代表词"
        };
        b.push_str(&format!(
            "\n{reason} · 相似度 {:.1}%（{}/{}）",
            100. * s,
            pair["shared_count"],
            pair["union_count"]
        ));
    }
    [cell(&pair["left"]), b]
}

fn calendar(pair: &Value) -> Option<String> {
    let mut lines = vec![];
    let number = |n: &Value| n.as_u64().map_or_else(|| "—".into(), |n| n.to_string());
    for year in rows(&pair["years"]) {
        let share = |key: &str| match (year[key].as_u64(), year[format!("{key}_total")].as_u64()) {
            (Some(n), Some(total)) => format!("{n}/{total}"),
            _ => "—".to_owned(),
        };
        let delta = year["delta"]
            .as_i64()
            .map_or_else(String::new, |d| format!("    ({d:+} 篇)"));
        lines.push(format!(
            "{}    {} → {}{delta}",
            year["year"],
            share("left"),
            share("right")
        ));
    }
    let (a, b) = (&pair["left"], &pair["right"]);
    if [a, b]
        .iter()
        .any(|t| t["undated"].as_u64().is_some_and(|n| n > 0))
    {
        lines.push(format!(
            "缺年份    {} → {} 篇",
            number(&a["undated"]),
            number(&b["undated"])
        ));
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!("{} → {}\n{}", label(a), label(b), lines.join("\n")))
}

pub(super) fn append(fields: &mut Vec<Item>, groups: &Value) {
    for group in rows(groups) {
        let name = title(group);
        fields.push(Item::note(&format!("主题对齐 · {name}"), summary(group)));
        let pairs = rows(&group["pairs"]);
        if pairs.is_empty() {
            continue;
        }
        let mut table = vec![["基准".to_owned(), "对照 · 匹配依据".to_owned()]];
        table.extend(pairs.iter().map(alignment));
        fields.push(Item::paired_note("主题和代表词 · 每组列前 5 个词", table));
        let years = pairs.iter().filter_map(calendar).collect::<Vec<_>>();
        if !years.is_empty() {
            fields.push(Item::note(&format!("年度篇数 · {name}"),format!(
                "基准 → 对照。分子为该主题篇数，分母为当年有主主题的文档总数。每篇只计一个主主题，括号内为篇数变化。仅列该主题有记录的年份。“—”表示该年无可核对的归属或主题未匹配。\n\n{}",
                years.join("\n\n"))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::append;
    use serde_json::json;

    #[test]
    fn copyable_alignment_distinguishes_locked_zero_from_missing_years() {
        let comparison = json!([{
            "matched":1,"node_id":"t",
            "left":{"label":"住房","available":true,"topic_count":1,"algorithm":"nmf","year_status":"已核实文档主题归档"},
            "right":{"label":"城市","available":true,"topic_count":1,"algorithm":"lda","year_status":"已核实文档主题归档"},
            "pairs":[{"left":{"topic_label":"交通","label_locked":true,"terms":["公路"],"undated":1},
                      "right":{"topic_label":"交通","label_locked":true,"terms":["高铁"],"undated":0},
                      "basis":"locked","similarity":0.0,"shared_count":0,"union_count":2,
                      "years":[{"year":2020,"left":0,"left_total":5,"right":3,"right_total":8,"delta":3},
                               {"year":2021,"right":1,"right_total":4}]}]
        }]);
        let mut items = vec![];
        append(&mut items, &comparison);
        assert_eq!(items.len(), 3);
        assert!(items[0].label.contains("住房 → 城市"));
        assert!(items[0].value.contains("NMF"));
        assert!(items[1].value.contains("同名锁定 · 相似度 0.0%（0/2）"));
        assert!(items[1].value.contains("公路\t交通"));
        assert!(items[2].value.contains("2020    0/5 → 3/8    (+3 篇)"));
        assert!(
            items[2]
                .value
                .contains("2021    — → 1/4\n缺年份    1 → 0 篇")
        );
    }

    #[test]
    fn unavailable_branch_does_not_imply_unmatched_topics() {
        let mut fields = vec![];
        append(
            &mut fields,
            &json!([{"left":{"status":"本轮未运行此主题节点"},"right":{"status":"资料不足"}}]),
        );
        assert_eq!(fields.len(), 1);
        assert!(fields[0].value.contains("基准    本轮未运行此主题节点"));
        assert!(fields[0].value.contains("对照    资料不足"));
        assert!(!fields[0].value.contains("未匹配"));
    }
}
