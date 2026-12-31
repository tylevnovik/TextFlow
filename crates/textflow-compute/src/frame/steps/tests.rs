use super::*;
use textflow_files::metrics::Metric;

// Each stable wire is also exercised on real rows. Test data is independent
// of the registry so an accidental key rename is a failing compatibility test.
fn case(
    step: Step,
) -> (
    &'static str,
    &'static str,
    Value,
    &'static str,
    Value,
    Option<Metric>,
) {
    use Step::*;
    let tf = Some(Metric::Tf);
    match step {
        SelectColumns => (
            "select_columns",
            "selected_rows",
            json!({"columns":"tf=count"}),
            "count",
            json!(2),
            tf,
        ),
        ConvertColumn => (
            "convert_column",
            "converted_rows",
            json!({"field":"tf","data_type":"text"}),
            "tf",
            json!("2"),
            None,
        ),
        FillMissing => (
            "fill_missing",
            "filled_rows",
            json!({"field":"tf","missing_mode":"flag","new_field":"absent"}),
            "absent",
            json!(false),
            None,
        ),
        FilterRows => (
            "filter_rows",
            "filtered_rows",
            json!({"field":"tf","operator":"gt","values_text":"1"}),
            "tf",
            json!(2),
            tf,
        ),
        SortRows => (
            "sort_rows",
            "sorted_rows",
            json!({"field":"tf","direction":"desc","order_type":"numeric","limit":1}),
            "tf",
            json!(6),
            tf,
        ),
        UniqueRows => (
            "unique_rows",
            "unique_rows",
            json!({"keys":"tf","keep":"first"}),
            "tf",
            json!(2),
            tf,
        ),
        DeriveColumn => (
            "derive_column",
            "derived_rows",
            json!({"field":"tf","calculation":"add","constant":3,"new_field":"n"}),
            "n",
            json!(5.0),
            None,
        ),
        StandardizeValues => (
            "standardize_values",
            "standardized_rows",
            json!({"value_field":"tf","scale_method":"share","scale_missing":"error","new_field":"share"}),
            "share",
            json!(0.25),
            Some(Metric::ScaledShare),
        ),
        AggregateRows => (
            "aggregate_rows",
            "grouped_rows",
            json!({"aggregation":"sum","value_field":"tf","new_field":"total"}),
            "total",
            json!(8.0),
            None,
        ),
        AppendRows => (
            "append_rows",
            "appended_rows",
            json!({"align":"strict"}),
            "tf",
            json!(2),
            tf,
        ),
        PivotRows => (
            "pivot_rows",
            "pivoted_rows",
            json!({"pivot_field":"id","value_field":"tf","aggregation":"unique"}),
            "a",
            json!(2),
            tf,
        ),
        UnpivotRows => (
            "unpivot_rows",
            "unpivoted_rows",
            json!({"columns":"tf","name_field":"metric","value_field":"amount"}),
            "amount",
            json!(2),
            tf,
        ),
        SelectKeys => (
            "select_keys",
            "matched_rows",
            json!({"field":"tf","right_field":"tf","membership":"include"}),
            "tf",
            json!(2),
            tf,
        ),
        TermSet => (
            "term_set",
            "term_set_rows",
            json!({"field":"tf"}),
            "term",
            json!("2"),
            None,
        ),
    }
}

