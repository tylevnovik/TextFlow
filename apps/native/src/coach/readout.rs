//! Read only the in-memory result projections and archived run summaries.
//! The regular concordance worker retrieves the original text from the run.
use super::lexicon::phrase;
use crate::{Page, Studio, Value, clip, field, results::result_name, rows};
use std::collections::BTreeMap;

use textflow_core::{concordance::Passage, result_key};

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
        .find(|(_, candidate)| {
            candidate["scope"] == "doc"
                && candidate["keyword"] == row["keyword"]
                && candidate["doc_id"] == "R01"
                && docs.iter().any(|doc| {
                    doc["doc_id"] == candidate["doc_id"]
                        && doc["institution"] == row["institution"]
                        && row["year"].is_number()
                        && doc["year"] == row["year"]
                })
        })
        .map(|(index, _)| index)
}

fn pair(row: &Value) -> bool {
    let a = field(row, "term_a");
    let b = field(row, "term_b");
    (a == phrase(1) && b == "动力电池") || (b == phrase(1) && a == "动力电池")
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
        // Derive the issuing authority and year from R01 in the archived
        // input. Do not pick another authority's row with the same keyword.
        return results
            .iter()
            .enumerate()
            .filter(|(_, r)| r["keyword"] == phrase(2))
            .find_map(|(i, row)| {
                let doc = keywords_for(run, tables, row)?;
                Some((i, doc))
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

pub(super) fn showing(s: &Studio, name: &str, index: usize) -> bool {
    s.page == Page::Results
        && s.analysis.quick.is_none()
        && s.analysis.comparison.is_none()
        && s.analysis.key == name
        && s.grid.items.selected == Some(index)
        && s.grid.items.position(index).is_some()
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
    document_table(s)
        && target(s, 2).is_some_and(|(_, index)| showing(s, KEYWORDS, index))
        && s.evidence_target().is_some()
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
            1 => {
                data.window.is_some()
                    && s.cell(doc, "cooccurrence_count") == data.occurrences
                    && s.cell(doc, "document_support") == data.documents.len()
            }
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
            "「{}」出现 {} 次，分布在 {} 条材料里。",
            name("term"),
            row["tf"].as_u64()?,
            row["df"].as_u64()?
        ),
        1 => format!(
            "「{}」和「{}」在 {} 个窗口中共现，涉及 {} 条材料。",
            name("term_a"),
            name("term_b"),
            row["cooccurrence_count"].as_u64()?,
            row["document_support"].as_u64()?
        ),
        2 => {
            let year = row["year"]
                .as_i64()
                .map(|n| format!("{n} 年"))
                .unwrap_or_default();
            format!(
                "{year}{}有 {} 条材料提取出「{}」。",
                field(row, "institution"),
                row["cooccurrence_count"].as_u64()?,
                name("keyword")
            )
        }
        _ => return None,
    })
}

// Totals are meaningful only with the whole table in memory. The initial
// project preview may contain just 50 rows and omit entire institutions.
fn complete_size(s: &Studio, name: &str) -> Option<usize> {
    let total = *s.project()?.result_counts.get(name)?;
    (s.page == Page::Results
        && s.analysis.key == name
        && s.analysis.quick.is_none()
        && s.analysis.comparison.is_none()
        && total > 0
        && s.record_count() == total)
        .then_some(total)
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub(super) struct Tally {
    rows: u64,
    institutions: BTreeMap<String, u64>,
}

impl Tally {
    fn collect<'a>(records: impl Iterator<Item = (&'a str, &'a Value)>) -> Option<Self> {
        let mut tally = Self {
            rows: 0,
            institutions: BTreeMap::new(),
        };
        for (name, count) in records {
            if name.is_empty() {
                return None;
            }
            let n = tally.institutions.entry(name.to_owned()).or_default();
            *n = n.checked_add(count.as_u64()?)?;
            tally.rows += 1;
        }
        (tally.rows > 0).then_some(tally)
    }

    fn list(&self) -> String {
        let mut groups: Vec<_> = self.institutions.iter().collect();
        groups.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        groups
            .iter()
            .map(|(name, n)| format!("{name} {n} 条"))
            .collect::<Vec<_>>()
            .join("、")
    }

    fn units(&self) -> String {
        format!(
            "{} 行按机关和年份分组，涉及 {} 个发布机关、{} 条材料。",
            self.rows,
            self.institutions.len(),
            self.clauses()
        )
    }

    fn clauses(&self) -> u64 {
        self.institutions.values().sum()
    }

    /// A preview is sufficient only if the comparison worker verified the
    /// same number of matches in the complete archived table.
    fn verified_projection(table: &Value, expected: u64) -> Option<Self> {
        Self::collect(
            rows(table)
                .iter()
                .filter(|r| r["keyword"] == phrase(2))
                .map(|r| (field(r, "institution"), &r["cooccurrence_count"])),
        )
        .filter(|t| t.rows == expected)
    }
}

