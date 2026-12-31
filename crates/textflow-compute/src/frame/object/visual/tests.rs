use super::*;
use crate::frame::transform;
fn sample(k: &str, c: Value, input: Value) -> Result<Frame> {
    let f = Frame::from_rows(input.as_array().unwrap().clone())?;
    let mut cfg = json!({"plot_missing":"error","combine":"reject","palette":"contrast","seed":38,"point_limit":40,
        "measure_field":"v","label_field":"label","x_field":"x","y_field":"y","year_field":"y","gap_policy":"break","moving":1});
    for (key, v) in c.as_object().unwrap() {
        cfg[key] = v.clone();
    }
    transform(k, &cfg, &f, None, &RunControl::default())
}
#[test]
fn gaps_roll_over_contiguous_years_and_stack_only_aligned_series() -> Result<()> {
    let data = json!([{"y":2001,"v":9},{"y":2003,"v":6},{"y":2004,"v":2}]);
    let mut cfg = json!({"plot_mode":"line","moving":2});
    let out = sample("trend_chart", cfg.clone(), data.clone())?;
    assert_eq!(out.audit["unobserved_years"], 1);
    assert_eq!(out.rows[1]["y"], 6.);
    assert_eq!(out.rows[2]["y"], 4.);
    assert_eq!(out.origins[2], [Origin(0, 1), Origin(0, 2)]);
    cfg["gap_policy"] = "zero".into();
    let out = sample("trend_chart", cfg.clone(), data.clone())?;
    assert_eq!(out.audit["imputed"], 1);
    assert_eq!(out.rows[1]["y"], 4.5);
    assert_eq!(out.rows[2]["y"], 3.);
    cfg["plot_mode"] = "stacked".into();
    cfg["gap_policy"] = "break".into();
    assert!(sample("trend_chart", cfg, data).is_err());
    Ok(())
}
#[test]
fn repeated_keys_require_policy_and_nonobserved_cells_do_not_become_zero() -> Result<()> {
    let data = json!([{"a":"one","b":"x","v":2},{"a":"one","b":"y","v":0},{"a":"one","b":"x","v":3},{"a":"two","b":"x","v":5}]);
    let mut cfg = json!({"row_field":"a","column_field":"b","plot_mode":"row"});
    assert!(sample("heatmap_chart", cfg.clone(), data.clone()).is_err());
    cfg["combine"] = "sum".into();
    let out = sample("heatmap_chart", cfg.clone(), data.clone())?;
    assert_eq!(out.audit["empty_cells"], 1);
    assert_eq!(out.rows[0]["y"], 1.);
    assert_eq!(out.rows[0]["raw_value"], 5.);
    assert_eq!(out.origins[0].len(), 2);
    assert_eq!(out.rows[2]["y"], 0.);
    cfg["plot_mode"] = "column".into();
    assert!(sample("heatmap_chart", cfg, data).is_err());
    Ok(())
}
#[test]
fn signed_grouped_and_nonnegative_stacked_use_distinct_baselines() -> Result<()> {
    let data =
        json!([{"label":"x","v":-2,"lower":-3,"upper":0},{"label":"y","v":4,"lower":1,"upper":5}]);
    let mut cfg = json!({"plot_mode":"grouped","lower_field":"lower","upper_field":"upper"});
    let out = sample("value_chart", cfg.clone(), data.clone())?;
    assert_eq!(out.rows[0]["y"], -2.);
    cfg["share"] = true.into();
    assert!(sample("value_chart", cfg, data).is_err());
    let stacked = sample(
        "value_chart",
        json!({"plot_mode":"stacked","series_field":"tag","share":true}),
        json!([{"label":"a","tag":"red","v":1},{"label":"a","tag":"white","v":3}]),
    )?;
    assert_eq!(stacked.rows[0]["y"], 0.25);
    assert_eq!(stacked.rows[1]["lower"], 0.25);
    assert_eq!(stacked.rows[1]["weight"], 0.75);
    assert_eq!(stacked.rows[1]["y"], 1.);
    Ok(())
}
#[test]
fn quantile_whiskers_bin_boundaries_missing_and_outliers_are_explicit() -> Result<()> {
    let data =
        json!([{"v":0},{"v":1},{"v":1},{"v":1},{"v":3},{"v":5},{"v":10},{"v":100},{"v":null}]);
    let mut cfg = json!({"plot_mode":"histogram","bins":10});
    assert!(sample("distribution_chart", cfg.clone(), data.clone()).is_err());
    cfg["plot_missing"] = "skip".into();
    let hist = sample("distribution_chart", cfg.clone(), data.clone())?;
    assert_eq!(hist.audit["excluded_count"], 1);
    assert_eq!(hist.origins[0].len(), 6);
    assert_eq!(hist.origins[1], [Origin(0, 6)]);
    assert_eq!(hist.origins[9], [Origin(0, 7)]);
    cfg["plot_mode"] = "box".into();
    let out = sample("distribution_chart", cfg, data)?;
    assert_eq!(out.rows[0]["y"], 2.);
    assert_eq!(out.rows[0]["upper"], 6.25);
    assert_eq!(out.rows[0]["weight"], 1.);
    assert_eq!(out.rows[0]["raw_value"], 10.);
    Ok(())
}
#[test]
fn scatter_subsample_is_repeatable_and_keeps_named_target_but_checks_all_rows() -> Result<()> {
    let data = json!([{"label":"a","x":1,"y":1},{"label":"b","x":2,"y":2},{"label":"c","x":3,"y":3},{"label":"d","x":4,"y":0}]);
    let mut cfg = json!({"point_limit":2,"keep_label":"a"});
    let one = sample("scatter_chart", cfg.clone(), data.clone())?;
    assert_eq!(one.audit["excluded_count"], 2);
    assert!(one.rows.iter().any(|r| r["label"] == "a"));
    assert_eq!(
        sample("scatter_chart", cfg.clone(), data.clone())?.rows,
        one.rows
    );
    cfg["y_log"] = true.into();
    assert!(sample("scatter_chart", cfg, data).is_err());
    Ok(())
}
#[test]
fn flow_rejects_scores_and_cannot_treat_unknown_units_as_counts() {
    let data = json!([{"s":"x","t":"y","v":0.8,"similarity":0.8}]);
    let mut cfg = json!({"from_field":"s","to_field":"t"});
    assert!(sample("flow_chart", cfg.clone(), data.clone()).is_err());
    cfg["flow_unit"] = "quantity".into();
    cfg["measure_field"] = "similarity".into();
    assert!(sample("flow_chart", cfg, data).is_err());
}

