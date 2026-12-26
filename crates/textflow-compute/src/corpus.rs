//! Deterministic upstream operations. The selected documents travel through the
//! same request format in Studio and the headless engine. Never change sources.
pub(crate) mod branches;
mod partitions;
mod sampling;

use crate::{Document, StageRun, Tables};
use anyhow::{Result, ensure};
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
                .split(|c| c == ';' || separators.contains(c))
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
        if year != "year"
            && let Some(y) = textflow_files::year(&lookup(d, year))
            && d.year != Some(y)
        {
            audit.push(json!({"doc_id":d.doc_id,"field":"year","old":d.year,"new":y}));
            d.year = Some(y)
        }
    }
    Ok(())
}

fn dedup(documents: &mut Vec<Document>, cfg: &Dedup) -> Result<()> {
    ensure!(
        matches!(cfg.strategy.as_str(), "" | "keep_first"),
        "去重策略须为保留首条"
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
    if !fields.is_empty() {
        let mut seen = HashSet::new();
        documents.retain(|d| seen.insert(fields.iter().map(|k| lookup(d, k)).collect::<Vec<_>>()));
    }
    Ok(())
}

fn sample(documents: &mut Vec<Document>, cfg: &Sample) -> Result<()> {
    ensure!(
        matches!(cfg.sample_mode.as_str(), "" | "random"),
        "抽样模式无效"
    );
    let n = documents.len();
    let count = if let Some(r) = cfg.sample_ratio {
        ensure!((0.0..=1.0).contains(&r), "抽样比例须在 0 至 1 之间");
        (n as f64 * r).round_ties_even() as usize
    } else {
        cfg.sample_size.filter(|&n| n > 0).unwrap_or(n)
    };
    if count < n {
        let mut selection = sampling::choose(n, count, cfg.seed.filter(|s| *s != 0).unwrap_or(42))
            .into_iter()
            .peekable();
        let mut index = 0;
        documents.retain(|_| {
            let keep = selection.next_if_eq(&index).is_some();
            index += 1;
            keep
        });
    }
    Ok(())
}

fn filter(documents: &mut Vec<Document>, cfg: &Filter) -> Result<()> {
    let rules = if cfg.conditions.is_empty() {
        std::slice::from_ref(cfg)
    } else {
        &cfg.conditions
    };
    for cond in rules {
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
        let op = cond.operator.as_str();
        ensure!(
            matches!(op, "" | "in" | "not_in" | "contains" | "eq"),
            "元数据筛选条件无效"
        );
        let set = values.iter().collect::<HashSet<_>>();
        documents.retain(|d| {
            let value = text(&lookup(d, cond.field.trim()));
            match op {
                "contains" => values.iter().any(|v| value.contains(v)),
                "eq" => values.first().is_some_and(|s| s == &value),
                "not_in" => !set.contains(&value),
                _ => set.contains(&value),
            }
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
        let (key, method) = match step {
            CorpusStep::NormalizeMetadata(cfg) => {
                normalize(documents, cfg, tables)?;
                ("normalize_metadata", "元数据别名与年份统一")
            }
            CorpusStep::DeduplicateDocuments(cfg) => {
                dedup(documents, cfg)?;
                ("deduplicate_documents", "多字段精确去重 · 保留首条")
            }
            CorpusStep::SampleCorpus(cfg) => {
                sample(documents, cfg)?;
                ("sample_corpus", "带种子的不放回抽样 · 保持原序")
            }
            CorpusStep::FilterByMetadata(cfg) => {
                filter(documents, cfg)?;
                ("filter_by_metadata", "元数据条件筛选")
            }
        };
        ensure!(!trace.contains_key(key), "重复的语料步骤 {key}");
        let mut info = StageRun::elapsed(start, method, before, documents.len());
        if preview {
            info.samples=documents.iter().take(5).map(|d|json!({"doc_id":d.doc_id,"title":d.title,"institution":d.institution,"year":d.year,
                "country_or_region":d.metadata["country_or_region"],"category_or_tag":d.metadata["category_or_tag"]})).collect()
        }
        trace.insert(key.to_string(), info);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
