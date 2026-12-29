//! The initial score can be either a weighted rank sum or a cosine. Keep the
//! distinction visible in narrow grids, score charts and run comparisons.
use super::*;
use textflow_core::retrieval::{Score, audit, is_search, ranking};

pub(super) fn label(score: Score) -> &'static str {
    match score {
        Score::Fusion => "排名融合分",
        Score::Cosine | Score::Fallback => "余弦相似度",
        Score::Unknown => "检索分（未知）",
    }
}

fn notice(score: Score) -> &'static str {
    match score {
        Score::Fusion => "BM25 + 语义 · 排名融合分（RRF）",
        Score::Cosine => "纯语义 · 余弦相似度",
        Score::Fallback => "BM25 无命中 · 已回退到余弦相似度，不可与融合分直接比较",
        Score::Unknown => "未记录检索方法 · 请按名次核对",
    }
}

pub(super) fn branch(trace: &Value, key: &str, preview: &Value) -> Option<String> {
    let base = result_base(key);
    let outputs = &trace["analysis_outputs"];
    if !is_search(key) || (key == base && outputs.get(format!("{base}__2")).is_none()) {
        return None;
    }
    let info = outputs.get(key)?;
    let ordinal = info["ordinal"].as_u64().unwrap_or(1);
    let label = field(info, "label").trim();
    let caption = if textflow_core::is_default_branch_label(base, label, ordinal) {
        preview[0]["query"]
            .as_str()
            .or_else(|| audit(trace, key)["query"].as_str())?
    } else {
        label
    };
    Some(format!("{} {ordinal} · {caption}", result_name(base)))
}

fn method(summary: &Value) -> Score {
    Score::of(&summary["hits"][0], &summary["audit"])
}

fn parameters(summary: &Value) -> String {
    let info = &summary["audit"];
    let row = &summary["hits"][0];
    let value = |column: &str, key: &str| {
        if row[column].is_number() {
            display(&row[column])
        } else if info[key].is_number() {
            display(&info[key])
        } else {
            "未记录".to_owned()
        }
    };
    let mut output = notice(method(summary)).to_owned();
    if matches!(method(summary), Score::Fusion | Score::Fallback) {
        output.push_str(&format!(
            "\nBM25 命中 {} 个单元 · k1 {} · b {} · 融合常数 {} · 权重（语义 / 词项）{} / {}",
            value("lexical_matches", "lexical_matches"),
            value("bm25_k1", "k1"),
            value("bm25_b", "b"),
            value("rrf_constant", "rrf_constant"),
            value("semantic_weight", "semantic_weight"),
            value("lexical_weight", "lexical_weight"),
        ));
    }
    if let Some(threshold) = info.get("min_similarity") {
        output.push_str(&format!(
            "\n按原始余弦 ≥ {} 筛选，最多保留 {} 项。",
            display(threshold),
            display(&info["top_k"])
        ));
    }
    output
}

fn identity(hit: &Value) -> &str {
    hit["unit_id"]
        .as_str()
        .unwrap_or_else(|| field(hit, "doc_id"))
}

fn hit_line(hit: &Value, rerank: bool, score: Score) -> String {
    let title = ["title", "snippet"]
        .into_iter()
        .map(|key| field(hit, key))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let mut line = format!(
        "{}  {}  {}",
        display(&hit["rank"]),
        identity(hit),
        clip(title, 14)
    );
    if rerank {
        line.push_str(&format!(
            "\n重排 {}（初排第 {}）",
            display(&hit["rerank_logit"]),
            display(&hit["first_rank"])
        ));
    } else {
        let number = hit["score"]
            .as_f64()
            .map_or_else(|| "—".into(), search_number);
        line.push_str(&format!("\n{} {number}", label(score)));
        if score == Score::Fusion {
            let lexical = hit["lexical_rank"]
                .as_u64()
                .map_or_else(|| "未命中".into(), |v| format!("第 {v}"));
            line.push_str(&format!(
                "（语义第 {} · BM25 {lexical}）",
                display(&hit["semantic_rank"])
            ));
        }
    }
    line
}

