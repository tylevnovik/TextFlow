use super::*;
use crate::frame::transform;

fn frame(rows: Value) -> Frame {
    Frame::from_rows(rows.as_array().unwrap().clone()).unwrap()
}
fn run(kind: &str, c: Value, a: &Frame, b: Option<&Frame>) -> Result<Frame> {
    transform(kind, &c, a, b, &RunControl::default())
}
fn dense_params() -> Value {
    json!({"id_field":"doc","unit":"document","vector_format":"vector","vector_field":"v"})
}
fn fit_params() -> Value {
    json!({"groups":2,"document_iterations":30,"start_mode":"richest"})
}
fn eval_params() -> Value {
    json!({"alignment":"same","evaluation_distance":"cosine","silhouette_samples":0})
}
fn signed() -> Frame {
    frame(
        json!([{"doc":"e","v":"[0,0]"},{"doc":"b","v":"[4,0.1]"},{"doc":"d","v":"[-4,0]"},{"doc":"c","v":"[-4,0.1]"},{"doc":"a","v":"[4,0]"}]),
    )
}
#[test]
fn signed_vectors_share_handles_keep_exclusions_and_explain_scores() {
    let m = run("vector_matrix", dense_params(), &signed(), None).unwrap();
    assert_eq!(m.audit["nonzero"], 6);
    assert_eq!(m.audit["zero_rows"], 1);
    assert_eq!(m.origins[0], [Origin(0, 4)]);
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    assert_eq!(g.audit["actual_k"], 2);
    assert_eq!(g.rows[0]["group_id"], g.rows[1]["group_id"]);
    assert_ne!(g.rows[0]["group_id"], g.rows[2]["group_id"]);
    assert!(g.rows[4]["group_id"].is_null());
    let p = run("matrix_projection", Value::Null, &m, None).unwrap();
    assert!(p.rows[4]["x"].is_null());
    assert!(p.rows[0]["x"].as_f64().unwrap() * p.rows[3]["x"].as_f64().unwrap() < 0.);
    let s = run("group_summary", Value::Null, &g, None).unwrap();
    assert_eq!(s.rows[0]["share"], 0.5);
    assert_eq!(s.rows[0]["assigned"], 4);
    assert_eq!(s.rows[0]["total"], 5);
    let q = run("matrix_evaluation", eval_params(), &m, Some(&g)).unwrap();
    assert_eq!(q.rows.len(), 3);
    assert_eq!(q.origins[0].len(), 8);
    assert_eq!(q.origins[1].len(), 4);
    assert_eq!(q.rows[1]["nearest_cluster_id"], q.rows[2]["cluster_id"]);
    assert!(q.rows[0]["silhouette_score"].as_f64().unwrap() > 0.99);
    assert_eq!(q.audit["excluded_count"], 1);
    let mut reversed = signed();
    reversed.rows.reverse();
    let again = run("vector_matrix", dense_params(), &reversed, None).unwrap();
    assert_eq!(again.audit["space_id"], m.audit["space_id"]);
    assert_eq!(
        run("matrix_clusters", fit_params(), &again, None)
            .unwrap()
            .rows,
        g.rows
    );
}
#[test]
fn provided_members_must_align_by_key_unit_and_space() {
    let m = run("vector_matrix", dense_params(), &signed(), None).unwrap();
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    let input = frame(
        json!([{"d":"d","tag":"x"},{"d":"e","tag":null},{"d":"a","tag":"y"},{"d":"c","tag":"x"},{"d":"b","tag":"y"}]),
    );
    let mut cfg = json!({"group_field":"tag","id_field":"d","unit":"document"});
    assert!(run("map_members", cfg.clone(), &input, None).is_err());
    cfg["missing_group"] = json!("exclude");
    let mut ext = run("map_members", cfg, &input, None).unwrap();
    let pair = run("compare_members", Value::Null, &g, Some(&ext)).unwrap();
    assert_eq!(pair.rows[0]["adjusted_rand"], 1.);
    assert_eq!(pair.origins[0][1], Origin(1, 2));
    assert!(run("matrix_evaluation", eval_params(), &m, Some(&ext)).is_err());
    let mut c = eval_params();
    c["alignment"] = json!("compare");
    let q = run("matrix_evaluation", c.clone(), &m, Some(&ext)).unwrap();
    assert_eq!(q.audit["matched_space"], false);
    assert_eq!(q.audit["realigned"], 5);
    assert_eq!(q.rows[1]["cluster_id"], "y");
    assert_eq!(q.rows[1]["nearest_cluster_id"], "x");
    ext.audit["unit"] = json!("sentence");
    assert!(run("matrix_evaluation", c.clone(), &m, Some(&ext)).is_err());
    ext.audit["unit"] = json!("document");
    ext.rows[0]["object_id"] = json!("missing");
    assert!(run("matrix_evaluation", c, &m, Some(&ext)).is_err());
    ext.rows[0]["object_id"] = json!("e");
    assert!(run("compare_members", Value::Null, &g, Some(&ext)).is_err());
}
#[test]
fn term_weights_and_axes_reuse_real_counts_including_duplicate_keys() {
    let input = frame(
        json!([{"d":1,"t":"x","n":4},{"d":1,"t":"x","n":2},{"d":2,"t":"x","n":1},
        {"d":1,"t":"y","n":1},{"d":3,"t":"y","n":1},{"d":4,"t":"y","n":0}]),
    );
    let mut spaces = HashSet::new();
    for axis in ["document", "term"] {
        for weight in ["tfidf", "binary", "sqrt", "tf"] {
            let c = json!({"id_field":"d","term_field":"t","count_field":"n","axis":axis,"weighting":weight});
            let m = run("term_matrix", c, &input, None).unwrap();
            assert!(spaces.insert(m.audit["space_id"].as_str().unwrap().to_owned()));
            assert_eq!(m.origins[0].len(), 3);
            assert_eq!(
                m.audit["dimensions"],
                if axis == "document" { 2 } else { 4 }
            );
            assert_eq!(m.audit["nonzero"], 4);
            let data = handle(&m).unwrap();
            assert!(
                data.vectors
                    .rows
                    .iter()
                    .filter(|x| !x.is_empty())
                    .all(|r| (norm(r) - 1.).abs() < 1e-10)
            );
            if axis == "document" {
                assert_eq!(m.audit["zero_rows"], 1);
                let x = &data.vectors.rows[0];
                let ratio = x[0].1 / x[1].1;
                let target = match weight {
                    "binary" => 1.,
                    "sqrt" => 6f64.sqrt(),
                    _ => 6.,
                };
                assert!((ratio - target).abs() < 1e-10);
            }
        }
    }
}
#[test]
fn strict_vector_shapes_model_units_and_empty_partitions() {
    for bad in [
        json!({"doc":"a","v":"[0,1]"}),
        json!({"doc":"b","v":"[0,1,2]"}),
        json!({"doc":"b","v":"[1,0]","model":"b"}),
        json!({"doc":"b","v":"[1,0]","unit":"term"}),
        json!({"doc":"b","v":"[1,0]","dimensions":4}),
        json!({"doc":"b","v":"[1,null]"}),
        json!({"doc":"b","v":"[]"}),
    ] {
        let f = frame(json!([{"doc":"a","v":"[0,1]","model":"a"},bad]));
        assert!(run("vector_matrix", dense_params(), &f, None).is_err());
    }
    let input = frame(json!([{"id":"a","x":"0","y":0}]));
    let c = json!({"id_field":"id","unit":"record","vector_format":"wide","features":"y,x"});
    let m = run("vector_matrix", c, &input, None).unwrap();
    assert_eq!(m.audit["feature_preview"], json!(["y", "x"]));
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    assert_eq!(g.audit["actual_k"], 0);
    assert!(run("matrix_projection", Value::Null, &m, None).is_err());
    assert!(run("matrix_evaluation", eval_params(), &m, Some(&g)).is_err());
    assert!(run("matrix_clusters", Value::Null, &m, None).is_err());
}
