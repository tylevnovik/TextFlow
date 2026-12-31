//! Compare immutable, per-run summaries. Never compare the latest table to itself.
mod archive;
mod ranking;
mod search;
mod topics;
use crate::{
    model::{field, rows, string},
    repository::ProjectSource,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn artifacts(run: &Value) -> BTreeMap<String, &Value> {
    let mut out = BTreeMap::new();
    for r in rows(&run["artifacts"]) {
        let name = ["step", "result_key", "node_id", "kind"]
            .into_iter()
            .map(|k| field(r, k))
            .find(|s| !s.is_empty())
            .unwrap_or("artifact");
        let mut k = name.to_string();
        let mut index = 1;
        while out.contains_key(&k) {
            index += 1;
            k = format!("{name} ({index})")
        }
        out.insert(k, r);
    }
    out
}
fn count(a: &Value) -> i64 {
    ["record_count", "row_count", "preview_rows"]
        .into_iter()
        .find_map(|k| a[k].as_i64())
        .unwrap_or(0)
}
fn files(a: &Value) -> BTreeSet<String> {
    let mut out = rows(&a["output_files"])
        .iter()
        .map(string)
        .collect::<BTreeSet<_>>();
    if out.is_empty() && !field(a, "relative_path").is_empty() {
        out.insert(string(&a["relative_path"]));
    }
    out
}
fn metric(l: i64, r: i64) -> Value {
    json!({"left":l,"right":r,"delta":r-l})
}
fn workflow_changes(root: &Path, left: &Value, right: &Value) -> Value {
    use super::archived_workflow::read;
    let (Some(a), Some(b)) = (read(root, left), read(root, right)) else {
        return Value::Null;
    };
    let old = a
        .nodes
        .iter()
        .map(|n| (&n.node_id, n))
        .collect::<BTreeMap<_, _>>();
    let new = b
        .nodes
        .iter()
        .map(|n| (&n.node_id, n))
        .collect::<BTreeMap<_, _>>();
    let mut changes = vec![];
    for id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        match (old.get(id), new.get(id)) {
            (Some(x), Some(y)) if x.node_type == y.node_type => {
                for key in x
                    .config
                    .as_object()
                    .into_iter()
                    .chain(y.config.as_object())
                    .flat_map(|o| o.keys())
                    .collect::<BTreeSet<_>>()
                {
                    if x.config.get(key) != y.config.get(key) {
                        changes.push(json!({"node_id":id,"node_type":y.node_type,"label":y.label,
                            "key":key,"left":x.config[key],"right":y.config[key]}));
                    }
                }
                if x.bypassed() != y.bypassed() {
                    changes.push(json!({"node_id":id,"label":y.label,
                        "change":if y.bypassed(){"改为旁路"}else{"恢复运行"}}));
                }
            }
            (x, y) => {
                if let Some(n) = x {
                    changes.push(json!({"node_id":id,"label":n.label,"change":"移除节点"}));
                }
                if let Some(n) = y {
                    changes.push(json!({"node_id":id,"label":n.label,"change":"加入节点"}));
                }
            }
        }
    }
    Value::Array(changes)
}
fn compare(root: &Path, left: &Value, right: &Value) -> Value {
    let a = artifacts(left);
    let b = artifacts(right);
    let mut changes = vec![];
    let mut total = 0;
    for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
        let first = a.get(key).copied().unwrap_or(&Value::Null);
        let last = b.get(key).copied().unwrap_or(&Value::Null);
        let (l, r) = (count(first), count(last));
        let (lf, rf) = (files(first), files(last));
        total += r - l;
        changes.push(json!({"step":key,"left_record_count":l,"right_record_count":r,"record_count_delta":r-l,
            "added_files":rf.difference(&lf).collect::<Vec<_>>(),"removed_files":lf.difference(&rf).collect::<Vec<_>>(),
            "left":first,"right":last}));
    }
    let series = |k: &str| metric(rows(&left[k]).len() as i64, rows(&right[k]).len() as i64);
    let docs = metric(
        left["processed_document_count"].as_i64().unwrap_or(0),
        right["processed_document_count"].as_i64().unwrap_or(0),
    );
    let pair = |k: &str| json!({"left":left[k],"right":right[k]});
    let changed = |key: &str| {
        let a = field(&left["execution_plan"], key);
        let b = field(&right["execution_plan"], key);
        (!a.is_empty() && !b.is_empty()).then_some(a != b)
    };
    json!({"left_run_id":left["run_id"],"right_run_id":right["run_id"],
       "metrics":{"processed_document_count":docs,"warning_count":series("warnings"),"error_count":series("errors"),"artifact_count":metric(a.len()as i64,b.len()as i64)},
       "runtime_profile_diff":{"recipe":pair("recipe_id"),"output_bundle":pair("output_bundle_id"),"workflow_hash":pair("workflow_hash"),
           "scope":pair("run_scope_summary"),"request_changed":changed("input_sha256"),
           "dictionary_changed":changed("dictionary_hash"),
           "engine":{"left":left["execution_plan"]["mode"],"right":right["execution_plan"]["mode"]}},
       "workflow_changes":workflow_changes(root,left,right),"artifact_diffs":changes,
       "summary":format!("产物行数变化 {total:+}，文档数变化 {:+}。",docs["delta"].as_i64().unwrap_or(0))})
}
// Optional check on small archived tables. A short preview never proves
// absence. Keep the ordinary comparison available if an archive is missing.
fn exact_count(rows: &Value, expected: u64, column: &str, value: &str) -> Option<i64> {
    let data = rows.as_array()?;
    if data.len() as u64 != expected || data.iter().any(|row| !row[column].is_string()) {
        return None;
    }
    Some(data.iter().filter(|row| row[column] == value).count() as i64)
}
fn matching_rows(
    db: &rusqlite::Connection,
    run: &Value,
    query: crate::engine::RowMatch<'_>,
) -> Option<i64> {
    let crate::engine::RowMatch {
        table: key,
        column,
        value: text,
    } = query;
    let mut tables = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["result_key"] == key && a["kind"] == "table" && a["run_id"] == run["run_id"]);
    let a = tables.next()?;
    let n = a["row_count"].as_u64()?;
    if n > 4096 || tables.next().is_some() || column.is_empty() {
        return None;
    }
    let data = small_table(db, run, a, 4096)?;
    exact_count(&data, n, column, text)
}

