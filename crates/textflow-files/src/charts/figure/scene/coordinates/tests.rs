use super::*;
use serde_json::json;

fn spec(key: &str, mode: &str) -> Spec {
    Spec {
        key: key.into(),
        palette: "contrast".into(),
        title: "测试".into(),
        mode: mode.into(),
        ..Spec::default()
    }
}
fn fixture() -> Vec<Value> {
    vec![
        json!({"label":"x","x":1,"y":2,"series":"A-hidden","weight":100}),
        json!({"label":"y","x":8,"y":5,"series":"B","weight":4}),
        json!({"label":"z","x":3,"y":10,"series":"A-hidden","weight":25}),
    ]
}
fn pack(s: &Spec, rows: &mut [Value]) -> Result<()> {
    for r in rows {
        r["view_spec"] = serde_json::to_string(s)?.into();
    }
    Ok(())
}

#[test]
fn selected_points_hold_position_size_and_color_without_other_group_names() -> Result<()> {
    for key in ["trend_plot", "scatter_plot"] {
        let mut s = spec(key, "ordered");
        let mut rows = fixture();
        calibrate(&mut s, &mut rows, &Value::Null)?;
        pack(&s, &mut rows)?;
        let (_, marks) = draw(key, &rows)?;
        let one = &rows[1..2];
        let (chart, selected) = draw(key, one)?;
        let p = marks.iter().find(|m| m.row == 1).unwrap();
        let q = selected[0];
        assert_eq!([p.x, p.y, p.w, p.h], [q.x, q.y, q.w, q.h]);
        assert_eq!(q.row, 0);
        assert!(!serde_json::to_string(one)?.contains("A-hidden"));
        assert!(!chart.svg.contains("A-hidden"));
        assert!(chart.svg.contains("#bd5215") && !chart.svg.contains("#005d99"));
        rows[0]["series_slot"] = 1.into();
        assert!(draw(key, &rows).is_err());
        rows[0]["series_slot"] = 0.into();
        rows[0]["y"] = 200.into();
        assert!(draw(key, &rows).is_err());
    }
    Ok(())
}

#[test]
fn categorical_positions_and_box_colors_survive_slicing() -> Result<()> {
    for (key, mode) in [
        ("value_plot", "grouped"),
        ("distribution_plot", "histogram"),
        ("distribution_plot", "box"),
    ] {
        let mut s = spec(key, mode);
        let mut rows = vec![
            json!({"label":"a","series":"A","x":0,"lower":1,"upper":5,"y":2,"raw_value":8}),
            json!({"label":"b","series":"B","x":1,"lower":6,"upper":20,"y":10,"raw_value":30}),
        ];
        calibrate(&mut s, &mut rows, &Value::Null)?;
        pack(&s, &mut rows)?;
        let (_, all) = draw(key, &rows)?;
        let (chart, q) = draw(key, &rows[1..])?;
        let (p, q) = (all[1], q[0]);
        assert_eq!([p.x, p.y, p.w, p.h], [q.x, q.y, q.w, q.h], "{mode}");
        assert!(
            chart.svg.contains("#bd5215") && !chart.svg.contains("#005d99"),
            "{mode}"
        );
    }
    Ok(())
}