fn ranking_lines(side: &str, summary: &Value) -> Vec<String> {
    let base = result_base(field(summary, "key"));
    let query = summary["query"].as_str().unwrap_or("未记录查询内容");
    let rerank = base == "semantic_rerank";
    let mut settings = parameters(summary);
    if rerank {
        settings.push_str("\n最终按重排模型原分排序。以上方法用于初排。");
    }
    let mut lines = vec![format!("{side} · {}\n{query}", result_name(base)), settings];
    match summary["hits"].as_array() {
        Some(hits) if hits.is_empty() => lines.push("没有通过筛选的单元。".into()),
        Some(hits) => lines.extend(
            hits.iter()
                .map(|hit| hit_line(hit, rerank, method(summary))),
        ),
        None => lines.push("缺少完整的前十名记录，无法比较排名。".into()),
    }
    lines
}

fn compare(fields: &mut Vec<Item>, sides: [&str; 2], a: &Value, b: &Value) {
    let delta = difference(a, b);
    if !delta.is_empty() {
        fields.push(Item::note(&sides.join(" → "), delta));
    }
    let [mut left, mut right] = [ranking_lines(sides[0], a), ranking_lines(sides[1], b)];
    let count = left.len().max(right.len());
    left.resize(count, "—".to_owned());
    right.resize(count, "—".to_owned());
    let pairs = left.into_iter().zip(right).map(|(l, r)| [l, r]).collect();
    fields.push(Item::paired_note("按名次对照", pairs));
}

fn difference(left: &Value, right: &Value) -> String {
    let mut out = String::new();
    if method(left) != method(right) {
        out.push_str(&format!(
            "计分方式有变化。{} → {}。",
            notice(method(left)),
            notice(method(right))
        ));
    } else if method(left) == Score::Fusion {
        let changed = [
            ("k1", "k1"),
            ("b", "b"),
            ("rrf_constant", "融合常数"),
            ("semantic_weight", "语义权重"),
            ("lexical_weight", "词项权重"),
        ]
        .into_iter()
        .filter_map(|(key, label)| {
            let a = &left["audit"][key];
            let b = &right["audit"][key];
            (a.is_number() && b.is_number() && a.as_f64() != b.as_f64()).then_some(label)
        })
        .collect::<Vec<_>>();
        if !changed.is_empty() {
            out.push_str(&format!("{}有变化，请比较名次。", changed.join("、")));
        }
    }
    if let (Some(a), Some(b)) = (left["hits"].as_array(), right["hits"].as_array()) {
        let mut shared = vec![];
        let mut unmatched = b
            .iter()
            .map(|r| (identity(r), r))
            .collect::<std::collections::HashMap<_, _>>();
        for row in a {
            let id = identity(row);
            if !id.is_empty()
                && let Some(other) = unmatched.remove(id)
            {
                shared.push(format!(
                    "{id} {}→{}",
                    display(&row["rank"]),
                    display(&other["rank"])
                ));
            }
        }
        out.push_str(&format!(
            "两组前十共有 {} 个单元，移出 {} 个，新增 {} 个。",
            shared.len(),
            a.len() - shared.len(),
            b.len() - shared.len()
        ));
        if !shared.is_empty() {
            out.push('\n');
            out.push_str(&shared.join("，"));
        }
    }
    out
}

const GUIDE: &str = "按保存的名次列出每组前十项，以单元编号匹配。请比较命中单元与名次，不能直接比较不同查询、方法或参数的分数。";
const FORMULA: &str = "融合分 = 语义权重 ÷（常数 + 语义名次）+ 词项权重 ÷（常数 + BM25 名次）。名次从 1 起，单条未命中时词项贡献为 0。全部未命中时改用余弦相似度。双击记录可查看两路原分、名次与贡献。";