pub(super) fn institution_tally(s: &Studio) -> Option<Tally> {
    let n = complete_size(s, key(2))?;
    Tally::collect(
        (0..n)
            .filter(|&i| s.cell(i, "keyword") == phrase(2))
            .map(|i| {
                (
                    s.cell(i, "institution").as_str().unwrap_or_default(),
                    s.cell(i, "cooccurrence_count"),
                )
            }),
    )
}

pub(super) fn keyword_scope(s: &Studio) -> Option<String> {
    let n = complete_size(s, KEYWORDS)?;
    let mut docs = 0;
    for i in 0..n {
        match s.cell(i, "scope").as_str()? {
            "doc" => docs += 1,
            "project" => (),
            _ => return None,
        }
    }
    Some(format!(
        "「关键词提取」共 {n} 行，单篇 {docs} 行、项目 {} 行。",
        n - docs
    ))
}

pub(super) fn keyword_totals(s: &Studio) -> Option<String> {
    let example = s.coach.book.as_ref()?.keyword_example.as_ref()?;
    Some(example.tally.as_ref()?.units())
}

pub(super) fn threshold_hint(s: &Studio, course: usize) -> String {
    if course == 0
        && let Some(pr) = s.project()
        && let Some(row) = rows(&pr.results[key(0)])
            .iter()
            .find(|row| matches!(row["tf"].as_u64(), Some(1 | 2)) && !field(row, "term").is_empty())
    {
        return format!(
            "「{}」出现了 {} 次。提高最小词频后，查一下这个词是否还在表里。",
            clip(field(row, "term"), 12),
            row["tf"]
        );
    }
    super::COURSES[course].change.into()
}

fn first_keywords(keywords: &Value) -> Option<String> {
    let mut names = Vec::new();
    for rank in 1..=3 {
        let row = rows(keywords)
            .iter()
            .find(|r| r["scope"] == "doc" && r["doc_id"] == "R01" && r["rank"] == rank)?;
        let name = row["keyword"].as_str()?;
        if name.is_empty() {
            return None;
        }
        names.push(name);
    }
    Some(names.join("、"))
}

pub(super) fn export_note(s: &Studio, course: usize) -> String {
    let Some(pr) = s.project() else {
        return String::new();
    };
    let data = rows(&pr.results[key(course)]);
    match course {
        0 if let Some(row) = data.iter().find(|r| r["term"] == phrase(0))
            && let (Some(tf), Some(df)) = (row["tf"].as_u64(), row["df"].as_u64()) =>
        {
            format!(
                "「{}」出现 {tf} 次，涉及 {df} 条材料。标题也计入词频。",
                phrase(0)
            )
        }
        1 if let Some(row) = data.iter().find(|r| pair(r))
            && let Some(count) = row["cooccurrence_count"].as_u64() =>
        {
            format!(
                "窗口缩到 2 后，「动力电池」和「{}」相邻共现 {count} 次。",
                phrase(1)
            )
        }
        2 if let Some(top) = first_keywords(&pr.results[KEYWORDS]) => {
            format!("R01 前三名为「{top}」。此表按发布机关和年份汇总。")
        }
        _ => "核对表名、行数和本次参数，再保存完整数据。".into(),
    }
}

pub(crate) fn explain(s: &Studio, course: usize) -> String {
    if has_result(s, course)
        && let Some(text) = s.selected().and_then(|r| describe(course, &r))
    {
        if course == 2
            && let Some(tally) = institution_tally(s)
        {
            return format!("{text}按机关合计，{}。", tally.list());
        }
        return text;
    }
    "先定位练习里的结果行，再核对次数和原文。".into()
}

