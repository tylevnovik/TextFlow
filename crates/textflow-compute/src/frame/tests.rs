use super::*;

fn frame(rows: Value) -> Frame {
    Frame::from_rows(rows.as_array().unwrap().clone()).unwrap()
}
fn run(kind: &str, cfg: Value, input: &Frame) -> Frame {
    transform(kind, &cfg, input, None, &RunControl::default()).unwrap()
}
fn two(kind: &str, cfg: Value, a: &Frame, b: &Frame) -> Result<Frame> {
    transform(kind, &cfg, a, Some(b), &RunControl::default())
}

#[test]
fn sparse_schema_and_empty_frames_keep_names() {
    let a = frame(json!([{"v":5,"id":"0"},{"id":"1","later":"ok"}]));
    let b = run(
        "select_columns",
        json!({"columns":"id=编号,later=备注"}),
        &a,
    );
    assert_eq!(b.columns, ["编号", "备注"]);
    assert_eq!(b.rows[0], json!({"编号":"0","备注":null}));
    let c = run(
        "filter_rows",
        json!({"field":"编号","operator":"eq","values_text":"2"}),
        &b,
    );
    assert!(c.rows.is_empty());
    assert_eq!(c.columns, b.columns);
    let d = run(
        "aggregate_rows",
        json!({"group_by":"编号","aggregation":"count","new_field":"数目"}),
        &c,
    );
    assert_eq!(d.columns, ["编号", "数目"]);
    let e = run(
        "convert_column",
        json!({"field":"数目","data_type":"number","new_field":"n"}),
        &d,
    );
    assert_eq!(e.columns, ["编号", "数目", "n"]);
    assert!(
        transform(
            "select_columns",
            &json!({"columns":"foo"}),
            &c,
            None,
            &Default::default()
        )
        .is_err()
    );
    assert!(
        transform(
            "select_columns",
            &json!({"columns":"编号=a,备注=a"}),
            &c,
            None,
            &Default::default()
        )
        .is_err()
    );
}

#[test]
fn large_integers_filter_sort_and_keep_only_true_ties() {
    let base = 1_u64 << 53;
    let a = frame(json!([
        {"n":base + 2}, {"n":base + 1}, {"n":base}, {"n":null},
        {"n":"09007199254740993"}, {"n":base as f64}, {"n":-0.5}
    ]));
    let filtered = run(
        "filter_rows",
        json!({"field":"n","operator":"gt","values_text":base.to_string()}),
        &a,
    );
    assert_eq!(filtered.rows, [0, 1, 4].map(|i| a.rows[i].clone()));
    assert_eq!(filtered.audit["missing_count"], 1);
    let sorted = run(
        "sort_rows",
        json!({"field":"n","order_type":"numeric","direction":"asc","limit":0}),
        &a,
    );
    assert_eq!(
        sorted.rows,
        [6, 2, 5, 1, 4, 0, 3].map(|i| a.rows[i].clone())
    );
    let top = run(
        "sort_rows",
        json!({"field":"n","order_type":"numeric","direction":"desc","limit":2,"keep_ties":true}),
        &a,
    );
    assert_eq!(top.rows, filtered.rows);
    let ids = frame(json!([{"n":"1"},{"n":"001"},{"n":null}]));
    let exact = run(
        "filter_rows",
        json!({"field":"n","operator":"eq","values_text":"1"}),
        &ids,
    );
    assert_eq!(exact.rows, [json!({"n":"1"})]);
    let text = run(
        "sort_rows",
        json!({"field":"n","order_type":"text","direction":"asc","limit":0}),
        &ids,
    );
    assert_eq!(text.rows, [1, 0, 2].map(|i| ids.rows[i].clone()));
}

