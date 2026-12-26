//! Derived, in-memory counts for the last recorded audit. Never written back
//! into editable dictionary records.
use crate::model::{field, rows};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct AuditIndex(HashMap<String, HashMap<String, (String, u64)>>);

impl AuditIndex {
    pub(crate) fn build(table: &Value) -> Self {
        let mut groups = Self::default();
        for row in rows(&table["rows"]) {
            let kind = match field(row, "rule_type") {
                "regex_rule" => "regex_rules",
                v => v,
            };
            let id = field(row, "rule_entry_id");
            if id.is_empty() {
                continue;
            }
            let entry = groups
                .0
                .entry(kind.to_owned())
                .or_default()
                .entry(id.to_owned())
                .or_insert_with(|| (field(row, "rule_key").to_owned(), 0));
            entry.1 = entry
                .1
                .saturating_add(row["occurrences"].as_u64().unwrap_or(1));
        }
        groups
    }

    pub(crate) fn annotate(&self, kind: &str, sheet: &mut Value) {
        let Some(index) = self.0.get(kind) else {
            return;
        };
        let Some(entries) = sheet["entries"].as_array_mut() else {
            return;
        };
        for entry in entries {
            let Some((key, n)) = index.get(field(entry, "id")) else {
                continue;
            };
            let source = field(entry, "source");
            if key == source || (kind != "regex_rules" && *key == source.to_lowercase()) {
                entry["last_hits"] = (*n).into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn never_guess_hits_from_matching_words_or_mutate_stored_counts() {
        let counts = AuditIndex::build(&json!({"rows":[
            {"rule_type":"stopwords","rule_key":"abc","rule_entry_id":"stop-1"},
            {"rule_type":"stopwords","rule_key":"abc","rule_entry_id":"stop-1"},
            {"rule_type":"regex_rule","rule_key":"X","rule_entry_id":"rx","occurrences":4},
            {"rule_type":"standard_terms","rule_key":"abc","rule_entry_id":"stop-1"}
        ]}));
        let mut sheet = json!({"entries":[
            {"id":"stop-1","source":"ABC","hits":19},
            {"id":"stop-2","source":"abc"},
            {"id":"stop-1","source":"renamed"},
            {"id":"rx","source":"X"}
        ]});
        counts.annotate("stopwords", &mut sheet);
        assert_eq!(sheet["entries"][0]["last_hits"], 2);
        assert_eq!(sheet["entries"][0]["hits"], 19);
        assert!(sheet["entries"][1]["last_hits"].is_null());
        assert!(sheet["entries"][2]["last_hits"].is_null());
        counts.annotate("regex_rules", &mut sheet);
        assert_eq!(sheet["entries"][3]["last_hits"], 4);
    }
}
