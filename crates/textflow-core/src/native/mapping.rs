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
use textflow_files::{YearValue, value_text, year, year_value};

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
    target: Option<String>,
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
    fallback_raw: bool,
}

pub(super) struct Mapped {
    pub auto_id: bool,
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
        let columns = rows(&build["source_columns"]);
        let mut fallback_raw = true;
        let pieces = fields
            .into_iter()
            .map(|key| {
                if columns.iter().any(|column| column == key) {
                    fallback_raw = false;
                    return Piece {
                        target: None,
                        candidates: direct.get(key).copied().into_iter().collect(),
                    };
                }
                let mut candidates = find(key).into_iter().collect::<Vec<_>>();
                for r in &rules {
                    if r.source == key {
                        candidates.extend(&r.candidates);
                    }
                }
                Piece {
                    target: Some(key.into()),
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
            fallback_title: direct
                .get("title")
                .copied()
                .filter(|_| build["implicit_title"] != false),
            fallback_raw,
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
            if let Some(i) = resolve(&part.candidates)
                .or_else(|| part.target.as_deref().and_then(|k| targets.get(k).copied()))
            {
                // An alias and a mapped target can point to the same cell.
                // Equal answers in different columns are independent evidence.
                if seen.insert(i) {
                    pieces.push(value_text(&row[i]));
                    sources.push(self.fields[i].clone());
                }
            } else if !self.skip_empty {
                pieces.push(String::new());
            }
        }
        // Keep source boundaries even when the user chooses a single space
        // as delimiter. Offsets are byte positions in the *trimmed* raw text.
        let joined = if sources.is_empty() {
            String::new()
        } else {
            pieces.join(&self.delimiter)
        };
        let trim = joined.len() - joined.trim_start().len();
        let mut raw = if joined.trim().len() == joined.len() {
            joined
        } else {
            joined.trim().to_owned()
        };
        let mut breaks = Vec::new();
        if sources.len() > 1 {
            let mut cursor = 0usize;
            let mut first = true;
            for piece in &pieces {
                if !piece.trim().is_empty() {
                    if !first {
                        breaks.push(cursor.saturating_sub(trim));
                    }
                    first = false;
                }
                cursor += piece.len() + self.delimiter.len();
            }
        }
        if self.fallback_raw
            && raw.is_empty()
            && let Some(&i) = targets.get("raw_text")
        {
            raw = value_text(&row[i]).trim().into();
            sources = vec![self.fields[i].clone()];
        }
        let hash = raw_hash(&raw);
        let mut doc_id = value_text(get("doc_id")).trim().to_owned();
        let auto_id = doc_id.is_empty();
        if auto_id {
            doc_id = format!("{stem}-{}", &hash[..12]);
        }
        let mut title = value_text(get("title"));
        if title.trim().is_empty()
            && let Some(i) = self.fallback_title
        {
            title = value_text(&row[i]);
        }
        let generated = title.trim().is_empty();
        if generated {
            title = stem.into();
        }
        // Reserved provenance must not be set by an input column. Real titles
        // can be identical to the file name, so remember both cases.
        extra.insert(
            "_title_origin".into(),
            if generated { "filename" } else { "field" }.into(),
        );
        extra.insert("_body_fields".into(), json!(sources));
        for (key, column) in [
            (
                "_title_field",
                targets
                    .get("title")
                    .copied()
                    .or(self.fallback_title)
                    .filter(|_| !generated),
            ),
            ("_keyword_field", targets.get("keyword_field").copied()),
        ] {
            extra.remove(key);
            if let Some(index) = column {
                extra.insert(key.into(), self.fields[index].clone().into());
            }
        }
        extra.remove("_body_breaks");
        extra.remove("_body_delimiter");
        if !breaks.is_empty() {
            extra.insert("_body_breaks".into(), json!(breaks));
            if !self.delimiter.trim().is_empty() {
                extra.insert("_body_delimiter".into(), self.delimiter.clone().into());
            }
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
        let year_cell = get("year");
        if year_value(year_cell) == YearValue::Unrecognized {
            // Keep the unconfirmed original so quality hints can point to it
            // instead of losing what the source wrote.
            extra.insert("_year_raw".into(), year_cell.clone());
        }
        let mut doc = json!({"doc_id":doc_id,"id":doc_id,"source_profile":profile,"title":title,
            "year":year(year_cell),"status":"ready","raw_hash":hash});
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
            auto_id,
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
    fn year_mapping_accepts_2024_writings_and_keeps_unconfirmed_raw() {
        let template = json!({"field_mappings":[
            {"source_field":"text","target_field":"raw_text","required":true},
            {"source_field":"py","target_field":"year"}
        ]});
        let plan = Mapping::compile(&["text".to_string(), "py".to_string()], &template).unwrap();
        for (cell, expected) in [
            (json!(2024), json!(2024)),
            (json!(2024.0), json!(2024)),
            (json!("2024.0"), json!(2024)),
            (json!("20240601"), json!(2024)),
            (json!("2024.5"), Value::Null),
            (json!(2024.5), Value::Null),
            (json!(""), Value::Null),
        ] {
            let mapped = plan.map(&[json!("body"), cell.clone()], "doc");
            assert_eq!(mapped.doc["year"], expected, "{cell}");
            if expected.is_null() && !cell.as_str().is_some_and(|s| s.is_empty()) {
                assert_eq!(mapped.doc["extra_metadata"]["_year_raw"], cell);
            } else {
                assert!(mapped.doc["extra_metadata"].get("_year_raw").is_none());
            }
        }
    }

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
        assert_eq!(
            result.doc["extra_metadata"],
            json!({"p":3,"other":false,
            "_title_origin":"field","_title_field":"aa（中）","_body_fields":["aa（中）","Text"],"_body_breaks":[4],"_body_delimiter":" | "})
        );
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
        assert_eq!(result.doc["extra_metadata"]["_title_origin"], "filename");
        assert_eq!(result.doc["extra_metadata"]["_body_fields"], json!(["ab"]));
        assert!(result.doc["extra_metadata"].get("_body_breaks").is_none());
    }

    #[test]
    fn field_boundaries_preserve_trimmed_byte_offsets_and_real_titles_matching_stem() {
        let t = json!({"field_mappings":[{"source_field":"source","target_field":"title"}],
            "text_build":{"fields":["missing","first","also_missing","last"],"skip_empty":false,"delimiter":" "}});
        let names = ["source", "first", "last", "_title_origin", "_body_breaks"].map(String::from);
        let row = Mapping::compile(&names, &t).unwrap().map(
            &[
                json!("paper"),
                json!("  水文"),
                json!("solar "),
                json!("filename"),
                json!([1]),
            ],
            "paper",
        );
        assert_eq!(row.doc["raw_text"], "水文  solar");
        assert_eq!(row.doc["extra_metadata"]["_title_origin"], "field");
        assert_eq!(row.doc["extra_metadata"]["_body_breaks"], json!([8]));
    }

    #[test]
    fn selected_columns_do_not_pull_in_another_columns_content() {
        use crate::ingest::select_body_column;
        let mut template = json!({"field_mappings":[
            {"source_field":"abstract","target_field":"raw_text","aliases":["text"]}],
            "text_build":{"fields":["abstract"]}});
        let headers = ["评价内容", "abstract", "raw_text", "text"].map(String::from);
        let values = [json!(""), json!(null), json!(" "), json!("客服答复")];
        let map = |t: &Value| Mapping::compile(&headers, t).unwrap().map(&values, "问卷");
        // Unmodified templates still support row-level alias fallback.
        assert_eq!(map(&template).doc["raw_text"], "客服答复");
        for key in ["评价内容", "abstract", "raw_text", "缺失的列"] {
            select_body_column(&mut template, key, false);
            let row = map(&template);
            assert_eq!(row.doc["raw_text"], "", "{key}");
            assert!(row.sources.is_empty());
        }
        select_body_column(&mut template, "text", true);
        assert_eq!(map(&template).sources, ["text"]);
    }

    #[test]
    fn disabling_or_changing_title_prevents_implicit_use_of_the_title_column() {
        use crate::ingest::revise_with_columns;
        let template = json!({"field_mappings":[
            {"source_field":"title","target_field":"title"},
            {"source_field":"abstract","target_field":"raw_text","aliases":["text"]}],
            "text_build":{"fields":["title","abstract"]}});
        let headers = ["title", "标题", "abstract", "text"].map(String::from);
        let columns = headers.clone().map(Value::from);
        let map = |t: &Value| {
            Mapping::compile(&headers, t)
                .unwrap()
                .map(
                    &[json!("旧列"), json!(null), json!(null), json!("回复")],
                    "问卷",
                )
                .doc
        };
        for source in ["", "标题"] {
            let form = json!({"source-0":source,"source-1":"abstract","body":"abstract"});
            let t = revise_with_columns(&template, &form, &columns).unwrap();
            let row = map(&t);
            assert_eq!(row["title"], "问卷");
            assert_eq!(row["extra_metadata"]["_title_origin"], "filename");
            assert!(row["extra_metadata"].get("_title_field").is_none());
            assert_eq!(row["raw_text"], "");
        }
        let legacy = json!({"text_build":{"fields":["text"]}});
        assert_eq!(map(&legacy)["title"], "旧列");
    }

    #[test]
    fn each_distinct_column_counts_even_if_answers_match_but_delimiters_alone_are_empty() {
        let template = json!({"field_mappings":[{"source_field":"A","target_field":"raw_text"}],
            "text_build":{"fields":["A","raw_text","B"],"delimiter":" | ","skip_empty":false}});
        let headers = ["A", "B"].map(String::from);
        let plan = Mapping::compile(&headers, &template).unwrap();
        let row = plan.map(&[json!("满意"), json!("满意")], "问卷");
        assert_eq!(row.doc["raw_text"], "满意 | 满意");
        assert_eq!(row.sources, ["A", "B"]);
        assert_eq!(row.doc["extra_metadata"]["_body_breaks"], json!([9]));
        let empty = plan.map(&[json!(" "), json!(null)], "问卷");
        assert_eq!(empty.doc["raw_text"], "");
        assert!(empty.sources.is_empty());
    }
}