#[test]
fn distinguish_zero_bad_values_and_missing() {
    let a = frame(
        json!([{"year":"2024-12-02","v":"0"},{"year":"2021","v":""},{"year":"2022","v":"x"},{"year":"2023","v":"4"}]),
    );
    let b = run(
        "convert_column",
        json!({"field":"year","data_type":"year"}),
        &a,
    );
    assert_eq!(b.rows[0]["year"], 2024);
    let invalid = json!({"field":"v","data_type":"number"});
    assert!(transform("convert_column", &invalid, &b, None, &Default::default()).is_err());
    let c = run(
        "convert_column",
        json!({"field":"v","data_type":"number","invalid":"null"}),
        &b,
    );
    assert_eq!(c.audit["invalid_count"], 1);
    assert_eq!(c.audit["missing_count"], 1);
    let d = run(
        "fill_missing",
        json!({"field":"v","missing_mode":"median"}),
        &c,
    );
    assert_eq!(d.rows[2]["v"], 2.);
    let e = run(
        "derive_column",
        json!({"field":"year","other_field":"v","calculation":"divide","new_field":"rate"}),
        &d,
    );
    assert_eq!(e.audit["zero_divisors"], 1);
    assert!(e.rows[0]["rate"].is_null());
    assert_eq!(e.rows[1]["rate"], 1010.5);
    let f = run(
        "filter_rows",
        json!({"field":"rate","operator":"missing"}),
        &e,
    );
    assert_eq!(f.origins, vec![vec![Origin(0, 0)]]);
    let g = run(
        "filter_rows",
        json!({"field":"v","operator":"gte","values_text":"2"}),
        &d,
    );
    assert_eq!(g.audit["output_count"], 3);
}

#[test]
fn group_pivot_unpivot_and_evidence() {
    let a = frame(
        json!([{"g":"A","y":2021,"v":0},{"g":"B","y":2022,"v":null},{"g":"A","y":2021,"v":20},{"g":"A","y":2022,"v":"2"}]),
    );
    let mut cfg = json!({"group_by":["g"],"value_field":"v","pivot_field":"y","aggregation":"unique","new_field":"x"});
    assert!(transform("pivot_rows", &cfg, &a, None, &Default::default()).is_err());
    cfg["aggregation"] = json!("mean");
    let b = run("pivot_rows", cfg.clone(), &a);
    assert_eq!(b.columns, ["g", "2021", "2022"]);
    assert_eq!(b.rows[0], json!({"g":"A","2021":10.,"2022":2.}));
    assert_eq!(b.rows[1], json!({"g":"B","2021":null,"2022":null}));
    assert_eq!(b.origins[0], vec![Origin(0, 0), Origin(0, 2), Origin(0, 3)]);
    let c = run(
        "unpivot_rows",
        json!({"columns":"2021,2022","name_field":"year","value_field":"n","drop_missing":true}),
        &b,
    );
    assert_eq!(c.audit["excluded_count"], 2);
    assert_eq!(c.rows[1], json!({"g":"A","year":"2022","n":2.}));
    for (op, expected) in [
        ("count", json!(3)),
        ("nonempty", json!(3)),
        ("sum", json!(22.)),
        ("min", json!(0.)),
        ("median", json!(2.)),
        ("distinct", json!(3)),
    ] {
        cfg["aggregation"] = op.into();
        assert_eq!(
            run("aggregate_rows", cfg.clone(), &a).rows[0]["x"],
            expected
        );
    }
}

