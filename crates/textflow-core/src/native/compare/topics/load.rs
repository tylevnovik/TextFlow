//! Verify each branch independently. Keep a good topic alignment usable when
//! the much larger per-document table did not survive an older archive.
use super::{Branch, Calendar, Topic};
use crate::{
    model::{field, rows},
    result_base,
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const TERMS: &str = "topic_term_table";
const DOCS: &str = "document_topic_table";
const OP: &str = "topic_modeling";

fn topic_table(key: &str) -> bool {
    matches!(result_base(key), TERMS | DOCS)
}

pub(super) fn nodes(run: &Value) -> BTreeSet<&str> {
    let mut nodes = BTreeSet::new();
    for item in rows(&run["node_runs"]) {
        if item["node_type"] == OP
            || rows(&item["output_ports"])
                .iter()
                .filter_map(Value::as_str)
                .any(topic_table)
        {
            nodes.insert(field(item, "node_id"));
        }
    }
    for (key, item) in run["execution_plan"]["analysis_outputs"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if topic_table(key) {
            nodes.insert(field(item, "node_id"));
        }
    }
    for item in rows(&run["artifacts"]) {
        if item["kind"] == "table" && topic_table(field(item, "result_key")) {
            nodes.insert(field(item, "node_id"));
        }
    }
    if nodes.is_empty() && run["execution_plan"]["operations"][OP].is_object() {
        // An old trace can prove the operator ran without identifying the
        // node. Report this as insufficient evidence for a comparison.
        nodes.insert("");
    }
    nodes
}

fn artifact<'a>(run: &'a Value, node: &str, base: &str, record: &Value) -> Option<&'a Value> {
    let tables = rows(&run["artifacts"]);
    let mut found = tables.iter().filter(|item| {
        item["kind"] == "table"
            && item["node_id"] == node
            && result_base(field(item, "result_key")) == base
    });
    let item = found.next()?;
    let key = field(item, "result_key");
    let bindings = &run["execution_plan"]["analysis_outputs"];
    let binding = &bindings[key];
    let n = &record["output_previews"][base]["row_count"];
    let ports = rows(&record["output_ports"]);
    let ordinal = key
        .rsplit_once("__")
        .and_then(|(_, n)| n.parse::<u64>().ok())
        .unwrap_or(1);
    if found.next().is_some()
        || field(item, "artifact_id").is_empty()
        || (!ports.is_empty() && !ports.iter().any(|port| port == base || port == key))
        || bindings
            .as_object()
            .into_iter()
            .flatten()
            .any(|(name, b)| result_base(name) == base && b["node_id"] == node && name != key)
        || tables
            .iter()
            .filter(|other| {
                other["artifact_id"] == item["artifact_id"]
                    || (other["kind"] == "table" && other["result_key"] == key)
            })
            .count()
            != 1
        || (!n.is_null() && n != &item["row_count"])
        || (!binding.is_null()
            && (binding["node_id"] != node
                || (!binding["base"].is_null() && binding["base"] != base)
                || (!binding["ordinal"].is_null() && binding["ordinal"] != ordinal)
                || (!binding["route"].is_null()
                    && !record["text_route"].is_null()
                    && binding["route"] != record["text_route"])))
    {
        return None;
    }
    Some(item)
}

#[derive(Deserialize)]
struct Term {
    topic_id: usize,
    topic_label: String,
    #[serde(default)]
    label_locked: bool,
    term: String,
    rank: usize,
    topic_algorithm: Option<String>,
}

fn topics(db: &Connection, run: &Value, table: &Value) -> Option<(Vec<Topic>, Option<String>)> {
    let mut data = BTreeMap::new();
    let mut algorithm = None;
    super::super::archive::read(db, run, table, |row: Term| {
        if row.rank == 0 || row.term.trim().is_empty() || row.topic_label.trim().is_empty() {
            return None;
        }
        if let Some(method) = row.topic_algorithm
            && *algorithm.get_or_insert_with(|| method.clone()) != method
        {
            return None;
        }
        let (name, lock, terms) = data
            .entry(row.topic_id)
            .or_insert_with(|| (row.topic_label.clone(), row.label_locked, BTreeMap::new()));
        if *name != row.topic_label
            || *lock != row.label_locked
            || terms.insert(row.rank, row.term).is_some()
            || data.len() > 32
        {
            return None;
        }
        Some(())
    })?;
    let mut locked = HashSet::new();
    let mut topics = Vec::new();
    for (id, (label, lock, terms)) in data {
        if terms.keys().copied().ne(1..=terms.len()) || (lock && !locked.insert(label.clone())) {
            return None;
        }
        topics.push(Topic {
            id,
            label,
            locked: lock,
            preview: terms.values().take(5).cloned().collect(),
            terms: terms.into_values().collect(),
            years: Calendar::new(),
        });
    }
    Some((topics, algorithm))
}