#[test]
fn correlation_heatmaps_preserve_zero_unknown_pair_count_and_source_order() -> Result<()> {
    let data = json!([
        {"a":"x","b":"z","v":0,"n":4,"s":"已计算"},
        {"a":"x","b":"y","v":null,"n":1,"s":"配对不足"},
        {"a":"z","b":"x","v":-0.2,"n":3,"s":"已计算"},
        {"a":"u","b":"x","v":null,"n":4,"s":"变量为常数"}
    ]);
    let mut cfg = json!({"row_field":"a","column_field":"b","plot_mode":"correlation","pair_count_field":"n","pair_status_field":"s","plot_missing":"hatch"});
    let out = sample("heatmap_chart", cfg.clone(), data.clone())?;
    assert_eq!(out.rows.len(), 4);
    let by_source = |i| {
        out.rows
            .iter()
            .zip(&out.origins)
            .find(|(_, o)| o.as_slice() == [Origin(0, i)])
            .unwrap()
            .0
    };
    assert_eq!(by_source(0)["y"], 0.);
    assert_eq!(by_source(0)["missing"], false);
    assert_eq!(by_source(0)["weight"], 4.);
    assert!(by_source(1)["y"].is_null());
    assert_eq!(by_source(1)["mark_reason"], "配对不足");
    assert_eq!(by_source(3)["mark_reason"], "变量为常数");
    let mut marked = data.clone();
    let mut by_method = cfg.clone();
    by_method["pair_method_field"] = "method".into();
    for row in marked.as_array_mut().unwrap() {
        row["method"] = "spearman".into();
    }
    let one = sample("heatmap_chart", by_method.clone(), marked.clone())?;
    assert!(
        one.rows[0]["view_spec"]
            .as_str()
            .unwrap()
            .contains("Spearman")
    );
    marked[3]["method"] = "pearson".into();
    assert!(sample("heatmap_chart", by_method, marked).is_err());
    let view = textflow_files::figure::scene::preview("heatmap_plot", &out.rows)?;
    assert_eq!(view.marks.len(), 4);
    for (key, value) in [
        ("v", json!(1.01)),
        ("v", json!(-1.01)),
        ("n", json!(1)),
        ("n", json!(2.5)),
    ] {
        let mut invalid = data.clone();
        invalid[0][key] = value;
        assert!(sample("heatmap_chart", cfg.clone(), invalid).is_err());
    }
    cfg["combine"] = "sum".into();
    assert!(sample("heatmap_chart", cfg, data).is_err());
    Ok(())
}