#[test]
fn repeated_join_checks_multiplicity_and_retains_unmatched_slots() {
    let a = frame(json!([{"k":"001","a":1},{"k":"001","a":2},{"k":null,"a":3}]));
    let b = frame(json!([{"k":"001","a":4},{"k":"001","a":5},{"k":"1","a":6},{"k":null,"a":7}]));
    let mut cfg = json!({"join_keys":["k"],"join_type":"outer"});
    let c = two("join_results", cfg.clone(), &a, &b).unwrap();
    assert_eq!(c.audit["estimated_rows"], 7);
    assert_eq!(c.audit["right_duplicates"], 1);
    assert_eq!(c.audit["unmatched_left"], 1);
    assert_eq!(c.audit["unmatched_right"], 2);
    assert_eq!(c.origins[3], vec![Origin(0, 1), Origin(1, 1)]);
    assert_eq!(c.origins[4], vec![Origin(1, 2)]);
    assert_eq!(c.origins[5], vec![Origin(0, 2)]);
    let forecast = forecast_join(&a, &b, &cfg, &RunControl::default()).unwrap();
    assert_eq!(forecast.estimated_rows, c.rows.len());
    assert_eq!(
        (
            forecast.left_duplicates,
            forecast.missing_left,
            forecast.missing_right
        ),
        (1, 1, 1)
    );
    cfg["join_type"] = "inner".into();
    let d = two("join_results", cfg.clone(), &c, &b).unwrap();
    assert_eq!(d.rows.len(), 9);
    assert_eq!(d.rows[0]["a_right_right"], 4);
    for (mode, count) in [("left", 5), ("right", 6), ("inner", 4)] {
        cfg["join_type"] = mode.into();
        assert_eq!(
            two("join_results", cfg.clone(), &a, &b).unwrap().rows.len(),
            count
        );
    }
    let huge = Frame::from_rows(vec![json!({"k":1}); 400]).unwrap();
    assert!(
        two("join_results", cfg, &huge, &huge)
            .unwrap_err()
            .to_string()
            .contains("160000")
    );
}

#[test]
fn optional_union_dedup_and_membership_preserve_stable_order() {
    let a = frame(
        json!([{"label":"A","score":"5"},{"label":"a","score":"5"},{"label":"B","score":"10"},{"label":"B","score":null}]),
    );
    let b = run(
        "term_set",
        json!({"field":"label","case_sensitive":false}),
        &a,
    );
    assert_eq!(b.rows[0], json!({"term":"a","source_count":2}));
    let c = run(
        "sort_rows",
        json!({"field":"score","order_type":"numeric","direction":"desc","limit":2,"keep_ties":true}),
        &a,
    );
    assert_eq!(
        c.origins,
        vec![vec![Origin(0, 2)], vec![Origin(0, 0)], vec![Origin(0, 1)]]
    );
    let d = run("unique_rows", json!({"keys":"label","keep":"last"}), &a);
    assert!(d.rows[2]["score"].is_null());
    let e = two(
        "select_keys",
        json!({"field":"label","right_field":"term","membership":"exclude"}),
        &a,
        &b,
    )
    .unwrap();
    assert_eq!(e.rows.len(), 3);
    assert!(two("append_rows", json!({"align":"strict"}), &a, &b).is_err());
    let f = two(
        "append_rows",
        json!({"align":"union","source_field":"origin"}),
        &a,
        &b,
    )
    .unwrap();
    assert_eq!(f.rows.len(), 6);
    assert_eq!(f.rows[5]["origin"], "right");
    assert!(f.rows[4]["score"].is_null());
    let stop = RunControl::watched();
    stop.start();
    assert!(stop.request_stop());
    assert!(transform("select_columns", &json!({}), &a, None, &stop).is_err());
}

#[test]
fn composite_names_keep_the_id_and_only_separate_present_values() {
    let rows = frame(
        json!([{"id":0,"name":"相同"},{"id":1,"name":"相同"},{"id":2,"name":null},{"id":null,"name":"相同"}]),
    );
    let out = run(
        "derive_column",
        json!({"field":"id","other_field":"name","new_field":"caption","calculation":"concat","concat_separator":" · "}),
        &rows,
    );
    assert_eq!(out.rows[0]["caption"], "0 · 相同");
    assert_eq!(out.rows[1]["caption"], "1 · 相同");
    assert_eq!(out.rows[2]["caption"], "2");
    assert!(out.rows[3]["caption"].is_null());
}