/// In overlapping windows, the nearest pair is what matters for width two.
/// Inspect the filtered tokens that the reader actually highlights.
fn pair_gap(window: &[String]) -> Option<&[String]> {
    let mut previous: Option<(usize, &str)> = None;
    let mut closest: Option<&[String]> = None;
    for (i, word) in window.iter().map(String::as_str).enumerate() {
        if word != "动力电池" && word != phrase(1) {
            continue;
        }
        if let Some((j, last)) = previous
            && last != word
        {
            let gap = &window[j + 1..i];
            if closest.is_none_or(|current| gap.len() < current.len()) {
                closest = Some(gap);
            }
        }
        previous = Some((i, word));
    }
    closest
}

fn gap_at(doc: &Passage, hit: usize) -> Option<&[String]> {
    let start = *doc.positions.get(hit)?;
    pair_gap(doc.tokens.get(start..doc.hit_end(start))?)
}

fn first_adjacent(doc: &Passage) -> Option<usize> {
    (0..doc.positions.len()).find(|&i| gap_at(doc, i).is_some_and(<[String]>::is_empty))
}

/// Follow the reader itself. A user may go straight to a different document
/// or workflow instead of walking through the first overlapping windows.
pub(super) fn next_hit(s: &Studio, course: usize) -> bool {
    let Some(reader) = s
        .analysis
        .evidence
        .as_ref()
        .filter(|r| r.doc == 0 && has_evidence(s, course))
    else {
        return false;
    };
    let doc = &reader.data.documents[0];
    match course {
        0 => reader.occurrence == 0 && doc.positions.len() > 1,
        1 => first_adjacent(doc).is_some_and(|i| reader.occurrence < i),
        _ => false,
    }
}

fn reading_cue(course: usize, doc: &Passage, hit: usize) -> String {
    match course {
        0 if let Some(body) = doc
            .original
            .strip_prefix(&doc.title)
            .and_then(|s| s.strip_prefix('\n')) =>
        {
            let word = phrase(0);
            let title_count = doc.title.matches(word).count();
            let body_count = body.matches(word).count();
            if hit == 0 {
                format!("标题有 {title_count} 处，条文有 {body_count} 处。看「原文片段」核对。")
            } else {
                "标题和条文一起统计。按 ↓ 换一条核对。".into()
            }
        }
        1 if let Some(gap) = gap_at(doc, hit) => {
            let n = hit + 1;
            if gap.is_empty() {
                format!("第 {n} 处，过滤后这两个词相邻。窗口宽度设为 2 时也会统计这一次。")
            } else {
                let words = clip(&gap.join("、"), 18);
                if first_adjacent(doc).is_some_and(|i| i > hit) {
                    format!("第 {n} 处，隔着「{words}」。窗口会重叠，继续找相邻处。")
                } else {
                    format!(
                        "第 {n} 处，两词之间隔着「{words}」。改成只统计相邻的两个词后，再回来核对这里。"
                    )
                }
            }
        }
        2 => format!(
            "在「原文片段」里找到「{}」，记下排名，稍后和只保留前三名的结果比较。",
            phrase(2)
        ),
        _ => "按 ↑ ↓ 换一条材料，按 ← → 换一处命中。".into(),
    }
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
        1 => format!("{id} 有 {hits} 个命中窗口，宽度为 {} 个词。", window?),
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
    let note = passage_note(
        course,
        &doc.id,
        doc.positions.len(),
        reader.data.window,
        rank,
    )?;
    Some(format!(
        "{note}{}",
        reading_cue(course, doc, reader.occurrence)
    ))
}

// A visible row can establish a rank, but proving absence requires the
// background worker's comparison of both complete archives.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub(super) struct KeywordExample {
    rank: u64,
    pub(super) counts: Option<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) tally: Option<Tally>,
}

impl KeywordExample {
    fn tallies(&self, s: &Studio) -> Option<(&Tally, Tally)> {
        let (before, after) = self.counts?;
        let first = self.tally.as_ref().filter(|t| t.rows == before)?;
        let last = Tally::verified_projection(&s.project()?.results[key(2)], after)
            .or_else(|| institution_tally(s).filter(|t| t.rows == after))?;
        Some((first, last))
    }
}

