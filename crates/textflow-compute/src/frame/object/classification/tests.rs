use super::*;
use crate::frame::transform;
fn apply(kind: &str, config: Value, t: &Frame, right: Option<&Frame>) -> Result<Frame> {
    transform(kind, &config, t, right, &RunControl::default())
}
fn fixture() -> Result<(Frame, Frame)> {
    let raw = Frame::from_rows(vec![
        json!({"id":1,"A":0.9,"B":0.1}),
        json!({"id":2,"A":0.6,"B":0.4}),
        json!({"id":3,"A":0.6,"B":0.4}),
        json!({"id":4,"A":0.2,"B":0.8}),
    ])?;
    let scores = apply(
        "class_scores",
        json!({"score_source":"columns","id_field":"id","score_columns":"A,B","task_name":"测试"}),
        &raw,
        None,
    )?;
    let gold = Frame::from_rows(vec![
        json!({"id":"3","gold":"B"}),
        json!({"id":"1","gold":"A"}),
        json!({"id":"4","gold":"B"}),
        json!({"id":"2","gold":"A"}),
    ])?;
    Ok((scores, gold))
}
fn reference() -> Value {
    json!({"truth_id":"id","truth_field":"gold","alignment":"exact","independent_truth":true,"positive_label":"A"})
}
#[test]
fn ties_enter_together_and_average_precision_is_not_trapezoidal() -> Result<()> {
    let (scores, truth) = fixture()?;
    let out = apply("class_curve", reference(), &scores, Some(&truth))?;
    assert_eq!(out.rows.len(), 4);
    assert!(out.rows[0]["precision"].is_null());
    assert!(out.rows[0]["threshold"].is_null());
    assert_eq!(out.rows[2]["added"], 2);
    assert_eq!(out.rows[2]["tp"], 2);
    assert_eq!(out.rows[2]["fp"], 1);
    assert_eq!(
        out.origins[2],
        vec![Origin(0, 1), Origin(1, 3), Origin(0, 2), Origin(1, 0)]
    );
    assert_eq!(out.audit["roc_auc"], 0.875);
    assert!((out.audit["average_precision"].as_f64().unwrap() - 5. / 6.).abs() < 1e-12);
    for kind in ["roc", "pr"] {
        let rendered = apply(
            "curve_chart",
            json!({"plot_mode":kind,"view_title":"test","palette":"ocean"}),
            &out,
            None,
        )?;
        assert_eq!(rendered.rows.len(), if kind == "roc" { 4 } else { 3 });
        let mut rows = rendered.rows;
        rows.reverse();
        let image = textflow_files::figure::scene::preview("curve_plot", &rows)?;
        assert_eq!(image.marks.len(), rows.len());
        assert!(image.png.starts_with(b"\x89PNG"));
    }
    Ok(())
}
#[test]
fn pending_is_its_own_column_and_abstentions_stay_in_the_denominator() -> Result<()> {
    let (scores, truth) = fixture()?;
    let decision = apply(
        "class_decision",
        json!({"min_confidence":0.8,"min_margin":0.0}),
        &scores,
        None,
    )?;
    assert_eq!(decision.rows[3]["decision"], "B");
    assert_eq!(decision.audit["withheld"], 2);
    let tested = apply("class_evaluation", reference(), &decision, Some(&truth))?;
    assert_eq!(tested.rows.len(), 6);
    assert_eq!(tested.audit["accuracy"], 0.5);
    assert_eq!(tested.audit["coverage"], 0.5);
    assert_eq!(tested.rows[0]["accuracy_decided"], 1.0);
    assert_eq!(tested.rows[0]["precision"], 1.0);
    assert_eq!(tested.rows[0]["recall"], 0.5);
    assert_eq!(
        tested
            .rows
            .iter()
            .filter(|r| r["predicted"] == "待确认" && r["count"] == 1)
            .count(),
        2
    );
    let all = apply(
        "class_decision",
        json!({"min_confidence":1.0,"min_margin":0.0}),
        &scores,
        None,
    )?;
    assert!(
        apply("class_evaluation", reference(), &all, Some(&truth))?.rows[0]["accuracy_decided"]
            .is_null()
    );
    Ok(())
}
#[test]
fn truth_is_explicit_unique_and_two_sided_for_curves() -> Result<()> {
    let (scores, mut truth) = fixture()?;
    let calc = |cfg: Value, t: &Frame| apply("class_curve", cfg, &scores, Some(t));
    for (key, wrong) in [
        ("independent_truth", json!(false)),
        ("truth_field", json!("id")),
        ("positive_label", json!("X")),
    ] {
        let mut cfg = reference();
        cfg[key] = wrong;
        assert!(calc(cfg, &truth).is_err());
    }
    truth.rows.pop();
    assert!(calc(reference(), &truth).is_err());
    let mut cfg = reference();
    cfg["alignment"] = "intersection".into();
    assert_eq!(calc(cfg.clone(), &truth)?.audit["without_truth"], 1);
    truth.rows.push(truth.rows[0].clone());
    assert!(calc(cfg.clone(), &truth).is_err());
    truth.rows.pop();
    truth.rows[1]["gold"] = "B".into();
    assert!(calc(cfg, &truth).is_err());
    Ok(())
}