#[test]
fn scale_heatmap_freezes_domain_keeps_counts_and_rejects_ambiguous_cells() -> Result<()> {
    let mut cfg = json!({"plot_mode":"standardized","row_field":"term","column_field":"year","plot_missing":"hatch"});
    let data = json!([
        {"term":"x","year":2021,"v":-1.8,"v_method":"population","v_status":"已计算","v_n":11},
        {"term":"x","year":2022,"v":0.2,"v_method":"population","v_status":"已计算","v_n":11},
        {"term":"y","year":2022,"v":null,"v_method":"population","v_status":"组内为常量","v_n":1}
    ]);
    let out = sample("heatmap_chart", cfg.clone(), data.clone())?;
    let spec: Spec = serde_json::from_str(out.rows[1]["view_spec"].as_str().unwrap())?;
    assert_eq!(spec.heat_limit, Some(1.8));
    assert!(spec.heat_signed);
    assert_eq!(out.rows[1]["weight"], 11.);
    assert_eq!(out.rows[2]["mark_reason"], "组内为常量");
    let view = textflow_files::figure::scene::preview("heatmap_plot", &out.rows[1..])?;
    assert_eq!(view.marks.len(), 2);
    let mut copy = out.rows.clone();
    copy[0]["y"] = (-2.).into();
    assert!(textflow_files::figure::scene::preview("heatmap_plot", &copy).is_err());
    for (k, v) in [
        ("heat_domain", json!("positive")),
        ("heat_limit", json!(1.0)),
        ("heat_limit", json!(-1)),
        ("combine", json!("mean")),
    ] {
        let mut bad = cfg.clone();
        bad[k] = v;
        assert!(sample("heatmap_chart", bad, data.clone()).is_err());
    }
    for (k, v) in [
        ("v_method", json!("sample")),
        ("v_n", json!(1)),
        ("v_status", json!("缺少数值")),
    ] {
        let mut bad = data.clone();
        bad[1][k] = v;
        assert!(sample("heatmap_chart", cfg.clone(), bad).is_err());
    }
    cfg["heat_limit"] = json!(4.5);
    let fixed = sample("heatmap_chart", cfg.clone(), data.clone())?;
    let spec: Spec = serde_json::from_str(fixed.rows[0]["view_spec"].as_str().unwrap())?;
    assert_eq!(spec.heat_limit, Some(4.5));
    let mut wrong = data;
    for r in wrong.as_array_mut().unwrap() {
        r["v_method"] = "share".into();
    }
    assert!(sample("heatmap_chart", cfg, wrong).is_err());
    Ok(())
}

#[test]
fn network_attribute_keys_scales_and_frame_validation() -> Result<()> {
    let left = Frame::from_rows(vec![
        json!({"source":"003","target":"001","weight":4,"directed":true,"observations":1}),
        json!({"source":"001","target":"003","weight":3,"directed":true,"observations":1}),
        json!({"source":"002","target":"001","weight":1,"directed":true,"observations":1}),
    ])?;
    let mut cfg = json!({"palette":"ink","plot_mode":"fixed","edge_min":0,"edge_limit":20,
        "vertex_id_field":"k","vertex_size_field":"v","vertex_group_field":"g","vertex_x_field":"a",
        "vertex_y_field":"b","vertex_extent":"fit","vertex_match":"exact"});
    let data = json!([{"k":"002","g":"A","v":1,"a":0,"b":-1},{"k":"003","g":"A","v":5,"a":3,"b":1},
        {"k":"001","g":"<汉>&","v":3,"a":-1,"b":1}]);
    let run = |c: &Value, rows: &Value| -> Result<Frame> {
        let input = Frame::from_rows(rows.as_array().unwrap().clone())?;
        transform(
            "network_chart",
            c,
            &left,
            Some(&input),
            &RunControl::default(),
        )
    };
    let output = run(&cfg, &data)?;
    assert_eq!(output.audit["vertex_rows"], json!([[1, 2], [2, 1], [0, 2]]));
    assert_eq!(output.origins[1], vec![Origin(0, 1)]);
    let s = &output.rows;
    assert_eq!(s[0]["source_group"], "A");
    assert_eq!(s[0]["source_value"], 5.);
    assert_eq!(s[0]["reciprocal"], true);
    assert_eq!(s[2]["reciprocal"], false);
    let full = textflow_files::figure::scene::preview("network_plot", s)?;
    let one = textflow_files::figure::scene::preview("network_plot", &s[1..2])?;
    assert_eq!(one.marks[0].x, full.marks[1].x);
    assert_eq!(one.marks[0].y, full.marks[1].y);
    let mut broken = s.clone();
    broken[0]["source_x"] = 0.5.into();
    assert!(textflow_files::figure::scene::preview("network_plot", &broken).is_err());
    for (k, v) in [
        ("k", json!("3")),
        ("v", json!(-0.1)),
        ("g", json!("")),
        ("a", json!("nan")),
    ] {
        let mut bad = data.clone();
        bad[1][k] = v;
        assert!(run(&cfg, &bad).is_err());
    }
    let mut extra = data.clone();
    extra.as_array_mut().unwrap().push(json!({"k":"000"}));
    assert!(run(&cfg, &extra).is_err());
    cfg["vertex_match"] = "allow_extra".into();
    assert_eq!(run(&cfg, &extra)?.audit["unused_vertices"], 1);
    cfg["vertex_extent"] = "unit".into();
    assert!(run(&cfg, &data).is_err());
    cfg["plot_mode"] = "force".into();
    cfg["seed"] = 38.into();
    let plain = transform("network_chart", &cfg, &left, None, &Default::default())?;
    assert_eq!(plain.rows[0]["source_value"], 2.);
    assert_eq!(plain.rows[0]["source_group"], "");
    Ok(())
}

