//! Compare immutable, per-run summaries. Never compare the latest table to itself.
use crate::{
    model::{field, rows, string},
    repository::{ProjectSource, file},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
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
fn diff(a: &Value, b: &Value, key: &str) -> Value {
    if !a[key].is_array() || !b[key].is_array() {
        return json!({"available":false,"added":[],"removed":[]});
    }
    let (a, b) = (rows(&a[key]), rows(&b[key]));
    json!({"available":true,"added":b.iter().filter(|v|!a.contains(v)).collect::<Vec<_>>(),
        "removed":a.iter().filter(|v|!b.contains(v)).collect::<Vec<_>>()})
}

/// Older runs did not have comparison_snapshot. Read their saved CSVs only
/// when every path component is a real directory inside the project.
fn legacy(path: &Path, column: &str) -> Option<Value> {
    if !path.is_file() || path.symlink_metadata().ok()?.file_type().is_symlink() {
        return None;
    }
    let mut reader = csv::Reader::from_path(path).ok()?;
    let i = reader.headers().ok()?.iter().position(|s| s == column)?;
    let mut seen = HashSet::new();
    let mut terms = vec![];
    for r in reader.records() {
        let r = r.ok()?;
        let word = r.get(i)?.trim();
        if !word.is_empty() && seen.insert(word.to_owned()) && column != "cluster_id" {
            terms.push(word.to_owned());
            if terms.len() == 25 {
                break;
            }
        }
    }
    Some(if column == "cluster_id" {
        json!(seen.len())
    } else {
        json!(terms)
    })
}
fn snapshot(root: &Path, run: &Value) -> Value {
    if let Some(v) = run.get("comparison_snapshot").filter(|v| v.is_object()) {
        return v.clone();
    }
    let id = field(run, "run_id");
    let mut values = json!({});
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return values;
    }
    let Ok(base) = root.canonicalize() else {
        return values;
    };
    let folder = base.join("runs").join(id).join("outputs");
    if folder.canonicalize().ok().as_ref() != Some(&folder) {
        return values;
    }
    for (k, column) in [
        ("frequency_table", "term"),
        ("keyword_result", "keyword"),
        ("keyword_cluster_result", "cluster_id"),
    ] {
        if let Some(v) = legacy(&folder.join(format!("{k}.csv")), column) {
            values[k] = v;
        }
    }
    values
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
    let (first, last) = (snapshot(root, left), snapshot(root, right));
    let cluster = "keyword_cluster_result";
    let clusters = match (first[cluster].as_i64(), last[cluster].as_i64()) {
        (Some(l), Some(r)) => json!({"available":true,"left":l,"right":r,"delta":r-l}),
        _ => json!({"available":false,"left":null,"right":null,"delta":null}),
    };
    let series = |k: &str| metric(rows(&left[k]).len() as i64, rows(&right[k]).len() as i64);
    let docs = metric(
        left["processed_document_count"].as_i64().unwrap_or(0),
        right["processed_document_count"].as_i64().unwrap_or(0),
    );
    let pair = |k: &str| json!({"left":left[k],"right":right[k]});
    json!({"left_run_id":left["run_id"],"right_run_id":right["run_id"],
       "metrics":{"processed_document_count":docs,"warning_count":series("warnings"),"error_count":series("errors"),"artifact_count":metric(a.len()as i64,b.len()as i64)},
       "runtime_profile_diff":{"recipe":pair("recipe_id"),"output_bundle":pair("output_bundle_id"),"workflow_hash":pair("workflow_hash"),
           "engine":{"left":left["execution_plan"]["mode"],"right":right["execution_plan"]["mode"]}},
       "top_term_diff":diff(&first,&last,"frequency_table"),"top_keyword_diff":diff(&first,&last,"keyword_result"),
       "cluster_count_diff":clusters,"artifact_diffs":changes,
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
fn matching_rows(src: &ProjectSource, run: &Value, query: &Value) -> Option<i64> {
    let key = query["table"].as_str()?;
    let column = query["column"].as_str()?;
    let text = query["value"].as_str()?;
    let mut tables = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["result_key"] == key && a["kind"] == "table" && a["run_id"] == run["run_id"]);
    let a = tables.next()?;
    let n = a["row_count"].as_u64()?;
    if n > 4096 || tables.next().is_some() || column.is_empty() {
        return None;
    }
    let id = a["artifact_id"].as_str()?;
    let metadata = src.artifact(id, Some(0)).ok()?;
    if metadata["run_id"] != run["run_id"]
        || metadata["node_id"] != a["node_id"]
        || metadata["row_count"] != n
        || metadata["kind"] != "table"
    {
        return None;
    }
    exact_count(&src.artifact(id, None).ok()?, n, column, text)
}
pub fn runs(src: &ProjectSource, p: &Value) -> Result<Value> {
    let m = file(&src.root().join("project.json"))?;
    let find = |key: &str| {
        rows(&m["run_history"])
            .iter()
            .find(|v| v["run_id"] == p[key])
            .context("找不到指定的运行记录")
    };
    let (left, right) = (find("left_run_id")?, find("right_run_id")?);
    let mut result = compare(src.root(), left, right);
    if let Some(query) = p.get("match_rows")
        && let (Some(a), Some(b)) = (
            matching_rows(src, left, query),
            matching_rows(src, right, query),
        )
    {
        result["matched_rows"] = metric(a, b);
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
        let v = compare(dir.path(), &a, &b);
        assert_eq!(
            v["top_term_diff"],
            json!({"available":true,"added":["乙"],"removed":["书","册"]})
        );
        assert_eq!(v["top_keyword_diff"]["available"], false);
        assert_eq!(v["artifact_diffs"][0]["record_count_delta"], -2);
        assert_eq!(v["artifact_diffs"][1]["step"], "a (2)");
        assert_eq!(
            snapshot(dir.path(), &json!({"run_id":"../runs/run-1"})),
            json!({})
        );
    }
}
