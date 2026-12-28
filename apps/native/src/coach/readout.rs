//! Read only the in-memory result projections and archived run summaries.
//! The regular concordance worker retrieves the original text from the run.
use super::lexicon::phrase;
use crate::{Context, Page, Studio, Value, Window, clip, field, rows};
use anyhow::{Context as _, Result, ensure};
use textflow_core::result_key;

const KEYWORDS: &str = "keyword_result";

pub(crate) fn key(course: usize) -> &'static str {
    match course {
        0 => "frequency_table",
        1 => "cooccurrence_table",
        2 => "institution_keyword_cooccurrence",
        _ => "",
    }
}

fn table<'a>(run: &'a Value, name: &str) -> Option<&'a Value> {
    if name.is_empty() || run["status"] != "completed" || field(run, "run_id").is_empty() {
        return None;
    }
    rows(&run["artifacts"])
        .iter()
        .find(|a| a["kind"] == "table" && a["result_key"] == name && a["run_id"] == run["run_id"])
}

fn keywords_for(run: &Value, tables: &Value, row: &Value) -> Option<usize> {
    // An institution/year aggregate is not a concordance target. Join a real
    // document-level keyword to the *archived* input, never today's metadata.
    let outputs = &run["execution_plan"]["analysis_outputs"];
    if outputs[KEYWORDS]["route"] != outputs[key(2)]["route"]
        || outputs[KEYWORDS]["pass"] != outputs[key(2)]["pass"]
        || field(row, "institution").is_empty()
        || field(row, "keyword").is_empty()
    {
        return None;
    }
    let input = rows(&run["node_runs"])
        .iter()
        .find(|n| n["node_type"] == "corpus_input")?;
    let docs = rows(&input["output_previews"]["corpus"]["rows"]);
    rows(&tables[KEYWORDS])
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            candidate["scope"] == "doc"
                && candidate["keyword"] == row["keyword"]
                && !field(candidate, "doc_id").is_empty()
                && docs.iter().any(|doc| {
                    doc["doc_id"] == candidate["doc_id"]
                        && doc["institution"] == row["institution"]
                        && (row["year"].is_null() || doc["year"] == row["year"])
                })
        })
        .min_by_key(|(_, candidate)| candidate["doc_id"] != "R01")
        .map(|(index, _)| index)
}

fn pair(row: &Value) -> bool {
    let a = field(row, "term_a");
    let b = field(row, "term_b");
    (a == phrase(1) && b == "电池") || (b == phrase(1) && a == "电池")
}

// Both indices refer to actual table rows. The third course needs a separate
// document keyword for Ctrl+E, even when its aggregate has only one match.
fn representative(run: &Value, tables: &Value, course: usize) -> Option<(usize, usize)> {
    if table(run, key(course))?["row_count"].as_u64()? == 0 {
        return None;
    }
    let evidence = if course == 2 { KEYWORDS } else { key(course) };
    if course == 2 {
        table(run, evidence)?;
    }
    let route = run["execution_plan"]["analysis_outputs"][evidence]["route"]
        .as_u64()
        .unwrap_or(1);
    table(
        run,
        &result_key("filtered_documents", usize::try_from(route).ok()?),
    )?;
    let results = rows(&tables[key(course)]);
    if course == 2 {
        // Prefer the protected phrase. With fewer keywords per document it
        // may drop out of the preview, so keep a traceable alternative.
        return results
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let doc = keywords_for(run, tables, row)?;
                Some((i, doc))
            })
            .min_by_key(|&(i, doc)| {
                (
                    results[i]["keyword"] != phrase(2),
                    results[i]["institution"] != "清源生态研究院",
                    tables[KEYWORDS][doc]["doc_id"] != "R01",
                )
            });
    }
    let i = results.iter().position(|r| {
        if course == 0 {
            r["term"] == phrase(0)
        } else {
            pair(r)
        }
    })?;
    Some((i, i))
}

fn target(s: &Studio, course: usize) -> Option<(usize, usize)> {
    let p = s.project()?;
    representative(p.latest()?, &p.results, course)
}

