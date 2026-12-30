//! Replay the actual token projection feeding a count. A pair contributes
//! once per window, including the shorter windows at document end.
use super::*;
use textflow_compute::{Focus, FocusVocabulary, Projection, Report, result_base};

#[derive(Default)]
pub(crate) struct Basis {
    pub key: String,
    pub window: Option<usize>,
    pub count_unit: Option<PairUnit>,
    pub cross_sentence: bool,
    pub focus: Option<FocusVocabulary>,
    pub(super) tokens_only: bool,
    pub(super) yake: Option<HashMap<String, String>>,
    expected: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Candidate {
    keyword: String,
    term: String,
    scope: String,
    selected: bool,
}

impl Basis {
    pub fn archived(source: &ProjectSource, run: &Value, p: &Value) -> Result<Self> {
        let key = field(p, "result_key");
        let options = &run["execution_plan"]["count_inputs"][key];
        // Older runs lack the exact projection. Keep the same-document
        // mode explicit instead of silently assuming today's window size.
        let window = options
            .get("window")
            .map(|v| serde_json::from_value::<usize>(v.clone()))
            .transpose()?;
        if let Some(width) = window {
            ensure!(
                (1..=128).contains(&width) && result_base(key) == "cooccurrence_table",
                "共现窗口记录无效"
            );
        }
        let count_unit = options
            .get("cooccurrence_unit")
            .map(|v| serde_json::from_value::<PairUnit>(v.clone()))
            .transpose()?
            .or(window.map(|_| PairUnit::Window));
        ensure!(
            count_unit != Some(PairUnit::Window) || window.is_some(),
            "归档的共现窗口缺少宽度"
        );
        let cross_sentence = options["cross_sentence"].as_bool().unwrap_or(true);
        let window = window.filter(|_| count_unit == Some(PairUnit::Window));
        let focus = if let Some(table) = options["candidates"].as_str() {
            let cfg: Focus = serde_json::from_value(options["focus"].clone())?;
            let candidates: Vec<Candidate> = archive_table(source, run, table)?;
            Some(match result_base(table) {
                "document_keyword_rows" | "project_keyword_rows" => {
                    cfg.vocabulary(candidates.iter().map(|v| v.keyword.as_str()))
                        .1
                }
                "keyword_result" => {
                    cfg.vocabulary(
                        candidates
                            .iter()
                            .filter(|v| !cfg.project_keywords_only || v.scope == "project")
                            .map(|v| v.keyword.as_str()),
                    )
                    .1
                }
                "term_set_rows" => cfg.vocabulary(candidates.iter().map(|v| v.term.as_str())).1,
                "selected_feature_terms" => {
                    cfg.vocabulary(
                        candidates
                            .iter()
                            .filter(|v| !cfg.selected_only || v.selected)
                            .map(|v| v.term.as_str()),
                    )
                    .1
                }
                _ => anyhow::bail!("记录中的聚焦词表类型不受支持"),
            })
        } else {
            None
        };
        Ok(Self {
            key: key.to_owned(),
            window,
            count_unit,
            cross_sentence,
            focus,
            tokens_only: super::phrases::tokens_only(&run["execution_plan"], key),
            yake: super::yake::archived(source, run, p)?,
            expected: p["expected_count"].as_u64(),
        })
    }
    pub fn quick(report: &Report, p: &Value) -> Self {
        let key = field(p, "result_key");
        let projection = match key {
            "frequency_table" => Some(Projection::FrequencyStatistics),
            "term_document_table" => Some(Projection::TermDocumentAnalysis),
            "cooccurrence_table" => Some(Projection::CooccurrenceAnalysis),
            _ => None,
        };
        let focus = report
            .options
            .focus
            .as_ref()
            .filter(|cfg| projection.is_some_and(|v| cfg.consumers.contains(&v)))
            .map(|cfg| cfg.candidates(&report.tables).2);
        Self {
            key: key.to_owned(),
            window: (key == "cooccurrence_table"
                && report.options.tuning.cooccurrence_unit == PairUnit::Window)
                .then_some(report.options.cooccurrence_window),
            count_unit: (key == "cooccurrence_table")
                .then_some(report.options.tuning.cooccurrence_unit),
            cross_sentence: report.options.tuning.cross_sentence,
            focus,
            tokens_only: !report.options.keep_original_order,
            yake: super::yake::quick(report, p),
            expected: p["expected_count"].as_u64(),
        }
    }

    /// Both directions of evidence must use exactly the original sentence
    /// boundaries. Within each segment apply the same optional vocabulary.
    pub fn project_segments(
        &self,
        tokens: &mut Vec<String>,
        raw: Option<&str>,
    ) -> Result<Vec<std::ops::Range<usize>>> {
        let segments = if self.count_unit == Some(PairUnit::Sentence)
            || (self.window.is_some() && !self.cross_sentence)
        {
            textflow_compute::sentence_segments(tokens, raw, &|| Ok(()))?.0
        } else {
            std::iter::once(0..tokens.len()).collect()
        };
        let Some(vocab) = &self.focus else {
            return Ok(segments);
        };
        let mut projected = Vec::with_capacity(segments.len());
        let mut words = std::mem::take(tokens).into_iter();
        for range in segments {
            let index = tokens.len();
            tokens.extend(
                words
                    .by_ref()
                    .take(range.len())
                    .filter(|word| vocab.retains(word)),
            );
            projected.push(index..tokens.len());
        }
        Ok(projected)
    }