#[derive(Deserialize)]
struct Document {
    topic_id: usize,
    year: Option<i64>,
    doc_id: Option<String>,
    topic_label: Option<String>,
    topic_algorithm: Option<String>,
}

fn documents(
    db: &Connection,
    run: &Value,
    table: &Value,
    topics: &mut [Topic],
    algorithm: Option<&str>,
) -> Option<Calendar> {
    let mut seen = HashSet::new();
    let mut totals = Calendar::new();
    let mut counts = vec![Calendar::new(); topics.len()];
    super::super::archive::read(db, run, table, |row: Document| {
        let i = topics.binary_search_by_key(&row.topic_id, |t| t.id).ok()?;
        if row
            .topic_label
            .as_ref()
            .is_some_and(|s| s != &topics[i].label)
            || row
                .topic_algorithm
                .as_deref()
                .zip(algorithm)
                .is_some_and(|(x, y)| x != y)
            || row
                .doc_id
                .is_some_and(|id| id.is_empty() || !seen.insert(id))
        {
            return None;
        }
        *totals.entry(row.year).or_default() += 1;
        *counts[i].entry(row.year).or_default() += 1;
        Some(())
    })?;
    for (topic, years) in topics.iter_mut().zip(counts) {
        topic.years = years;
    }
    Some(totals)
}

pub(super) fn branch(db: Option<&Connection>, run: &Value, node: &str, present: bool) -> Branch {
    let records = rows(&run["node_runs"]);
    let mut found = records.iter().filter(|r| r["node_id"] == node);
    let record = found.next().unwrap_or(&Value::Null);
    let mut branch = Branch {
        meta: json!({"available":false,"status":"资料不足，无法核实代表词归档",
            "label":record["label"],"route":record["text_route"]}),
        ..Default::default()
    };
    if !present {
        branch.meta["status"] =
            if !records.is_empty() && records.iter().all(|r| r["node_type"].is_string()) {
                "本轮未运行此主题节点"
            } else {
                "缺少节点记录，无法确认本轮是否运行"
            }
            .into();
        return branch;
    }
    if node.is_empty()
        || field(run, "run_id").is_empty()
        || found.next().is_some()
        || (!record["node_type"].is_null() && record["node_type"] != OP)
    {
        branch.meta["status"] = "资料不足，无法核实主题节点身份".into();
        return branch;
    }
    if (!run["status"].is_null() && run["status"] != "completed")
        || (!record["status"].is_null() && record["status"] != "completed")
    {
        branch.meta["status"] = "本轮未完成此主题分析".into();
        return branch;
    }
    let (Some(db), Some(table)) = (db, artifact(run, node, TERMS, record)) else {
        return branch;
    };
    let key = field(table, "result_key");
    let binding = &run["execution_plan"]["analysis_outputs"][key];
    if field(record, "label").is_empty() {
        branch.meta["label"] = binding["label"].clone();
    }
    if record["text_route"].is_null() {
        branch.meta["route"] = binding["route"].clone();
    }
    branch.meta["terms_key"] = key.into();
    let Some((mut topics, algorithm)) = topics(db, run, table) else {
        return branch;
    };
    if topics.is_empty() {
        branch.meta["status"] = "本轮已运行，没有可供对齐的代表词".into();
        return branch;
    }
    branch.meta["available"] = true.into();
    branch.meta["status"] = "已核实代表词归档".into();
    branch.meta["topic_count"] = topics.len().into();
    branch.meta["algorithm"] = json!(algorithm);
    // A suffix may change between runs, but both tables from one node must
    // carry the same suffix *within* that run.
    if let Some(table) = artifact(run, node, DOCS, record)
        && field(table, "result_key").strip_prefix(DOCS) == key.strip_prefix(TERMS)
        && let Some(totals) = documents(db, run, table, &mut topics, algorithm.as_deref())
    {
        branch.meta["documents_key"] = table["result_key"].clone();
        branch.meta["document_count"] = totals.values().sum::<i64>().into();
        branch.meta["undated"] = totals.get(&None).copied().unwrap_or(0).into();
        branch.meta["has_years"] = totals.keys().any(Option::is_some).into();
        branch.meta["year_status"] = if totals.is_empty() {
            "没有获分配主主题的文档"
        } else if totals.keys().all(Option::is_none) {
            "未记录年份，无法按年核对"
        } else {
            "已核实文档主题归档"
        }
        .into();
        branch.calendar = Some(totals);
    } else {
        branch.meta["year_status"] = "资料不足，无法核实文档主题归档或年份".into();
    }
    branch.topics = topics;
    branch
}
