//! Project-aware parameter controls. Older graphs can use structured
//! settings that take precedence over the catalog's text fields. Show
//! whichever representation the executor actually reads.
use super::*;
use anyhow::Result;

pub(super) fn hint<'a>(key: &str, description: &'a str) -> &'a str {
    match key {
        "resource_mode" if description.contains("MVP") => {
            "使用当前项目导入的语料。可在下方限定文档范围。"
        }
        "overlay_rows_text" => {
            "每行一条，按 类型|原词|目标词|true 填写。例如 stopwords|本文||true。仅对本次流程有效。"
        }
        "splits_text" => "每行一个分组和权重。例如 train:0.7 和 test:0.3。种子相同可复现划分。",
        "selected_table_ids_text" => {
            "填写分表编号或词表类型，多个值用英文逗号或换行分隔。留空使用全部已启用分表。"
        }
        "values_text" => "多个条件值用英文逗号分隔。相等和数值比较使用第一个值。",
        "dedupe_keys_text" => "按这些字段的组合去重。使用英文字段名，多个字段用英文逗号分隔。",
        "comparison_groups_text" => "多个对比分组用逗号或换行分隔。留空选全部，另列基准组供核对。",
        "join_keys_text" => "使用左右两表共有的字段名，多个字段用英文逗号分隔。",
        "review_id" => "关联复核队列中的一项任务。运行时按当时的处理状态判断。",
        "resource_id" => "当前项目词表标识为 project:dictionary_set。可用选择词表节点指定分表。",
        "top_n" => "高频词视图默认显示的词数。可在结果页切换到全部，统计和导出始终保留完整词表。",
        "language_mode" => {
            "原生模式按文字类型切分。自动和混合都保留中英文，选中文或英文时仅保留该类词、数字和受保护短语。"
        }
        "sample_ratio" => "填写 0 到 1 之间的比例。例如 0.25 表示抽取四分之一。",
        "sample_size" => "填写 0 或超过文档总数时保留全部。",
        "rank_window" => "0 使用算法默认窗口，或输入 2 到 64。主题图默认比较全文。",
        "term_support" => "没有明显分隔符时，短语内部相邻词至少共同出现几次。设为 1 会放宽筛选。",
        "enable_ngrams" => {
            "按分词结果追加组合词，可能跨过标点。保留词序时，图排序、RAKE、C/NC-Value 和文档级 EmbedRank 会跳过追加项。"
        }
        "keep_original_order" => {
            "建议保留原词序。关闭后会对词项排序，改变窗口共现，也无法按原文断句提取短语。"
        }
        "filter_by_pos" => {
            "原生模式按中文词典过滤介词、连词、助词、语气词、代词、叹词和拟声词。可在规则命中中查看词性标记。"
        }
        "conflict_resolution" => {
            "先排除，再依次查标准词、同义词和近义词。同类同词有不同改法时，按实际载入顺序去掉完全相同的规则，再取首条或末条。"
        }
        "check_rewritten_stopwords" => {
            "例如把甲改为乙，而乙是停用词。打开会再删掉乙。关闭时保留改写得到的乙，原本就是乙的词仍会被过滤。"
        }
        "top_k_per_doc" => "每篇文档最多保留的关键词数量。",
        "top_k_project" => "C-Value、NC-Value 在全语料重新计分。其他算法按单篇结果和覆盖篇数汇总。",
        key if key.ends_with("_aliases_text") => {
            "每行一个映射，例如 原名|统一名称。也可以用制表符分隔。"
        }
        _ => description,
    }
}

fn review(param: &Param, cfg: &Value, project: Option<&Project>) -> Item {
    let id = if field(cfg, "review_id").is_empty() {
        field(cfg, "task_id")
    } else {
        field(cfg, "review_id")
    };
    let mut choices = vec![(String::new(), "不关联".into())];
    for task in project
        .into_iter()
        .flat_map(|pr| pr.review_tasks.iter())
        .rev()
    {
        let key = task["review_id"]
            .as_str()
            .unwrap_or_else(|| field(task, "id"));
        if key.is_empty() {
            continue;
        }
        let label = field(task, "title");
        let state = match field(task, "status") {
            "open" => "待处理",
            "resolved" => "已通过",
            "rejected" => "已驳回",
            other => other,
        };
        let short = clip(if label.is_empty() { key } else { label }, 18);
        choices.push((
            key.to_owned(),
            format!(
                "{short} · {state} · {}",
                key.chars()
                    .rev()
                    .take(5)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
            ),
        ));
    }
    if !choices.iter().any(|(k, _)| k == id) {
        choices.push((id.into(), format!("未找到任务 · {}", clip(id, 20))))
    }
    if choices.len() == 1 {
        Item::line("review_id", &param.label, id)
            .hint("尚无复核任务。可先在复核队列添加任务，或在这里填写已有任务编号。")
    } else {
        Item::pick("review_id", &param.label, id, choices).hint(hint("review_id", ""))
    }
}

