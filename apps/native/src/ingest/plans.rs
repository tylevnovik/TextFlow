//! The draft keeps one mapping per selected file, and one deduplication
//! choice for the ordered batch. Changing files never commits a preview.
use super::*;
use crate::corpus::Import;
use std::{collections::BTreeMap, path::Path};

pub(super) fn name(sample: &Value) -> &str {
    Path::new(field(sample, "path"))
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("未命名文件")
}

pub(super) fn hint(mode: &str) -> &'static str {
    match mode {
        "none" => "适合问卷。保留所有正文有效的行，编号冲突时依次生成 ~2、~3，原编号可追溯。",
        "doc_id" => "保留每个编号的第一份记录。没有编号的有效行独立保留，自动生成唯一编号。",
        _ => "适合文献。正文相同或编号已存在就跳过，优先保留项目中已有或本批先出现的记录。",
    }
}

pub(super) fn policy_field(draft: &Import) -> Item {
    let choices = DedupMode::ALL
        .into_iter()
        .map(|m| {
            (
                m.key().to_owned(),
                format!("{} · 当前预览保留 {} 行", m.label(), draft.total(m)),
            )
        })
        .collect();
    Item::pick("dedupe", "去重方式（整批）", draft.mode().key(), choices).choice_hint(hint)
}

pub(super) fn metadata(template: &Value, sample: &Value) -> String {
    rows(&template["field_mappings"])
        .iter()
        .filter(|r| rows(&sample["fields"]).contains(&r["source_field"]))
        .map(|r| {
            format!(
                "{} → {}",
                field(r, "source_field"),
                results::column_name(field(r, "target_field"))
            )
        })
        .collect::<Vec<_>>()
        .join("、")
}

/// Once the user has pinned every body field to an original column, an
/// additional suggestion must not put a title back in the text. Reuse only
/// unmatched metadata slots proposed by the reader. A slot the user removed
/// is intentionally absent. Never recreate it or modify a required flag.
pub(super) fn metadata_only(current: &Value, suggested: &Value, sample: &Value) -> Option<Value> {
    let build = &current["text_build"];
    let headers = rows(&sample["fields"]);
    let pinned = rows(&build["source_columns"]);
    let fields = rows(&build["fields"]);
    if fields.is_empty()
        || !fields
            .iter()
            .all(|f| pinned.contains(f) && headers.contains(f))
    {
        return None;
    }
    let mut next = current.clone();
    let mut changed = false;
    for m in next["field_mappings"].as_array_mut()? {
        if m["target_field"] == "raw_text"
            || headers.contains(&m["source_field"])
            || rows(&m["aliases"]).iter().any(|v| headers.contains(v))
        {
            continue;
        }
        if let Some(proposal) = rows(&suggested["field_mappings"]).iter().find(|r| {
            r["target_field"] == m["target_field"] && headers.contains(&r["source_field"])
        }) {
            m["source_field"] = proposal["source_field"].clone();
            m["aliases"] = json!([]);
            changed = true;
        }
    }
    changed.then_some(next)
}

