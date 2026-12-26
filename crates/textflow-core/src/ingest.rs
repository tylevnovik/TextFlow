//! Field selection preserves unmodified rules, aliases and vendor extensions.
use crate::model::{field, rows, string};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;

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

pub fn revise(template: &Value, form: &Value) -> Result<Value> {
    let mut next = template.clone();
    let mut rules = vec![];
    for (i, mut rule) in mapping_slots(template).into_iter().enumerate() {
        let source = field(form, &format!("source-{i}")).trim();
        if source.is_empty() {
            continue;
        }
        if source != field(&rule, "source_field") {
            rule["aliases"] = json!([])
        }
        rule["source_field"] = json!(source);
        rule["required"] = form[format!("required-{i}")].clone();
        rules.push(rule);
    }
    let selected: Vec<_> = field(form, "body")
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(
        !selected.is_empty(),
        "请指定至少一个正文字段，每行填写一个列名。"
    );
    next["field_mappings"] = json!(rules);
    next["text_build"] = json!({
        "fields":selected,
        "mode":if selected.len()==1{"single_field"}else{"concat_fields"},
        "delimiter":field(form,"delimiter").replace("\\n","\n").replace("\\t","\t"),
        "skip_empty":form["skip_empty"],
    });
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
}
