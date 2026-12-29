//! Field selection preserves unmodified rules, aliases and vendor extensions.
use crate::model::{field, rows, string};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;

mod policy;
pub use policy::{DedupMode, suggested_mapping};

/// Validate a selection as a unit before a picker, paste or drop replaces
/// the import draft. No synchronous file-system operations on the UI thread.
pub fn validate_sources(paths: &[PathBuf]) -> Result<()> {
    ensure!(!paths.is_empty(), "请选择文件");
    for path in paths {
        ensure!(path.to_str().is_some(), "无法读取文件名，请先重命名");
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        ensure!(
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "txt" | "csv" | "tsv" | "xls" | "xlsx" | "json" | "jsonl"
            ),
            "无法导入「{}」。请选择 TXT、CSV、TSV、Excel、JSON 或 JSONL 文件",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    Ok(())
}

#[test]
fn validate_the_entire_file_selection_without_opening_files() {
    assert!(validate_sources(&[]).is_err());
    assert!(validate_sources(&["中文.CSV".into(), "论文.XlsX".into(), "a.jsonl".into()]).is_ok());
    assert!(validate_sources(&["资料".into()]).is_err());
    let error = validate_sources(&["a.txt".into(), "日程.exe".into()]).unwrap_err();
    assert!(error.to_string().contains("日程.exe"));
}

pub const TARGETS: [&str; 11] = [
    "doc_id",
    "title",
    "raw_text",
    "year",
    "source",
    "author",
    "institution",
    "country_or_region",
    "category_or_tag",
    "keyword_field",
    "source_type",
];

pub fn mapping_slots(template: &Value) -> Vec<Value> {
    let mut rules = rows(&template["field_mappings"]).to_vec();
    for key in TARGETS {
        if !rules.iter().any(|r| r["target_field"] == key) {
            rules.push(json!({"source_field":"","target_field":key,"required":false,"aliases":[]}));
        }
    }
    rules
}

/// Preserve the user's order while ignoring blank lines, including a final
/// line break pasted from a spreadsheet. Practice uses this same parser.
pub fn selected_fields(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// An original column picked by name must never resolve to a different
/// column on an empty row. Keep this distinction when saving a template.
fn set_body(template: &mut Value, fields: Vec<Value>, columns: Vec<Value>) {
    let build = &mut template["text_build"];
    if !build.is_object() {
        *build = json!({});
    }
    build["mode"] = if fields.len() == 1 {
        "single_field"
    } else {
        "concat_fields"
    }
    .into();
    build["fields"] = fields.into();
    if columns.is_empty() {
        build.as_object_mut().unwrap().remove("source_columns");
    } else {
        build["source_columns"] = columns.into();
    }
}

pub fn select_body_column(template: &mut Value, name: &str, append: bool) {
    let include = |key: &str| {
        let mut values = if append {
            rows(&template["text_build"][key]).to_vec()
        } else {
            Vec::new()
        };
        if !values.iter().any(|v| v == name) {
            values.push(name.into());
        }
        values
    };
    let (fields, columns) = (include("fields"), include("source_columns"));
    set_body(template, fields, columns);
}

pub fn revise(template: &Value, form: &Value) -> Result<Value> {
    revise_with_columns(template, form, &[])
}

/// Editing unrelated settings must not convert a legacy, alias-aware
/// template into a list of literal columns.
pub fn revise_with_columns(template: &Value, form: &Value, headers: &[Value]) -> Result<Value> {
    let mut next = template.clone();
    let mut rules = vec![];
    let mut explicit_title = false;
    for (i, mut rule) in mapping_slots(template).into_iter().enumerate() {
        let key = format!("source-{i}");
        let source = field(form, &key).trim();
        let changed = source != field(&rule, "source_field");
        if rule["target_field"] == "title"
            && form.get(&key).is_some()
            && (changed || source.is_empty())
        {
            explicit_title = true;
        }
        if source.is_empty() {
            continue;
        }
        if changed {
            rule["aliases"] = json!([])
        }
        rule["source_field"] = json!(source);
        rule["required"] = form[format!("required-{i}")].clone();
        rules.push(rule);
    }
    let selected = selected_fields(field(form, "body"));
    ensure!(
        !selected.is_empty(),
        "请指定至少一个正文字段，每行填写一个列名。"
    );
    let previous = &template["text_build"];
    let fields = selected.into_iter().map(Value::from).collect::<Vec<_>>();
    let changed = rows(&previous["fields"]) != fields;
    let columns = fields
        .iter()
        .filter(|k| {
            rows(&previous["source_columns"]).contains(k) || (changed && headers.contains(k))
        })
        .cloned()
        .collect();
    next["field_mappings"] = rules.into();
    set_body(&mut next, fields, columns);
    if explicit_title {
        next["text_build"]["implicit_title"] = false.into();
    }
    next["text_build"]["delimiter"] = field(form, "delimiter")
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .into();
    next["text_build"]["skip_empty"] = form["skip_empty"].clone();
    Ok(next)
}
pub fn field_list(template: &Value) -> String {
    rows(&template["text_build"]["fields"])
        .iter()
        .map(string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_aliases_only_for_unchanged_columns() {
        let template = json!({"field_mappings":[
            {"target_field":"title","source_field":"TI","aliases":["Title"]},
            {"target_field":"raw_text","source_field":"body","aliases":["content"]}]});
        let next = revise(
            &template,
            &json!({"source-0":"TI","source-1":"正文","required-1":true,"delimiter":"\\n",
            "body":"TI\n A,B \n正文","skip_empty":true}),
        )
        .unwrap();
        assert_eq!(next["field_mappings"][0]["aliases"], json!(["Title"]));
        assert_eq!(next["field_mappings"][1]["aliases"], json!([]));
        assert_eq!(next["text_build"]["delimiter"], "\n");
        assert_eq!(field_list(&next), "TI\nA,B\n正文");
        assert!(revise(&template, &json!({"body":"\n"})).is_err());
    }

    #[test]
    fn body_edits_preserve_legacy_lookups_and_keep_mapped_targets_distinct_from_columns() {
        let template = json!({"text_build":{"fields":["title","abstract"],"vendor":123},
            "field_mappings":[{"source_field":"abstract","target_field":"raw_text","aliases":["text"]}]});
        let columns = [json!("title"), json!("abstract"), json!("text")];
        let mut form =
            json!({"body":"title\n abstract \n", "delimiter":" ", "source-0":"abstract"});
        let edited = revise_with_columns(&template, &form, &columns).unwrap();
        assert!(edited["text_build"].get("source_columns").is_none());
        assert_eq!(edited["text_build"]["vendor"], 123);
        form["body"] = "abstract\nraw_text".into();
        let pinned = revise_with_columns(&edited, &form, &columns).unwrap();
        assert_eq!(pinned["text_build"]["source_columns"], json!(["abstract"]));
        assert_eq!(pinned["field_mappings"][0]["aliases"], json!(["text"]));
        assert_eq!(revise(&pinned, &form).unwrap(), pinned);
        form["body"] = "raw_text".into();
        let mapped = revise_with_columns(&pinned, &form, &columns).unwrap();
        assert!(mapped["text_build"].get("source_columns").is_none());
    }
}
