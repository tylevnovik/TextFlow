//! Deterministic upstream operations. The selected documents travel through the
//! same request format in Studio and the headless engine. Never change sources.
pub(crate) mod branches;
pub mod changes;
use changes::Log;
pub mod keys;
pub mod metadata;
mod partitions;
mod sampling;
mod selection;

use crate::{Document, StageRun, Tables};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Instant,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "step", content = "config", rename_all = "snake_case")]
pub enum CorpusStep {
    NormalizeMetadata(Metadata),
    DeduplicateDocuments(Dedup),
    SampleCorpus(Sample),
    FilterByMetadata(Filter),
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Metadata {
    institution_aliases_text: String,
    country_aliases_text: String,
    category_aliases_text: String,
    split_delimiters: String,
    keep_first_institution: Option<bool>,
    year_source_field: String,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dedup {
    dedupe_keys_text: String,
    dedupe_keys: Option<Vec<String>>,
    strategy: String,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sample {
    seed: Option<i64>,
    sample_mode: String,
    sample_ratio: Option<f64>,
    sample_size: Option<usize>,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    field: String,
    operator: String,
    values_text: String,
    values: Option<Vec<Value>>,
    conditions: Vec<Filter>,
}
fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn lookup(d: &Document, k: &str) -> Value {
    match k {
        "doc_id" | "id" => json!(d.doc_id),
        "year" => json!(d.year),
        "raw_text" => json!(d.raw_text),
        "title" => json!(d.title),
        "source" => json!(d.source),
        "institution" => json!(d.institution),
        _ if k.contains('.') && d.metadata.get(k).is_none() => {
            k.split('.').fold(&d.metadata, |v, key| &v[key]).clone()
        }
        _ => d
            .metadata
            .get(k)
            .unwrap_or(&d.metadata["extra_metadata"][k])
            .clone(),
    }
}
fn aliases(text: &str) -> Result<HashMap<&str, &str>> {
    let mut values = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line
            .split(if line.contains('\t') { '\t' } else { '|' })
            .map(str::trim);
        let old = parts.next().unwrap_or("");
        let new = parts.next().unwrap_or("");
        ensure!(
            !old.is_empty() && !new.is_empty(),
            "别名表的第 {} 行需要填写原名和新名，用竖线或制表符分隔",
            i + 1
        );
        values.insert(old, new);
    }
    Ok(values)
}

fn normalize(documents: &mut [Document], cfg: &Metadata, tables: &mut Tables) -> Result<()> {
    let institutions = aliases(&cfg.institution_aliases_text)?;
    let categories = aliases(&cfg.category_aliases_text)?;
    let mut countries = aliases(&cfg.country_aliases_text)?;
    for alias in ["CN", "中国", "China"] {
        countries.entry(alias).or_insert("China");
    }
    for alias in ["US", "USA", "美国", "United States"] {
        countries.entry(alias).or_insert("United States");
    }
    let separators = if cfg.split_delimiters.is_empty() {
        ";；|"
    } else {
        cfg.split_delimiters.as_str()
    };
    let year = match cfg.year_source_field.trim() {
        "" => "year",
        name => name,
    };
    let audit = tables.extra.entry("metadata_audit_table").or_default();
    for d in documents {
        if let Some(old) = d.institution.as_deref().filter(|s| !s.trim().is_empty()) {
            let n = if cfg.keep_first_institution == Some(false) {
                usize::MAX
            } else {
                1
            };
            let parts = old
                .split(|c| separators.contains(c))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(n);
            let new = parts
                .map(|s| institutions.get(s).copied().unwrap_or(s))
                .collect::<Vec<_>>()
                .join("; ");
            if old != new {
                audit.push(json!({"doc_id":d.doc_id,"field":"institution","old":old,"new":new}));
                d.institution = Some(new);
            }
        }
        for (field, map) in [
            ("country_or_region", &countries),
            ("category_or_tag", &categories),
        ] {
            let old = &d.metadata[field];
            if let Some(raw) = old.as_str()
                && let Some(&new) = map.get(raw.trim())
                && raw != new
            {
                audit.push(json!({"doc_id":d.doc_id,"field":field,"old":old,"new":new}));
                d.metadata[field] = new.into()
            }
        }
        if year != "year" {
            let raw = lookup(d, year);
            match textflow_files::year_value(&raw) {
                textflow_files::YearValue::Year(y) => {
                    if d.year != Some(y) {
                        audit.push(json!({"doc_id":d.doc_id,"field":"year","old":d.year,"new":y}));
                        d.year = Some(y);
                    }
                }
                textflow_files::YearValue::Unrecognized => audit.push(json!({
                    "doc_id":d.doc_id,"field":"year","source":year,"old":raw,
                    "new":d.year,"warning":"无法确认年份，已保留原值"
                })),
                textflow_files::YearValue::Empty => {}
            }
        }
    }
    Ok(())
}

fn dedup(documents: &mut Vec<Document>, cfg: &Dedup, audit: &mut Log) -> Result<()> {
    ensure!(
        matches!(
            cfg.strategy.as_str(),
            "" | "keep_first" | "keep_last" | "longest_text"
        ),
        "去重策略应为保留首条、保留末条或保留最长正文"
    );
    let src = if cfg.dedupe_keys_text.trim().is_empty() {
        "title,year"
    } else {
        &cfg.dedupe_keys_text
    };
    let fields = cfg.dedupe_keys.as_ref().map_or_else(
        || {
            src.split([',', '，'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        },
        |v| v.iter().map(String::as_str).collect(),
    );
    if fields.is_empty() {
        return Ok(());
    }
    let key = |d: &Document| fields.iter().map(|k| lookup(d, k)).collect::<Vec<_>>();
    let longest = cfg.strategy == "longest_text";
    if longest || audit.active() {
        // Count Unicode characters, not UTF-8 bytes. A tie keeps the first
        // document. Always emit the winners in their original corpus order.
        let mut winners = HashMap::new();
        for (index, d) in documents.iter().enumerate() {
            let length = if longest {
                d.raw_text.as_deref().map_or(0, |text| text.chars().count())
            } else {
                0
            };
            let current = winners.entry(key(d)).or_insert((index, length));
            if length > current.1 || cfg.strategy == "keep_last" {
                *current = (index, length);
            }
        }
        let mut keep = vec![false; documents.len()];
        for &(index, _) in winners.values() {
            keep[index] = true;
        }
        if audit.active() && winners.len() < documents.len() {
            for (i, d) in documents.iter().enumerate().filter(|(i, _)| !keep[*i]) {
                let winner = winners.get(&key(d)).context("去重键解析不一致")?.0;
                debug_assert_ne!(winner, i);
                audit.duplicate(d, &documents[winner]);
            }
        }
        drop(winners);
        let mut keep = keep.into_iter();
        documents.retain(|_| keep.next().unwrap_or(false));
    } else {
        let last = cfg.strategy == "keep_last";
        if last {
            documents.reverse();
        }
        let mut seen = HashSet::new();
        documents.retain(|d| seen.insert(key(d)));
        if last {
            documents.reverse();
        }
    }
    Ok(())
}

fn sample(documents: &mut Vec<Document>, cfg: &Sample, audit: &mut Log) -> Result<()> {
    ensure!(
        matches!(
            cfg.sample_mode.as_str(),
            "" | "random" | "first" | "last" | "systematic"
        ),
        "抽样模式无效"
    );
    let n = documents.len();
    let count = if let Some(r) = cfg.sample_ratio {
        ensure!((0.0..=1.0).contains(&r), "抽样比例须在 0 至 1 之间");
        (n as f64 * r).round_ties_even() as usize
    } else {
        cfg.sample_size.filter(|&n| n > 0).unwrap_or(n)
    };
    if count >= n {
        return Ok(());
    }
    match cfg.sample_mode.as_str() {
        "first" => {
            if audit.active() {
                for d in &documents[count..] {
                    audit.push(d, "超出保留的前段样本");
                }
            }
            documents.truncate(count);
        }
        "last" => {
            if audit.active() {
                for d in &documents[..n - count] {
                    audit.push(d, "不在保留的末段样本中");
                }
            }
            documents.drain(..n - count);
        }
        mode => {
            let selection = if mode == "systematic" {
                // Pick the centre of each equal-length interval. This also
                // handles a zero count: the iterator never evaluates its body.
                (0..count)
                    .map(|i| ((2 * i as u128 + 1) * n as u128 / (2 * count as u128)) as usize)
                    .collect()
            } else {
                sampling::choose(n, count, cfg.seed.filter(|s| *s != 0).unwrap_or(42))
            };
            let mut selection = selection.into_iter().peekable();
            let mut index = 0;
            documents.retain(|d| {
                let keep = selection.next_if_eq(&index).is_some();
                if !keep {
                    audit.push(
                        d,
                        if mode == "systematic" {
                            "等距抽样未抽中"
                        } else {
                            "不放回抽样未抽中"
                        },
                    );
                }
                index += 1;
                keep
            });
        }
    }
    Ok(())
}

fn filter(documents: &mut Vec<Document>, cfg: &Filter, audit: &mut Log) -> Result<()> {
    let rules = if cfg.conditions.is_empty() {
        std::slice::from_ref(cfg)
    } else {
        &cfg.conditions
    };
    for (rule, cond) in rules.iter().enumerate() {
        if cond.field.trim().is_empty() {
            continue;
        }
        let values = cond.values.as_ref().map_or_else(
            || {
                cond.values_text
                    .split([',', '，', '\n'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            },
            |v| v.iter().map(text).collect(),
        );
        let field: std::sync::Arc<str> = cond.field.trim().into();
        let op = cond.operator.as_str();
        ensure!(
            matches!(
                op,
                "" | "in" | "not_in" | "contains" | "eq" | "neq" | "gt" | "gte" | "lt" | "lte"
            ),
            "元数据筛选条件无效"
        );
        if matches!(op, "gt" | "gte" | "lt" | "lte") {
            use crate::numeric::Numeric;
            let target = values
                .first()
                .and_then(|s| Numeric::parse(s))
                .context("元数据数值比较需要有效的数字")?;
            documents.retain(|d| {
                let raw = lookup(d, &field);
                let Some(value) = Numeric::read(&raw) else {
                    audit.filtered(
                        d,
                        rule,
                        &field,
                        if raw.is_null() || raw.as_str().is_some_and(|s| s.trim().is_empty()) {
                            "筛选字段为空或缺失"
                        } else {
                            "字段不能解析为有限数值"
                        },
                    );
                    return false;
                };
                let keep = match op {
                    "gt" => value > target,
                    "gte" => value >= target,
                    "lt" => value < target,
                    _ => value <= target,
                };
                if !keep {
                    audit.filtered(d, rule, &field, "不符合数值筛选条件");
                }
                keep
            });
            continue;
        }
        let set = values.iter().collect::<HashSet<_>>();
        documents.retain(|d| {
            let value = text(&lookup(d, cond.field.trim()));
            let keep = match op {
                "contains" => values.iter().any(|v| value.contains(v)),
                "eq" => values.first().is_some_and(|s| s == &value),
                "neq" => values.first().is_some_and(|s| s != &value),
                "not_in" => !set.contains(&value),
                _ => set.contains(&value),
            };
            if !keep {
                audit.filtered(d, rule, &field, "不符合文本筛选条件");
            }
            keep
        });
    }
    Ok(())
}
pub(crate) fn apply(
    steps: &[CorpusStep],
    documents: &mut Vec<Document>,
    tables: &mut Tables,
    trace: &mut BTreeMap<String, StageRun>,
    preview: bool,
) -> Result<()> {
    for step in steps {
        let before = documents.len();
        let start = Instant::now();
        let mut audit = Log::new(preview);
        let (key, method) = match step {
            CorpusStep::NormalizeMetadata(cfg) => {
                normalize(documents, cfg, tables)?;
                ("normalize_metadata", "元数据别名与年份统一")
            }
            CorpusStep::DeduplicateDocuments(cfg) => {
                dedup(documents, cfg, &mut audit)?;
                (
                    "deduplicate_documents",
                    match cfg.strategy.as_str() {
                        "keep_last" => "多字段精确去重 · 保留末条",
                        "longest_text" => "多字段精确去重 · 保留最长正文",
                        _ => "多字段精确去重 · 保留首条",
                    },
                )
            }
            CorpusStep::SampleCorpus(cfg) => {
                sample(documents, cfg, &mut audit)?;
                (
                    "sample_corpus",
                    match cfg.sample_mode.as_str() {
                        "first" => "按原序取前部样本",
                        "last" => "按原序取尾部样本",
                        "systematic" => "等距抽样 · 每段取中间一篇",
                        _ => "带种子的不放回抽样 · 保持原序",
                    },
                )
            }
            CorpusStep::FilterByMetadata(cfg) => {
                filter(documents, cfg, &mut audit)?;
                ("filter_by_metadata", "元数据条件筛选")
            }
        };
        ensure!(!trace.contains_key(key), "重复的语料步骤 {key}");
        let mut info = StageRun::elapsed(start, method, before, documents.len());
        if preview {
            info.samples=documents.iter().take(5).map(|d|json!({"doc_id":d.doc_id,"title":d.title,"institution":d.institution,"year":d.year,
                "country_or_region":d.metadata["country_or_region"],"category_or_tag":d.metadata["category_or_tag"]})).collect()
        }
        audit.finish(tables, key);
        trace.insert(key.to_string(), info);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logged_exceptions_follow_complete_rules_and_preserve_winners() -> Result<()> {
        for (strategy, winner) in [
            ("longest_text", "b"),
            ("keep_last", "c"),
            ("keep_first", "a"),
        ] {
            let steps: Vec<CorpusStep> = serde_json::from_value(json!([
                {"step":"deduplicate_documents","config":{"dedupe_keys_text":"title","strategy":strategy}},
                {"step":"filter_by_metadata","config":{"conditions":[
                    {"field":"title","operator":"neq","values_text":"excluded"},
                    {"field":"score","operator":"gte","values_text":"1"}
                ]}}
            ]))?;
            for preview in [false, true] {
                let mut input = serde_json::from_value(json!([
                    {"doc_id":"a","title":"dup","raw_text":"极","metadata":{"score":5}},
                    {"doc_id":"ex","title":"excluded"},
                    {"doc_id":"b","title":"dup","raw_text":"ab","metadata":{"score":3}},
                    {"doc_id":"none","title":"other"},
                    {"doc_id":"c","title":"dup","raw_text":"中文","metadata":{"score":1}},
                    {"doc_id":"bad","title":"text","metadata":{"score":"NaN"}}
                ]))?;
                let mut tables = Tables::default();
                apply(
                    &steps,
                    &mut input,
                    &mut tables,
                    &mut BTreeMap::new(),
                    preview,
                )?;
                assert_eq!(input.len(), 1);
                assert_eq!(input[0].doc_id, winner);
                if !preview {
                    assert!(tables.document_changes.is_empty());
                    continue;
                }
                let log = &tables.document_changes;
                assert_eq!(log.len(), 2);
                assert_eq!(log[0].rows.len(), 2);
                assert!(log[0].rows.iter().all(|e|e.retained_doc_id.as_deref()==Some(winner)&&e.doc_id!=winner));
                let filter = &log[1].rows;
                assert_eq!(filter.len(), 3);
                assert_eq!(filter[0].criterion, Some(1));
                assert_eq!(filter[1].criterion, Some(2));
                assert_eq!(filter[2].field.as_deref(), Some("score"));
                assert!(filter[1].decision.contains("缺失"));
                assert!(filter[2].decision.contains("有限数值"));
            }
        }
        Ok(())
    }

    #[test]
    fn normalize_uses_the_shared_year_contract_and_keeps_unconfirmed_source() {
        let cfg = Metadata {
            year_source_field: "pub".into(),
            ..Metadata::default()
        };
        let mut docs: Vec<Document> = serde_json::from_value(json!([
            {"doc_id":"a","metadata":{"extra_metadata":{"pub":"2024.0"}}},
            {"doc_id":"b","metadata":{"extra_metadata":{"pub":20240601}}},
            {"doc_id":"c","metadata":{"extra_metadata":{"pub":"2024.5"}},"year":2019},
            {"doc_id":"d","metadata":{"extra_metadata":{"pub":"20240601"}}},
            {"doc_id":"e","metadata":{"extra_metadata":{"pub":"2024-06-01"}}},
            {"doc_id":"f","metadata":{"extra_metadata":{"pub":2024.0}}}
        ]))
        .unwrap();
        let mut tables = Tables::default();
        normalize(&mut docs, &cfg, &mut tables).unwrap();
        assert_eq!(docs[0].year, Some(2024));
        assert_eq!(docs[1].year, None);
        assert_eq!(docs[2].year, Some(2019));
        assert_eq!(docs[3].year, Some(2024));
        assert_eq!(docs[4].year, Some(2024));
        assert_eq!(docs[5].year, Some(2024));
        let audit = &tables.extra["metadata_audit_table"];
        let warnings: Vec<_> = audit
            .iter()
            .filter(|row| row.get("warning").is_some())
            .collect();
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0]["doc_id"], "b");
        assert_eq!(warnings[0]["old"], 20240601);
        assert_eq!(warnings[1]["doc_id"], "c");
        assert_eq!(warnings[1]["old"], "2024.5");
        assert_eq!(warnings[1]["new"], 2019);
    }

    #[test]
    fn explicit_institution_delimiters_replace_the_default_set() {
        for (delimiters, first, expected) in [
            ("", true, "A"),
            (";；|", true, "A"),
            ("|", true, "A;B"),
            ("|", false, "A;B; C；D"),
            ("；", true, "A;B|C"),
        ] {
            let mut docs = [Document {
                institution: Some("A;B|C；D".into()),
                ..Document::default()
            }];
            let cfg = Metadata {
                split_delimiters: delimiters.into(),
                keep_first_institution: Some(first),
                ..Metadata::default()
            };
            let mut tables = Tables::default();
            normalize(&mut docs, &cfg, &mut tables).unwrap();
            assert_eq!(docs[0].institution.as_deref(), Some(expected));
            assert_eq!(tables.extra["metadata_audit_table"][0]["new"], expected);
        }
    }

    #[test]
    fn metadata_changes_and_selection_follow_saved_sequence() {
        let steps:Vec<CorpusStep>=serde_json::from_value(json!([
            {"step":"normalize_metadata","config":{"institution_aliases_text":"Old|New","year_source_field":"pub","country_aliases_text":"CN|中国"}},
            {"step":"deduplicate_documents","config":{"dedupe_keys_text":"institution,year"}},
            {"step":"filter_by_metadata","config":{"field":"institution","operator":"contains","values_text":"New"}}
        ])).unwrap();
        let mut docs:Vec<Document>=serde_json::from_value(json!([
            {"doc_id":"1","institution":"Old；B","metadata":{"country_or_region":"CN","extra_metadata":{"pub":"2022-01"}}},
            {"doc_id":"2","institution":"New","year":2022},{"doc_id":"3","institution":"B"}
        ])).unwrap();
        let mut trace = BTreeMap::new();
        let mut t = Tables::default();
        apply(&steps, &mut docs, &mut t, &mut trace, true).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].doc_id, "1");
        assert_eq!(docs[0].metadata["country_or_region"], "中国");
        assert_eq!(t.extra["metadata_audit_table"].len(), 3);
        assert_eq!(trace["deduplicate_documents"].output_count, 2);
    }
}
