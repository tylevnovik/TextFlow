//! Compile header aliases once per file. The selected alias can vary by row
//! when the preferred cell is empty. Preview and import use the same code.
use crate::{
    ingest::TARGETS,
    model::{field, rows},
};
use anyhow::{Result, ensure};
use md5::{Digest, Md5};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use textflow_files::{value_text, year};

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '（' => '(',
            '）' => ')',
            '【' => '[',
            '】' => ']',
            '｛' => '{',
            '｝' => '}',
            '：' => ':',
            '，' => ',',
            '；' => ';',
            _ => c,
        })
        .collect()
}

pub(super) fn present(v: &Value) -> bool {
    !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())
}

/// Legacy v2 document dedupe field. It is not an authenticity check.
pub(super) fn raw_hash(text: &str) -> String {
    use std::fmt::Write;
    let mut hash = String::with_capacity(32);
    for byte in Md5::digest(text.as_bytes()) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

struct Rule {
    source: String,
    target: String,
    candidates: Vec<usize>,
    required: bool,
}
struct Piece {
    key: String,
    candidates: Vec<usize>,
}

pub(super) struct Mapping {
    fields: Vec<String>,
    rules: Vec<Rule>,
    pieces: Vec<Piece>,
    profile: String,
    delimiter: String,
    skip_empty: bool,
    fallback_title: Option<usize>,
}

pub(super) struct Mapped {
    pub doc: Value,
    pub missing: Vec<String>,
    pub sources: Vec<String>,
}

impl Mapping {
    pub fn compile(headers: &[String], template: &Value) -> Result<Self> {
        let map = |f: fn(&str) -> String| {
            headers
                .iter()
                .enumerate()
                .map(|(i, s)| (f(s), i))
                .collect::<HashMap<_, _>>()
        };
        let direct = map(str::to_string);
        let lower = map(str::to_lowercase);
        let variants = map(normalize);
        let find = |s: &str| {
            direct
                .get(s)
                .or_else(|| lower.get(&s.trim().to_lowercase()))
                .or_else(|| variants.get(&normalize(s)))
                .copied()
        };
        let mut rules = vec![];
        for rule in rows(&template["field_mappings"]) {
            let source = field(rule, "source_field");
            let target = field(rule, "target_field");
            ensure!(
                !source.trim().is_empty() && !target.is_empty(),
                "字段映射中存在空列名"
            );
            let candidates = std::iter::once(source)
                .chain(rows(&rule["aliases"]).iter().filter_map(Value::as_str))
                .filter_map(find)
                .collect();
            rules.push(Rule {
                source: source.into(),
                target: target.into(),
                candidates,
                required: rule["required"] == true,
            });
        }
        let build = &template["text_build"];
        let mut fields = rows(&build["fields"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        if fields.is_empty() {
            fields.push("raw_text");
        }
        let pieces = fields
            .into_iter()
            .map(|key| {
                let mut candidates = find(key).into_iter().collect::<Vec<_>>();
                for r in &rules {
                    if r.source == key {
                        candidates.extend(&r.candidates);
                    }
                }
                Piece {
                    key: key.into(),
                    candidates,
                }
            })
            .collect();
        Ok(Self {
            fields: headers.to_owned(),
            rules,
            pieces,
            profile: template["source_profile"]
                .as_str()
                .unwrap_or("generic")
                .into(),
            delimiter: build["delimiter"].as_str().unwrap_or("\n\n").to_string(),
            skip_empty: build["skip_empty"] != false,
            fallback_title: direct.get("title").copied(),
        })
    }

    pub fn map(&self, row: &[Value], stem: &str) -> Mapped {
        let resolve = |indices: &[usize]| {
            indices
                .iter()
                .copied()
                .find(|&i| row.get(i).is_some_and(present))
        };
        let mut targets = HashMap::new();
        let mut extra = Map::new();
        let mut used = vec![false; self.fields.len()];
        let mut missing = vec![];
        for r in &self.rules {
            if let Some(i) = resolve(&r.candidates) {
                used[i] = true;
                if r.target == "extra_metadata" {
                    if let Some(fields) = row[i].as_object() {
                        extra.extend(fields.clone());
                    } else {
                        extra.insert(self.fields[i].clone(), row[i].clone());
                    }
                } else {
                    targets.insert(r.target.as_str(), i);
                }
            } else if r.required {
                missing.push(r.source.clone());
            }
        }
        for (i, k) in self.fields.iter().enumerate() {
            if !used[i]
                && !TARGETS.contains(&k.as_str())
                && k != "extra_metadata"
                && present(&row[i])
            {
                extra.entry(k.clone()).or_insert_with(|| row[i].clone());
            }
        }
        let get = |key: &str| targets.get(key).map_or(&Value::Null, |&i| &row[i]);
        let mut pieces = Vec::new();
        let mut sources = Vec::new();
        let mut seen = HashSet::new();
        for part in &self.pieces {
            if let Some(i) =
                resolve(&part.candidates).or_else(|| targets.get(part.key.as_str()).copied())
            {
                let text = value_text(&row[i]);
                if seen.insert(text.clone()) {
                    pieces.push(text);
                    sources.push(self.fields[i].clone());
                }
            } else if !self.skip_empty {
                pieces.push(String::new());
            }
        }
        let mut raw = pieces.join(&self.delimiter).trim().to_owned();
        if raw.is_empty()
            && let Some(&i) = targets.get("raw_text")
        {
            raw = value_text(&row[i]).trim().into();
            sources = vec![self.fields[i].clone()];
        }
        let hash = raw_hash(&raw);
        let mut doc_id = value_text(get("doc_id")).trim().to_owned();
        if doc_id.is_empty() {
            doc_id = format!("{stem}-{}", &hash[..12]);
        }
        let mut title = value_text(get("title"));
        if title.trim().is_empty()
            && let Some(i) = self.fallback_title
        {
            title = value_text(&row[i]);
        }
        if title.trim().is_empty() {
            title = stem.into();
        }
        let ty = get("source_type");
        if present(ty) {
            extra.entry("source_type").or_insert_with(|| ty.clone());
        }
        let profile = match ty.as_str() {
            Some(
                s @ ("generic" | "literature" | "wos" | "scopus" | "patent" | "incopat"
                | "business_reserved"),
            ) => s,
            _ => self.profile.as_str(),
        };
        let mut doc = json!({"doc_id":doc_id,"id":doc_id,"source_profile":profile,"title":title,
            "year":year(get("year")),"status":"ready","raw_hash":hash});
        doc["raw_text"] = raw.into();
        doc["extra_metadata"] = Value::Object(extra);
        for key in [
            "author",
            "institution",
            "country_or_region",
            "category_or_tag",
            "keyword_field",
            "source",
        ] {
            let cell = get(key);
            doc[key] = if present(cell) {
                value_text(cell).into()
            } else {
                Value::Null
            };
        }
        Mapped {
            doc,
            sources,
            missing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matched_aliases_per_row_and_no_duplicate_text() {
        let t = json!({"source_profile":"patent","field_mappings":[
            {"source_field":"AA (中)","target_field":"title","required":true},
            {"source_field":"AB","aliases":["text"],"target_field":"raw_text","required":true},
            {"source_field":"ID","target_field":"doc_id"},
            {"source_field":"data","target_field":"extra_metadata"}],
            "text_build":{"fields":["title","AB","raw_text","missing_col"],"delimiter":" | "}});
        let names = ["aa（中）", "ab", "Text", "id", "data", "other"].map(String::from);
        let plan = Mapping::compile(&names, &t).unwrap();
        let result = plan.map(
            &[
                json!("A"),
                json!(""),
                json!("B"),
                json!("001"),
                json!({"p":3}),
                json!(false),
            ],
            "doc",
        );
        assert_eq!(result.sources, ["aa（中）", "Text"]);
        assert_eq!(result.doc["raw_text"], "A | B");
        assert_eq!(result.doc["doc_id"], "001");
        assert_eq!(result.doc["extra_metadata"], json!({"p":3,"other":false}));
        assert!(result.missing.is_empty());
        let result = plan.map(
            &[
                json!(""),
                json!("B"),
                json!("C"),
                json!(""),
                json!(null),
                json!(null),
            ],
            "doc",
        );
        assert_eq!(result.missing, ["AA (中)"]);
        assert_eq!(result.sources, ["ab"]);
        assert_eq!(result.doc["raw_text"], "B");
        assert_eq!(result.doc["extra_metadata"]["Text"], "C");
    }
}
