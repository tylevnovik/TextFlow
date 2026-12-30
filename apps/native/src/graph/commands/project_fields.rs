//! Project-backed choices read the same immutable snapshot as the draft.
//! Corpus scans are deferred until a picker opens, on its background worker.
use super::*;
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

type Choices = Vec<(String, String)>;

const SCOPE: [(&str, &str, &str); 4] = [
    ("source_values", "来源", "source"),
    ("institution_values", "机构", "institution"),
    ("category_values", "类别或标签", "category_or_tag"),
    ("selected_doc_ids", "指定文档", "doc_id"),
];

// Only fields projected by native::pipeline::input::document are usable.
// In particular `id` aliases doc_id and status belongs to the project UI.
const COLUMNS: &[&str] = &[
    "year",
    "source",
    "institution",
    "category_or_tag",
    "country_or_region",
    "title",
    "author",
    "language",
    "keyword_field",
    "source_profile",
    "doc_id",
    "raw_text",
    "raw_hash",
];

fn column(key: &str) -> (String, String) {
    let label = results::column_name(key);
    let title = if label == key {
        key.into()
    } else {
        format!("{label} · {key}")
    };
    (key.into(), title)
}

fn extras(value: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    let Some(map) = value.as_object() else { return };
    for (name, cell) in map {
        // Dots in a path are traversed by the executor, never escaped.
        if name.trim().is_empty() || name.contains('.') || cell.is_null() {
            continue;
        }
        if cell.is_object() {
            extras(cell, &format!("{prefix}.{name}"), out);
        } else if prefix == "extra_metadata"
            && !COLUMNS.contains(&name.as_str())
            && !matches!(name.as_str(), "id" | "extra_metadata")
        {
            out.insert(name.clone());
        } else {
            out.insert(format!("{prefix}.{name}"));
        }
    }
}

fn corpus_columns(docs: &[Value]) -> Choices {
    let mut extra = BTreeSet::new();
    for doc in docs {
        extras(&doc["extra_metadata"], "extra_metadata", &mut extra);
    }
    COLUMNS
        .iter()
        .filter(|&&name| docs.iter().any(|d| !table::missing(d, name)))
        .map(|name| column(name))
        .chain(
            extra
                .into_iter()
                .map(|name| (name.clone(), format!("{name} · 补充信息"))),
        )
        .collect()
}

pub(in crate::graph) fn corpus_field(
    ws: &Arc<Workspace>,
    key: &str,
    label: &str,
    value: impl Into<String>,
) -> Item {
    let ws = ws.clone();
    Item::combo(key, label, value, vec![])
        .value_caption(results::column_name)
        .choices_from(move |_| corpus_columns(&ws.corpus))
}

pub(in crate::graph) fn entity_types(cfg: &Value) -> Item {
    Item::checklist(
        "entity_types",
        "保留的实体类型",
        rows(&cfg["entity_types"]).iter().map(string).collect(),
        textflow_core::semantic::ENTITY_TYPES
            .iter()
            .map(|&(id, label)| (id.to_owned(), format!("{label} · {id}")))
            .collect(),
    )
    .hint("可多选，留空保留全部类型。自填时请输入类型名称或 PER、ORG、LOC、MISC。")
}

pub(in crate::graph) fn parse_entity_types(value: &Value) -> Result<Vec<String>> {
    let mut values: Vec<String> =
        serde_json::from_value(value.clone()).context("请从列表中选择要保留的实体类型")?;
    for value in &mut values {
        if let Some(&(code, _)) = textflow_core::semantic::ENTITY_TYPES
            .iter()
            .find(|&&(code, name)| value.trim().eq_ignore_ascii_case(code) || value.trim() == name)
        {
            *value = code.to_owned();
        }
    }
    textflow_core::semantic::validate_entity_types(&values)?;
    Ok(values)
}

fn documents(docs: &[Value]) -> Choices {
    docs.iter()
        .filter_map(|doc| {
            let id = field(doc, "doc_id");
            if id.trim().is_empty() {
                return None;
            }
            let title = field(doc, "title").trim();
            let title = if title.is_empty() {
                "未命名文档"
            } else {
                title
            };
            Some((id.to_owned(), format!("{title} · {id}")))
        })
        .collect()
}

fn dictionary_choices(project: &Project) -> Choices {
    let mut choices = Vec::new();
    for (kind, collection) in &project.dictionary_set.collections {
        let mut enabled = collection.tables.iter().filter(|t| t.enabled).peekable();
        if enabled.peek().is_none() {
            continue;
        }
        let group = dictionary::dictionary_label(kind);
        choices.push((kind.clone(), format!("{group} · 全部已启用分表")));
        for t in enabled {
            choices.push((
                t.id.clone(),
                format!("{group} · {} · {} 条", t.name, count(t.entry_count)),
            ));
        }
    }
    choices
}

fn result_rows<'a>(ws: &'a Workspace, name: Option<&'a str>) -> impl Iterator<Item = &'a Value> {
    ws.current_project
        .iter()
        .flat_map(|p| p.results.as_object())
        .flatten()
        .filter(move |(key, _)| {
            key.as_str() != "report_files" && name.is_none_or(|n| key.as_str() == n)
        })
        .flat_map(|(_, table)| rows(table))
        .filter(|v| v.is_object())
}