pub(super) fn keyword_query() -> textflow_core::engine::RowMatch<'static> {
    textflow_core::engine::RowMatch {
        table: key(2),
        column: "keyword",
        value: phrase(2),
    }
}

pub(super) fn keyword_example(s: &Studio) -> Option<KeywordExample> {
    let p = s.project()?;
    let rank = rows(&p.results[KEYWORDS])
        .iter()
        .find(|r| r["doc_id"] == "R01" && r["scope"] == "doc" && r["keyword"] == phrase(2))?["rank"]
        .as_u64()?;
    Some(KeywordExample {
        rank,
        counts: None,
        tally: None,
    })
}

fn compare(
    before: &Value,
    after: &Value,
    latest_rows: &Value,
    course: usize,
    example_term: Option<&str>,
) -> Option<String> {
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
        0 => "词种",
        1 => "词对",
        2 => "机构、年份和关键词组合",
        _ => return None,
    };
    let mut text = format!(
        "「{}」按{label}计行，上次 {old}，本次 {new}。",
        result_name(name)
    );
    if before["processed_document_count"] != after["processed_document_count"] {
        text.push_str("两次处理的材料条数不同，请核对输入范围。");
    } else if course == 0 {
        let counts = |run: &Value| {
            let node = rows(&run["node_runs"])
                .iter()
                .find(|n| n["node_id"] == b["node_id"])?;
            let r = rows(&node["output_previews"][name]["rows"])
                .iter()
                .find(|r| r["term"] == phrase(0))?;
            Some((
                r["tf"].as_u64()?,
                r["df"].as_u64()?,
                r["retained_tokens"].as_u64(),
            ))
        };
        if let (Some((old_tf, old_df, left)), Some((tf, df, right))) =
            (counts(before), counts(after))
            && (old_tf, old_df) == (tf, df)
        {
            let term = phrase(0);
            if let Some(other) = example_term.filter(|v| !v.is_empty() && *v != term) {
                text.push_str(&format!("弹窗核对「{other}」。另看表中「{term}」一行，"));
            } else {
                text.push_str(&format!("「{term}」"));
            }
            text.push_str(&format!("仍出现 {tf} 次，覆盖 {df} 条。"));
            if let (Some(a), Some(b)) = (left, right)
                && a > 0
                && b > 0
                && a != b
            {
                text.push_str(&format!("占比从 {tf}/{a} 变为 {tf}/{b}。"));
            }
        }
    } else if course == 1 && old > 0 && new > 0 {
        // Never treat a missing entry in a five-row preview as a zero.
        let hits = |run: &Value, projected: &Value| {
            let node = rows(&run["node_runs"])
                .iter()
                .find(|n| n["node_id"] == b["node_id"])?;
            let row = rows(&node["output_previews"][name]["rows"])
                .iter()
                .chain(rows(projected))
                .find(|r| pair(r))?;
            Some((
                row["cooccurrence_count"].as_u64()?,
                row["document_support"].as_u64(),
            ))
        };
        // Only the latest run owns the project table. The baseline must
        // always come from its own archived node, never from today's rows.
        if let (Some((x, docs_before)), Some((y, docs_after))) =
            (hits(before, &Value::Null), hits(after, latest_rows))
        {
            text.push_str(&format!(
                "「动力电池」和「{}」共现从 {x} 次变为 {y} 次。",
                phrase(1)
            ));
            if let (Some(a), Some(b)) = (docs_before, docs_after) {
                text.push_str(&format!("涉及的材料从 {a} 条变为 {b} 条。"));
            }
        }
    }
    Some(text)
}