pub(super) fn compound_filter(def: &CatalogEntry, cfg: &Value) -> bool {
    def.kind == "filter_by_metadata" && !rows(&cfg["conditions"]).is_empty()
}
fn structured_key<'a>(node: &str, key: &'a str, cfg: &Value) -> Option<&'a str> {
    let name = key.strip_suffix("_text")?;
    match (node, name) {
        ("conditional_router", "values")
            if rows(&cfg[name]).is_empty() && !cfg["value"].is_null() && cfg["value"] != "" =>
        {
            Some("value")
        }
        ("filter_by_metadata", "values") | ("deduplicate_documents", "dedupe_keys")
            if cfg[name].is_array() =>
        {
            Some(name)
        }
        ("overlay_dictionary_rules", "overlay_rows")
        | ("split_corpus", "splits")
        | ("select_dictionary_tables", "selected_table_ids")
        | ("conditional_router", "values")
        | ("group_compare", "comparison_groups")
        | ("join_results", "join_keys")
            if !rows(&cfg[name]).is_empty() =>
        {
            Some(name)
        }
        _ => None,
    }
}
fn use_json(key: &str, value: &Value) -> bool {
    matches!(key, "conditions" | "overlay_rows" | "splits")
        || !value.is_array()
        || rows(value).iter().any(|v| {
            v.as_str()
                .is_none_or(|s| s.contains(['\n', '\r']) || s.trim() != s || s.is_empty())
        })
}
fn structured_item(key: &str, label: &str, value: &Value) -> Item {
    if use_json(key, value) {
        let note = match key {
            "conditions" => "各条件需同时满足。每项包含 field、operator 和 values 数组。",
            "overlay_rows" => "每项包含 kind、source、target 和 enabled。仅本次流程有效。",
            "splits" => "每项包含分组名 name 和非负权重 ratio。",
            "value" => "保留 JSON 类型，字符串需使用双引号。",
            _ => "以 JSON 数组编辑，保留各项原始类型。",
        };
        Item::line(
            key,
            &format!("{label}（JSON）"),
            serde_json::to_string_pretty(value).unwrap_or_default(),
        )
        .multi(if key == "value" { 60. } else { 176. })
        .hint(note)
    } else {
        Item::line(
            key,
            label,
            rows(value)
                .iter()
                .map(string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .multi(100.)
        .hint("每行一个完整值，含逗号的值仍算作一项。")
    }
}
pub(super) fn items(
    def: &CatalogEntry,
    cfg: &Value,
    ws: Option<&std::sync::Arc<Workspace>>,
) -> Vec<Item> {
    let project = ws.and_then(|ws| ws.current_project.as_ref());
    if compound_filter(def, cfg) {
        return vec![
            tables::item(&def.kind, "conditions", "筛选条件", cfg)
                .unwrap_or_else(|| structured_item("conditions", "筛选条件", &cfg["conditions"])),
        ];
    }
    let mut fields = Vec::new();
    for p in &def.params {
        let k = p.param_id.as_str();
        if def.kind == "sample_corpus" && k == "sample_size" {
            fields.push(Item::pick(
                "_sample_by",
                "抽样依据",
                if cfg["sample_ratio"].is_number() {
                    "ratio"
                } else {
                    "size"
                },
                vec![
                    ("size".into(), "按篇数".into()),
                    ("ratio".into(), "按比例".into()),
                ],
            ));
        }
        let item = if let Some(binding) = crate::graph::project_binding(&def.kind, k)
            && (cfg[k] == binding.id || (cfg[k].is_null() && p.default_value == binding.id))
        {
            let mut info =
                Item::note(&format!("{}（只读）", p.label), binding.title).hint(binding.hint);
            info.key = k.into();
            info
        } else if let Some(item) = tables::item(&def.kind, k, &p.label, cfg)
            .or_else(|| project_fields::item(def, p, cfg, ws))
        {
            item
        } else if k == "review_id" && def.kind == "manual_review_gate" {
            review(p, cfg, project)
        } else if let Some(alias) = structured_key(&def.kind, k, cfg) {
            structured_item(alias, &p.label, &cfg[alias])
        } else {
            schema_field(p, &cfg[k], def)
        };
        fields.push(item);
    }
    fields.extend(tables::additional_conditions(def, cfg));
    fields.extend(project_fields::scope_items(def, cfg, ws));
    if def.kind == "keyword_extraction" {
        // Keep the chosen method's controls together, above the project rollup.
        fields.sort_by_key(|item| match item.key.as_str() {
            "keyword_method" => 0,
            "top_k_per_doc" => 1,
            "keyword_min_chars" => 2,
            "top_k_project" => 4,
            "project_scoring" => 5,
            "project_min_docs" => 6,
            _ => 3,
        });
    } else if def.kind.starts_with("save_") {
        fields.sort_by_key(|field| !field.key.starts_with("export_"));
    }
    fields
}

fn parse_json(data: &Value, key: &str) -> Result<Value> {
    serde_json::from_str(field(data, key))
        .map_err(|e| anyhow::anyhow!("请检查 JSON 格式，第 {} 行、第 {} 列", e.line(), e.column()))
}
pub(super) fn update_conditions(next: &mut Value, data: &Value) -> Result<()> {
    let conditions = parse_json(data, "conditions")?;
    ensure!(!rows(&conditions).is_empty(), "请保留至少一条筛选条件");
    for (i, c) in rows(&conditions).iter().enumerate() {
        ensure!(
            !field(c, "field").trim().is_empty() && c["values"].is_array(),
            "第 {} 条筛选条件需要字段名和取值列表",
            i + 1
        );
    }
    next["conditions"] = conditions;
    Ok(())
}
pub(super) fn save_structured(
    node: &str,
    key: &str,
    original: &Value,
    data: &Value,
    next: &mut Value,
) -> Result<bool> {
    let Some(alias) = structured_key(node, key, original) else {
        return Ok(false);
    };
    let value = if use_json(alias, &original[alias]) {
        parse_json(data, alias)?
    } else {
        json!(
            field(data, alias)
                .lines()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
        )
    };
    if original[alias] == value {
        return Ok(true);
    }
    if alias == "value" {
        ensure!(
            !value.is_object() && !value.is_array() && !value.is_null(),
            "请输入一个字符串、数字或布尔值"
        );
    } else {
        ensure!(value.is_array(), "此参数需要 JSON 数组");
        if matches!(alias, "splits" | "overlay_rows") {
            ensure!(
                !rows(&value).is_empty() && rows(&value).iter().all(Value::is_object),
                "请保留至少一个有效项目"
            );
        }
    }
    next[alias] = value;
    // A stale text fallback can silently reactivate a removed condition.
    next.as_object_mut().unwrap().remove(key);
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::{CatalogEntry, Param, Result, items, update_config};
    use serde_json::json;
    fn node(kind: &str, key: &str) -> CatalogEntry {
        CatalogEntry {
            kind: kind.into(),
            params: vec![Param {
                param_id: key.into(),
                kind: "string".into(),
                label: "参数".into(),
                options: vec![],
                description: String::new(),
                default_value: json!(""),
            }],
            ..Default::default()
        }
    }
    #[test]
    fn fixed_project_references_can_be_inspected_without_rewriting_old_values() -> Result<()> {
        for (kind, key, id) in [
            ("corpus_input", "resource_mode", "project_corpus"),
            ("dictionary_input", "resource_mode", "project_dictionary"),
            ("dictionary_input", "resource_id", "project:dictionary_set"),
        ] {
            let mut def = node(kind, key);
            def.params[0].default_value = json!(id);
            for config in [json!({}), json!({key:id})] {
                let fields = items(&def, &config, None);
                assert_eq!(fields[0].key, key);
                assert!(matches!(fields[0].kind, crate::forms::Kind::Info));
                assert_eq!(update_config(&def, &config, &json!({}))?, config);
            }
            let old = items(&def, &json!({key:"previous"}), None);
            assert!(!matches!(old[0].kind, crate::forms::Kind::Info));
            assert_eq!(old[0].value, "previous");
        }
        Ok(())
    }
    #[test]
    fn edits_the_effective_value_without_losing_legacy_metadata() -> Result<()> {
        let def = node("join_results", "join_keys_text");
        let start = json!({"join_keys":["pre,fix","id"],"join_keys_text":"stale","extra":true});
        let fields = items(&def, &start, None);
        assert_eq!(fields[0].value, "pre,fix\nid");
        assert_eq!(
            update_config(&def, &start, &json!({"join_keys":"pre,fix\nid"}))?,
            start
        );
        assert_eq!(
            update_config(&def, &start, &json!({"join_keys":"a\nid"}))?,
            json!({"join_keys":["a","id"],"extra":true})
        );
        let def = node("split_corpus", "splits_text");
        let start = json!({"splits":[{"name":"one","ratio":1.0}]});
        assert!(update_config(&def, &start, &json!({"splits":"["})).is_err());
        assert_eq!(
            update_config(
                &def,
                &start,
                &json!({"splits":items(&def,&start,None)[0].value})
            )?,
            start
        );
        Ok(())
    }
    #[test]
    fn compound_filters_preserve_types_and_do_not_show_inactive_values() -> Result<()> {
        let def = node("filter_by_metadata", "values_text");
        let cfg = json!({"conditions":[{"field":"year","values":[2026]}],"field":"unused"});
        let fields = items(&def, &cfg, None);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].key, "conditions");
        assert_eq!(
            update_config(&def, &cfg, &json!({"conditions":fields[0].value}))?,
            cfg
        );
        assert!(update_config(&def, &cfg, &json!({"conditions":"[{}]"})).is_err());
        Ok(())
    }
}