fn table_columns<'a>(rows: impl Iterator<Item = &'a Value>) -> BTreeSet<&'a str> {
    rows.filter_map(Value::as_object)
        .flat_map(|m| m.keys().map(String::as_str))
        .collect()
}

fn artifacts(project: &Project) -> Choices {
    project
        .result_keys()
        .into_iter()
        .filter(|key| rows(&project.results[*key]).iter().any(Value::is_object))
        .map(|key| {
            let label = results::result_name(textflow_core::result_base(key));
            (key.to_owned(), format!("{label} · {key}"))
        })
        .collect()
}

fn table_route(data: &Value) -> bool {
    matches!(
        field(data, "source_kind"),
        "table_field" | "comparison_result"
    )
}

fn numeric_comparison(op: &str) -> bool {
    matches!(op, "gt" | "gte" | "lt" | "lte")
}

fn single_operand(data: &Value) -> bool {
    let op = field(data, "operator");
    matches!(op, "eq" | "neq") || numeric_comparison(op)
}

fn cell<'a>(row: &'a Value, name: &str, table: bool) -> &'a Value {
    if !table && name == "id" {
        return &row["doc_id"];
    }
    if (table || COLUMNS.contains(&name))
        && let Some(v) = row.get(name)
    {
        return v;
    }
    if name.contains('.') {
        let mut at = row;
        for part in name.split('.') {
            let Some(next) = at.get(part) else {
                return &Value::Null;
            };
            at = next;
        }
        return at;
    }
    &row["extra_metadata"][name]
}

fn as_text(value: &Value, route: bool) -> String {
    match (route, value) {
        (true, Value::Bool(true)) => "True".into(),
        (true, Value::Bool(false)) => "False".into(),
        _ => string(value),
    }
}

fn distinct<'a>(
    rows: impl Iterator<Item = &'a Value>,
    name: &str,
    table: bool,
    route: bool,
    groups: bool,
) -> Choices {
    let name = name.trim();
    // Don't duplicate the entire project body in a choice list. The user
    // can still type a substring or literal text for a raw_text condition.
    if name.is_empty() || name == "raw_text" {
        return vec![];
    }
    let mut values = BTreeMap::<String, usize>::new();
    for row in rows {
        let v = as_text(cell(row, name, table), route);
        if !v.trim().is_empty() {
            let key = if groups { v.trim().to_owned() } else { v };
            *values.entry(key).or_default() += 1;
        }
    }
    values
        .into_iter()
        .map(|(v, n)| {
            let label = format!("{v} · {}", count(n));
            (v, label)
        })
        .collect()
}

fn groups(ws: &Workspace, data: &Value) -> Choices {
    let name = field(data, "group_field").trim();
    distinct(
        ws.corpus.iter(),
        if name.is_empty() { "institution" } else { name },
        false,
        false,
        true,
    )
}

fn join_keys(ws: &Workspace, data: &Value) -> Choices {
    let columns = |key| table_columns(result_rows(ws, Some(field(data, key))));
    let left = columns("left_artifact");
    let right = columns("right_artifact");
    left.intersection(&right).map(|key| column(key)).collect()
}

fn metrics(ws: &Workspace, data: &Value, names: bool) -> Choices {
    let selected = Some(field(data, "metric_artifact"));
    // A wide gate sees only the overall summary. In particular a candidate
    // K or a per-cluster field cannot supply a missing overall statistic.
    let summary = result_rows(ws, selected).find(|row| row["row_type"] == "overall");
    if let Some(row) = summary
        && let Some(map) = row.as_object()
    {
        let fields = map
            .iter()
            .filter(|(_, value)| !names || value.is_number())
            .map(|(k, _)| k.as_str())
            .collect::<BTreeSet<_>>();
        return fields.into_iter().map(column).collect();
    }
    if !names {
        return table_columns(result_rows(ws, selected))
            .into_iter()
            .map(column)
            .collect();
    }
    // Both long tables (metric/value) and wide tables (one column per
    // metric, e.g. cluster evaluation) are supported by the result gate.
    let mut choices = BTreeSet::new();
    for row in result_rows(ws, selected) {
        let v = cell(row, field(data, "metric_name_field"), true);
        if let Some(name) = v.as_str().filter(|v| !v.trim().is_empty()) {
            choices.insert(name);
        }
        if cell(row, field(data, "metric_field").trim(), true).is_null()
            && let Some(map) = row.as_object()
        {
            choices.extend(
                map.iter()
                    .filter(|(_, v)| v.is_number())
                    .map(|(k, _)| k.as_str()),
            );
        }
    }
    choices.into_iter().map(column).collect()
}

// New nodes are initialized with catalog examples. Those examples are not
// implicit filters, baselines or table names on an older, sparse node.
fn scalar(kind: &str, p: &Param, cfg: &Value) -> String {
    let key = p.param_id.as_str();
    if !cfg[key].is_null() {
        return string(&cfg[key]);
    }
    match (kind, key) {
        ("filter_by_metadata" | "conditional_router", "field")
        | ("group_compare" | "keyness_analysis", "baseline_group")
        | ("keyness_analysis", "comparison_group")
        | ("join_results", "left_artifact" | "right_artifact") => String::new(),
        _ => string(&p.default_value),
    }
}