pub(crate) fn difference(s: &Studio, course: usize) -> Option<String> {
    let book = s.coach.book.as_ref()?;
    let project = s.project()?;
    let current = project.latest()?;
    if book.compared.is_empty() || book.compared != current["run_id"] || !s.coach_imported(course) {
        return None;
    }
    // The general comparison form chooses its own frequency example.
    // Name the word actually on screen instead of assuming it is our row.
    let example = s
        .editor
        .as_ref()
        .filter(|e| e.form.has_role(super::FormRole::RunComparison))
        .and_then(|e| {
            e.form
                .fields
                .iter()
                .find_map(|f| f.label.strip_prefix("词频核对 · "))
        });
    let mut summary = compare(
        book.baseline(s)?,
        current,
        &project.results[key(course)],
        course,
        example,
    )?;
    if course == 2
        && let Some(e) = &book.keyword_example
    {
        let keyword = phrase(2);
        if let Some((a, b)) = e.counts {
            summary.push_str(&format!("「{keyword}」从 {a} 行变为 {b} 行。"));
            if let Some((first, last)) = e.tallies(s) {
                summary.push_str(&format!(
                    "涉及的材料从 {} 条变为 {} 条。",
                    first.clauses(),
                    last.clauses()
                ));
            }
        }
        if e.rank > 3 {
            summary.push_str(&format!("在 R01 原排第 {}，只取前三名就会漏掉。", e.rank));
        } else {
            summary.push_str(&format!("在 R01 原排第 {}。", e.rank));
        }
    }
    Some(summary)
}