    /// The original token indices refer to the unfiltered stream. Compress
    /// each segment independently when a focus vocabulary is present.
    pub fn pair_hits(
        &self,
        tokens: &mut Vec<String>,
        raw: Option<&str>,
        a: &str,
        b: &str,
    ) -> Result<(Vec<usize>, Vec<usize>)> {
        let segments = self.project_segments(tokens, raw)?;
        let mut starts_out = Vec::new();
        let mut ends = Vec::new();
        for range in segments {
            let index = range.start;
            let slice = &tokens[range.clone()];
            if let Some(width) = self.window {
                for i in starts(slice, a, b, width) {
                    starts_out.push(index + i);
                    ends.push((index + i + width).min(range.end));
                }
            } else if slice.iter().any(|t| t == a) && slice.iter().any(|t| t == b) {
                starts_out.push(index);
                ends.push(range.end);
            }
        }
        Ok((starts_out, ends))
    }

    pub fn verify(&self, n: usize) -> Result<()> {
        if self.count_unit.is_some()
            && let Some(expected) = self.expected
        {
            ensure!(
                n as u64 == expected,
                "重建得到 {n} 次共现，与所选表的 {expected} 次不一致。请核对运行记录和聚焦设置"
            );
        }
        Ok(())
    }
}
pub(super) fn archive_table<T: serde::de::DeserializeOwned>(
    source: &ProjectSource,
    run: &Value,
    key: &str,
) -> Result<Vec<T>> {
    let artifact = rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == key && a["kind"] == "table")
        .with_context(|| format!("本次运行没有保存 {key}"))?;
    let (count,bytes):(i64,Vec<u8>)=source.db()?.query_row(
        "SELECT row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1 AND run_id=?2 AND kind='table'",
        [field(artifact,"artifact_id"),field(run,"run_id")],|r| Ok((r.get(0)?,r.get(1)?))
    ).with_context(||format!("找不到原运行中的 {key}"))?;
    let decoder = std::io::BufReader::new(GzDecoder::new(bytes.as_slice()));
    let data: Vec<T> =
        serde_json::from_reader(decoder).with_context(|| format!("无法读取 {key}"))?;
    ensure!(
        data.len() == usize::try_from(count)?,
        "归档表 {key} 数量不一致"
    );
    Ok(data)
}

pub(super) fn starts(tokens: &[String], a: &str, b: &str, width: usize) -> Vec<usize> {
    let (mut next_a, mut next_b) = (usize::MAX, usize::MAX);
    let mut out = Vec::new();
    for (i, term) in tokens.iter().enumerate().rev() {
        if term == a {
            next_a = i
        } else if term == b {
            next_b = i
        }
        if next_a.max(next_b) < i.saturating_add(width) {
            out.push(i)
        }
    }
    out.reverse();
    out
}
#[test]
fn repeated_terms_and_short_tails_count_each_start_once() {
    for terms in [
        "ababa",
        "aaaa",
        "aaab",
        "baaabbb",
        "xxab",
        "axb",
        "aaxbxxxxxaabb",
    ] {
        let row = terms.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        for width in 1..=10 {
            let exact = (0..row.len())
                .filter(|&i| {
                    let window = &row[i..(i + width).min(row.len())];
                    window.iter().any(|t| t == "a") && window.iter().any(|t| t == "b")
                })
                .collect::<Vec<_>>();
            assert_eq!(starts(&row, "a", "b", width), exact);
        }
    }
}

#[test]
fn replay_uses_the_same_sentence_cuts_and_tail_widths_as_live_counting() -> Result<()> {
    let raw = "solar battery storage. Solar battery storage!";
    for (unit, cross, expected) in [
        (PairUnit::Window, true, 5),
        (PairUnit::Window, false, 4),
        (PairUnit::Document, false, 1),
        (PairUnit::Sentence, false, 2),
    ] {
        let request = serde_json::json!({"stage":"filtered","documents":[
            {"doc_id":"a","raw_text":raw,"filtered_tokens":["solar","battery","storage","solar","battery","storage"]}],
            "options":{"cooccurrence":true,"cooccurrence_window":5,"min_cooccurrence":1,
            "tuning":{"cooccurrence_unit":unit,"cross_sentence":cross}}});
        let report = textflow_compute::analyze(serde_json::from_value(request)?)?;
        let pair = report
            .tables
            .cooccurrence_table
            .iter()
            .find(|p| &*p.term_a == "battery" && &*p.term_b == "storage")
            .unwrap();
        assert_eq!(pair.cooccurrence_count, expected);
        let basis = Basis::quick(
            &report,
            &serde_json::json!({"result_key":"cooccurrence_table","expected_count":expected}),
        );
        let target = Target {
            term: "battery".into(),
            second: Some("storage".into()),
            document: None,
        };
        let original = Document {
            doc_id: "a".into(),
            raw_text: Some(raw.into()),
            ..Default::default()
        };
        let words = "solar battery storage solar battery storage"
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let result = collect(target, None, vec![original], &basis, [("a", words)])?;
        let doc = &result.documents[0];
        assert_eq!(result.occurrences, expected);
        if !cross && unit != PairUnit::Document {
            assert_eq!(doc.hit_end(0), 3);
            assert_eq!(doc.hit_end(3), 6);
        }
        assert!(
            doc.positions
                .iter()
                .all(|&i| doc.tokens[i..doc.hit_end(i)].iter().any(|w| w == "battery"))
        );
    }
    Ok(())
}