pub(super) fn select(
    s: &mut Studio,
    name: &str,
    index: usize,
    w: &mut Window,
    cx: &mut Context<Studio>,
) -> Result<()> {
    // choose_result preserves a quick-statistics session by design. Leave it
    // first so the lesson never reads a similarly named temporary projection.
    if s.analysis.quick.is_some() {
        s.go(Page::Overview, w, cx);
    }
    s.choose_result(name.to_owned(), w, cx);
    // Keep the lookup visible. Use the keyword in the aggregate table and
    // the document ID in the per-document table, as in the manual path.
    if name == key(2) || name == KEYWORDS {
        let word = s
            .cell(
                index,
                if name == KEYWORDS {
                    "doc_id"
                } else {
                    "keyword"
                },
            )
            .as_str()
            .context("缺少关键词或文档编号")?
            .to_owned();
        s.query.clone_from(&word);
        s.search
            .update(cx, |input, cx| input.set_value(word, w, cx));
        s.rebuild_grid(cx);
    }
    let position = s
        .grid
        .items
        .position(index)
        .context("请先展开完整结果表，再核对练习行")?;
    ensure!(s.reveal_result_row(index), "请先切回结果表，再核对练习行");
    s.grid.items.select_at(position);
    cx.notify();
    Ok(())
}

pub(super) fn showing(s: &Studio, name: &str, index: usize) -> bool {
    s.page == Page::Results
        && s.analysis.quick.is_none()
        && s.analysis.comparison.is_none()
        && s.analysis.key == name
        && s.grid.items.selected == Some(index)
        && s.selected()
            .is_some_and(|row| s.project().is_some_and(|p| *row == p.results[name][index]))
}

pub(crate) fn has_result(s: &Studio, course: usize) -> bool {
    s.analysis.evidence.is_none()
        && target(s, course).is_some_and(|(index, _)| {
            showing(s, key(course), index) && (course == 2 || s.evidence_target().is_some())
        })
}

pub(super) fn document_table(s: &Studio) -> bool {
    s.analysis.key == KEYWORDS && s.analysis.quick.is_none() && s.analysis.comparison.is_none()
}

/// Absolute source index, not the visible slot after sorting or searching.
/// Resolving the target neither runs a search nor selects the row.
pub(super) fn exercise_row(s: &Studio, course: usize, evidence: bool) -> Option<usize> {
    if s.page != Page::Results
        || s.grid.job.is_some()
        || s.analysis.quick.is_some()
        || s.analysis.comparison.is_some()
        || s.analysis.evidence.is_some()
    {
        return None;
    }
    let (index, doc) = target(s, course)?;
    let (table, row) = if evidence && course == 2 {
        (KEYWORDS, doc)
    } else {
        (key(course), index)
    };
    (s.analysis.key == table && *s.record(row)? == s.project()?.results[table][row]).then_some(row)
}

pub(super) fn selected_keyword(s: &Studio) -> bool {
    s.grid.items.selected.is_some_and(|index| {
        s.cell(index, "doc_id") == "R01"
            && s.cell(index, "scope") == "doc"
            && s.cell(index, "keyword") == phrase(2)
    })
}

pub(super) fn keyword_hint(s: &Studio) -> String {
    let word = phrase(2);
    if document_table(s) {
        if let Some((_, doc)) = target(s, 2)
            && showing(s, KEYWORDS, doc)
            && s.evidence_target().is_some()
        {
            let id = s.cell(doc, "doc_id");
            return format!(
                "已选中 {} 的单篇关键词「{word}」。按 Ctrl+E 或点「查语境」回到这篇原文。",
                id.as_str().unwrap_or_default()
            );
        }
        if s.query.trim().eq_ignore_ascii_case("R01")
            && let Some(e) = keyword_example(s)
        {
            return format!(
                "在 R01 的单篇记录中找到排第 {} 的「{word}」。向下滚动或用方向键选中，按 Ctrl+E。",
                e.rank
            );
        }
        return format!("搜 R01，选中范围为「单篇」的「{word}」行，按 Ctrl+E 看语境。");
    }
    let explanation = if has_result(s, 2) {
        explain(s, 2)
    } else {
        String::new()
    };
    format!("{explanation}切到「关键词提取」，搜 R01，选「{word}」的单篇行，按 Ctrl+E。")
}

