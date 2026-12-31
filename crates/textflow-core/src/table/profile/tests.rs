use super::*;
use serde_json::json;
fn read(data: &Value) -> Result<Vec<Column>> {
    scan(
        data.to_string().as_bytes(),
        &json!({"columns":["x","blank"]}),
        data.as_array().unwrap().len(),
        &RunControl::default(),
        &mut |_| {},
    )
}
#[test]
fn missing_kinds_and_native_numbers_are_not_numeric_codes() -> Result<()> {
    let cols = read(
        &json!([{"x":null},{"x":" "},{},{"x":"001","extra":"空"},{"x":1},{"x":2.5},{"x":"001"},{"x":true},{"x":"NA"}]),
    )?;
    let [x, blank, extra] = cols.as_slice() else {
        panic!()
    };
    assert_eq!((x.missing, x.absent, x.nulls, x.blanks), (3, 1, 1, 1));
    assert_eq!(
        (x.numbers, x.integers, x.text, x.numeric_text, x.booleans),
        (2, 1, 3, 2, 1)
    );
    assert_eq!((x.min, x.mean, x.max), (Some(1.), Some(1.75), Some(2.5)));
    assert_eq!(x.frequent, vec![("\"001\"".to_owned(), 2)]);
    assert_eq!((x.exact, x.distinct), (true, 5));
    assert_eq!(blank.missing, 9);
    assert_eq!(extra.missing, 8);
    assert_eq!(extra.text_range, Some((1, 1)));
    assert_eq!(read(&json!([]))?[0].mean, None);
    Ok(())
}
#[test]
fn bounded_counts_keep_all_rows_and_never_pass_partial_modes_off_as_complete() -> Result<()> {
    let mut data = (0..CATEGORIES + 1)
        .map(|n| json!({"x":n,"z":"same"}))
        .collect::<Vec<_>>();
    data.push(json!({"x":-53,"z":"same"}));
    let cols = read(&Value::Array(data))?;
    assert!(!cols[0].exact && cols[0].frequent.is_empty());
    assert_eq!((cols[0].min, cols[0].numbers), (Some(-53.), CATEGORIES + 2));
    assert_eq!(cols[2].frequent[0].1, CATEGORIES + 2);
    let a = read(&json!([{"x":1.7e308,"y":[1]},{"x":-1.7e308,"y":{"a":1}}]))?;
    assert_eq!(a[0].mean, Some(0.));
    assert!(!a[2].exact);
    assert_eq!(a[2].structured, 2);
    Ok(())
}
#[test]
fn reject_truncated_count_and_preserve_stop() {
    let control = RunControl::watched();
    for (raw, n) in [("[]", 1), ("[{}]", 0), ("[{}] true", 1), ("[9]", 1)] {
        assert!(scan(raw.as_bytes(), &Value::Null, n, &control, &mut |_| {}).is_err());
    }
    control.start();
    let err = scan("[{}]".as_bytes(), &Value::Null, 1, &control, &mut |_| {
        control.request_stop();
    })
    .unwrap_err();
    assert!(control.is_stopping(), "{err:#}");
}