pub(super) fn conclusion(s: &Studio, course: usize) -> String {
    let Some(change) = difference(s, course) else {
        return "练习已完成。两次运行的原始结果和参数可在「运行记录」核对。".into();
    };
    match course {
        0 => format!(
            "{}T06 的「轨道交通」只在标题里，T10 只在条文里。",
            export_note(s, 0)
        ),
        1 => format!(
            "共现不一定相邻。P01 标题里两词隔着「回收」，条文里有相邻写法。{}",
            export_note(s, 1)
        ),
        2 => {
            let Some(e) = s
                .coach
                .book
                .as_ref()
                .and_then(|b| b.keyword_example.as_ref())
            else {
                return change;
            };
            if let Some((first, last)) = e.tallies(s) {
                return format!(
                    "每条只取前三名后，「{}」入选的材料从 {} 条变为 {} 条。{}。原文提到它，也未必入选。",
                    phrase(2),
                    first.clauses(),
                    last.clauses(),
                    last.list()
                );
            }
            if let (Some(tally), Some((old, 0))) = (&e.tally, e.counts)
                && old == tally.rows
            {
                return format!(
                    "首轮提取出「{}」的有{}。只取前三名后，表里找不到它，R01 原文仍在。",
                    phrase(2),
                    tally.list()
                );
            }
            change
        }
        _ => change,
    }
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
            0 => "最小词频提高后，参与统计的词变少，原文保留不变。",
            1 => "一条材料能命中多个窗口。表的行数统计词对种数，选中一行能查这对词的共现次数。",
            _ => "每条只取前三名后，排名靠后的词会退出统计。回到语料库打开 R01，仍可查阅原文。",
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
        let note = |c, id, n| passage_note(c, id, n, Some(5), Some(1)).unwrap();
        assert_eq!(note(0, "T01", 2), "T01 命中 2 次，文档频次只加 1。");
        assert!(note(0, "T02", 3).starts_with("T02 命中 3 次"));
        assert!(note(1, "P01", 15).contains("15 个命中窗口"));
        assert!(note(2, "R01", 4).contains("第 1"));
        assert!(passage_note(2, "R01", 2, None, None).is_none());
        assert!(passage_note(0, "T02", 0, None, None).is_none());
    }

    #[test]
    fn reading_follows_the_active_document_and_hit() {
        for (id, head, excerpt) in [("T01", 1, 1), ("T06", 1, 0), ("T08", 1, 3), ("T10", 0, 1)] {
            let cells: Vec<_> = include_str!("../../../../resources/coach/transport.csv")
                .lines()
                .find(|row| row.starts_with(id))
                .unwrap()
                .split(',')
                .collect();
            let mut doc = Passage::default();
            doc.id = id.to_owned();
            doc.title = cells[1].to_owned();
            doc.original = format!("{}\n\n{}", cells[1], cells[2]);
            let note = reading_cue(0, &doc, 0);
            assert!(note.contains(&format!("标题有 {head} 处")));
            assert!(note.contains(&format!("条文有 {excerpt} 处")));
            if head + excerpt > 1 {
                assert_ne!(note, reading_cue(0, &doc, 1));
            }
        }
    }

    #[test]
    fn pair_adjacency_uses_the_actual_filtered_window_in_either_order() {
        let title = ["汽车", "废旧", "动力电池", "回收", "综合利用"].map(String::from);
        let clause = ["建立", "完善", "废旧", "动力电池", "综合利用"].map(String::from);
        assert_eq!(pair_gap(&title).unwrap(), ["回收"]);
        assert!(pair_gap(&clause).unwrap().is_empty());
        assert!(pair_gap(&title[..4]).is_none());
        let mut reversed = title;
        reversed.reverse();
        assert_eq!(pair_gap(&reversed).unwrap(), ["回收"]);
    }

    #[test]
    fn institution_year_rows_authority_count_and_clauses_are_distinct() {
        let one = json!(1);
        let two = json!(2);
        let tally = Tally::collect([("A", &one), ("B", &two), ("A", &two)].into_iter()).unwrap();
        assert_eq!(tally.list(), "A 3 条、B 2 条");
        assert_eq!(
            tally.units(),
            "3 行按机关和年份分组，涉及 2 个发布机关、5 条材料。"
        );
        assert!(Tally::collect([("A", &one), ("", &two)].into_iter()).is_none());
        assert!(Tally::collect([("A", &Value::Null)].into_iter()).is_none());
        assert!(Tally::collect(std::iter::empty()).is_none());
    }

    #[test]
    fn report_agencies_only_after_the_archive_confirms_all_keyword_rows_are_visible() {
        let table = json!([
            {"keyword":"海绵城市","institution":"杭州市人民政府","cooccurrence_count":2},
            {"keyword":"提升","institution":"杭州市人民政府","cooccurrence_count":1},
            {"keyword":"海绵城市","institution":"平凉市人民代表大会常务委员会","cooccurrence_count":2}
        ]);
        assert!(Tally::verified_projection(&table, 3).is_none());
        let last = Tally::verified_projection(&table, 2).unwrap();
        assert_eq!(last.clauses(), 4);
        assert!(last.list().contains("杭州市人民政府 2 条"));
        assert!(last.list().contains("平凉市人民代表大会常务委员会 2 条"));
    }

    #[test]
    fn first_three_terms_are_ranked_for_r01_and_never_borrowed_from_the_project() {
        let mut keywords = json!([
            {"scope":"project","doc_id":"R01","rank":1,"keyword":"项目词"},
            {"scope":"doc","doc_id":"R02","rank":2,"keyword":"另一篇"},
            {"scope":"doc","doc_id":"R01","rank":3,"keyword":"普及"},
            {"scope":"doc","doc_id":"R01","rank":1,"keyword":"海绵城市"},
            {"scope":"doc","doc_id":"R01","rank":2,"keyword":"提升"}
        ]);
        assert_eq!(
            first_keywords(&keywords).as_deref(),
            Some("海绵城市、提升、普及")
        );
        keywords[4]["rank"] = json!(4);
        assert!(first_keywords(&keywords).is_none());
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
                    {"doc_id":"R01","institution":"杭州市人民政府","year":2023},
                    {"doc_id":"R02","institution":"杭州市人民政府","year":2023}
                ]}}}
            ]
        })
    }

    #[test]
    fn frequency_uses_occurrences_and_document_count_and_requires_the_saved_tokens() {
        let mut run = saved("run", 0, 2);
        let table =
            json!({"frequency_table":[{"term":"运营"},{"term":"轨道交通","tf":21,"df":10}]});
        assert_eq!(representative(&run, &table, 0), Some((1, 1)));
        let line = describe(0, &table[key(0)][1]).unwrap();
        assert!(line.contains("21 次") && line.contains("10 条"));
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
                {"institution":"平凉市人民代表大会常务委员会","year":2023,"keyword":"海绵城市","cooccurrence_count":4},
                {"institution":"杭州市人民政府","year":2023,"keyword":"海绵城市","cooccurrence_count":2}
            ],
            "keyword_result":[
                {"keyword":"海绵城市","scope":"project"},
                {"keyword":"海绵城市","scope":"doc","doc_id":"R02"},
                {"keyword":"海绵城市","scope":"doc","doc_id":"R01"}
            ]
        });
        assert_eq!(representative(&run, &table, 2), Some((1, 2)));
        let line = describe(2, &table[key(2)][1]).unwrap();
        assert!(line.contains("2023 年") && line.contains("2 条") && line.contains("海绵城市"));
        assert!(Tally::verified_projection(&table[key(2)], 3).is_none());
        assert_eq!(
            Tally::verified_projection(&table[key(2)], 2)
                .unwrap()
                .clauses(),
            6
        );
        run["execution_plan"]["analysis_outputs"][KEYWORDS]["pass"] = json!(2);
        assert!(representative(&run, &table, 2).is_none());
        run["execution_plan"]["analysis_outputs"][key(2)]["pass"] = json!(2);
        table[KEYWORDS][2]["doc_id"] = json!("unrelated");
        assert!(representative(&run, &table, 2).is_none());
        table[KEYWORDS][2]["doc_id"] = json!("R01");
        table[KEYWORDS][2]["keyword"] = json!("无关关键词");
        table[key(2)][1]["keyword"] = json!("无关关键词");
        assert!(representative(&run, &table, 2).is_none());
    }

    #[test]
    fn institution_trace_finds_r01_even_when_later_years_and_peer_documents_come_first() {
        let run = saved("run", 2, 2);
        let tables = json!({
            "institution_keyword_cooccurrence":[
                {"institution":"杭州市人民政府","year":2024,"keyword":"海绵城市"},
                {"institution":"杭州市人民政府","year":2023,"keyword":"海绵城市"}
            ],
            "keyword_result":[
                {"keyword":"海绵城市","scope":"doc","doc_id":"R02"},
                {"keyword":"提升","scope":"doc","doc_id":"R01"},
                {"keyword":"海绵城市","scope":"project","doc_id":"R01"},
                {"keyword":"海绵城市","scope":"doc","doc_id":"R01"}
            ]
        });
        assert_eq!(representative(&run, &tables, 2), Some((1, 3)));
    }

    #[test]
    fn comparison_distinguishes_the_dialog_example_from_the_selected_frequency_row() {
        let mut first = saved("first", 0, 238);
        let mut last = saved("last", 0, 31);
        for (run, total) in [(&mut first, 546), (&mut last, 294)] {
            run["node_runs"][0]["output_previews"][key(0)]["rows"] = json!([
                {"term":"城市","tf":47,"df":18,"retained_tokens":total},
                {"term":"轨道交通","tf":21,"df":10,"retained_tokens":total}
            ]);
        }
        let note = |term| compare(&first, &last, &Value::Null, 0, term).unwrap();
        let other = note(Some("城市"));
        assert!(other.contains("弹窗核对「城市」。另看表中「轨道交通」一行"));
        assert!(other.contains("仍出现 21 次，覆盖 10 条"));
        assert!(other.contains("21/546") && other.contains("21/294"));
        assert!(!other.contains("47/"));
        for example in [None, Some("轨道交通"), Some("")] {
            let same = note(example);
            assert!(!same.contains("弹窗核对"));
            assert!(same.contains("「轨道交通」仍出现 21 次"));
        }
    }

    #[test]
    fn comparison_distinguishes_pair_counts_from_table_size_and_never_borrows_the_baseline() {
        let mut history = [saved("a", 1, 1023), saved("b", 1, 55)];
        let name = key(1);
        history[0]["node_runs"][0]["output_previews"][name]["rows"] = json!([
            {"term_a":"动力电池","term_b":"综合利用","cooccurrence_count":98,"document_support":18}
        ]);
        let before = compare(&history[0], &history[1], &Value::Null, 1, None).unwrap();
        assert!(before.contains("1023") && before.contains("55") && !before.contains("98 次"));
        // The narrower window moves the target outside the five-row node
        // preview. The projected table still contains the actual latest row.
        let projection = json!([
            {"term_a":"综合利用","term_b":"动力电池","cooccurrence_count":6,"document_support":3}
        ]);
        let note = compare(&history[0], &history[1], &projection, 1, None).unwrap();
        assert!(note.contains("98 次变为 6 次") && note.contains("18 条变为 3 条"));
        history[0]["node_runs"][0]["output_previews"][name]["rows"] = json!([]);
        let missing = compare(&history[0], &history[1], &projection, 1, None).unwrap();
        assert!(!missing.contains("6 次"));
        history[1]["artifacts"][0]["node_id"] = json!("other");
        assert!(compare(&history[0], &history[1], &projection, 1, None).is_none());
        history[1]["artifacts"][0]["node_id"] = json!("out");
        history[0]["status"] = json!("failed");
        assert!(compare(&history[0], &history[1], &projection, 1, None).is_none());
    }
}