pub(super) fn metadata_changes(current: &Value, next: &Value) -> String {
    rows(&next["field_mappings"])
        .iter()
        .filter(|rule| {
            !rows(&current["field_mappings"]).iter().any(|m| {
                m["target_field"] == rule["target_field"]
                    && m["source_field"] == rule["source_field"]
            })
        })
        .map(|r| {
            let source = field(r, "source_field");
            let target = results::column_name(field(r, "target_field"));
            if source == target {
                source.to_owned()
            } else {
                format!("「{source}」列作为{target}")
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

pub(super) fn body_policy(template: &Value) -> String {
    let build = &template["text_build"];
    let literal = rows(&build["source_columns"]);
    if literal.is_empty() {
        "当前按模板匹配，可使用别名".into()
    } else if rows(&build["fields"])
        .iter()
        .all(|key| literal.contains(key))
    {
        "当前只取指定原始列，不使用别名".into()
    } else {
        format!(
            "原始列 {} 不使用别名，其余按模板匹配",
            display(&build["source_columns"])
        )
    }
}

pub(super) fn excerpt(template: &Value, sample: &Value) -> String {
    let fields = rows(&template["text_build"]["fields"]);
    let example = rows(&sample["examples"])
        .iter()
        .map(|row| {
            fields
                .iter()
                .map(|k| string(&row["source"][string(k)]))
                .filter(|v| !v.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let matched = metadata(template, sample);
    if example.is_empty() {
        clip(&matched, 83)
    } else {
        format!("样例「{}」 · {}", clip(&example, 62), clip(&matched, 83))
    }
}

pub(crate) fn issue_text(issue: &Value) -> String {
    let file = field(issue, "file");
    let id = field(issue, "doc_id");
    let row = issue["row"].as_u64().unwrap_or_default();
    let target = field(issue, "retained_doc_id");
    let previous = if let Some(n) = issue["retained_row"].as_u64() {
        format!("{} 第 {n} 行（{target}）", field(issue, "retained_file"))
    } else {
        format!("项目中已有的 {target}")
    };
    let reason = match field(issue, "reason") {
        "duplicate_raw_text" => format!("正文重复，保留 {previous}"),
        "duplicate_doc_id" => format!("编号重复，保留 {previous}"),
        "renamed_doc_id" => format!(
            "编号与 {previous} 冲突，另存为 {}",
            field(issue, "new_doc_id")
        ),
        "missing_required_fields" => format!("缺少必填列 {}", display(&issue["missing_fields"])),
        "empty_raw_text" => "正文为空，请检查正文列或该行内容".into(),
        other => other.into(),
    };
    format!("{file} 第 {row} 行（{id}） · {reason}")
}

pub(crate) fn conflicts(plan: &Value) -> impl Iterator<Item = &Value> {
    rows(&plan["validation_issues"])
        .iter()
        .chain(rows(&plan["renamed_ids"]))
}

pub(super) fn number(plan: &Value, key: &str) -> usize {
    plan[key].as_u64().unwrap_or(0) as usize
}

pub(super) fn summary(plan: &Value) -> String {
    let mut message = format!("保留 {} 行", number(plan, "kept"));
    for (label, key) in [
        ("空正文", "empty"),
        ("缺必填列", "missing"),
        ("正文重复", "duplicate_text"),
        ("编号重复", "duplicate_id"),
        ("另存编号", "renamed"),
        ("自动编号", "generated"),
    ] {
        if let n @ 1.. = number(plan, key) {
            message.push_str(&format!(" · {label} {n}"));
        }
    }
    message
}

pub(crate) fn source_summary(source: &Value) -> String {
    let template = &source["import_template"];
    if !template.is_object() {
        return String::new();
    }
    let report = &source["import_summary"];
    let mut text = format!(
        "\n{} · {}\n正文列  {}\n{}",
        DedupMode::of(template).label(),
        summary(report),
        field_list(template).replace('\n', " → "),
        body_policy(template)
    );
    if let Some(path) = source["decision_log"].as_str() {
        text.push_str(&format!("\n逐行记录  {path}"));
        for item in conflicts(report).take(3) {
            text.push_str(&format!("\n{}", issue_text(item)));
        }
    }
    text
}

impl Import {
    pub(crate) fn mode(&self) -> DedupMode {
        DedupMode::of(&self.template)
    }
    pub(super) fn set_mode(&mut self, mode: DedupMode) {
        mode.apply(&mut self.template);
        for template in &mut self.file_templates {
            mode.apply(template);
        }
    }
    fn remember(&mut self) {
        if self.file_templates.len() != self.paths.len() {
            self.file_templates = vec![self.template.clone(); self.paths.len()];
        }
        if let Some(template) = self.file_templates.get_mut(self.file) {
            template.clone_from(&self.template);
        }
        let mode = self.mode();
        for template in &mut self.file_templates {
            if DedupMode::of(template) != mode {
                mode.apply(template);
            }
        }
    }
    pub(crate) fn select_file(&mut self, index: usize) {
        if index == self.file || index >= self.paths.len() {
            return;
        }
        self.remember();
        self.template.clone_from(&self.file_templates[index]);
        self.file = index;
    }

    pub(super) fn apply_matching(&mut self) {
        self.remember();
        let samples = rows(&self.preview["samples"]);
        let Some(active) = samples.get(self.file) else {
            return;
        };
        if rows(&active["fields"]).is_empty() {
            return;
        }
        for (template, item) in self.file_templates.iter_mut().zip(samples) {
            if item["fields"] == active["fields"] {
                template.clone_from(&self.template);
            }
        }
    }

    pub(super) fn exclude(&mut self, index: usize) {
        if self.paths.len() < 2 || index >= self.paths.len() {
            return;
        }
        self.remember();
        self.paths.remove(index);
        self.file_templates.remove(index);
        if !self.readers.is_empty() {
            self.readers.remove(index);
        }
        if let Some(samples) = self.preview["samples"].as_array_mut() {
            samples.remove(index);
        }
        self.file = index.min(self.paths.len() - 1);
        self.template.clone_from(&self.file_templates[self.file]);
        self.stale = true;
    }

    pub(super) fn request(&self) -> Value {
        let mut request = json!({"file_paths":self.paths,"import_template":self.template});
        if self.paths.len() > 1 && self.file_templates.len() == self.paths.len() {
            request["import_templates"] = json!(self.file_templates);
            request["import_templates"][self.file] = self.template.clone();
            // Selecting another preview cannot change a reviewed request.
            request["import_template"] = request["import_templates"][0].clone();
        }
        request
    }

    pub(super) fn inspect_request(&mut self) -> Value {
        self.remember();
        let mut request = self.request();
        request["interactive"] = true.into();
        if !self.readers.is_empty() {
            request["readers"] = json!(self.readers);
        }
        request
    }
    pub(super) fn suggestion(&self, index: usize) -> Option<Value> {
        let sample = &self.preview["samples"][index];
        let mut next = sample.get("suggested_template")?.clone();
        // Tab changes are instant and do not perform another file read.
        if DedupMode::of(&next) != self.mode() {
            self.mode().apply(&mut next);
        }
        Some(next)
    }

    pub(crate) fn plan(&self, index: usize) -> &Value {
        &self.preview["samples"][index]["plans"][self.mode().key()]
    }

    pub(crate) fn blocked_file(&self) -> Option<usize> {
        let samples = rows(&self.preview["samples"]);
        samples
            .iter()
            .position(|s| s["error"].is_string())
            .or_else(|| {
                samples
                    .iter()
                    .position(|s| s["plans"][self.mode().key()]["kept"] == 0)
            })
    }

    pub(super) fn total(&self, mode: DedupMode) -> usize {
        rows(&self.preview["samples"])
            .iter()
            .map(|s| number(&s["plans"][mode.key()], "kept"))
            .sum()
    }

    pub(crate) fn review_summary(&self) -> String {
        let samples = rows(&self.preview["samples"]);
        let mut groups = BTreeMap::<Vec<&str>, Vec<String>>::new();
        for (i, sample) in samples.iter().enumerate() {
            let keys = rows(&sample["fields"])
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let actual = rows(&sample["examples"]).iter().find(|e| {
                rows(&e["missing"]).is_empty() && !field(&e["mapped"], "raw_text").trim().is_empty()
            });
            let detail = if let Some(err) = sample["error"].as_str() {
                clip(err, 80)
            } else {
                summary(self.plan(i))
            };
            let mut line = format!("{}. {} · {detail}", i + 1, name(sample));
            if let Some(excerpt) = self.plan(i)["first_kept"]["excerpt"].as_str() {
                let row = &self.plan(i)["first_kept"];
                line.push_str(&format!(
                    "\n第 {} 行 · {} → {}",
                    row["row"],
                    display(&row["text_sources"]),
                    clip(excerpt, 55)
                ));
            } else if let Some(row) = actual {
                line.push_str(&format!(
                    "\n{} → {}",
                    display(&row["text_sources"]),
                    clip(field(&row["mapped"], "raw_text"), 55)
                ));
            }
            groups.entry(keys).or_default().push(line);
        }
        groups
            .into_iter()
            .map(|(fields, files)| {
                format!(
                    "列  {}\n{}",
                    clip(&fields.join("、"), 130),
                    files.join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(super) fn add_body(&mut self, key: &str) {
        let sample = &self.preview["samples"][self.file];
        let any = rows(&sample["examples"])
            .iter()
            .any(|e| !rows(&e["text_sources"]).is_empty())
            || number(&sample["plans"]["none"], "kept") > 0
            || rows(&self.template["text_build"]["fields"])
                .iter()
                .any(|k| rows(&sample["fields"]).contains(k));
        select_body_column(&mut self.template, key, any);
    }
}

#[cfg(test)]
mod tests {
    use super::{DedupMode, Import, Path, field_list, json, rows};

    #[test]
    fn optional_metadata_does_not_change_a_custom_body_or_restore_removed_mappings() {
        let draft = json!({"text_build":{"fields":["摘要"],"source_columns":["摘要"],"delimiter":" / "},
            "field_mappings":[{"target_field":"title","source_field":"title","required":true,"aliases":["Heading"]},
              {"target_field":"raw_text","source_field":"abstract"},
              {"target_field":"year","source_field":"时间","aliases":["年份"]}],
            "dedupe_rules":{"key":"none"}});
        let file = json!({"fields":["摘要","标题","年份","机构"]});
        let proposal = json!({"field_mappings":[
            {"target_field":"title","source_field":"标题"},
            {"target_field":"raw_text","source_field":"摘要"},
            {"target_field":"year","source_field":"年份"},
            {"target_field":"institution","source_field":"机构"}]});
        let next = super::metadata_only(&draft, &proposal, &file).unwrap();
        assert_eq!(next["text_build"], draft["text_build"]);
        assert_eq!(next["dedupe_rules"], draft["dedupe_rules"]);
        assert_eq!(rows(&next["field_mappings"]).len(), 3);
        assert_eq!(next["field_mappings"][0]["required"], true);
        assert_eq!(next["field_mappings"][1], draft["field_mappings"][1]);
        assert_eq!(next["field_mappings"][2], draft["field_mappings"][2]);
        let changes = super::metadata_changes(&draft, &next);
        assert_eq!(changes, "标题");
        assert!(super::metadata_only(&next, &proposal, &file).is_none());
        let mut dynamic = draft.clone();
        dynamic["text_build"]["source_columns"] = json!([]);
        assert!(super::metadata_only(&dynamic, &proposal, &file).is_none());
    }

    #[test]
    fn independent_mappings_survive_retry_and_switching_files() -> anyhow::Result<()> {
        let mut draft = Import {
            active: true,
            paths: vec!["a.csv".into(), "b.csv".into()],
            template: json!({"text_build":{"fields":["text"]}}),
            preview: json!({"samples":[
                {"fields":["text"],"path":"a.csv","plans":{"raw_hash":{"kept":4},"none":{"kept":4}}},
                {"fields":["摘要"],"path":"b.csv","plans":{"raw_hash":{"kept":0},"none":{"kept":0}}}
            ]}),
            ..Default::default()
        };
        draft.inspect_request();
        assert_eq!(draft.blocked_file(), Some(1));
        draft.select_file(1);
        draft.add_body("摘要");
        let request = draft.inspect_request();
        assert_eq!(
            request["import_templates"][0]["text_build"]["fields"],
            json!(["text"])
        );
        assert_eq!(
            request["import_templates"][1]["text_build"]["fields"],
            json!(["摘要"])
        );
        assert_eq!(
            request["import_templates"][1]["text_build"]["source_columns"],
            json!(["摘要"])
        );
        assert!(super::body_policy(&draft.template).contains("不使用别名"));
        draft.preview["samples"][1]["plans"]["raw_hash"]["kept"] = 4.into();
        assert_eq!(draft.blocked_file(), None);
        let approved = draft.confirmation()?;
        draft.select_file(0);
        assert_eq!(approved, draft.confirmation()?);
        draft.set_mode(DedupMode::Rows);
        assert_ne!(approved, draft.confirmation()?);
        draft.preview["samples"][0]["suggested_template"] = json!({"source_profile":"generic"});
        assert_eq!(
            DedupMode::of(&draft.suggestion(0).unwrap()),
            DedupMode::Rows
        );
        draft.exclude(0);
        assert!(draft.stale);
        assert_eq!(draft.paths, vec![Path::new("b.csv")]);
        assert_eq!(field_list(&draft.template), "摘要");
        assert_eq!(draft.mode(), DedupMode::Rows);
        Ok(())
    }
}
