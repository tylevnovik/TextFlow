//! Read the graph of a completed native run without consulting the current
//! draft. Older or incomplete projects can still display their result counts.
use super::store;
use crate::{
    model::{Workspace, field},
    workflow::Workflow,
};
use serde_json::Value;
use std::{fs::File, io::Read, path::Path};

const MAX_BYTES: u64 = 4 * 1024 * 1024;

impl Workspace {
    /// Read one verified parameter snapshot from the active project. This
    /// performs file I/O and hashing and should be called by a background task.
    pub fn archived_workflow(&self, index: usize) -> Option<Workflow> {
        let project = self.current_project.as_ref()?;
        let run = project.run_history.get(index)?;
        if field(run, "project_id") != project.id {
            return None;
        }
        read(&self.active_summary()?.path, run)
    }
}

pub(super) fn read(root: &Path, run: &Value) -> Option<Workflow> {
    let id = field(run, "run_id");
    let hash = field(run, "workflow_hash");
    let workflow = field(run, "workflow_id");
    if field(run, "status") != "completed"
        || workflow.is_empty()
        || hash.is_empty()
        || root.extension()? != "tfproj"
        || !(5..=128).contains(&id.len())
        || !id.starts_with("run-")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || field(run, "params_snapshot_path") != format!("runs/{id}/params_snapshot.json")
    {
        return None;
    }
    // Do not follow a path supplied by the manifest. ProjectSource already
    // restricts the active root to this workspace. Reject redirected children.
    let path = root
        .canonicalize()
        .ok()?
        .join("runs")
        .join(id)
        .join("params_snapshot.json");
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES || path.canonicalize().ok()? != path {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut saved: Value = serde_json::from_slice(&bytes).ok()?;
    let graph = saved.get_mut("workflow_definition")?.take();
    if saved["workflow_id"] != workflow
        || saved["workflow_hash"] != hash
        || graph["workflow_id"] != workflow
        || store::digest(&graph).ok()? != hash
    {
        return None;
    }
    serde_json::from_value(graph).ok()
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, read, store};
    use serde_json::json;
    use std::fs;

    #[test]
    fn only_matching_complete_bounded_local_graphs_are_read() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("demo.tfproj");
        let dir = root.join("runs/run-a");
        fs::create_dir_all(&dir)?;
        let file = dir.join("params_snapshot.json");
        let graph = json!({"workflow_id":"w","name":"练习","nodes":[],"edges":[]});
        let hash = store::digest(&graph)?;
        let run = json!({"run_id":"run-a","status":"completed","workflow_id":"w","workflow_hash":hash,
            "params_snapshot_path":"runs/run-a/params_snapshot.json"});
        let mut data = json!({"workflow_id":"w","workflow_hash":hash,"workflow_definition":graph});
        assert!(read(&root, &run).is_none());
        fs::write(&file, serde_json::to_vec(&data)?)?;
        assert_eq!(read(&root, &run).unwrap().name, "练习");
        for (key, bad) in [
            ("status", "failed"),
            ("workflow_hash", "mismatch"),
            ("workflow_id", "other"),
            ("params_snapshot_path", "../params_snapshot.json"),
            ("run_id", "run-../a"),
        ] {
            let mut invalid = run.clone();
            invalid[key] = json!(bad);
            assert!(read(&root, &invalid).is_none());
        }
        data["workflow_definition"]["name"] = json!("修改过的快照");
        fs::write(&file, serde_json::to_vec(&data)?)?;
        assert!(read(&root, &run).is_none());
        fs::write(&file, b"{")?;
        assert!(read(&root, &run).is_none());
        fs::File::create(&file)?.set_len(MAX_BYTES + 1)?;
        assert!(read(&root, &run).is_none());
        Ok(())
    }
}
