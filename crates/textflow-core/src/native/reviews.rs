//! Review decisions and their effects are a single project transaction.
//! Historical result payloads are immutable. Cluster labels are annotations.
use super::{corpus, dictionary, store};
use crate::model::{field, rows, string};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, write::GzEncoder};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;
pub(super) mod classification;

fn tasks(m: &mut Value) -> Result<&mut Vec<Value>> {
    if m["review_tasks"].is_null() {
        m["review_tasks"] = json!([])
    }
    m["review_tasks"].as_array_mut().context("复核队列格式异常")
}
fn overlay(src: &[&Value]) -> Value {
    let mut data = json!({});
    for v in src {
        if let Some(map) = v.as_object() {
            for (k, item) in map {
                if !item.is_null() {
                    data[k] = item.clone()
                }
            }
        }
    }
    data
}
pub fn create(m: &mut Value, p: &Value) -> Result<Value> {
    let raw = p.get("task").unwrap_or(p);
    let kind = field(raw, "review_type");
    let target = overlay(&[&raw["target_ref"]]);
    let body = overlay(&[&raw["payload"]]);
    let data = overlay(&[&target, &body]);
    let (op, key) = match kind {
        "keyword_merge" => ("合并关键词", "source_term"),
        "dictionary_patch" => ("更新词表", "dictionary_kind"),
        "document_patch" => ("修订文档", "doc_id"),
        "institution_merge" => ("统一机构名", "canonical_institution"),
        "cluster_rename" => ("重命名聚类", "cluster_id"),
        _ => bail!("不支持此复核类型"),
    };
    let title = match field(raw, "title").trim() {
        "" => format!("{op} {}", string(&data[key])),
        text => text.to_owned(),
    };
    let now = store::now()?;
    let task = json!({"review_id":store::id("review"),"project_id":m["id"],"review_type":kind,"status":"open",
        "target_ref":target,"title":title,"description":field(raw,"description"),"payload":body,"created_at":now,"updated_at":now});
    tasks(m)?.push(task.clone());
    Ok(json!({"task":task}))
}

pub fn list(m: &Value, p: &Value) -> Value {
    let status = field(p, "status").trim();
    let mut items = rows(&m["review_tasks"])
        .iter()
        .filter(|t| status.is_empty() || field(t, "status").eq_ignore_ascii_case(status))
        .collect::<Vec<_>>();
    items.sort_by(|a, b| {
        field(b, "status")
            .cmp(field(a, "status"))
            .then_with(|| field(b, "updated_at").cmp(field(a, "updated_at")))
    });
    json!({"project_id":m["id"],"tasks":items})
}