#[test]
fn fill_only_between_series_never_interpolates_an_unobserved_year() -> Result<()> {
    let rows = json!([
        {"y":2000,"tag":"a","v":2},
        {"y":2001,"tag":"b","v":3},
        {"y":2003,"tag":"b","v":0}
    ]);
    let mut cfg = json!({"plot_mode":"stacked","series_field":"tag","gap_policy":"observed_zero"});
    let f = sample("trend_chart", cfg.clone(), rows.clone())?;
    assert_eq!(f.rows.len(), 6);
    assert_eq!(f.audit["unobserved_years"], 5);
    assert_eq!(f.audit["imputed"], 3);
    assert_eq!(f.audit["absent_years"], 1);
    assert_eq!(f.audit["observed_years"], 3);
    assert!(f.rows.iter().all(|r| r["x"] != 2002.));
    assert_eq!(f.rows[1]["missing"], true);
    assert!(f.rows[1]["raw_value"].is_null() && f.origins[1].is_empty());
    assert_eq!(f.rows[5]["raw_value"], 0.);
    assert_eq!(f.rows[5]["missing"], false);
    assert_eq!(f.origins[5], [Origin(0, 2)]);
    cfg["moving"] = 2.into();
    let f = sample("trend_chart", cfg.clone(), rows)?;
    assert_eq!(f.rows[1]["weight"], 1.);
    assert_eq!(f.origins[1], [Origin(0, 0)]);
    assert_eq!(f.rows[5]["weight"], 0.);
    assert_eq!(f.origins[5], [Origin(0, 2)]);
    cfg["plot_missing"] = "skip".into();
    let incomplete = json!([{"y":2000,"tag":"a","v":2},{"y":2000,"tag":"b","v":null}]);
    assert!(sample("trend_chart", cfg, incomplete).is_err());
    Ok(())
}

#[test]
fn focusing_keeps_other_series_as_evidence_of_coverage_only() -> Result<()> {
    let f = sample(
        "trend_chart",
        json!({"plot_mode":"line","series_field":"tag","series_focus":"b","gap_policy":"observed_zero"}),
        json!([{"y":2001,"tag":"a","v":4},{"y":2002,"tag":"b","v":2},{"y":2004,"tag":"a","v":6}]),
    )?;
    assert_eq!(f.rows.len(), 3);
    assert_eq!(f.rows[0]["y"], 0.);
    assert_eq!(f.rows[2]["y"], 0.);
    assert!(f.origins[0].is_empty() && f.origins[2].is_empty());
    assert_eq!(f.audit["absent_year_sample"], json!([2003]));
    Ok(())
}

#[test]
fn conflicting_bar_bounds_in_external_requests_are_not_discarded() {
    let data = json!([{"label":"x","v":2,"lo":1,"hi":3}]);
    for cfg in [
        json!({"plot_mode":"grouped","lower_field":"lo"}),
        json!({"plot_mode":"grouped","lower_field":"lo","upper_field":"hi","combine":"sum"}),
        json!({"plot_mode":"grouped","lower_field":"lo","upper_field":"hi","share":true}),
        json!({"plot_mode":"stacked","lower_field":"lo","upper_field":"hi"}),
        json!({"plot_mode":"grouped","lower_field":"absent","upper_field":"hi"}),
    ] {
        assert!(
            sample("value_chart", cfg.clone(), data.clone()).is_err(),
            "{cfg}"
        );
    }
}