pub(super) fn scope_items(
    def: &CatalogEntry,
    cfg: &Value,
    ws: Option<&Arc<Workspace>>,
) -> Vec<Item> {
    if def.kind != "corpus_input" {
        return vec![];
    }
    SCOPE
        .into_iter()
        .map(|(key, label, name)| {
            let ws = ws.cloned();
            let selected = rows(&cfg[key]).iter().map(string).collect();
            Item::checklist(key, label, selected, vec![])
                .choices_from(move |_| match &ws {
                    None => vec![],
                    Some(ws) if name == "doc_id" => documents(&ws.corpus),
                    Some(ws) => distinct(ws.corpus.iter(), name, false, false, false),
                })
                .hint(if name == "doc_id" {
                    "按标题或编号搜索，勾选要处理的文档。"
                } else {
                    "留空不限。同一字段可多选，不同字段需同时满足。"
                })
        })
        .chain(std::iter::once(
            Item::flag(
                "preserve_selection_order",
                "手动选择时按选中顺序读取",
                cfg["preserve_selection_order"] == true,
            )
            .hint("关闭时按项目顺序读取。由快速统计生成的流程默认保留原列表的排序。"),
        ))
        .collect()
}

fn list_key(kind: &str, key: &str) -> Option<&'static str> {
    Some(match (kind, key) {
        ("filter_by_metadata" | "conditional_router", "values_text") => "values",
        ("deduplicate_documents", "dedupe_keys_text") => "dedupe_keys",
        ("group_compare", "comparison_groups_text") => "comparison_groups",
        ("join_results", "join_keys_text") => "join_keys",
        ("select_dictionary_tables", "selected_table_ids_text") => "selected_table_ids",
        _ => return None,
    })
}