pub(crate) fn has_evidence(s: &Studio, course: usize) -> bool {
    let Some(reader) = s.analysis.evidence.as_ref() else {
        return false;
    };
    let Some((_, doc)) = target(s, course) else {
        return false;
    };
    let data = &reader.data;
    let name = if course == 2 { KEYWORDS } else { key(course) };
    showing(s, name, doc)
        && data.run_id.as_deref().is_some_and(|id| {
            s.project()
                .and_then(|p| p.latest())
                .is_some_and(|r| r["run_id"] == id)
        })
        && data.result_key == name
        && s.evidence_target().as_ref() == Some(&data.target)
        && !data.documents.is_empty()
        && data.occurrences > 0
        && match course {
            0 => s.cell(doc, "tf") == data.occurrences && s.cell(doc, "df") == data.documents.len(),
            1 => data.window.is_some() && s.cell(doc, "cooccurrence_count") == data.occurrences,
            2 => {
                data.documents.len() == 1
                    && data.target.document.as_deref() == Some(data.documents[0].id.as_str())
            }
            _ => false,
        }
}

fn describe(course: usize, row: &Value) -> Option<String> {
    let name = |k| clip(field(row, k), 10);
    Some(match course {
        0 => format!(
            "「{}」出现 {} 次，分布在 {} 篇文档里。同篇重复只算一篇。",
            name("term"),
            row["tf"].as_u64()?,
            row["df"].as_u64()?
        ),
        1 => format!(
            "「{}」和「{}」同在 {} 个窗口中。一篇专利能命中多个窗口。",
            name("term_a"),
            name("term_b"),
            row["cooccurrence_count"].as_u64()?
        ),
        2 => {
            let year = row["year"]
                .as_i64()
                .map(|n| format!("{n} 年"))
                .unwrap_or_default();
            format!(
                "{year}{}有 {} 篇文档选出「{}」作关键词。",
                name("institution"),
                row["cooccurrence_count"].as_u64()?,
                name("keyword")
            )
        }
        _ => return None,
    })
}

pub(crate) fn explain(s: &Studio, course: usize) -> String {
    if has_result(s, course)
        && let Some(text) = s.selected().and_then(|r| describe(course, &r))
    {
        return text;
    }
    "先定位练习里的结果行，再核对次数和原文。".into()
}

// Base the explanation on the document *currently* selected in the reader.
// The numbered exercise is allowed to navigate away from its first example.
fn passage_note(
    course: usize,
    id: &str,
    hits: usize,
    window: Option<usize>,
    rank: Option<u64>,
) -> Option<String> {
    if id.is_empty() || hits == 0 {
        return None;
    }
    let id = clip(id, 10);
    Some(match course {
        0 => format!("{id} 命中 {hits} 次，文档频次只加 1。"),
        1 => format!("{id} 有 {hits} 个命中窗口，窗口宽度为 {} 个词。", window?),
        2 => format!("在 {id} 中，这个词排第 {}。", rank?),
        _ => return None,
    })
}
pub(super) fn current_evidence(s: &Studio, course: usize) -> Option<String> {
    if s.page != Page::Results || !has_evidence(s, course) {
        return None;
    }
    let reader = s.analysis.evidence.as_ref()?;
    let doc = reader.data.documents.get(reader.doc)?;
    let rank = if course == 2 {
        s.selected()?["rank"].as_u64()
    } else {
        None
    };
    passage_note(
        course,
        &doc.id,
        doc.positions.len(),
        reader.data.window,
        rank,
    )
}

// A visible row can establish a rank, but proving absence requires the
// background worker's comparison of both complete archives.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub(super) struct KeywordExample {
    rank: u64,
    pub(super) counts: Option<(u64, u64)>,
}

pub(super) fn keyword_query() -> Value {
    serde_json::json!({"table":key(2),"column":"keyword","value":phrase(2)})
}

pub(super) fn keyword_example(s: &Studio) -> Option<KeywordExample> {
    let p = s.project()?;
    let rank = rows(&p.results[KEYWORDS])
        .iter()
        .find(|r| r["doc_id"] == "R01" && r["scope"] == "doc" && r["keyword"] == phrase(2))?["rank"]
        .as_u64()?;
    Some(KeywordExample { rank, counts: None })
}