fn annotate(db: &Connection, m: &mut Value, data: &Value) -> Result<String> {
    let key = string(&data["cluster_id"]);
    let key = key.trim();
    let label = field(data, "label").trim();
    let label = if label.is_empty() {
        field(data, "new_label").trim()
    } else {
        label
    };
    ensure!(!key.is_empty() && !label.is_empty(), "需要分组编号和名称");
    let latest = rows(&m["run_history"])
        .last()
        .context("还没有可标注的运行记录")?;
    ensure!(
        field(data, "run_id").is_empty() || latest["run_id"] == data["run_id"],
        "结果已更新，请在最新结果中重新选择分组"
    );
    let table = field(data, "result_key");
    if !table.is_empty() {
        ensure!(
            matches!(
                textflow_compute::result_base(table),
                "clustering_result"
                    | "keyword_cluster_result"
                    | "institution_topic_result"
                    | "topic_summary"
                    | "community_result"
                    | "topic_document_result"
            ),
            "此表没有可标注的分组"
        );
    }
    let old: Option<String> = db
        .query_row(
            "SELECT preview_json FROM result_tables WHERE result_key='cluster_label_map'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut map = if let Some(old) = old {
        let v: Value = serde_json::from_str(&old)?;
        rows(&v).first().cloned().unwrap_or(json!({}))
    } else {
        json!({})
    };
    ensure!(map.is_object(), "分组标注格式异常");
    // Keep the legacy global map for direct requests. New UI reviews scope
    // IDs by result table so document #2 and keyword #2 do not collide.
    if table.is_empty() {
        map[key] = label.into()
    } else {
        ensure!(
            map[table].is_null() || map[table].is_object(),
            "分组标注类型不兼容"
        );
        map[table][key] = label.into()
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut encoder, &map)?;
    db.execute("INSERT OR REPLACE INTO result_tables(result_key,row_count,preview_json,payload_json_gz,updated_at)
        VALUES ('cluster_label_map',1,?1,?2,?3)",params![json!([map]).to_string(),encoder.finish()?,store::now()?])?;
    m["results"]["keys"]["cluster_label_map"] = json!({"row_count":1,"preview_rows":1});
    Ok(format!("cluster:{key}->{label}"))
}

fn institution(db: &Connection, data: &Value) -> Result<String> {
    let target = field(data, "canonical_institution").trim();
    let target = if target.is_empty() {
        field(data, "institution").trim()
    } else {
        target
    };
    ensure!(!target.is_empty(), "请填写统一名称");
    let ids = rows(&data["doc_ids"]);
    let aliases = rows(&data["source_values"])
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<HashSet<_>>();
    let count = if !ids.is_empty() || aliases.is_empty() {
        let ids = if ids.is_empty() {
            vec![&data["doc_id"]]
        } else {
            ids.iter().collect()
        };
        let mut changed = HashSet::new();
        for id in ids {
            let key = id
                .as_str()
                .filter(|s| !s.is_empty())
                .context("没有指定文档或机构")?;
            if !changed.insert(key) {
                continue;
            }
            ensure!(
                db.execute(
                    "UPDATE corpus_documents SET institution=?1 WHERE doc_id=?2",
                    params![target, key]
                )? == 1,
                "未找到指定文档 {key}"
            );
        }
        changed.len()
    } else {
        db.execute(
            "UPDATE corpus_documents SET institution=?1 WHERE trim(institution) IN
            (SELECT value FROM json_each(?2))",
            params![target, serde_json::to_string(&aliases)?],
        )?
    };
    ensure!(count > 0, "没有匹配所选机构的文档");
    Ok(format!("institution:{target}:{count}"))
}

fn apply(db: &Connection, m: &mut Value, task: &Value, resolution: &Value) -> Result<Vec<String>> {
    let data = overlay(&[&task["target_ref"], &task["payload"], resolution]);
    let mut changes = vec![];
    match field(task, "review_type") {
        kind @ ("keyword_merge" | "dictionary_patch") => {
            let merge = kind == "keyword_merge";
            let dict = match field(&data, "dictionary_kind") {
                "" if merge => "standard_terms",
                "" => "custom_lexicon",
                chosen => chosen,
            };
            let entries = rows(&data["entries"]);
            if !merge && !entries.is_empty() {
                for entry in entries {
                    changes.push(dictionary::review_entry(db, m, dict, entry)?)
                }
            } else {
                let mut entry = json!({"source":data["source_term"],"target":data["target_term"],"notes":data["notes"]});
                if merge {
                    ensure!(
                        !field(&entry, "target").trim().is_empty()
                            && field(&entry, "source").trim() != field(&entry, "target").trim(),
                        "合并需要两个不同的词"
                    );
                    entry["tags"] = json!(["review", "keyword-merge"]);
                }
                changes.push(dictionary::review_entry(db, m, dict, &entry)?)
            }
        }
        "document_patch" => {
            let id = field(&data, "doc_id");
            let mut patch = data["document_patch"].clone();
            let fields = patch.as_object().context("请指定文档修改内容")?;
            ensure!(!id.is_empty() && !fields.is_empty(), "请选择文档和更改字段");
            ensure!(
                fields.keys().all(|k| matches!(
                    k.as_str(),
                    "title"
                        | "language"
                        | "raw_text"
                        | "year"
                        | "source"
                        | "author"
                        | "institution"
                        | "country_or_region"
                        | "category_or_tag"
                        | "keyword_field"
                        | "extra_metadata"
                )),
                "包含不可修改的文档字段"
            );
            patch["doc_id"] = id.into();
            corpus::edit(db, &patch)?;
            changes.push(format!("document:{id}"))
        }
        "institution_merge" => changes.push(institution(db, &data)?),
        "cluster_rename" => changes.push(annotate(db, m, &data)?),
        kind if crate::semantic::classification_column(kind).is_some() => {
            return classification::validate_resolution(task, resolution);
        }
        _ => bail!("不支持此复核类型"),
    }
    Ok(changes)
}

pub fn resolve(db: &Connection, m: &mut Value, p: &Value) -> Result<Value> {
    let index = tasks(m)?
        .iter()
        .position(|t| t["review_id"] == p["review_id"])
        .context("未找到复核任务")?;
    let task = tasks(m)?[index].clone();
    let classifier = crate::semantic::classification_column(field(&task, "review_type")).is_some();
    let revise = task["status"] == "resolved" && classifier;
    if revise {
        ensure!(
            p["expected_resolved_at"].is_string()
                && p["expected_resolved_at"] == task["resolved_at"]
                && p["resolution"]["decision"] == "resolve",
            "该任务已处理，请重新打开原任务后更正人工核定"
        );
    } else {
        ensure!(task["status"] == "open", "该任务已处理");
    }
    let mut resolution = overlay(&[&p["resolution"]]);
    if classifier {
        // Only human annotations cross this boundary. An update cannot replace
        // a model score, a snapshot reference or an earlier review timestamp.
        resolution = json!({"decision":field(&resolution,"decision"),
            "human_label":field(&resolution,"human_label").trim(),"reason":field(&resolution,"reason").trim()});
        if resolution["decision"] == "reject" {
            resolution["human_label"] = Value::Null;
        }
    }
    let changes = match field(&resolution, "decision") {
        "reject" => vec![],
        "" | "resolve" => {
            resolution["decision"] = "resolve".into();
            apply(db, m, &task, &resolution)?
        }
        _ => bail!("未知复核决定"),
    };
    let now = store::now()?;
    resolution["resolved_at"] = json!(now);
    resolution["applied_changes"] = json!(changes);
    let task = &mut tasks(m)?[index];
    if revise {
        let previous = task["resolution"].take();
        if task["prior_resolutions"].is_null() {
            task["prior_resolutions"] = json!([]);
        }
        task["prior_resolutions"]
            .as_array_mut()
            .context("历史核定记录格式有误")?
            .push(previous);
    }
    task["resolution"] = resolution;
    task["status"] = "resolved".into();
    task["updated_at"] = json!(now);
    task["resolved_at"] = json!(now);
    Ok(json!({"task":task}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejecting_a_suggestion_is_final_and_side_effect_free() {
        let mut m = json!({"id":"demo"});
        let created = create(&mut m, &json!({"task":{"review_type":"document_patch"}})).unwrap();
        let db = Connection::open_in_memory().unwrap();
        let resolution =
            json!({"review_id":created["task"]["review_id"],"resolution":{"decision":"reject"}});
        assert!(resolve(&db, &mut m, &resolution).is_ok());
        assert!(resolve(&db, &mut m, &resolution).is_err());
        assert!(rows(&list(&m, &json!({"status":"open"}))["tasks"]).is_empty());
    }
}
