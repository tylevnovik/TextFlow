use super::*;
use crate::frame::transform;

fn compare(c: &Value, rows: Vec<Value>) -> Result<Frame> {
    transform(
        "correlate_columns",
        c,
        &Frame::from_rows(rows)?,
        None,
        &RunControl::default(),
    )
}
#[test]
fn ties_are_averaged_after_restricting_to_each_pair() -> Result<()> {
    let mut c = json!({"numeric_columns":"x,y,z","pair_missing":"pairwise","correlation_method":"spearman","minimum_pairs":3});
    let rows = vec![
        json!({"x":1,"y":1,"z":2}),
        json!({"x":2,"y":3,"z":1}),
        json!({"x":1.5,"y":null,"z":3}),
        json!({"x":2,"y":2,"z":null}),
        json!({"x":4,"y":4,"z":0}),
    ];
    let pair = compare(&c, rows.clone())?;
    assert_eq!(pair.rows.len(), 9);
    // x ranks [1,2.5,2.5,4], y ranks [1,3,2,4].
    let observed = pair.rows[1]["coefficient"].as_f64().unwrap();
    assert!((observed - 0.9_f64.sqrt()).abs() < 1e-13);
    assert_eq!(pair.rows[1]["coefficient"], pair.rows[3]["coefficient"]);
    assert_eq!(pair.rows[1]["paired_n"], 4);
    assert_eq!(pair.rows[1]["excluded_n"], 1);
    assert_eq!(
        pair.origins[1],
        vec![Origin(0, 0), Origin(0, 1), Origin(0, 3), Origin(0, 4)]
    );
    assert_eq!(pair.origins[1], pair.origins[3]);
    assert_eq!(pair.rows[5]["paired_n"], 3);
    assert_eq!(pair.rows[0]["paired_n"], 5);
    c["pair_missing"] = "listwise".into();
    let list = compare(&c, rows.clone())?;
    assert!(list.rows.iter().all(|r| r["paired_n"] == 3));
    assert_eq!(list.rows[1]["coefficient"], 1.);
    assert_eq!(list.rows[2]["coefficient"], -1.);
    c["pair_missing"] = "reject".into();
    assert!(
        compare(&c, rows)
            .unwrap_err()
            .to_string()
            .contains("第 3 行")
    );
    Ok(())
}
#[test]
fn small_constant_and_invalid_are_distinct_from_zero() -> Result<()> {
    let c = json!({"numeric_columns":"x,y,z,w","pair_missing":"pairwise","correlation_method":"pearson","minimum_pairs":3});
    let mut rows = vec![
        json!({"x":-1,"y":1,"z":3,"w":0}),
        json!({"x":0,"y":0,"z":3,"w":""}),
        json!({"x":1,"y":1,"z":3,"w":1}),
    ];
    let o = compare(&c, rows.clone())?;
    assert_eq!(o.rows[1]["coefficient"], 0.);
    assert_eq!(o.rows[2]["pair_status"], "变量为常数");
    assert_eq!(o.rows[3]["pair_status"], "配对不足");
    assert!(o.rows[2]["coefficient"].is_null() && o.rows[3]["coefficient"].is_null());
    rows[2]["w"] = "NaN".into();
    assert!(compare(&c, rows).is_err());
    Ok(())
}
#[test]
fn translation_scaling_and_tied_zero_ranks_do_not_overflow() {
    let mut small = [1e-300, 2e-300, 3e-300];
    let mut big = [f64::MAX, 0., -f64::MAX];
    let (v, _) = coefficient(&mut small, &mut big, false, 3);
    assert!((v.unwrap() + 1.).abs() < 1e-14);
    let mut zero = [0., -0., 3., 1.];
    midranks(&mut zero);
    assert_eq!(zero, [1.5, 1.5, 4., 3.]);
    let mut a = [1e15, 1e15 + 1., 1e15 + 2.];
    assert_eq!(coefficient(&mut a, &mut [1., 2., 3.], false, 3).0, Some(1.));
}