#[test]
fn every_transform_checks_headers_origins_and_repeated_result_keys() -> Result<()> {
    let control = RunControl::default();
    let data = Frame::from_rows(vec![json!({"id":"a","tf":2}), json!({"id":"b","tf":6})])?;
    let header = Frame::new(data.columns.clone(), vec![])?;
    let missing = Frame::new(vec!["id".into()], vec![])?;
    let source = Schema::known("frequency_table", data.columns.clone());
    let mut names = HashSet::new();
    let mut outputs = HashSet::new();
    assert_eq!(Step::ALL.len(), STEPS.len());
    for (&step, &legacy) in Step::ALL.iter().zip(STEPS) {
        let (kind, key, cfg, field, value, metric) = case(step);
        let spec = step.spec();
        assert_eq!(Step::from_kind(kind), Some(step));
        assert_eq!(Step::from_output(key), Some(step));
        assert!(names.insert(kind) && outputs.insert(key));
        assert_eq!(legacy, (kind, spec.title, key));
        assert_eq!(output(kind), Some(key));
        assert!(!object::OPS.iter().any(|o| o.kind == kind || o.out == key));
        assert_eq!(crate::result_base(&crate::result_key(key, 2)), key);
        assert_eq!(crate::exchange::table_label(key), spec.title);
        let pair = matches!(step, Step::SelectKeys | Step::AppendRows);
        assert_eq!(pair, binary(kind));
        if pair {
            assert_eq!(spec.inputs.ports(), ["left_table_in", "right_table_in"]);
            assert!(transform(kind, &cfg, &data, None, &control).is_err());
        } else {
            assert_eq!(spec.inputs.ports(), ["table_in"]);
        }
        let right = pair.then_some(&header);
        assert!(
            step.header(&cfg, &missing, right, HeaderUse::Validate)
                .is_err(),
            "{kind}"
        );
        assert!(
            transform(kind, &cfg, &missing, right, &control).is_err(),
            "{kind}"
        );
        let empty = transform(kind, &cfg, &header, right, &control)?;
        assert!(empty.rows.is_empty());
        let suggested = step.header(&cfg, &header, right, HeaderUse::Suggest)?;
        assert_eq!(suggested.as_ref(), Some(&empty.columns));
        let verified = step.header(&cfg, &header, right, HeaderUse::Validate)?;
        let actual = transform(kind, &cfg, &data, pair.then_some(&data), &control)?;
        if step == Step::PivotRows {
            assert!(verified.is_none());
            assert_eq!(actual.columns, ["a", "b"]);
        } else {
            assert_eq!(verified.as_ref(), Some(&actual.columns), "{kind}");
        }
        assert_eq!(actual.rows[0][field], value, "{kind}");
        assert_eq!(actual.audit["input_count"], 2);
        assert_eq!(actual.audit["output_count"], actual.rows.len());
        assert_eq!(actual.origins.len(), actual.rows.len());
        let first = match step {
            Step::SelectKeys => vec![Origin(0, 0), Origin(1, 0)],
            Step::AggregateRows | Step::PivotRows => vec![Origin(0, 0), Origin(0, 1)],
            Step::SortRows => vec![Origin(0, 1)],
            _ => vec![Origin(0, 0)],
        };
        assert_eq!(actual.origins[0], first, "{kind}");
        if step == Step::AppendRows {
            assert_eq!(actual.origins[2], [Origin(1, 0)]);
        }
        let mut result = Schema::known(key, actual.columns);
        result.derive(kind, &cfg, &source, &source);
        assert_eq!(result.measures.get(field).copied(), metric, "{kind}");
    }
    assert_eq!(names.len(), 14);
    assert_eq!(Step::from_kind("join_results"), None);
    assert!(binary("join_results"));
    assert!(transform("unknown", &json!({}), &data, None, &control).is_err());
    Ok(())
}

#[test]
fn imputation_requires_observations_at_execution_only() -> Result<()> {
    let step = Step::FillMissing;
    let data = Frame::from_rows(vec![json!({"x":2}), json!({"x":null}), json!({"x":6})])?;
    let empty = Frame::new(data.columns.clone(), vec![])?;
    for method in ["mean", "median"] {
        let cfg = json!({"field":"x","missing_mode":method});
        assert_eq!(
            step.header(&cfg, &empty, None, HeaderUse::Validate)?,
            Some(data.columns.clone())
        );
        assert!(
            step.header(&cfg, &Frame::default(), None, HeaderUse::Validate)
                .is_err()
        );
        assert!(step.header(&cfg, &data, None, HeaderUse::Validate).is_err());
        assert!(transform(step.spec().kind, &cfg, &empty, None, &RunControl::default()).is_err());
        let out = transform(step.spec().kind, &cfg, &data, None, &RunControl::default())?;
        assert_eq!(out.rows[1]["x"], 4.0);
    }
    Ok(())
}