/// Match the executor's precedence. For filters and deduplication even an
/// empty structured list suppresses the legacy text. Routing additionally
/// supports an older, typed single value.
fn effective(kind: &str, key: &str, alias: &str, cfg: &Value) -> Vec<Value> {
    if let Some(list) = cfg[alias].as_array() {
        if matches!(kind, "filter_by_metadata" | "deduplicate_documents") {
            return list.clone();
        }
        let values = list
            .iter()
            .filter(|v| !string(v).trim().is_empty())
            .cloned()
            .collect::<Vec<_>>();
        if !values.is_empty() {
            return values;
        }
    }
    if kind == "conditional_router" && !cfg["value"].is_null() && cfg["value"] != "" {
        return vec![cfg["value"].clone()];
    }
    let text = field(cfg, key);
    let dedup = kind == "deduplicate_documents";
    let text = if dedup && text.trim().is_empty() {
        "title,year"
    } else {
        text
    };
    text.split(|c| matches!(c, ',' | '，') || !dedup && c == '\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Value::from)
        .collect()
}

/// Suggest only fields of this wire, without querying the database on the UI thread.
pub(super) fn input_fields(g: &Workflow, id: &str, slot: usize, ws: &Workspace) -> Choices {
    let schema = textflow_core::views::input_schema(g, id, slot, |id| ws.artifact_schema(id));
    schema
        .columns
        .iter()
        .map(|s| {
            if let Some(metric) = schema.measures.get(s) {
                let m = metric.meaning();
                (s.clone(), format!("{} · {} · {s}", m.label, m.unit))
            } else {
                // Generic inputs do not inherit built-in interpretations by name.
                (s.clone(), s.clone())
            }
        })
        .collect()
}

pub(super) fn item(
    def: &CatalogEntry,
    p: &Param,
    cfg: &Value,
    ws: Option<&Arc<Workspace>>,
) -> Option<Item> {
    let kind = def.kind.as_str();
    let key = p.param_id.as_str();
    if (kind, key) == ("semantic_ner", "entity_types") {
        return Some(entity_types(cfg));
    }
    let ws = ws?;
    let label = p.label.as_str();
    if (kind, key) == ("document_metadata", "fields_text") {
        let values = field(cfg, key)
            .split([',', '，', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let project = ws.clone();
        return Some(
            Item::checklist(key, label, values, vec![])
                .choices_from(move |_| {
                    corpus_columns(&project.corpus)
                        .into_iter()
                        .filter(|(name, _)| {
                            !matches!(name.as_str(), "raw_text" | "doc_id")
                                && !name.contains([',', '，', '\n'])
                        })
                        .collect()
                })
                .hint("可多选或自填分组字段。始终保留文档编号，清空后只取编号。"),
        );
    }
    if kind == "apply_review" && key == "review_set" {
        let selected = field(cfg, key);
        let options = textflow_core::views::review_choices(ws.current_project.as_ref()?, selected);
        return Some(Item::pick(key, label, selected, options).expandable().hint(
            "先在复核队列核定分类。选定版本按核定时间和内容冻结。更正后可在这里另选新版本。",
        ));
    }
    if kind == "table_input" {
        match key {
            "table_text" => return Some(Item::line(key, label, field(cfg, key)).multi(148.).hint(
                "请连同第一行列名一起粘贴 CSV 或制表符分列的内容，最多 1 MiB。表格会随工作流保存。",
            )),
            "artifact_id" => {
                let mut options = vec![
                    (String::new(), "使用下面粘贴的表格".to_string()),
                    ("@choose_file".into(), "选择本地文件…".to_owned()),
                ];
                if let Some(pr) = &ws.current_project {
                    for source in pr.table_sources.iter().rev() {
                        let storage = if source["storage"] == "reference" {
                            "校验引用"
                        } else {
                            "项目快照"
                        };
                        options.push((
                            string(&source["id"]),
                            format!(
                                "{} · {} 行 · {} · {}",
                                field(source, "filename"),
                                source["row_count"],
                                storage,
                                clip(field(source, "sha256"), 8)
                            ),
                        ));
                    }
                    for (index, run) in pr.run_history.iter().enumerate().rev() {
                        for a in rows(&run["artifacts"])
                            .iter()
                            .filter(|a| a["kind"] == "table")
                        {
                            options.push((
                                string(&a["artifact_id"]),
                                format!(
                                    "{} · {} · {} 行",
                                    crate::research::run_name(run, index),
                                    results::result_name(field(a, "result_key")),
                                    a["row_count"]
                                ),
                            ));
                        }
                    }
                }
                let saved = field(cfg, key);
                if !options.iter().any(|(id, _)| id == saved) {
                    options.push((saved.into(), format!("原产物不可用 · {saved}")));
                }
                return Some(
                    Item::pick(key, label, saved, options)
                        .expandable()
                        .hint("选择本地文件后点“应用修改”，可先预览再确认保存方式。也可以直接选择项目里的已存表。"),
                );
            }
            _ => {}
        }
    }
    if let Some(alias) = list_key(kind, key) {
        let route = kind == "conditional_router";
        let selected = effective(kind, key, alias, cfg)
            .iter()
            .map(|v| as_text(v, route))
            .collect();
        let ws = ws.clone();
        let multi = Item::checklist(alias, label, selected, vec![]);
        return Some(match alias {
            "selected_table_ids" => multi.choices_from(move |_| ws.current_project.as_ref().map_or_else(Vec::new, dictionary_choices))
                .hint("可选一类词表或具体分表。留空使用所有已启用分表。停用的分表不会参与计算。"),
            "dedupe_keys" => multi.choices_from(move |_| corpus_columns(&ws.corpus))
                .hint("按所选字段的组合去重。清空全部字段后不执行去重。"),
            "join_keys" => multi.choices_from(move |v| join_keys(&ws, v))
                .hint("从两张结果表的预览中选共有列，也可填写当前输入表的列名。"),
            "comparison_groups" => multi.choices_from(move |v| groups(&ws, v))
                .hint("留空比较所有分组。已选择时会一并统计基准组。"),
            _ => multi.single_when(single_operand).choices_from(move |v| {
                let name = field(v, "field");
                if route && table_route(v) {
                    distinct(result_rows(&ws, None), name, true, true, false)
                } else {
                    distinct(ws.corpus.iter(), name, false, route, false)
                }
            }).hint("先选字段，再选择或输入条件值。相等、不等和数值比较只用首值，重新选择会替换原值。正文请直接输入。"),
        });
    }
    let value = scalar(kind, p, cfg);
    let combo = || Item::combo(key, label, value.clone(), vec![]);
    let snapshot = ws.clone();
    Some(match (kind, key) {
        ("corpus_input", "year_from" | "year_to")
        | ("technology_indicators", "indicator_current_year") => combo()
            .choices_from(move |_| {
                snapshot
                    .corpus
                    .years()
                    .iter()
                    .map(|(y, n)| (y.clone(), format!("{y} · {} 篇", count(*n))))
                    .collect()
            })
            .hint(if kind == "corpus_input" {
                "可选项目年份或输入整数，留空不设限。"
            } else {
                "这是近期窗口的最后一年。请核对后保存，重跑会继续用这个年份。"
            }),
        ("group_institutions", "aliases")
        | ("semantic_research" | "matrix_study", "kind_aliases") => Item::line(key, label, value)
            .multi(106.)
            .hint(p.description.as_str()),
        ("conditional_router", "field") => combo()
            .value_caption(results::column_name)
            .choices_from(move |v| {
                if table_route(v) {
                    table_columns(result_rows(&snapshot, None))
                        .into_iter()
                        .map(column)
                        .collect()
                } else {
                    corpus_columns(&snapshot.corpus)
                }
            })
            .hint("表格候选来自项目最近的结果预览。运行时按连线读取实际输入表。"),
        ("filter_by_metadata" | "bucket_by_time", "field")
        | ("normalize_metadata", "year_source_field")
        | ("semantic_research", "kind_field" | "discipline_field" | "research_group_field")
        | ("group_compare" | "keyness_analysis", "group_field") => {
            corpus_field(ws, key, label, value).hint(p.description.as_str())
        }
        ("group_compare" | "keyness_analysis", "baseline_group")
        | ("keyness_analysis", "comparison_group") => combo()
            .choices_from(move |v| groups(&snapshot, v))
            .hint("候选值随分组字段更新。也可直接输入经上游标准化后的组名。"),
        ("join_results", "left_artifact" | "right_artifact")
        | ("result_gate", "metric_artifact") => combo()
            .choices_from(move |_| {
                snapshot
                    .current_project
                    .as_ref()
                    .map_or_else(Vec::new, artifacts)
            })
            .hint("从最近的结果预览中选择结果键。连接了输入表时优先使用连线。"),
        ("result_gate", "metric_name_field" | "metric_field" | "metric_name") => {
            let names = key == "metric_name";
            combo()
                .value_caption(results::column_name)
                .choices_from(move |v| metrics(&snapshot, v, names))
                .hint("从结果预览选指标。聚类评估仅按当前分组的总体行判定，缺值不放行。")
        }
        ("focus_terms", "term_field") => combo()
            .value_caption(results::column_name)
            .choices_from(|v| {
                let mut choices = vec![("auto".into(), "自动识别".into())];
                if v["term_source"] != "keywords" {
                    choices.push(column("term"));
                }
                if v["term_source"] != "feature_terms" && v["term_source"] != "term_set" {
                    choices.push(column("keyword"));
                }
                choices
            })
            .hint("按连线取词。关键词用 keyword，特征词和词集合用 term。词集合匹配完整词。"),
        _ => return None,
    })
}

// Keep the original JSON types for retained choices (especially boolean
// router operands and typed/null scope values). New entries are strings.
fn changed(previous: &[Value], submitted: &[Value], route: bool) -> Result<Option<Value>> {
    ensure!(
        submitted.iter().all(Value::is_string),
        "请选择列表中的值或输入文本"
    );
    if previous.len() == submitted.len()
        && previous
            .iter()
            .zip(submitted)
            .all(|(old, new)| new.as_str() == Some(as_text(old, route).as_str()))
    {
        return Ok(None);
    }
    if previous.iter().all(Value::is_string) {
        return Ok(Some(Value::Array(submitted.to_vec())));
    }
    // JSON null and "", or 2024 and "2024", have the same editor text.
    // Retain each occurrence in order, including a typed duplicate before
    // or after its textual counterpart, when another choice is changed.
    let mut typed = HashMap::<String, Vec<&Value>>::new();
    for v in previous.iter().rev() {
        typed.entry(as_text(v, route)).or_default().push(v);
    }
    Ok(Some(Value::Array(
        submitted
            .iter()
            .map(|v| {
                typed
                    .get_mut(v.as_str().unwrap_or_default())
                    .and_then(Vec::pop)
                    .unwrap_or(v)
                    .clone()
            })
            .collect(),
    )))
}

pub(super) fn save(
    def: &CatalogEntry,
    p: &Param,
    original: &Value,
    data: &Value,
    next: &mut Value,
) -> Result<bool> {
    let kind = def.kind.as_str();
    let key = p.param_id.as_str();
    if (kind, key) == ("semantic_ner", "entity_types") {
        if let Some(value) = data.get(key) {
            let types = parse_entity_types(value)?;
            if original.get(key).is_some() || !types.is_empty() {
                next[key] = json!(types);
            }
        }
        return Ok(true);
    }
    if (kind, key) == ("correlate_columns", "numeric_columns")
        && let Some(submitted) = data[key].as_array()
    {
        let keys = submitted.iter().map(string).collect::<Vec<_>>();
        ensure!(
            keys.iter().all(|s| !s.contains([',', '，', '\n'])),
            "请每次填写一个字段名称"
        );
        next[key] = keys.join(",").into();
        return Ok(true);
    }
    if (kind, key) == ("document_metadata", "fields_text")
        && let Some(submitted) = data[key].as_array()
    {
        let keys = submitted.iter().map(string).collect::<Vec<_>>();
        ensure!(
            keys.iter().all(|s| !s.contains([',', '，', '\n'])),
            "请每次填写一个字段名称"
        );
        let fields_text = keys.join(",");
        let chosen = textflow_core::workflow::MetadataTable { fields_text };
        let fields = chosen.columns()?;
        let current = textflow_core::workflow::MetadataTable {
            fields_text: field(original, key).into(),
        };
        if current.columns().ok().as_ref() != Some(&fields) {
            next[key] = chosen.fields_text.into();
        }
        return Ok(true);
    }
    let Some(alias) = list_key(kind, key) else {
        if matches!(
            (kind, key),
            ("filter_by_metadata" | "conditional_router", "field")
                | ("group_compare" | "keyness_analysis", "baseline_group")
                | ("keyness_analysis", "comparison_group")
                | ("join_results", "left_artifact" | "right_artifact")
                | ("corpus_input", "year_from" | "year_to")
                | ("focus_terms", "term_field")
        ) {
            if data.get(key).is_none() || data[key] == scalar(kind, p, original) {
                return Ok(true);
            }
            // On sparse graphs a new-node example may coincide with an
            // explicit choice. It still needs writing if it was blank before.
            next[key] = def.value(key, &string(&data[key]), &original[key])?;
            return Ok(true);
        }
        return Ok(false);
    };
    let Some(submitted) = data[alias].as_array() else {
        // Allow older text/JSON forms to fall through to save_structured.
        return Ok(data.get(alias).is_none()
            && data.get(key).is_none()
            && (kind != "conditional_router" || data.get("value").is_none()));
    };
    let old = effective(kind, key, alias, original);
    let route = kind == "conditional_router";
    if let Some(value) = changed(&old, submitted, route)? {
        if alias == "join_keys" {
            let keys = rows(&value)
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .collect::<BTreeSet<_>>();
            ensure!(
                !keys.is_empty() && !keys.contains("") && keys.len() == submitted.len(),
                "连接键不能为空或重复"
            );
        }
        next[alias] = value;
        // Clearing one list must not revive an obsolete fallback.
        if let Some(map) = next.as_object_mut() {
            map.remove(key);
            if route {
                map.remove("value");
            }
        }
    }
    Ok(true)
}

pub(super) fn save_scope(
    def: &CatalogEntry,
    original: &Value,
    data: &Value,
    next: &mut Value,
) -> Result<()> {
    if def.kind == "conditional_router" {
        // Run after *all* parameters, regardless of the catalog ordering.
        // Old workflows with an unusable operand remain readable and an
        // unrelated label edit must not silently change the old predicate.
        if numeric_comparison(field(next, "operator"))
            && [
                "operator",
                "field",
                "source_kind",
                "values",
                "value",
                "values_text",
            ]
            .iter()
            .any(|&k| next.get(k) != original.get(k))
        {
            let values = effective("conditional_router", "values_text", "values", next);
            let valid = values.first().is_some_and(|value| match value {
                Value::Bool(_) => true, // The router compares booleans as 0 or 1.
                Value::String(s) => s.trim().parse::<f64>().is_ok_and(f64::is_finite),
                _ => value.as_f64().is_some_and(f64::is_finite),
            });
            ensure!(valid, "数值比较需要有效数字，请重新选择或输入条件值");
        }
        return Ok(());
    }
    if def.kind != "corpus_input" {
        return Ok(());
    }
    if let Some(ordered) = data["preserve_selection_order"].as_bool() {
        if ordered {
            next["preserve_selection_order"] = true.into();
        } else if let Some(map) = next.as_object_mut() {
            map.remove("preserve_selection_order");
        }
    }
    for (key, _, _) in SCOPE {
        if let Some(submitted) = data.get(key) {
            let values = submitted
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("请选择文档或筛选值"))?;
            if let Some(value) = changed(rows(&original[key]), values, false)? {
                next[key] = value;
            }
        }
    }
    match field(next, "mode") {
        "selected_documents" => ensure!(
            rows(&next["selected_doc_ids"])
                .iter()
                .filter_map(Value::as_str)
                .any(|id| !id.trim().is_empty()),
            "请至少选择一篇文档"
        ),
        "filtered_subset" => {
            if let (Some(a), Some(b)) = (next["year_from"].as_i64(), next["year_to"].as_i64()) {
                ensure!(a <= b, "起始年份不能晚于结束年份");
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::update_config;
    use super::{
        CatalogEntry, Choices, Param, Project, Result, Value, Workspace, cell, corpus_columns,
        dictionary_choices, distinct, documents, groups, join_keys, metrics, result_rows, save,
        save_scope, single_operand, table_columns,
    };
    use serde_json::json;

    fn node(kind: &str, key: &str) -> CatalogEntry {
        CatalogEntry {
            kind: kind.into(),
            params: vec![Param {
                param_id: key.into(),
                kind: "string".into(),
                label: "参数".into(),
                default_value: json!(""),
                description: String::new(),
                options: vec![],
            }],
            ..Default::default()
        }
    }

    fn update(kind: &str, key: &str, original: Value, data: Value) -> Result<Value> {
        let def = node(kind, key);
        let mut next = original.clone();
        assert!(save(&def, &def.params[0], &original, &data, &mut next)?);
        Ok(next)
    }

    fn keys(choices: Choices) -> Vec<String> {
        choices.into_iter().map(|(key, _)| key).collect()
    }

    #[test]
    fn scalar_operators_replace_the_operand_and_numeric_routes_reject_stale_text() -> Result<()> {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../../resources/native-catalog.json"))?;
        let def: CatalogEntry = serde_json::from_value(
            catalog["node_definitions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["type"] == "conditional_router")
                .unwrap()
                .clone(),
        )?;
        for op in ["eq", "neq", "gt", "gte", "lt", "lte"] {
            assert!(single_operand(&json!({"operator":op})));
        }
        for op in ["in", "not_in", "contains", ""] {
            assert!(!single_operand(&json!({"operator":op})));
        }
        let old =
            json!({"field":"institution","operator":"in","values_text":"OpenAI","extension":7});
        for op in ["gt", "gte", "lt", "lte"] {
            let mut data = json!({"field":"year","operator":op,"values":["OpenAI","2020"]});
            assert!(update_config(&def, &old, &data).is_err());
            for bad in [json!([]), json!(["NaN"]), json!(["1e309"]), json!(["   "])] {
                data["values"] = bad;
                assert!(update_config(&def, &old, &data).is_err());
            }
            data["values"] = json!(["2020"]);
            assert_eq!(
                update_config(&def, &old, &data)?,
                json!({"field":"year","operator":op,"values":["2020"],"extension":7})
            );
        }
        let legacy = json!({"field":"year","operator":"gt","values_text":"old"});
        assert_eq!(
            update_config(
                &def,
                &legacy,
                &json!({"field":"year","operator":"gt","values":["old"]})
            )?,
            legacy
        );
        let typed = json!({"field":"year","operator":"gte","values":[2020,2021]});
        assert_eq!(
            update_config(&def, &typed, &json!({"values":["2020","2021"]}))?,
            typed
        );
        assert_eq!(
            update_config(&def, &typed, &json!({"values":["2021"]}))?["values"],
            json!([2021])
        );
        let boolean = json!({"operator":"eq","field":"flag","value":true});
        assert_eq!(
            update_config(&def, &boolean, &json!({"operator":"gte","values":["True"]}))?["value"],
            true
        );
        Ok(())
    }

    #[test]
    fn clearing_missing_values_does_not_change_other_values_with_identical_text() -> Result<()> {
        let cfg = json!({"mode":"filtered_subset","institution_values":[null,"","2024",2024]});
        let mut next = cfg.clone();
        let def = node("corpus_input", "mode");
        save_scope(
            &def,
            &cfg,
            &json!({"institution_values":["","","2024","2024","x"]}),
            &mut next,
        )?;
        assert_eq!(
            next["institution_values"],
            json!([null, "", "2024", 2024, "x"])
        );
        save_scope(
            &def,
            &cfg,
            &json!({"institution_values":["2024","2024"]}),
            &mut next,
        )?;
        assert_eq!(next["institution_values"], json!(["2024", 2024]));
        let old = json!({"values":[null,""],"values_text":"stale"});
        assert_eq!(
            update(
                "filter_by_metadata",
                "values_text",
                old,
                json!({"values":[]})
            )?,
            json!({"values":[]})
        );
        Ok(())
    }

    #[test]
    fn choosing_an_example_for_a_sparse_legacy_node_persists_the_explicit_selection() -> Result<()>
    {
        let mut def = node("filter_by_metadata", "field");
        def.params[0].default_value = json!("institution");
        let cfg = json!({"extension":"x"});
        let mut next = cfg.clone();
        assert!(save(
            &def,
            &def.params[0],
            &cfg,
            &json!({"field":""}),
            &mut next
        )?);
        assert_eq!(next, cfg);
        assert!(save(
            &def,
            &def.params[0],
            &cfg,
            &json!({"field":"institution"}),
            &mut next
        )?);
        assert_eq!(next, json!({"field":"institution","extension":"x"}));
        Ok(())
    }

    #[test]
    fn entity_types_accept_known_names_and_reject_unknown_or_duplicate_codes() -> Result<()> {
        let original = json!({"extra":true});
        let submit = |v: Value| {
            update(
                "semantic_ner",
                "entity_types",
                original.clone(),
                json!({"entity_types":v}),
            )
        };
        assert_eq!(submit(json!([]))?, original);
        assert_eq!(
            submit(json!([" per ", "机构"]))?,
            json!({"extra":true,"entity_types":["PER","ORG"]})
        );
        for v in [
            json!(["per", "人名"]),
            json!(["XYZ"]),
            json!("LOC"),
            json!([123]),
        ] {
            assert!(submit(v).is_err());
        }
        Ok(())
    }

    #[test]
    fn titles_search_by_name_but_scope_stores_exact_ids_and_full_values() -> Result<()> {
        let docs = [
            json!({"doc_id":"A,1","title":"同名"}),
            json!({"doc_id":"B","title":"同名"}),
        ];
        let choices = documents(&docs);
        assert!(choices.iter().all(|(_, label)| label.contains("同名")));
        assert_ne!(choices[0].1, choices[1].1);
        assert_eq!(keys(choices), ["A,1", "B"]);
        let def = node("corpus_input", "mode");
        let cfg = json!({"mode":"selected_documents","source_values":[null, "上海,中国"],
            "selected_doc_ids":["gone"],"extension":1});
        let mut next = cfg.clone();
        save_scope(
            &def,
            &cfg,
            &json!({"selected_doc_ids":["gone","A,1"]}),
            &mut next,
        )?;
        assert_eq!(
            next,
            json!({"mode":"selected_documents","source_values":[null,"上海,中国"],
            "selected_doc_ids":["gone","A,1"],"extension":1})
        );
        assert!(save_scope(&def, &cfg, &json!({"selected_doc_ids":[]}), &mut next).is_err());
        next = json!({"mode":"filtered_subset","year_from":2025,"year_to":2024});
        assert!(save_scope(&def, &cfg, &json!({}), &mut next).is_err());
        Ok(())
    }

    #[test]
    fn corpus_choices_follow_the_compute_projection_and_grouping_rules() {
        let ws = Workspace {
            corpus: vec![
                json!({"doc_id":"1","id":"internal","status":"ready","source":"岩土工程",
                    "institution":" 甲 ","year":2020,"extra_metadata":{"discipline":"工程","source":"专利","ref":{"type":"A"}}}),
                json!({"doc_id":"2","institution":"甲","year":2021,"extra_metadata":{"active":true}}),
            ].into(),
            ..Default::default()
        };
        let fields = keys(corpus_columns(&ws.corpus));
        for name in [
            "year",
            "source",
            "extra_metadata.source",
            "discipline",
            "extra_metadata.ref.type",
            "active",
        ] {
            assert!(fields.iter().any(|key| key == name), "{name}");
        }
        assert!(!fields.iter().any(|key| matches!(&**key, "id" | "status")));
        let row = &ws.corpus[0];
        assert_eq!(cell(row, "id", false), "1");
        assert_eq!(cell(row, "source", false), "岩土工程");
        assert_eq!(cell(row, "extra_metadata.source", false), "专利");
        assert_eq!(cell(row, "extra_metadata.ref.type", false), "A");
        assert_eq!(keys(groups(&ws, &json!({}))), ["甲"]);
        assert_eq!(
            keys(groups(&ws, &json!({"group_field":"year"}))),
            ["2020", "2021"]
        );
        assert_eq!(
            keys(distinct(
                ws.corpus.iter(),
                "institution",
                false,
                false,
                false
            )),
            [" 甲 ", "甲"]
        );
        assert_eq!(
            keys(distinct(ws.corpus.iter(), "active", false, true, false)),
            ["True"]
        );
        assert_eq!(
            keys(distinct(ws.corpus.iter(), "active", false, false, false)),
            ["true"]
        );
    }

    #[test]
    fn metadata_and_routing_use_different_fallbacks_and_preserve_types() -> Result<()> {
        let cfg = json!({"values":[],"values_text":"stale","extension":{"tag":1}});
        assert_eq!(
            update(
                "filter_by_metadata",
                "values_text",
                cfg.clone(),
                json!({"values":[]})
            )?,
            cfg
        );
        let old = json!({"values":[],"value":true,"values_text":"stale","extension":2});
        assert_eq!(
            update(
                "conditional_router",
                "values_text",
                old.clone(),
                json!({"values":["True"]})
            )?,
            old
        );
        assert_eq!(
            update(
                "conditional_router",
                "values_text",
                old.clone(),
                json!({"values":["True","a,b"]})
            )?,
            json!({"values":[true,"a,b"],"extension":2})
        );
        assert_eq!(
            update(
                "conditional_router",
                "values_text",
                old,
                json!({"values":[]})
            )?,
            json!({"values":[],"extension":2})
        );
        let typed = json!({"values":[2025,"A，B"],"values_text":"old"});
        assert_eq!(
            update(
                "filter_by_metadata",
                "values_text",
                typed,
                json!({"values":["2025","上海,中国"]})
            )?,
            json!({"values":[2025,"上海,中国"]})
        );
        Ok(())
    }

    #[test]
    fn legacy_lists_round_trip_unchanged_and_clear_without_stale_text() -> Result<()> {
        for (kind, key, alias, text, expected) in [
            (
                "select_dictionary_tables",
                "selected_table_ids_text",
                "selected_table_ids",
                " A，b\nc ",
                json!(["A", "b", "c"]),
            ),
            (
                "group_compare",
                "comparison_groups_text",
                "comparison_groups",
                " 甲，乙\n丙 ",
                json!(["甲", "乙", "丙"]),
            ),
            (
                "deduplicate_documents",
                "dedupe_keys_text",
                "dedupe_keys",
                "",
                json!(["title", "year"]),
            ),
        ] {
            let cfg = json!({(key):text,"custom":"retained"});
            assert_eq!(
                update(kind, key, cfg.clone(), json!({(alias):expected}))?,
                cfg
            );
            assert_eq!(
                update(kind, key, cfg, json!({(alias):[]}))?,
                json!({(alias):[],"custom":"retained"})
            );
        }
        assert!(
            update(
                "join_results",
                "join_keys_text",
                json!({"join_keys":["id"]}),
                json!({"join_keys":["a"," a "]})
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn enabled_sheets_and_actual_result_columns_drive_choices() -> Result<()> {
        let p: Project = serde_json::from_value(json!({
            "id":"p","name":"","description":"","updated_at":"","source_files":[],"settings":{},
            "workflow_definitions":[],"active_workflow_id":"","import_template":{},
            "dictionary_set":{"collections":{"stopwords":{"name":"停用词","description":"","tables":[
                {"id":"one","name":"项目词","editable":true,"built_in":false,"enabled":true,"entry_count":2},
                {"id":"two","name":"已停用","editable":true,"built_in":false,"enabled":false,"entry_count":3}
            ]}}},"run_history":[],"results":{
                "left":[{"term":"A","count":2}],"right":[{"term":"A","score":1}],
                "wide":[{"row_type":"cluster","cluster_share":0.8},
                    {"row_type":"overall","silhouette_score":0.56,"stability_ari":null},
                    {"row_type":"candidate","stability_ari":0.95,"iterations":1}],
                "long":[{"metric":"rank","value":1}],"report_files":[{"secret":"skip"}]},
            "result_counts":{"left":1,"right":1,"long":1,"wide":1},
            "corpus_resources":[],"corpus_views":[],"ingestion_specs":[],"review_tasks":[],
            "experiment_specs":[],"artifact_records":[]
        }))?;
        assert_eq!(keys(dictionary_choices(&p)), ["stopwords", "one"]);
        let ws = Workspace {
            current_project: Some(p),
            ..Default::default()
        };
        assert_eq!(
            keys(join_keys(
                &ws,
                &json!({"left_artifact":"left","right_artifact":"right"})
            )),
            ["term"]
        );
        assert!(!table_columns(result_rows(&ws, None)).contains("secret"));
        let mut data =
            json!({"metric_artifact":"long","metric_name_field":"metric","metric_field":"value"});
        assert_eq!(keys(metrics(&ws, &data, true)), ["rank"]);
        data["metric_artifact"] = "wide".into();
        assert_eq!(keys(metrics(&ws, &data, true)), ["silhouette_score"]);
        assert_eq!(
            keys(metrics(&ws, &data, false)),
            ["row_type", "silhouette_score", "stability_ari"]
        );
        Ok(())
    }
}
