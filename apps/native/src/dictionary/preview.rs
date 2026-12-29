//! Live examples are deliberately limited to snippets from an existing
//! workspace projection. Authoritative counts use the normal analysis worker.
use super::*;
use std::cell::RefCell;
use textflow_core::{phrase_key, preview_phrase};

const MAX_DOCS: usize = 20;
const MAX_CHARS: usize = 512;

fn preview(entry: &Value, phrase: bool, snippets: &[String], context: &Value) -> String {
    let source = field(entry, "source").trim();
    let target = field(entry, "target").trim();
    if source.is_empty() {
        return String::new();
    }
    if source.chars().count() > 128 || target.chars().count() > 128 {
        return "长词条请保存后使用快速统计试切前三篇，查看实际命中。".to_owned();
    }
    let lookup = phrase_key(if phrase { source } else { target }, None);
    let old = &context["keys"][lookup.to_lowercase()];
    let mut notes = vec![];
    if entry["enabled"] == false {
        notes.push("此词条已停用，以下为启用后的预览。".to_owned());
    }
    if phrase {
        let key = phrase_key(source, Some(target));
        notes.push(format!("按词界匹配 · {source} → {key}"));
        if !snippets.is_empty()
            && let Ok(result) = preview_phrase(source, snippets.iter().map(String::as_str))
        {
            notes.push(format!(
                "前 {} 篇原文各取前 {MAX_CHARS} 字，字面匹配 {} 次，跳过 {} 次词内子串。",
                snippets.len(),
                result.matched,
                result.blocked
            ));
            if let Some(s) = result.matched_example {
                notes.push(format!("保留    {s}"));
            }
            if let Some(s) = result.blocked_example {
                notes.push(format!("避免误匹配    {s}"));
            }
        }
        if let Some(n) = old["mappings"].as_u64() {
            notes.push(format!(
                "已有 {n} 条映射（如「{}」）的目标可并入 {key}。",
                clip(field(old, "example"), 30)
            ));
        }
        if let Some(existing) = old["token"].as_str().filter(|s| *s != key) {
            notes.push(format!(
                "已有同名短语指向「{}」，请核对规则顺序。",
                clip(existing, 48)
            ));
        }
        notes.push("旧版兼容会匹配词内子串。清洗和长短语优先级可能改变实际命中。".to_owned());
    } else if let Some(key) = old["token"].as_str() {
        notes.push(format!(
            "启用短语「{}」时，{source} → {target} 与 {key} 记作同一词项。",
            clip(field(old, "phrase"), 48)
        ));
        if let Some(n) = old["mappings"].as_u64() {
            notes.push(format!(
                "项目中已有 {n} 条同目标映射，示例「{}」。",
                clip(field(old, "example"), 30)
            ));
        }
    } else if lookup.contains('_') {
        notes.push(format!(
            "{source} → {target}。若要同时统计正文中的完整短语，请在「短语保护」添加「{}」。",
            lookup.replace('_', " ")
        ));
    }
    if context["truncated"] == true {
        notes.push("大词表仅检查部分映射，建议试切并核对规则命中。".to_owned());
    }
    notes.join("\n")
}

impl Studio {
    pub(super) fn entry_preview(&self, form: Form, batch: bool) -> Form {
        let kind = self.dict.kind.clone();
        let phrase = kind == "phrase_lexicon";
        if !phrase && !needs_target(&kind) {
            return form;
        }
        let snippets = if phrase {
            self.ws
                .corpus
                .iter()
                .take(MAX_DOCS)
                .map(|doc| {
                    field(doc, "raw_text")
                        .chars()
                        .take(MAX_CHARS)
                        .collect::<String>()
                })
                .collect()
        } else {
            Vec::new()
        };
        let sheet = self.dict.loaded.clone();
        let recent = RefCell::new((Value::Null, String::new()));
        form.live_hint(if batch { "rows" } else { "target" }, move |values| {
            // A large paste should not compile hundreds of regular expressions
            // per frame. Show the first nonempty line and label it as a sample.
            let first;
            let entry = if batch {
                let Some(line) = field(values, "rows").lines().find(|s| !s.trim().is_empty())
                else {
                    return String::new();
                };
                let Ok(mut entries) = parse_entries(line, &kind) else {
                    return String::new();
                };
                first = entries.remove(0);
                &first
            } else {
                values
            };
            let mut memo = recent.borrow_mut();
            if memo.0 != *entry {
                memo.0 = entry.clone();
                memo.1 = preview(entry, phrase, &snippets, &sheet["phrase_preview"]);
                if batch && !memo.1.is_empty() {
                    memo.1.insert_str(0, "首条示例 · ");
                }
            }
            memo.1.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::preview;
    use serde_json::{Value, json};
    #[test]
    fn preview_shows_literal_false_positives_and_active_alias_merges() {
        let examples = vec![
            "维护AI系统".to_owned(),
            "The train failed in heavy rain.".to_owned(),
        ];
        let out = preview(&json!({"source":"AI"}), true, &examples, &Value::Null);
        assert!(out.contains("【AI】") && out.contains("tr【ai】n") && out.contains("跳过 3 次"));
        let context = json!({"keys":{"large_language_model":{"token":"large_language_model","phrase":"large language model","mappings":2,"example":"llm"}}});
        let out = preview(
            &json!({"source":"LLM","target":"large language model"}),
            false,
            &[],
            &context,
        );
        assert!(
            out.contains("同一词项")
                && out.contains("large_language_model")
                && out.contains("2 条")
        );
    }
}
