//! A YAKE candidate can be supported by several fields of one document.
//! Replay only the fields recorded on that document's selected result.
//! Older runs lack this evidence and retain the original token-only lookup.
use super::{Document, Passage, ProjectSource, field, phrases, rows, windows};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::Range;
use textflow_compute::{Report, result_base, title_from_filename, yake_field_tokens};

type Selection = HashMap<String, String>;

fn separate(details: &Value) -> bool {
    details["keyword_method"] == "yake" && details["field_boundaries"] == "separate"
}

pub(super) fn quick(report: &Report, p: &Value) -> Option<Selection> {
    let needle = p["target"]["term"].as_str()?;
    if p["result_key"] != "keyword_result"
        || !separate(&report.operations.get("keyword_extraction")?.details)
    {
        return None;
    }
    Some(
        report
            .tables
            .keyword_result
            .iter()
            .filter(|row| row.keyword.as_ref() == needle)
            .filter_map(|row| {
                Some((
                    row.doc_id.as_ref()?.to_string(),
                    row.source_fields.to_owned(),
                ))
            })
            .collect(),
    )
}

#[derive(Deserialize)]
struct Evidence {
    doc_id: Option<String>,
    keyword: String,
    source_fields: String,
}

pub(super) fn archived(
    source: &ProjectSource,
    run: &Value,
    p: &Value,
) -> Result<Option<Selection>> {
    let key = field(p, "result_key");
    if result_base(key) != "keyword_result"
        || !phrases::details(&run["execution_plan"], key).is_some_and(separate)
    {
        return Ok(None);
    }
    let needle = field(&p["target"], "term");
    let data: Vec<Evidence> = windows::archive_table(source, run, key)?;
    let selected = data
        .into_iter()
        .filter(|row| row.keyword == needle)
        .filter_map(|row| Some((row.doc_id?, row.source_fields)))
        .collect();
    Ok(Some(selected))
}

// The stored corpus uses top-level metadata columns. Compute's internal
// projection groups those columns under metadata for a smaller working set.
pub(super) fn originals(bytes: &[u8]) -> Result<Vec<Document>> {
    #[derive(Deserialize)]
    struct Original {
        #[serde(flatten)]
        document: Document,
        keyword_field: Option<String>,
        #[serde(default)]
        extra_metadata: Value,
    }
    let saved: Vec<Original> = serde_json::from_slice(bytes).context("无法读取关键词来源快照")?;
    Ok(saved
        .into_iter()
        .map(|row| {
            let mut doc = row.document;
            if let Some(keywords) = row.keyword_field {
                doc.metadata["keyword_field"] = keywords.into();
            }
            if row.extra_metadata.is_object() {
                doc.metadata["extra_metadata"] = row.extra_metadata;
            }
            doc
        })
        .collect())
}

fn source_name(label: &str, name: &str) -> String {
    if name.is_empty() || name == label {
        label.to_owned()
    } else {
        format!("{label} · {name}")
    }
}

#[derive(Debug)]
pub(super) struct Column {
    pub label: String,
    pub range: Range<usize>,
}

