use super::*;

// Exercise the actual worker reply, index, project reopen and durable logs.
// Timing values are intentionally checked as bounds, not clock resolutions.
#[test]
fn table_replies_reopen_with_the_same_record_and_save_timing() -> Result<()> {
    let mut c = Case::new()?;
    let input = c.node("table_input", json!({"table_text":"name,n\na,3\nb,5"}));
    let csv = c.node("save_csv", json!({}));
    c.wire(&input, &csv)?;
    let patch = c.ws.current_project.as_ref().unwrap().workflow_patch(&c.g);
    c.session.execute(SaveProject, &patch, |_| {})?;
    let mut previous = Value::Null;
    for _ in 0..2 {
        let response = c
            .session
            .execute(
                RunWorkflow,
                &json!({"project_id": c.pid, "execution_mode":"rust", "run_mode":"incremental"}),
                |_| {},
            )?
            .value;
        c.open()?;
        let run = c.last();
        assert_ne!(previous, run["run_id"]);
        previous = run["run_id"].clone();
        assert_eq!(
            response,
            json!({
                "run_id": previous, "project_id": c.pid, "processed_document_count": 0,
                "status":"completed","targeted":false
            })
        );
        let plan = &run["execution_plan"];
        let persist = plan["io"]["persist_ms"].as_f64().unwrap();
        assert!(persist >= 0.0 && persist <= plan["elapsed_ms"].as_f64().unwrap());
        assert_eq!(run["recipe_id"], "table_views");
        assert!(run["ended_at"].as_str().unwrap() >= run["started_at"].as_str().unwrap());
        let log =
            c.ws.active_summary()
                .unwrap()
                .path
                .join("runs")
                .join(previous.as_str().unwrap())
                .join("logs.json");
        let data: Value = serde_json::from_slice(&std::fs::read(log)?)?;
        assert_eq!(&data, &run["logs"]);
        assert!(!rows(&data).is_empty());
    }
    Ok(())
}