fn compare(before: &Value, after: &Value, course: usize) -> Option<String> {
    if before["run_id"] == after["run_id"]
        || field(before, "workflow_id").is_empty()
        || before["workflow_id"] != after["workflow_id"]
    {
        return None;
    }
    let name = key(course);
    let a = table(before, name)?;
    let b = table(after, name)?;
    if field(a, "node_id").is_empty() || a["node_id"] != b["node_id"] {
        return None;
    }
    let (old, new) = (a["row_count"].as_u64()?, b["row_count"].as_u64()?);
    let label = match course {
        0 => "词频表中的词种数",
        1 => "共现表中的词对数",
        2 => "机构关键词表行数",
        _ => return None,
    };
    let mut text = format!("{label}，上次 {old}，本次 {new}。");
    if before["processed_document_count"] != after["processed_document_count"] {
        text.push_str("两次处理篇数不同，请核对输入范围。");
    } else if course == 0 {
        let counts = |run: &Value| {
            let node = rows(&run["node_runs"])
                .iter()
                .find(|n| n["node_id"] == b["node_id"])?;
            let r = rows(&node["output_previews"][name]["rows"])
                .iter()
                .find(|r| r["term"] == phrase(0))?;
            Some((r["tf"].as_u64()?, r["df"].as_u64()?))
        };
        if let (Some(first), Some((tf, df))) = (counts(before), counts(after))
            && first == (tf, df)
        {
            text.push_str(&format!("「{}」仍出现 {tf} 次，覆盖 {df} 篇。", phrase(0)));
        }
    } else if course == 1 && old > 0 && new > 0 {
        // Never treat a missing entry in a five-row preview as a zero.
        let hits = |run: &Value| {
            let node = rows(&run["node_runs"])
                .iter()
                .find(|n| n["node_id"] == b["node_id"])?;
            rows(&node["output_previews"][name]["rows"])
                .iter()
                .find(|r| pair(r))?["cooccurrence_count"]
                .as_u64()
        };
        if let (Some(x), Some(y)) = (hits(before), hits(after)) {
            text.push_str(&format!("电池和液冷板的共现从 {x} 次变为 {y} 次。"));
        }
    }
    Some(text)
}

pub(crate) fn difference(s: &Studio, course: usize) -> Option<String> {
    let book = s.coach.book.as_ref()?;
    let current = s.project()?.latest()?;
    if !book.compared.is_empty() && book.compared != current["run_id"] {
        return None;
    }
    let mut summary = compare(book.baseline(s)?, current, course)?;
    if course == 2
        && let Some(e) = &book.keyword_example
    {
        let keyword = phrase(2);
        if let Some((a, b)) = e.counts {
            summary.push_str(&format!("「{keyword}」从 {a} 行变为 {b} 行。"));
        }
        summary.push_str(&format!("「{keyword}」在 R01 原排第 {}。", e.rank));
    }
    Some(summary)
}