// A preview is not an authority on a historical row, even if it happens
// to contain all visible hits. A missing/corrupt archive leaves no evidence.
fn small_table(db: &rusqlite::Connection, run: &Value, a: &Value, limit: usize) -> Option<Value> {
    let key = a["result_key"].as_str()?;
    let table = crate::archive::TableRef::find(run, key).ok()?;
    table
        .bounded_rows(db, limit, 32 << 20)
        .ok()
        .map(Value::Array)
}
pub fn runs(src: &ProjectSource, p: &Value) -> Result<Value> {
    let m = super::store::manifest(src)?;
    let find =
        |key: &str| crate::archive::lookup_run(&m, field(p, key))?.context("找不到指定的运行记录");
    let (left, right) = (find("left_run_id")?, find("right_run_id")?);
    let limit = p
        .get("top_k")
        .map(|n| {
            n.as_u64()
                .filter(|k| (1..=100).contains(k))
                .context("比较范围应为 1 至 100 项")
        })
        .transpose()?
        .unwrap_or(25) as usize;
    let mut result = compare(src.root(), left, right);
    result["project_id"] = m["id"].clone();
    let db = src.db().ok();
    ranking::enrich(
        &mut result,
        db.as_ref(),
        src.root(),
        left,
        right,
        limit,
        field(p, "term").trim(),
        &ranking::Selections::from_request(p),
    );
    if let Some(query) = crate::engine::RowMatch::requested(p)
        && let Some(conn) = db.as_ref()
        && let (Some(a), Some(b)) = (
            matching_rows(conn, left, query),
            matching_rows(conn, right, query),
        )
    {
        result["matched_rows"] = metric(a, b);
        result["matched_rows"]["query"] = json!(query);
    }
    let queries = search::compare(db.as_ref(), left, right);
    if !queries.is_empty() {
        result["search_comparison"] = Value::Array(queries);
    }
    let topics = topics::compare(db.as_ref(), left, right);
    if !topics.is_empty() {
        result["topic_comparison"] = Value::Array(topics);
    }
    Ok(result)
}
pub fn list(src: &ProjectSource, p: &Value) -> Result<Value> {
    let mut artifacts = crate::repository::artifacts(&src.db()?)?;
    if !field(p, "run_id").is_empty() {
        artifacts
            .as_array_mut()
            .unwrap()
            .retain(|a| a["run_id"] == p["run_id"]);
    }
    Ok(artifacts)
}
#[cfg(test)]
mod tests {
    #[test]
    fn exact_matching_distinguishes_zero_from_a_missing_column_or_partial_archive() {
        let sample = serde_json::json!([{"term":"甲"},{"term":"乙"},{"term":"甲"}]);
        assert_eq!(super::exact_count(&sample, 3, "term", "甲"), Some(2));
        assert_eq!(super::exact_count(&sample, 3, "term", "丙"), Some(0));
        assert_eq!(super::exact_count(&sample, 4, "term", "丙"), None);
        assert_eq!(super::exact_count(&sample, 3, "other", "丙"), None);
    }
    use super::*;
    #[test]
    fn legacy_csv_keeps_order_and_missing_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = dir.path().join("runs/run-1/outputs");
        std::fs::create_dir_all(&outputs).unwrap();
        std::fs::write(
            outputs.join("frequency_table.csv"),
            "term\n书\n甲\n甲\n册\n",
        )
        .unwrap();
        let a = json!({"run_id":"run-1","artifacts":[{"node_id":"a","row_count":5},{"node_id":"a","row_count":1}]});
        let b = json!({"run_id":"run-2","comparison_snapshot":{"frequency_table":["甲","乙"]},"artifacts":[{"node_id":"a","row_count":3}]});
        let mut v = compare(dir.path(), &a, &b);
        ranking::enrich(
            &mut v,
            None,
            dir.path(),
            &a,
            &b,
            25,
            "",
            &ranking::Selections::default(),
        );
        assert_eq!(
            v["top_term_diff"],
            json!({"available":true,"added":["乙"],"removed":["书","册"]})
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert_eq!(v["artifact_diffs"][0]["record_count_delta"], -2);
        assert_eq!(v["artifact_diffs"][1]["step"], "a (2)");
        ranking::enrich(
            &mut v,
            None,
            dir.path(),
            &json!({"run_id":"../runs/run-1"}),
            &b,
            25,
            "",
            &ranking::Selections::default(),
        );
        assert_eq!(v["top_term_diff"]["available"], false);
    }
}
