use super::*;
use rusqlite::{Connection, params};
use std::fs;

/// Use the real writer and both desktop readers. Only the disposable project's
/// stored bytes change. Substitutions keep the original owner, shape and count.
#[test]
fn warmed_readers_reject_crossed_previews_payloads_and_manifest_bindings() -> Result<()> {
    let mut c = Case::new()?;
    let text = |letter: char| {
        let mut raw = String::from("label,value\n");
        for i in 0..4096 {
            raw.push_str(&format!("{letter}{i},{i}\n"));
        }
        raw
    };
    let src = c.node("table_input", json!({"table_text":text('a')}));
    c.run()?;
    let first = c.last().clone();
    let original = rows(&first["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "source_rows")
        .unwrap();
    for key in ["preview_binding_sha256", "table_binding_sha256"] {
        assert_eq!(field(original, key).len(), 64);
    }
    let id = field(original, "artifact_id");
    c.g.node_mut(&src).unwrap().config["table_text"] = text('b').into();
    c.run()?;
    c.open()?;
    let second = c.last().clone();
    let other = rows(&second["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "source_rows")
        .unwrap();
    let peer = field(other, "artifact_id");
    let root = c.ws.active_summary().unwrap().path.clone();
    let db = Connection::open(root.join("project.db"))?;
    let load = json!({"project_id":c.pid,"artifact_id":id,"columnar":true,"limit":1});
    let comparison = json!({"project_id":c.pid,"left_run_id":first["run_id"],"right_run_id":second["run_id"],
        "match_rows":{"table":"source_rows","column":"label","value":"a1"}});
    let preview = c.session.call(LoadArtifactPreview, &load, |_| {})?;
    assert_eq!(preview["preview_rows"], 1);
    assert_eq!(preview["rows"][0]["label"], "a0");
    let packed = c
        .session
        .execute(LoadArtifactPayload, &load, |_| {})?
        .packed
        .unwrap();
    assert_eq!(packed.len(), 4096);
    assert_eq!(packed.cell(4095, "label"), "a4095");
    let result = c.session.call(CompareRuns, &comparison, |_| {})?;
    assert_eq!(result["project_id"], c.pid);
    assert_eq!(result["matched_rows"]["left"], 1);
    assert_eq!(result["matched_rows"]["right"], 0);

    // Reject a different project and an ambiguous run before consulting the database.
    let path = root.join("project.json");
    let saved = fs::read_to_string(&path)?;
    let mut missing = comparison.clone();
    missing.as_object_mut().unwrap().remove("project_id");
    assert!(c.session.call(CompareRuns, &missing, |_| {}).is_err());
    let mut swapped: Value = serde_json::from_str(&saved)?;
    swapped["id"] = "other-project".into();
    fs::write(&path, serde_json::to_vec(&swapped)?)?;
    let err = c
        .session
        .call(CompareRuns, &comparison, |_| {})
        .unwrap_err();
    assert!(format!("{err:#}").contains("项目身份"), "{err:#}");
    swapped["id"] = c.pid.clone().into();
    swapped["run_history"]
        .as_array_mut()
        .unwrap()
        .push(json!({"run_id": first["run_id"], "status": "failed"}));
    fs::write(&path, serde_json::to_vec(&swapped)?)?;
    let err = c
        .session
        .call(CompareRuns, &comparison, |_| {})
        .unwrap_err();
    assert!(format!("{err:#}").contains("运行编号重复"), "{err:#}");
    let selection = json!({"project_id":c.pid,"run_id":first["run_id"],"scope":"current",
        "current_table":"source_rows","result_key":"source_rows","formats":["csv"]});
    for op in [TraceEvidence, ExportProject] {
        let err = c.session.call(op, &selection, |_| {}).unwrap_err();
        assert!(format!("{err:#}").contains("运行编号重复"), "{err:#}");
    }
    fs::write(&path, &saved)?;
    c.session.call(CompareRuns, &comparison, |_| {})?;

    // Same path, same size, same modification time. Cached metadata must not
    // authorize the table after a change to the published binding.
    let stamp = path.metadata()?.modified()?;
    let digest = field(original, "table_binding_sha256");
    let forged = saved.replacen(digest, &"f".repeat(64), 1);
    assert_eq!(forged.len(), saved.len());
    assert_ne!(forged, saved);
    fs::write(&path, forged)?;
    fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(stamp)?;
    assert!(c.session.call(LoadArtifactPayload, &load, |_| {}).is_err());
    fs::write(&path, saved)?;
    assert_eq!(
        c.session.call(LoadArtifactPayload, &load, |_| {})?[4095]["label"],
        "a4095"
    );

    // A damaged preview invalidates only that member. A damaged full table
    // invalidates the columnar reader, JSON reader, comparison and re-export.
    let old_preview: String = db.query_row(
        "SELECT preview_json FROM artifacts WHERE artifact_id=?1",
        [id],
        |r| r.get(0),
    )?;
    assert_eq!(db.execute(
        "UPDATE artifacts SET preview_json=(SELECT preview_json FROM artifacts WHERE artifact_id=?1) WHERE artifact_id=?2",
        params![peer,id])?,1);
    assert!(c.session.call(LoadArtifactPreview, &load, |_| {}).is_err());
    assert_eq!(
        c.session.call(LoadArtifactPayload, &load, |_| {})?[0]["label"],
        "a0"
    );
    assert_eq!(db.execute(
        "UPDATE artifacts SET preview_json=?3, payload_json_gz=(SELECT payload_json_gz FROM artifacts WHERE artifact_id=?1) WHERE artifact_id=?2",
        params![peer,id,old_preview])?,1);
    drop(db);
    assert!(
        c.session
            .execute(LoadArtifactPayload, &load, |_| {})
            .is_err()
    );
    assert!(c.session.call(LoadArtifactPayload, &load, |_| {}).is_err());
    assert!(
        c.session
            .call(CompareRuns, &comparison, |_| {})?
            .get("matched_rows")
            .is_none()
    );
    let export = json!({"project_id":c.pid,"run_id":first["run_id"],"scope":"current",
        "current_table":"source_rows","formats":["csv"]});
    let err = c.session.call(ExportProject, &export, |_| {}).unwrap_err();
    assert!(format!("{err:#}").contains("校验"), "{err:#}");
    assert_eq!(c.stored("source_rows")?[0]["label"], "b0");

    c.g = Workflow::default();
    let bad = c.node("table_input", json!({"artifact_id":id}));
    let sibling = c.node(
        "table_input",
        json!({"table_text":"label,value\nunrelated,3"}),
    );
    let sort = c.node("sort_rows", json!({"field":"value","limit":2}));
    c.wire(&bad, &sort)?;
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&bad)["status"], "failed");
    assert_eq!(c.record(&sort)["status"], "blocked");
    assert_eq!(c.record(&sibling)["status"], "completed");
    Ok(())
}