pub(super) fn body(doc: &Document) -> (String, Vec<Column>) {
    let extra = &doc.metadata["extra_metadata"];
    let names = rows(&extra["_body_fields"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let label = source_name("正文", &names.join("、"));
    let offsets = rows(&extra["_body_breaks"]);
    if offsets.is_empty() || names.len() != offsets.len() + 1 {
        return (label, Vec::new());
    }
    let raw = doc.raw_text.as_deref().unwrap_or_default();
    let delimiter = field(extra, "_body_delimiter");
    let mut ranges = Vec::with_capacity(names.len());
    let mut start = 0;
    for (index, name) in names.into_iter().enumerate() {
        let end = offsets.get(index).map_or(raw.len(), |v| {
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or_default()
        });
        let Some(part) = raw.get(start..end) else {
            return (label, Vec::new());
        };
        let text = if index < offsets.len() {
            part.strip_suffix(delimiter).unwrap_or(part)
        } else {
            part
        };
        let left = start + text.len() - text.trim_start().len();
        let right = start + text.trim_end().len();
        if left >= right {
            return (label, Vec::new());
        }
        ranges.push(Column {
            label: source_name("正文", name),
            range: left..right,
        });
        start = end;
    }
    (label, ranges)
}

pub(super) fn body_hits(
    query: &phrases::Keyword,
    tokens: &[String],
    source: Option<&str>,
    single: bool,
) -> Result<(Vec<usize>, Vec<u8>)> {
    let (positions, widths) = query.hits(tokens, source)?;
    if !positions.is_empty() {
        if !single {
            return Ok((positions, widths));
        }
        return Ok(positions
            .into_iter()
            .zip(widths)
            .filter(|&(_, n)| n == 1)
            .unzip());
    }
    // YAKE can split a retained compound (solar_energy) or normalize an
    // apostrophe. Recover the hit within the *retained* token, preserving
    // the original ordinal for the reader and CSV.
    let mut parts = Vec::with_capacity(tokens.len());
    let mut origins = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        for part in yake_field_tokens(token) {
            parts.push(part);
            origins.push(index);
        }
    }
    let (positions, widths) = query.hits(&parts, source)?;
    let mut hits = Vec::new();
    let mut spans = Vec::new();
    for (at, n) in positions.into_iter().zip(widths) {
        let first = origins[at];
        let last = origins[at + usize::from(n) - 1];
        if (!single || first == last) && hits.last() != Some(&first) {
            hits.push(first);
            spans.push(u8::try_from(last - first + 1)?);
        }
    }
    Ok((hits, spans))
}

pub(super) fn metadata(
    doc: &Document,
    id: &str,
    fields: &str,
    query: &phrases::Keyword,
) -> Result<Vec<Passage>> {
    let extra = &doc.metadata["extra_metadata"];
    let title = doc.title.as_deref().unwrap_or_default();
    let mut output = Vec::new();
    for key in fields.split('+') {
        let (original, label) = match key {
            "title" if !title_from_filename(title, extra) => {
                (title, source_name("标题", field(extra, "_title_field")))
            }
            "keyword_field" => (
                field(&doc.metadata, "keyword_field"),
                source_name("导入关键词", field(extra, "_keyword_field")),
            ),
            _ => continue,
        };
        let tokens = yake_field_tokens(original);
        let (positions, widths) = query.hits(&tokens, None)?;
        if !positions.is_empty() {
            output.push(Passage {
                id: id.to_owned(),
                title: if title.trim().is_empty() { id } else { title }.to_owned(),
                year: doc.year,
                source: doc.source.clone().unwrap_or_default(),
                keyword_source: label,
                original: original.to_owned(),
                tokens,
                positions,
                widths,
                ..Default::default()
            });
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::super::{Basis, Target, collect, prefixes};
    use super::*;
    use serde_json::json;

    #[test]
    fn compound_parts_retain_the_body_token_number() -> Result<()> {
        let mut basis = Basis::default();
        basis.key = "keyword_result".into();
        let row = json!({"scope":"project","keyword":"energy storage"});
        let target = Target::for_row("keyword_result", &row).unwrap();
        let query = phrases::Keyword::for_target(&basis, &target).unwrap();
        let tokens = ["first", "solar_energy", "storage"].map(String::from);
        assert_eq!(
            body_hits(&query, &tokens, Some("first solar energy storage"), false)?,
            (vec![1], vec![2])
        );
        assert!(body_hits(&query, &tokens, None, true)?.0.is_empty());
        Ok(())
    }

    #[test]
    fn a_repeated_term_keeps_its_own_column_and_original_for_each_hit() -> Result<()> {
        let original = "solar battery | solar storage";
        let report = textflow_compute::analyze(serde_json::from_value(json!({
            "stage":"filtered",
            "documents":[{"doc_id":"a","title":"Solar","raw_text":original,
                "filtered_tokens":["solar","battery","solar","storage"],
                "metadata":{"keyword_field":"Solar, Energy","extra_metadata":{
                    "_body_fields":["摘要","附录"],"_body_breaks":[16],"_body_delimiter":" | "
                }}}],
            "options":{"keywords":true,"include_tokens":true,"keyword_method":"yake"}
        }))?)?;
        let row = report
            .tables
            .keyword_result
            .iter()
            .find(|r| r.scope == "project" && r.keyword.as_ref() == "solar")
            .unwrap();
        assert_eq!(row.source_fields, "title+filtered_tokens+keyword_field");
        let target = Target::for_row("keyword_result", &json!(row)).unwrap();
        let p = json!({"result_key":"keyword_result","target":target});
        let docs = originals(&serde_json::to_vec(&json!([{"doc_id":"a","title":"Solar",
        "raw_text":original,"keyword_field":"Solar, Energy","extra_metadata":{
            "_body_fields":["摘要","附录"],"_body_breaks":[16],"_body_delimiter":" | "
        }}]))?)?;
        let data = collect(
            target,
            None,
            docs,
            &Basis::quick(&report, &p),
            prefixes::quick(&report, "keyword_result")?,
        )?;
        assert_eq!(data.occurrences, 4);
        assert_eq!(data.documents.len(), 3);
        let body = &data.documents[0];
        assert_eq!(body.positions, [0, 2]);
        assert_eq!(body.source_at(0), "正文 · 摘要");
        assert_eq!(body.source_at(1), "正文 · 附录");
        for (i, part) in ["solar battery", "solar storage"].into_iter().enumerate() {
            assert_eq!(body.original_at(i), part);
            assert_eq!(body.snippet(i, None, 200).text, part);
        }
        Ok(())
    }
}
