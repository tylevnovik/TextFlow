//! The workspace lock serializes attempts, including experiment variants.
//! An attempt never authorizes loading data or replaces a published run.
//! A single pre-run record survives process loss. Join to the *committed*
//! manifest on read so a crash after commit cannot label a success failed.
use super::{Path, Result, Value, check, field, json, rows, store, views::Checkpoints};
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const KEEP: usize = 32;
const LIMIT: u64 = 512 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    run: String,
    started: String,
    scope: String,
    state: String,
    reason: String,
    node: String,
}

pub(super) struct Journal {
    path: PathBuf,
    entries: Vec<Entry>,
}

fn name(key: &str) -> String {
    format!("{}.json", crate::native::table_source::sha(key.as_bytes()))
}
fn read(path: &Path) -> Result<Vec<Entry>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    ensure!(
        path.metadata()?.len() <= LIMIT,
        "本机运行尝试记录超过大小限制"
    );
    let entries: Vec<Entry> = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(entries.len() <= KEEP, "本机运行尝试记录条数异常");
    Ok(entries)
}

impl Journal {
    pub(super) fn begin(
        workspace: &Path,
        key: &str,
        run: &str,
        p: &Value,
        variant: &Value,
    ) -> Result<Self> {
        ensure!(workspace.is_dir(), "没有本机工作区");
        let path = store::child(&store::directory(workspace, "attempts")?, &name(key))?;
        let mut entries = read(&path)?;
        let scope = if let Some(label) = variant["variant_label"].as_str() {
            format!("实验 · {}", label.chars().take(100).collect::<String>())
        } else if let Some(start) = p["resume"]["node_id"].as_str() {
            format!(
                "从节点继续 · {}",
                start.chars().take(90).collect::<String>()
            )
        } else if let Some(targets) = p["targets"].as_array() {
            format!("局部运行 · {} 个目标", targets.len())
        } else {
            "整张流程".into()
        };
        entries.truncate(KEEP - 1);
        entries.insert(
            0,
            Entry {
                run: run.to_owned(),
                started: store::now()?,
                scope,
                state: "interrupted".into(),
                reason: "没有提交记录。可能在运行期间中断。".into(),
                node: String::new(),
            },
        );
        store::atomic(&path, &json!(entries))?;
        Ok(Self { path, entries })
    }

    pub(super) fn reject(mut self, error: &anyhow::Error, stopped: bool) -> Result<()> {
        let first = &mut self.entries[0];
        first.state = if stopped { "cancelled" } else { "failed" }.into();
        first.reason = format!("{error:#}").chars().take(700).collect();
        if let Some(at) = error.downcast_ref::<check::At>() {
            first.node = at.0.chars().take(100).collect();
        }
        store::atomic(&self.path, &json!(self.entries))
    }
}

pub(in crate::native) fn list(workspace: &Path, root: &Path, key: &str) -> Result<Value> {
    let manifest = crate::repository::file(&store::child(root, "project.json")?)?;
    let history = rows(&manifest["run_history"]);
    let dir = store::child(workspace, "attempts")?;
    let entries = if dir.try_exists()? {
        read(&store::child(&dir, &name(key))?)?
    } else {
        Vec::new()
    };
    let inventory = Checkpoints::inventory(root);
    let checkpoints = inventory.as_ref().ok();
    let records = entries
        .into_iter()
        .map(|mut entry| {
            if let Some(record) = history.iter().rev().find(|r| r["run_id"] == entry.run) {
                entry.state = field(record, "status").to_owned();
                entry.reason = field(record, "run_scope_summary").to_owned();
                entry.node.clear();
            }
            let count = checkpoints.map(|c| c.get(&entry.run).copied().unwrap_or_default());
            let mut value = json!(entry);
            value["checkpoints"] = json!(count);
            value
        })
        .collect::<Vec<_>>();
    let latest = history
        .iter()
        .rev()
        .find(|r| r["status"] == "completed" && !r["target_scope"].is_object());
    Ok(
        json!({"records":records, "limit": KEEP, "latest_success":latest.map(|r|field(r,"run_id")),
        "checked":inventory.is_ok(), "available":checkpoints.map(|m|m.values().sum::<usize>())}),
    )
}

pub(in crate::native) fn forget(workspace: &Path, key: &str) -> Result<()> {
    let dir = store::child(workspace, "attempts")?;
    let path = store::child(&dir, &name(key))?;
    if path.is_file() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_attempt_is_distinct_from_a_commit_followed_by_a_crash() -> Result<()> {
        let t = tempfile::tempdir()?;
        let w = t.path();
        let root = store::directory(w, "project")?;
        let id = "project-test";
        store::atomic(
            &root.join("project.json"),
            &json!({"id":id,"run_history":[{"run_id":"run-1","status":"completed"},{"run_id":"run-2","status":"partial"}]}),
        )?;
        for r in ["run-1", "run-2", "run-3"] {
            drop(Journal::begin(w, id, r, &Value::Null, &Value::Null)?);
        }
        let v = list(w, &root, id)?;
        assert_eq!(v["latest_success"], "run-1");
        assert_eq!(v["records"][0]["state"], "interrupted");
        assert_eq!(v["records"][1]["state"], "partial");
        assert_eq!(v["records"][2]["state"], "completed");
        assert!(!root.join("cache").exists());
        forget(w, id)?;
        assert!(rows(&list(w, &root, id)?["records"]).is_empty());
        Ok(())
    }
}