impl Studio {
    pub(crate) fn lesson_comparison(&self, comparison: &Value) -> Option<String> {
        let c = self.coach.active_course()?;
        let before = self.coach.book.as_ref()?.baseline(self)?;
        let after = self.project()?.latest()?;
        if comparison["left_run_id"] != before["run_id"]
            || comparison["right_run_id"] != after["run_id"]
        {
            return None;
        }
        let change = difference(self, c)?;
        let note = match c {
            0 => "最低词频筛掉出现次数少的词。词种减少，并不表示导入的文章变少。",
            1 => "同一篇文章能命中多个窗口。词对总数与某一对词的共现次数是两个指标。",
            _ => "每篇只取前三名后，排名靠后的词会退出统计。回到语料库打开 R01，原文仍保留这个词。",
        };
        Some(format!("{change}\n{note}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn current_document_explains_the_unit_of_measurement() {
        let note = |c, id, n| passage_note(c, id, n, Some(5), Some(7)).unwrap();
        assert_eq!(note(0, "T01", 2), "T01 命中 2 次，文档频次只加 1。");
        assert!(note(0, "T02", 1).starts_with("T02 命中 1 次"));
        assert!(note(1, "P01", 4).contains("4 个命中窗口"));
        assert!(note(2, "R01", 2).contains("第 7"));
        assert!(passage_note(2, "R01", 2, None, None).is_none());
        assert!(passage_note(0, "T02", 0, None, None).is_none());
    }

    fn saved(id: &str, course: usize, count: u64) -> Value {
        let name = key(course);
        json!({
            "workflow_id":"w", "status":"completed", "run_id":id, "processed_document_count":18,
            "artifacts":[
                {"run_id":id,"node_id":"out","kind":"table","result_key":name,"row_count":count},
                {"run_id":id,"kind":"table","result_key":"filtered_documents","row_count":18},
                {"run_id":id,"kind":"table","result_key":"keyword_result","row_count":40}
            ],
            "node_runs":[
                {"node_id":"out","output_previews":{(name):{"rows":[]}}},
                {"node_type":"corpus_input","output_previews":{"corpus":{"rows":[
                    {"doc_id":"A","institution":"清源生态研究院","year":2022},
                    {"doc_id":"B","institution":"清源生态研究院","year":2023}
                ]}}}
            ]
        })
    }

    #[test]
    fn frequency_uses_occurrences_and_document_count_and_requires_the_saved_tokens() {
        let mut run = saved("run", 0, 2);
        let table =
            json!({"frequency_table":[{"term":"换乘"},{"term":"轨道交通","tf":17,"df":13}]});
        assert_eq!(representative(&run, &table, 0), Some((1, 1)));
        let line = describe(0, &table[key(0)][1]).unwrap();
        assert!(line.contains("17 次") && line.contains("13 篇"));
        run["execution_plan"]["analysis_outputs"][key(0)]["route"] = json!(2);
        assert_eq!(representative(&run, &table, 0), None);
        run["artifacts"][1]["result_key"] = json!("filtered_documents__2");
        assert_eq!(representative(&run, &table, 0), Some((1, 1)));
    }

    #[test]
    fn institution_trace_uses_the_correct_document_year_and_analysis_pass() {
        let mut run = saved("run", 2, 2);
        let mut table = json!({
            "institution_keyword_cooccurrence":[
                {"institution":"其他学院","year":2022,"keyword":"雨水花园","cooccurrence_count":5},
                {"institution":"清源生态研究院","year":2022,"keyword":"雨水花园","cooccurrence_count":1}
            ],
            "keyword_result":[
                {"keyword":"雨水花园","scope":"project"},
                {"keyword":"雨水花园","scope":"doc","doc_id":"B"},
                {"keyword":"雨水花园","scope":"doc","doc_id":"A"}
            ]
        });
        assert_eq!(representative(&run, &table, 2), Some((1, 2)));
        let line = describe(2, &table[key(2)][1]).unwrap();
        assert!(line.contains("2022 年") && line.contains("1 篇") && line.contains("雨水花园"));
        run["execution_plan"]["analysis_outputs"][KEYWORDS]["pass"] = json!(2);
        assert!(representative(&run, &table, 2).is_none());
        run["execution_plan"]["analysis_outputs"][key(2)]["pass"] = json!(2);
        table[KEYWORDS][2]["doc_id"] = json!("unrelated");
        assert!(representative(&run, &table, 2).is_none());
    }

    #[test]
    fn institution_trace_finds_r01_even_when_later_years_and_peer_documents_come_first() {
        let mut run = saved("run", 2, 2);
        run["node_runs"][1]["output_previews"]["corpus"]["rows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"doc_id":"R01","institution":"清源生态研究院","year":2022}));
        let tables = json!({
            "institution_keyword_cooccurrence":[
                {"institution":"清源生态研究院","year":2023,"keyword":"雨水花园"},
                {"institution":"清源生态研究院","year":2022,"keyword":"雨水花园"}
            ],
            "keyword_result":[
                {"keyword":"雨水花园","scope":"doc","doc_id":"B"},
                {"keyword":"雨水花园","scope":"doc","doc_id":"A"},
                {"keyword":"雨水花园","scope":"project","doc_id":"R01"},
                {"keyword":"雨水花园","scope":"doc","doc_id":"R01"}
            ]
        });
        assert_eq!(representative(&run, &tables, 2), Some((1, 3)));
    }

    #[test]
    fn comparison_distinguishes_total_pairs_from_the_same_pair_in_each_preview() {
        let mut history = [saved("a", 1, 117), saved("b", 1, 62)];
        let name = key(1);
        history[0]["node_runs"][0]["output_previews"][name]["rows"] = json!([
            {"term_a":"电池","term_b":"液冷板","cooccurrence_count":24}
        ]);
        let before = compare(&history[0], &history[1], 1).unwrap();
        assert!(before.contains("117") && before.contains("62") && !before.contains("24"));
        history[1]["node_runs"][0]["output_previews"][name]["rows"] = json!([
            {"term_a":"接头","term_b":"密封","cooccurrence_count":11},
            {"term_a":"液冷板","term_b":"电池","cooccurrence_count":8}
        ]);
        assert!(
            compare(&history[0], &history[1], 1)
                .unwrap()
                .contains("24 次变为 8 次")
        );
        history[1]["artifacts"][0]["node_id"] = json!("other");
        assert!(compare(&history[0], &history[1], 1).is_none());
        history[1]["artifacts"][0]["node_id"] = json!("out");
        history[0]["status"] = json!("failed");
        assert!(compare(&history[0], &history[1], 1).is_none());
    }
}
