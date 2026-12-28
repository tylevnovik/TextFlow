//! Replay the actual token projection feeding a count. A pair contributes
//! once per window, including the shorter windows at document end.
use super::*;
use textflow_compute::{Focus, FocusVocabulary, Projection, Report, result_base};

#[derive(Default)]
pub(crate) struct Basis {
    pub key: String,
    pub window: Option<usize>,
    pub focus: Option<FocusVocabulary>,
    pub(super) tokens_only: bool,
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
        let focus = if let Some(table) = options["candidates"].as_str() {
            let cfg: Focus = serde_json::from_value(options["focus"].clone())?;
            let candidates: Vec<Candidate> = archive_table(source, run, table)?;
            Some(match result_base(table) {
                "keyword_result" => {
                    cfg.vocabulary(
                        candidates
                            .iter()
                            .filter(|v| !cfg.project_keywords_only || v.scope == "project")
                            .map(|v| v.keyword.as_str()),
                    )
                    .1
                }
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
            focus,
            tokens_only: super::phrases::tokens_only(&run["execution_plan"], key),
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
            window: (key == "cooccurrence_table").then_some(report.options.cooccurrence_window),
            focus,
            tokens_only: !report.options.keep_original_order,
            expected: p["expected_count"].as_u64(),
        }
    }

    pub fn verify(&self, n: usize) -> Result<()> {
        if self.window.is_some()
            && let Some(expected) = self.expected
        {
            ensure!(
                n as u64 == expected,
                "重建得到 {n} 个窗口，与所选表的 {expected} 次不一致。请核对运行记录和聚焦设置"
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
    let mut plain = vec![];
    GzDecoder::new(bytes.as_slice()).read_to_end(&mut plain)?;
    let data: Vec<T> = serde_json::from_slice(&plain).with_context(|| format!("无法读取 {key}"))?;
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
