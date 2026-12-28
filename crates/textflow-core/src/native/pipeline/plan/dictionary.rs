//! Compile project table selection and ephemeral overlays into the exact
//! sequence saved in the stand-alone request. Never mutate project entries.
use super::Plan;
use crate::{
    model::{field, rows},
    quick,
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashSet;
use textflow_compute::{Kind, Rule};

fn selected(cfg: &Value) -> HashSet<String> {
    let mut values = rows(&cfg["selected_table_ids"])
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    if values.is_empty() {
        values.extend(
            field(cfg, "selected_table_ids_text")
                .split([',', '，', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase),
        );
    }
    values
}

fn overlays(cfg: &Value) -> Result<Vec<Rule>> {
    let mut data = rows(&cfg["overlay_rows"]).to_vec();
    if data.is_empty() {
        for (i, line) in field(cfg, "overlay_rows_text").lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let parts = line.split('|').map(str::trim).collect::<Vec<_>>();
            ensure!(
                (3..=4).contains(&parts.len()),
                "第 {} 行临时规则格式有误，请用 类型|原词|替换词|true",
                i + 1
            );
            let enabled = match parts
                .get(3)
                .copied()
                .unwrap_or("true")
                .to_ascii_lowercase()
                .as_str()
            {
                "" | "true" => true,
                "false" => false,
                _ => anyhow::bail!("第 {} 行需要填写 true 或 false", i + 1),
            };
            data.push(json!({"kind":parts[0],"source":parts[1],"target":(!parts[2].is_empty()).then_some(parts[2]),"enabled":enabled}));
        }
    }
    data.into_iter()
        .enumerate()
        .map(|(i, row)| {
            let mut rule: Rule = serde_json::from_value(row)
                .with_context(|| format!("第 {} 条临时规则的类型或参数无效", i + 1))?;
            rule.source = rule.source.trim().to_string();
            ensure!(!rule.source.is_empty(), "第 {} 条临时规则的原词为空", i + 1);
            rule.id = format!("runtime-{}-{}", rule.kind.name(), i + 1);
            Ok(rule)
        })
        .collect()
}

impl Plan {
    pub(in crate::native::pipeline) fn rule_selection(
        &self,
    ) -> Result<(HashSet<String>, Vec<Rule>)> {
        let regex = self.options.uses_regex_rules();
        let mut selection = HashSet::new();
        let mut appended = vec![];
        for n in self.ordered() {
            match n.node_type.as_str() {
                "select_dictionary_tables" => {
                    selection = selected(&n.config);
                    if !selection.is_empty() {
                        appended.retain(|r: &Rule| {
                            selection.contains(r.kind.name())
                                || selection.contains(&format!("runtime-overlay-{}", r.kind.name()))
                        });
                    }
                }
                "overlay_dictionary_rules" => appended = overlays(&n.config)?,
                _ => (),
            }
        }
        appended.retain(|r| r.enabled && (r.kind != Kind::RegexRules || regex));
        Ok((selection, appended))
    }
    pub(crate) fn rules(
        &self,
        db: &Connection,
        control: &textflow_compute::RunControl,
    ) -> Result<Vec<Rule>> {
        if !self.has("dictionary_input") {
            return Ok(Vec::new());
        }
        let (selection, appended) = self.rule_selection()?;
        let mut values =
            quick::selected_rules(db, self.options.uses_regex_rules(), &selection, control)?;
        values.extend(appended);
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structured_and_multiline_edits_respect_precedence_and_ids() -> Result<()> {
        assert_eq!(
            selected(
                &json!({"selected_table_ids":["Private-CN"],"selected_table_ids_text":"other"})
            ),
            HashSet::from(["private-cn".to_owned()])
        );
        assert_eq!(
            selected(&json!({"selected_table_ids_text":" A, b\r\nA，C"})).len(),
            3
        );
        let rules = overlays(
            &json!({"overlay_rows_text":"stopwords| one ||false\nstandard_terms|LLM|语言模型|true"}),
        )?;
        assert!(!rules[0].enabled);
        assert_eq!(rules[1].id, "runtime-standard_terms-2");
        assert_eq!(rules[1].target.as_deref(), Some("语言模型"));
        let data = overlays(
            &json!({"overlay_rows":[{"kind":"regex_rules","source":"a|b","target":"c"}]}),
        )?;
        assert_eq!(data[0].source, "a|b");
        assert!(overlays(&json!({"overlay_rows_text":"unknown|bar|"})).is_err());
        Ok(())
    }
}