impl Studio {
    fn retrieval_audit(&self) -> &Value {
        if self.analysis.quick.is_some() {
            return &Value::Null;
        }
        self.project()
            .and_then(Project::latest)
            .map_or(&Value::Null, |run| {
                audit(&run["execution_plan"], &self.analysis.key)
            })
    }
    pub(super) fn retrieval_score(&self) -> Score {
        Score::of(
            self.record(0).as_deref().unwrap_or(&Value::Null),
            self.retrieval_audit(),
        )
    }
    pub(super) fn retrieval_banner(&self, p: Palette, cx: &Context<Self>) -> Div {
        let score = self.retrieval_score();
        let query = self
            .cell(0, "query")
            .as_str()
            .or_else(|| self.retrieval_audit()["query"].as_str())
            .unwrap_or_default();
        let color = if score == Score::Fallback {
            p.amber
        } else {
            p.blue
        };
        let mut caption = notice(score).to_owned();
        if result_base(&self.analysis.key) == "semantic_rerank" {
            caption.push_str("（初排）");
        }
        if !query.is_empty() {
            caption.push_str(&format!("   ·   {query}"));
        }
        row()
            .flex_shrink_0()
            .gap(px(6.))
            .on_children_prepainted(|_bounds, _, _cx| {
                #[cfg(feature = "capture")]
                if let Some(button) = _bounds.last() {
                    gpui_liquid_glass::capture::record("retrieval-details", &[*button], _cx);
                }
            })
            .child(icon(Icon::Info, 14., color))
            .child(text(caption, 12., color).flex_1().min_w_0().truncate())
            .child(
                link("retrieval-details", "计分与前十对照", p)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| s.retrieval_details(w, cx))),
            )
    }
    fn retrieval_details(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let mut fields = vec![Item::note("怎么看", GUIDE)];
        let key = &self.analysis.key;
        let records = (0..self.record_count().min(10))
            .filter_map(|i| self.record(i).map(|v| v.into_owned()))
            .collect::<Vec<_>>();
        let project = self.project().filter(|_| self.analysis.quick.is_none());
        let trace = project
            .and_then(Project::latest)
            .map_or(&Value::Null, |run| &run["execution_plan"]);
        let count = project
            .and_then(|p| p.result_counts.get(key))
            .copied()
            .unwrap_or_else(|| self.record_count());
        let current = ranking(trace, key, count, &records);
        let mut compared = false;
        if let Some(p) = project {
            for (other, n) in &p.result_counts {
                if other == key || result_base(other) != result_base(key) {
                    continue;
                }
                let group = ranking(trace, other, *n, rows(&p.results[other]));
                compare(&mut fields, ["当前查询", "对照查询"], &current, &group);
                compared = true;
            }
        }
        if !compared {
            fields.push(Item::note(
                "当前查询前十名",
                ranking_lines("当前查询", &current).join("\n"),
            ));
            fields.push(Item::note(
                "怎么添加对照查询",
                "在语义检索向导中每行输入一个问题，或在运行记录中选择两次运行进行对比。",
            ));
        }
        fields.push(Item::note("排名融合分（RRF）", FORMULA));
        self.show(Form::new("检索计分与前十对照", fields), w, cx);
    }
    pub(crate) fn search_comparison(fields: &mut Vec<Item>, pairs: &Value) {
        if rows(pairs).is_empty() {
            return;
        }
        fields.push(Item::note("检索前十对照", GUIDE));
        for pair in rows(pairs) {
            let (a, b) = (&pair["left"], &pair["right"]);
            if !a.is_null() && !b.is_null() {
                compare(fields, ["左侧运行", "右侧运行"], a, b);
            } else if !a.is_null() {
                fields.push(Item::note(
                    "仅左侧有此节点",
                    ranking_lines("左侧运行", a).join("\n"),
                ));
            } else if !b.is_null() {
                fields.push(Item::note(
                    "仅右侧有此节点",
                    ranking_lines("右侧运行", b).join("\n"),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{compare, difference, label, method};
    use serde_json::json;
    #[test]
    fn compare_visible_methods_and_distinct_units_without_subtracting_scores() {
        let a = json!({"hits":[{"unit_id":"D1-1","rank":1,"search_method":"bm25_rrf"},{"unit_id":"D1-2","rank":2}]});
        let b = json!({"hits":[{"unit_id":"D1-2","rank":1,"search_method":"cosine","hybrid_requested":true,"lexical_matches":0}]});
        let text = difference(&a, &b);
        assert!(text.contains("回退") && text.contains("D1-2 2→1") && text.contains("移出 1"));
        assert_eq!(label(method(&a)), "排名融合分");
        assert_eq!(label(method(&b)), "余弦相似度");
        let mut fields = Vec::new();
        compare(&mut fields, ["先", "后"], &a, &b);
        let rows = fields.last().unwrap().value.lines().collect::<Vec<_>>();
        assert_eq!(rows.len(), 4);
        assert!(rows[0].starts_with("先") && rows[0].contains("\t后"));
        assert!(rows[3].ends_with("\t—"));
    }

    #[test]
    fn changed_weights_are_visible_even_when_the_method_is_unchanged() {
        let a = json!({"audit":{"method":"bm25_rrf","k1":1.2,"semantic_weight":1}});
        let b = json!({"audit":{"method":"bm25_rrf","k1":1.2,"semantic_weight":2}});
        assert_eq!(difference(&a, &b), "语义权重有变化，请比较名次。");
    }
}