#[test]
fn manual_limits_are_data_values_and_must_include_whiskers_baselines_and_intervals() -> Result<()> {
    let mut s = spec("scatter_plot", "points");
    s.x_log = true;
    s.y_log = true;
    let mut rows = fixture();
    calibrate(
        &mut s,
        &mut rows,
        &json!({"x_range":"1..100","y_range":"1..1000","x_log":true,"y_log":true}),
    )?;
    let axes = s.coordinates.unwrap();
    assert_eq!(axes.x.unwrap().unit(10.), 0.5);
    assert_eq!(axes.y.unit(10.), 1. / 3.);
    for r in [
        "1..2", "2..10", "1..1", "-1..100", "NaN..100", "..1", "1..inf", "1..1..10",
    ] {
        assert!(
            calibrate(&mut s, &mut rows, &json!({"x_range":r})).is_err(),
            "{r}"
        );
    }
    let mut s = spec("value_plot", "grouped");
    let mut bars = vec![json!({"label":"a","series":"A","x":0,"lower":1,"upper":5,"y":2})];
    assert!(calibrate(&mut s, &mut bars, &json!({"y_range":"0..4"})).is_err());
    assert!(calibrate(&mut s, &mut bars, &json!({"y_range":"1..6"})).is_err());
    calibrate(&mut s, &mut bars, &json!({"y_range":"0..5"}))?;
    assert!(
        validate_ranges(
            "trend_plot",
            &json!({"x_range":"1900.5..2000","plot_mode":"line"})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn filtering_intermediate_observations_never_replaces_two_lines_with_one() -> Result<()> {
    for (key, mode) in [
        ("trend_plot", "ordered"),
        ("trend_plot", "line"),
        ("curve_plot", "roc"),
        ("curve_plot", "pr"),
    ] {
        let mut s = spec(key, mode);
        s.gap = "connect".into();
        let mut rows = vec![
            json!({"x":0.1,"y":0.4,"series":"s","raw_value":1.}),
            json!({"x":0.2,"y":0.6,"series":"s","raw_value":0.5}),
            json!({"x":0.4,"y":0.7,"series":"s","raw_value":0.1}),
        ];
        calibrate(&mut s, &mut rows, &Value::Null)?;
        pack(&s, &mut rows)?;
        rows.reverse();
        let lines = |slice: &[Value]| -> Result<usize> {
            Ok(draw(key, slice)?
                .0
                .svg
                .matches("stroke-width=\"3.5\"")
                .count())
        };
        let start = usize::from(mode == "pr");
        assert_eq!(lines(&rows)?, 2 + start);
        assert_eq!(lines(&rows[..2])?, 1);
        rows.remove(1);
        assert_eq!(lines(&rows)?, start);
        let (chart, _) = draw(key, &rows)?;
        assert!(chart.svg.contains("原图 3 项"));
    }
    Ok(())
}

#[test]
fn nearby_and_large_values_get_distinct_tick_labels_or_an_actionable_error() -> Result<()> {
    for (lo, hi, log) in [
        (0.001, 0.001001, false),
        (1_000_001., 1_000_002., false),
        (1e-9, 1.1e-9, true),
    ] {
        let labels = Scale::fixed(lo, hi, log).labels(false)?;
        assert_eq!(labels.iter().collect::<BTreeSet<_>>().len(), 6);
        assert!(
            labels
                .iter()
                .all(|s| s.parse::<f64>().is_ok() && s.len() <= 13)
        );
    }
    let scale = Scale::fixed(2000., 2001., false);
    assert_eq!(scale.labels(true)?.iter().collect::<BTreeSet<_>>().len(), 2);
    assert!(Scale::fixed(1e15, 1e15 + 1., false).labels(false).is_err());
    Ok(())
}

#[test]
fn observed_year_policy_marks_imputation_and_breaks_lines_and_fills() -> Result<()> {
    for mode in ["stacked", "line"] {
        let mut s = spec("trend_plot", mode);
        s.gap = "observed_zero".into();
        let mut rows = vec![
            json!({"x":1999,"y":3,"series":"s","lower":0,"weight":3}),
            json!({"x":2000,"y":0,"series":"s","lower":0,"weight":0,"missing":true,"mark_reason":"missing <&>"}),
            json!({"x":2002,"y":0,"series":"s","lower":0,"weight":0}),
        ];
        calibrate(&mut s, &mut rows, &Value::Null)?;
        pack(&s, &mut rows)?;
        let chart = draw("trend_plot", &rows)?.0;
        assert_eq!(chart.svg.matches(r#"stroke-width="3.5""#).count(), 1);
        assert_eq!(
            chart.svg.matches(r#"opacity=".68""#).count(),
            usize::from(mode == "stacked")
        );
        assert_eq!(chart.svg.matches("补零 · missing &lt;&amp;&gt;").count(), 1);
    }
    Ok(())
}
