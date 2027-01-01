//! Exercise real catalog entries with two instances per transform, through
//! Studio's connection, inspection, run and project reopening paths.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use textflow_core::{
    engine::{Action::*, Config, Session},
    model::rows,
    result_key,
    views::{TableTransform as Step, column_picker, input_columns},
    workflow::{ConnectionRoute, ParameterState, parameter_state, parameter_tier},
};

fn settings(step: Step) -> Value {
    use Step::*;
    match step {
        SelectColumns => json!({"columns":"id,tf=count"}),
        ConvertColumn => json!({"field":"tf","data_type":"number"}),
        FillMissing => json!({"field":"tf","missing_mode":"mean"}),
        FilterRows => json!({"field":"tf","operator":"gt","values_text":"1"}),
        SortRows => json!({"field":"tf","limit":1}),
        UniqueRows => json!({"keys":"id"}),
        DeriveColumn => json!({"field":"tf","constant":"1"}),
        StandardizeValues => json!({"value_field":"tf","scale_method":"share"}),
        AggregateRows => json!({"group_by":"id"}),
        AppendRows => json!({"source_field":"source"}),
        PivotRows => json!({"pivot_field":"id","value_field":"tf","aggregation":"unique"}),
        UnpivotRows => json!({"columns":"tf"}),
        SelectKeys => json!({"field":"id","right_field":"id"}),
        TermSet => json!({"field":"id"}),
    }
}

#[test]
fn every_table_transform_binds_both_instances_in_the_opened_project() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(root.path().join("workspace"))?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let ws = session
        .execute(
            CreateProject,
            &json!({"name":"节点契约","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap();
    let mut g = ws.workflow().unwrap().clone();
    let sources = ["id,tf\na,2\nb,6", "tf,id\n6,b\n2,a\n10,d"].map(|text| {
        let id = g.add(ws.definition("table_input").unwrap(), Default::default());
        g.node_mut(&id).unwrap().config["table_text"] = text.into();
        id
    });
    let mut instances = vec![];
    for &step in Step::ALL {
        let spec = step.spec();
        let def = ws
            .definition(spec.kind)
            .context("missing table definition")?;
        assert_eq!(def.title, spec.title);
        assert_eq!(def.outputs.len(), 1);
        assert_eq!(def.outputs[0].port_id, spec.out);
        assert_eq!(def.outputs[0].port_type, "ViewRows");
        assert_eq!(def.outputs[0].extra["result_bundle_key"], spec.out);
        let ports = spec.inputs.ports();
        assert_eq!(
            def.inputs
                .iter()
                .map(|p| p.port_id.as_str())
                .collect::<Vec<_>>(),
            ports
        );
        assert!(def.inputs.iter().all(|p| p.port_type == "AnyTable"));
        for source in 0..2 {
            let id = g.add(def, Default::default());
            let config = &mut g.node_mut(&id).unwrap().config;
            for p in &def.params {
                assert_eq!(config[&p.param_id], p.default_value);
                if let Some(role) = column_picker(spec.kind, &p.param_id) {
                    assert!(role.slot < ports.len());
                }
            }
            for (key, value) in settings(step).as_object().unwrap() {
                assert!(def.parameter(key).is_some(), "{}/{key}", spec.kind);
                config[key] = value.clone();
            }
            // Physical edge order must not change the input slots.
            for (slot, &port) in ports.iter().enumerate().rev() {
                let selected = (source + slot) % 2;
                let producer = g.node(&sources[selected]).unwrap();
                let consumer = g.node(&id).unwrap();
                assert_eq!(
                    g.connection_route(
                        &ws,
                        producer,
                        &producer.outputs[0],
                        consumer,
                        &consumer.inputs[slot]
                    )?,
                    ConnectionRoute::Direct
                );
                g.connect(
                    &sources[selected],
                    "source_rows",
                    &id,
                    port,
                    &ws.port_compatibility,
                )?;
                let expected = if selected == 0 {
                    ["id", "tf"]
                } else {
                    ["tf", "id"]
                };
                assert_eq!(input_columns(&g, &id, slot, |_| vec![]), expected);
            }
            instances.push((id, step, source));
        }
    }
    let inspected = ws.inspect_workflow(&g).unwrap();
    let mut keys = BTreeSet::new();
    let mut outputs = vec![];
    for (id, step, source) in &instances {
        let def = step.spec();
        let binding = &inspected.bindings.nodes[id];
        let key = &binding.outputs[0].key;
        assert!(keys.insert(key.clone()));
        assert!(binding.notices.is_empty(), "{id} {:?}", binding.notices);
        assert_eq!(binding.outputs[0].port, def.out);
        let config = &g.node(id).unwrap().config;
        for p in &binding.parameters {
            let state = parameter_state(def.kind, &p.key, |k| config[k].as_str().unwrap_or(""));
            assert_eq!(
                p.active,
                state == ParameterState::Shown,
                "{}: {}",
                def.kind,
                p.key
            );
            assert_eq!(p.level, parameter_tier(def.kind, &p.key).label());
        }
        assert_eq!(
            binding.parameters.len(),
            ws.definition(def.kind).unwrap().params.len()
        );
        let inputs = def
            .inputs
            .ports()
            .iter()
            .enumerate()
            .map(|(i, port)| {
                let expected = &sources[(i + source) % 2];
                let slot = binding.inputs.iter().find(|b| b.port == **port).unwrap();
                assert_eq!(slot.source.as_ref(), Some(expected));
                assert_eq!(slot.key, inspected.bindings.nodes[expected].outputs[0].key);
                &slot.key
            })
            .collect::<Vec<_>>();
        outputs.push((id, key, inputs));
    }
    for step in Step::ALL {
        for ordinal in [1, 2] {
            assert!(keys.contains(&result_key(step.spec().out, ordinal)));
        }
    }
    let mut bad = g.clone();
    bad.node_mut(&instances[0].0).unwrap().outputs[0].port_id = "unknown".into();
    assert!(ws.inspect_workflow(&bad).is_err());
    let mut bad = g.clone();
    let pair = &instances
        .iter()
        .find(|(_, step, _)| *step == Step::SelectKeys)
        .unwrap()
        .0;
    bad.edges
        .retain(|e| e.to_node != *pair || e.to_port != "right_table_in");
    assert!(ws.inspect_workflow(&bad).is_err());

    session.execute(SaveProject, &project.workflow_patch(&g), |_| {})?;
    let request = json!({"project_id":project.id,"execution_mode":"rust","run_mode":"incremental"});
    session.execute(RunWorkflow, &request, |_| {})?;
    let reopened = session
        .execute(OpenProject, &json!({"project_id":project.id}), |_| {})?
        .workspace
        .unwrap();
    let result = reopened.current_project.as_ref().unwrap();
    let run = result.latest().unwrap();
    assert_eq!(run["status"], "completed", "{:?}", run["node_runs"]);
    for (id, key, inputs) in outputs {
        let a = rows(&run["artifacts"])
            .iter()
            .find(|a| a["result_key"] == *key)
            .context("missing archived result")?;
        assert_eq!(a["node_id"], *id);
        assert_eq!(a["has_origins"], true, "{key}");
        assert!(result.result_counts[key] > 0, "{key}");
        let details = &run["execution_plan"]["operations"][format!("@{id}")]["details"];
        assert_eq!(details["input_tables"], json!(inputs), "{key}");
        assert_eq!(details["result_key"], *key);
        assert_eq!(
            reopened.workflow().unwrap().node(id).unwrap().config,
            g.node(id).unwrap().config
        );
    }
    Ok(())
}

#[test]
fn picker_roles_distinguish_keys_grouping_and_new_output_names() {
    assert_eq!(column_picker("select_keys", "right_field").unwrap().slot, 1);
    assert_eq!(column_picker("select_keys", "field").unwrap().slot, 0);
    for kind in ["aggregate_rows", "pivot_rows", "standardize_values"] {
        let field = column_picker(kind, "group_by").unwrap();
        assert!(field.multiple && !field.show_empty_list);
        assert_eq!(field.slot, 0);
    }
    assert!(
        column_picker("derive_column", "other_field")
            .unwrap()
            .blank
            .is_some()
    );
    assert_eq!(column_picker("unpivot_rows", "value_field"), None);
    assert_eq!(column_picker("standardize_values", "new_field"), None);
    assert_eq!(column_picker("wasm_unknown", "field"), None);
}

#[test]
fn inactive_table_parameters_do_not_drive_the_kernel() -> Result<()> {
    use textflow_compute::frame::{Frame, transform};
    use textflow_core::workflow::Tier;
    let input = Frame::from_rows(vec![json!({"id":"a","tf":2}), json!({"id":"b","tf":6})])?;
    for (step, key, cfg, ignored, trigger) in [
        (
            Step::FillMissing,
            "replacement",
            json!({"field":"tf","missing_mode":"flag","new_field":"missing","data_type":"number"}),
            json!("not a number"),
            "missing_mode",
        ),
        (
            Step::FilterRows,
            "values_text",
            json!({"field":"tf","operator":"present"}),
            json!("99"),
            "operator",
        ),
        (
            Step::DeriveColumn,
            "other_field",
            json!({"field":"id","calculation":"length","new_field":"n"}),
            json!("absent"),
            "calculation",
        ),
        (
            Step::DeriveColumn,
            "constant",
            json!({"field":"tf","calculation":"add","other_field":"tf","new_field":"n"}),
            json!("not a number"),
            "other_field",
        ),
        (
            Step::AggregateRows,
            "value_field",
            json!({"aggregation":"count","new_field":"n"}),
            json!("absent"),
            "aggregation",
        ),
        (
            Step::PivotRows,
            "value_field",
            json!({"aggregation":"count","pivot_field":"id"}),
            json!("absent"),
            "aggregation",
        ),
    ] {
        let kind = step.spec().kind;
        let state = parameter_state(kind, key, |k| cfg[k].as_str().unwrap_or(""));
        match state {
            ParameterState::Requires(k, _) | ParameterState::NeedsInput(k, _) => {
                assert_eq!(k, trigger)
            }
            _ => panic!("{kind}.{key} should explain the dormant input"),
        }
        let run = |c: &Value| transform(kind, c, &input, None, &Default::default());
        let baseline = run(&cfg)?;
        let mut old = cfg;
        old[key] = ignored;
        let actual = run(&old)?;
        assert_eq!(actual.rows, baseline.rows, "{kind}");
        assert_eq!(actual.origins, baseline.origins, "{kind}");
    }
    for (kind, key) in [
        ("sort_rows", "keep_ties"),
        ("derive_column", "invalid"),
        ("convert_column", "invalid"),
    ] {
        assert_eq!(parameter_tier(kind, key), Tier::Advanced);
    }
    Ok(())
}

// --- TF-005: audited declarations, tiers, inactive conditions and outputs ---

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DefaultCondition {
    Shown,
    Requires(&'static str, &'static str),
}

type ExpectedParameter = (
    &'static str,
    Value,
    textflow_core::workflow::Tier,
    DefaultCondition,
);

fn expected_table_declarations() -> Vec<(Step, Vec<ExpectedParameter>)> {
    use DefaultCondition::{Requires, Shown};
    use Step::*;
    use serde_json::json;
    use textflow_core::workflow::Tier::{Advanced, Basic};
    vec![
        (SelectColumns, vec![("columns", json!(""), Basic, Shown)]),
        (
            ConvertColumn,
            vec![
                ("field", json!(""), Basic, Shown),
                ("data_type", json!("number"), Basic, Shown),
                ("new_field", json!(""), Basic, Shown),
                ("invalid", json!("error"), Advanced, Shown),
            ],
        ),
        (
            FillMissing,
            vec![
                ("field", json!(""), Basic, Shown),
                ("missing_mode", json!("flag"), Basic, Shown),
                ("new_field", json!("缺失"), Basic, Shown),
                (
                    "replacement",
                    json!("0"),
                    Basic,
                    Requires("missing_mode", "fill"),
                ),
                (
                    "data_type",
                    json!("number"),
                    Basic,
                    Requires("missing_mode", "fill"),
                ),
            ],
        ),
        (
            FilterRows,
            vec![
                ("field", json!(""), Basic, Shown),
                ("operator", json!("eq"), Basic, Shown),
                ("values_text", json!(""), Basic, Shown),
            ],
        ),
        (
            SortRows,
            vec![
                ("field", json!(""), Basic, Shown),
                ("direction", json!("desc"), Basic, Shown),
                ("order_type", json!("numeric"), Basic, Shown),
                ("limit", json!(0), Basic, Shown),
                ("keep_ties", json!(true), Advanced, Shown),
            ],
        ),
        (
            UniqueRows,
            vec![
                ("keys", json!(""), Basic, Shown),
                ("keep", json!("first"), Basic, Shown),
            ],
        ),
        (
            DeriveColumn,
            vec![
                ("field", json!(""), Basic, Shown),
                ("calculation", json!("add"), Basic, Shown),
                ("other_field", json!(""), Basic, Shown),
                ("constant", json!(""), Basic, Shown),
                (
                    "concat_separator",
                    json!(""),
                    Basic,
                    Requires("calculation", "concat"),
                ),
                ("new_field", json!("计算值"), Basic, Shown),
                ("invalid", json!("error"), Advanced, Shown),
            ],
        ),
        (
            StandardizeValues,
            vec![
                ("value_field", json!(""), Basic, Shown),
                ("group_by", json!(""), Basic, Shown),
                ("scale_method", json!("ask"), Basic, Shown),
                ("scale_missing", json!("error"), Basic, Shown),
                ("new_field", json!("scaled"), Basic, Shown),
            ],
        ),
        (
            AggregateRows,
            vec![
                ("group_by", json!(""), Basic, Shown),
                (
                    "value_field",
                    json!(""),
                    Basic,
                    Requires("aggregation", "sum"),
                ),
                ("aggregation", json!("count"), Basic, Shown),
                ("new_field", json!("汇总值"), Basic, Shown),
            ],
        ),
        (
            AppendRows,
            vec![
                ("align", json!("strict"), Basic, Shown),
                ("source_field", json!(""), Basic, Shown),
            ],
        ),
        (
            PivotRows,
            vec![
                ("group_by", json!(""), Basic, Shown),
                ("pivot_field", json!(""), Basic, Shown),
                (
                    "value_field",
                    json!(""),
                    Basic,
                    Requires("aggregation", "sum"),
                ),
                ("aggregation", json!("count"), Basic, Shown),
            ],
        ),
        (
            UnpivotRows,
            vec![
                ("columns", json!(""), Basic, Shown),
                ("name_field", json!("指标"), Basic, Shown),
                ("value_field", json!("数值"), Basic, Shown),
                ("drop_missing", json!(false), Basic, Shown),
            ],
        ),
        (
            SelectKeys,
            vec![
                ("field", json!(""), Basic, Shown),
                ("right_field", json!(""), Basic, Shown),
                ("membership", json!("include"), Basic, Shown),
            ],
        ),
        (
            TermSet,
            vec![
                ("field", json!(""), Basic, Shown),
                ("case_sensitive", json!(true), Basic, Shown),
            ],
        ),
    ]
}

#[test]
fn audited_table_declarations_match_catalog_defaults_tiers_conditions_and_outputs() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(root.path().join("workspace"))?);
    session.execute(LoadWorkspace, &serde_json::json!({}), |_| {})?;
    let ws = session
        .execute(
            CreateProject,
            &serde_json::json!({"name":"声明核对","empty":true}),
            |_| {},
        )?
        .workspace
        .context("missing workspace")?;
    let expected = expected_table_declarations();
    assert_eq!(expected.len(), Step::ALL.len());
    for (step, fields) in expected {
        let spec = step.spec();
        let def = ws.definition(spec.kind).context("missing definition")?;
        assert_eq!(def.title, spec.title, "{}", spec.kind);
        assert_eq!(def.outputs.len(), 1, "{}", spec.kind);
        assert_eq!(def.outputs[0].port_id, spec.out, "{}", spec.kind);
        assert_eq!(def.outputs[0].port_type, "ViewRows", "{}", spec.kind);
        assert_eq!(
            def.outputs[0].extra["result_bundle_key"], spec.out,
            "{}",
            spec.kind
        );
        let ports: Vec<&str> = def.inputs.iter().map(|p| p.port_id.as_str()).collect();
        assert_eq!(ports, spec.inputs.ports(), "{}", spec.kind);
        assert!(def.inputs.iter().all(|p| p.port_type == "AnyTable"));
        assert_eq!(def.params.len(), fields.len(), "{}", spec.kind);
        let expected_config: serde_json::Map<String, serde_json::Value> = fields
            .iter()
            .map(|(key, default, _, _)| ((*key).to_owned(), default.clone()))
            .collect();
        assert_eq!(
            def.initial_config(&ws.corpus),
            serde_json::Value::Object(expected_config),
            "{}: empty-corpus insert config differs from catalog defaults",
            spec.kind
        );
        for (param, (key, default, tier, condition)) in def.params.iter().zip(fields) {
            assert_eq!(param.param_id, key, "{}", spec.kind);
            assert_eq!(param.default_value, default, "{}: {key}", spec.kind);
            assert_eq!(
                parameter_tier(&def.kind, &param.param_id),
                tier,
                "{}: {key}",
                spec.kind
            );
            let get = |name: &str| -> &str {
                def.params
                    .iter()
                    .find(|p| p.param_id == name)
                    .map_or("", |p| match &p.default_value {
                        serde_json::Value::String(s) => s.as_str(),
                        serde_json::Value::Bool(true) => "true",
                        serde_json::Value::Bool(false) => "false",
                        _ => "",
                    })
            };
            let state = parameter_state(&def.kind, &param.param_id, get);
            match condition {
                DefaultCondition::Shown => {
                    assert_eq!(state, ParameterState::Shown, "{}: {key}", spec.kind)
                }
                DefaultCondition::Requires(trigger, value) => assert_eq!(
                    state,
                    ParameterState::Requires(trigger, value),
                    "{}: {key}",
                    spec.kind
                ),
            }
        }
    }
    Ok(())
}

type AuditState = (
    &'static str,
    &'static str,
    Value,
    Vec<(&'static str, Value)>,
);

fn table_audit_states() -> Vec<AuditState> {
    use serde_json::json;
    vec![
        (
            "fill_flag",
            "fill_missing",
            json!({"field":"text","missing_mode":"flag","new_field":"missing","replacement":"0","data_type":"text"}),
            vec![
                ("replacement", json!("99")),
                ("data_type", json!("boolean")),
            ],
        ),
        (
            "fill_fill",
            "fill_missing",
            json!({"field":"text","missing_mode":"fill","replacement":"空白","data_type":"text","new_field":"ignored"}),
            vec![("new_field", json!("other"))],
        ),
        (
            "fill_mean",
            "fill_missing",
            json!({"field":"tf","missing_mode":"mean","new_field":"缺失","replacement":"0","data_type":"number"}),
            vec![
                ("new_field", json!("other")),
                ("replacement", json!("not a number")),
                ("data_type", json!("boolean")),
            ],
        ),
        (
            "fill_drop",
            "fill_missing",
            json!({"field":"text","missing_mode":"drop","new_field":"缺失","replacement":"0","data_type":"number"}),
            vec![
                ("new_field", json!("other")),
                ("replacement", json!("not a number")),
                ("data_type", json!("boolean")),
            ],
        ),
        (
            "fill_median",
            "fill_missing",
            json!({"field":"tf","missing_mode":"median","new_field":"缺失","replacement":"0","data_type":"number"}),
            vec![
                ("new_field", json!("other")),
                ("replacement", json!("not a number")),
                ("data_type", json!("boolean")),
            ],
        ),
        (
            "filter_missing",
            "filter_rows",
            json!({"field":"text","operator":"missing","values_text":""}),
            vec![("values_text", json!("99,alpha"))],
        ),
        (
            "filter_present",
            "filter_rows",
            json!({"field":"text","operator":"present","values_text":""}),
            vec![("values_text", json!("absent"))],
        ),
        (
            "derive_length",
            "derive_column",
            json!({"field":"text","calculation":"length","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![
                ("other_field", json!("bad")),
                ("constant", json!("not a number")),
                (
                    "concat_separator",
                    json!("0123456789012345678901234567890123456789"),
                ),
            ],
        ),
        (
            "derive_ln",
            "derive_column",
            json!({"field":"tf","calculation":"ln","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![
                ("other_field", json!("bad")),
                ("constant", json!("not a number")),
                (
                    "concat_separator",
                    json!("0123456789012345678901234567890123456789"),
                ),
            ],
        ),
        (
            "derive_trim",
            "derive_column",
            json!({"field":"text","calculation":"trim","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![
                ("other_field", json!("bad")),
                ("constant", json!("not a number")),
                (
                    "concat_separator",
                    json!("0123456789012345678901234567890123456789"),
                ),
            ],
        ),
        (
            "derive_lowercase",
            "derive_column",
            json!({"field":"text","calculation":"lowercase","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![
                ("other_field", json!("bad")),
                ("constant", json!("not a number")),
                (
                    "concat_separator",
                    json!("0123456789012345678901234567890123456789"),
                ),
            ],
        ),
        (
            "derive_add_other",
            "derive_column",
            json!({"field":"tf","calculation":"add","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![
                ("constant", json!("not a number")),
                (
                    "concat_separator",
                    json!("0123456789012345678901234567890123456789"),
                ),
            ],
        ),
        (
            "derive_concat_other",
            "derive_column",
            json!({"field":"text","calculation":"concat","other_field":"id","constant":"X","concat_separator":"-","new_field":"n","invalid":"error"}),
            vec![("constant", json!("Y"))],
        ),
        (
            "aggregate_count",
            "aggregate_rows",
            json!({"group_by":"id","value_field":"tf","aggregation":"count","new_field":"汇总值"}),
            vec![("value_field", json!("absent"))],
        ),
        (
            "pivot_count",
            "pivot_rows",
            json!({"group_by":"id","pivot_field":"tf","value_field":"tf","aggregation":"count"}),
            vec![("value_field", json!("absent"))],
        ),
    ]
}

fn table_audit_input() -> Result<textflow_compute::frame::Frame> {
    use serde_json::json;
    textflow_compute::frame::Frame::from_rows(vec![
        json!({"id":"a","tf":2,"text":"alpha","lo":1}),
        json!({"id":"b","tf":6,"text":"beta","lo":3}),
        json!({"id":"c","tf":4,"text":"","lo":4}),
        json!({"id":"d","tf":2,"text":"gamma","lo":5}),
    ])
}

#[test]
fn every_inactive_table_parameter_is_inert_in_the_kernel_including_empty_input() -> Result<()> {
    use std::collections::BTreeSet;
    use textflow_compute::frame::{Frame, transform};
    let input = table_audit_input()?;
    let empty = Frame::new(input.columns.clone(), vec![])?;
    for (name, kind, base, variants) in table_audit_states() {
        let state = |cfg: &serde_json::Value, key: &str| {
            parameter_state(kind, key, |k| {
                cfg.get(k).and_then(serde_json::Value::as_str).unwrap_or("")
            })
        };
        let mut inactive = BTreeSet::new();
        for key in base.as_object().context("state config")?.keys() {
            if !matches!(state(&base, key), ParameterState::Shown) {
                inactive.insert(key.clone());
            }
        }
        let expected: BTreeSet<String> = variants.iter().map(|(key, _)| key.to_string()).collect();
        assert_eq!(inactive, expected, "{name} inactive keys");
        let run = |cfg: &serde_json::Value, frame: &Frame| {
            transform(kind, cfg, frame, None, &Default::default())
        };
        let baseline = serde_json::to_value(run(&base, &input)?)?;
        let empty_baseline = match run(&base, &empty) {
            Ok(frame) => Some(serde_json::to_value(&frame)?),
            Err(_) => None,
        };
        for (key, alt) in &variants {
            assert_ne!(base.get(*key), Some(alt), "{name}/{key} alternate");
            let mut cfg = base.clone();
            cfg[*key] = alt.clone();
            assert!(
                matches!(
                    state(&cfg, key),
                    ParameterState::Requires(..) | ParameterState::NeedsInput(..)
                ),
                "{name}/{key} should stay inactive: {:?}",
                state(&cfg, key)
            );
            let actual = serde_json::to_value(run(&cfg, &input)?)?;
            assert_eq!(
                actual, baseline,
                "{name}/{key} changed rows, origins or audit"
            );
            if let Some(expected_empty) = &empty_baseline {
                let actual_empty = serde_json::to_value(run(&cfg, &empty)?)?;
                assert_eq!(
                    &actual_empty, expected_empty,
                    "{name}/{key} changed empty-table output"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn active_table_parameters_stay_shown_and_still_change_results() -> Result<()> {
    use serde_json::{Value, json};
    use textflow_compute::frame::transform;
    let input = table_audit_input()?;
    let cases: Vec<(&str, &str, Value, &str, Value)> = vec![
        (
            "fill_new_field",
            "fill_missing",
            json!({"field":"text","missing_mode":"flag","new_field":"missing","replacement":"0","data_type":"text"}),
            "new_field",
            json!("有缺"),
        ),
        (
            "fill_replacement",
            "fill_missing",
            json!({"field":"text","missing_mode":"fill","replacement":"空白","data_type":"text","new_field":"缺失"}),
            "replacement",
            json!("未填"),
        ),
        (
            "fill_data_type",
            "fill_missing",
            json!({"field":"text","missing_mode":"fill","replacement":"1","data_type":"text","new_field":"缺失"}),
            "data_type",
            json!("number"),
        ),
        (
            "filter_values",
            "filter_rows",
            json!({"field":"id","operator":"eq","values_text":"a"}),
            "values_text",
            json!("b"),
        ),
        (
            "derive_separator",
            "derive_column",
            json!({"field":"text","calculation":"concat","other_field":"id","constant":"X","concat_separator":"-","new_field":"n","invalid":"error"}),
            "concat_separator",
            json!("_"),
        ),
        (
            "derive_other_field",
            "derive_column",
            json!({"field":"tf","calculation":"add","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            "other_field",
            json!("tf"),
        ),
        (
            "aggregate_value",
            "aggregate_rows",
            json!({"group_by":"id","value_field":"tf","aggregation":"sum","new_field":"汇总值"}),
            "value_field",
            json!("lo"),
        ),
        (
            "pivot_value",
            "pivot_rows",
            json!({"group_by":"id","pivot_field":"tf","value_field":"tf","aggregation":"sum"}),
            "value_field",
            json!("lo"),
        ),
    ];
    for (name, kind, base, key, alt) in cases {
        let state = |cfg: &Value| {
            parameter_state(kind, key, |k| {
                cfg.get(k).and_then(Value::as_str).unwrap_or("")
            })
        };
        assert_eq!(
            state(&base),
            ParameterState::Shown,
            "{name}/{key} inactive before"
        );
        let before = transform(kind, &base, &input, None, &Default::default())?;
        let mut changed = base;
        changed[key] = alt;
        assert_eq!(
            state(&changed),
            ParameterState::Shown,
            "{name}/{key} inactive after"
        );
        let after = transform(kind, &changed, &input, None, &Default::default())?;
        assert_ne!(
            serde_json::to_value(&after)?,
            serde_json::to_value(&before)?,
            "{name}/{key} active change did not affect the result"
        );
    }
    Ok(())
}

#[test]
fn inactive_table_parameters_keep_workflow_plan_bindings_and_archived_results() -> Result<()> {
    use serde_json::json;
    use std::collections::{BTreeMap, HashMap};
    let root = tempfile::tempdir()?;
    let mut session = Session::new(Config::for_workspace(root.path().join("workspace"))?);
    session.execute(LoadWorkspace, &json!({}), |_| {})?;
    let mut ws = session
        .execute(
            CreateProject,
            &json!({"name":"参数生效","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let project = ws.current_project.as_ref().unwrap().id.clone();
    let kinds = [
        "fill_missing",
        "filter_rows",
        "derive_column",
        "aggregate_rows",
        "pivot_rows",
    ];
    let defaults: HashMap<&str, serde_json::Value> = [
        (
            "fill_missing",
            json!({"field":"text","missing_mode":"flag","new_field":"missing","replacement":"0","data_type":"text"}),
        ),
        (
            "filter_rows",
            json!({"field":"id","operator":"eq","values_text":"a"}),
        ),
        (
            "derive_column",
            json!({"field":"text","calculation":"length","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
        ),
        (
            "aggregate_rows",
            json!({"group_by":"id","value_field":"tf","aggregation":"count","new_field":"汇总值"}),
        ),
        (
            "pivot_rows",
            json!({"group_by":"id","pivot_field":"tf","value_field":"tf","aggregation":"count"}),
        ),
    ]
    .into_iter()
    .collect();
    let mut graph = ws.workflow().unwrap().clone();
    let source = graph.add(ws.definition("table_input").unwrap(), Default::default());
    graph.node_mut(&source).unwrap().config["table_text"] =
        "id,tf,text,lo\na,2,alpha,1\nb,6,beta,3\nc,4,,4\nd,2,gamma,5".into();
    let mut nodes = HashMap::new();
    for kind in kinds {
        let id = graph.add(ws.definition(kind).unwrap(), Default::default());
        graph.node_mut(&id).unwrap().config = defaults[kind].clone();
        graph.connect(
            &source,
            "source_rows",
            &id,
            "table_in",
            &ws.port_compatibility,
        )?;
        nodes.insert(kind, id);
    }
    ws.inspect_workflow(&graph)
        .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let project_snapshot = ws.current_project.as_ref().unwrap();
    session.execute(
        SaveProject,
        &project_snapshot.workflow_patch(&graph),
        |_| {},
    )?;
    let request = json!({"project_id":project,"run_mode":"full","execution_mode":"rust"});
    ws = session
        .execute(RunWorkflow, &request, |_| {})?
        .workspace
        .unwrap();

    // Compare every public field of the inspected plan, including raw
    // serialized bindings, without stripping individual differences.
    fn plan_bytes(i: &textflow_core::Inspection) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            &i.bindings,
            i.table_only,
            &i.models,
            &i.independent,
            &i.levels,
            &i.outputs,
            &i.fused,
            &i.analysis_passes,
            &i.route_names,
            &i.pass_routes,
            &i.skipped,
        ))?)
    }
    let all_states = table_audit_states();
    let mut checks = 0usize;
    for (name, kind, base, variants) in &all_states {
        let id = nodes[*kind].clone();
        let result_key = Step::ALL
            .iter()
            .find(|step| step.spec().kind == *kind)
            .context("unknown step")?
            .spec()
            .out;
        // Reset every node to a valid baseline config before selecting this state.
        let reset_and_set = |graph: &mut textflow_core::workflow::Workflow,
                             config: &serde_json::Value| {
            for (other, other_id) in &nodes {
                graph.node_mut(other_id).unwrap().config = defaults[other].clone();
            }
            graph.node_mut(&id).unwrap().config = config.clone();
        };
        let mut graph = ws.workflow().unwrap().clone();
        reset_and_set(&mut graph, base);
        let before_inspect = ws
            .inspect_workflow(&graph)
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        let baseline_plan = plan_bytes(&before_inspect)?;
        let before_binding = &before_inspect.bindings.nodes[&id];
        assert!(before_binding.notices.is_empty(), "{name}");
        let before_active: BTreeMap<String, bool> = before_binding
            .parameters
            .iter()
            .map(|p| (p.key.clone(), p.active))
            .collect();
        let before_outputs = serde_json::to_value(&before_binding.outputs)?;
        let before_inputs = serde_json::to_value(&before_binding.inputs)?;
        let snapshot = ws.current_project.as_ref().unwrap();
        session.execute(SaveProject, &snapshot.workflow_patch(&graph), |_| {})?;
        ws = session
            .execute(RunWorkflow, &request, |_| {})?
            .workspace
            .unwrap();
        assert_eq!(
            ws.current_project.as_ref().unwrap().latest().unwrap()["status"],
            "completed",
            "{name} baseline run"
        );
        let baseline_value = session.call(
            LoadResult,
            &json!({"project_id":project,"key":result_key}),
            |_| {},
        )?;
        let baseline_rows = serde_json::to_vec(&baseline_value["rows"])?;
        let checkpoint = |ws: &textflow_core::model::Workspace| -> Result<String> {
            Ok(ws.current_project.as_ref().unwrap().latest().unwrap()["execution_plan"]["operations"]
                [format!("@{id}")]["details"]["checkpoint_key"].as_str().context("missing checkpoint")?.to_owned())
        };
        let baseline_key = checkpoint(&ws)?;

        for (key, alt) in variants {
            checks += 1;
            let mut graph = ws.workflow().unwrap().clone();
            reset_and_set(&mut graph, base);
            graph.node_mut(&id).unwrap().config[*key] = alt.clone();
            let cfg = graph.node(&id).unwrap().config.clone();
            let inspect = ws
                .inspect_workflow(&graph)
                .map_err(|e| anyhow::anyhow!("{}", e.message))?;
            assert!(
                baseline_plan == plan_bytes(&inspect)?,
                "{name}/{key} changed serialized execution plan"
            );
            let binding = &inspect.bindings.nodes[&id];
            assert!(binding.notices.is_empty(), "{name}/{key}");
            for p in &binding.parameters {
                let state = parameter_state(kind, &p.key, |k| {
                    cfg.get(k).and_then(serde_json::Value::as_str).unwrap_or("")
                });
                assert_eq!(
                    p.active,
                    state == ParameterState::Shown,
                    "{name}/{key}: {} plan active disagrees with rule {:?}",
                    p.key,
                    state
                );
            }
            let target = binding
                .parameters
                .iter()
                .find(|p| p.key == *key)
                .context("missing mutated parameter")?;
            assert!(!target.active, "{name}/{key} still active in plan");
            assert!(!target.condition.is_empty(), "{name}/{key} lacks condition");
            assert_eq!(target.value, "不参与", "{name}/{key} plan value");
            assert_eq!(target.source, "未启用", "{name}/{key} plan source");
            let after_active: BTreeMap<String, bool> = binding
                .parameters
                .iter()
                .map(|p| (p.key.clone(), p.active))
                .collect();
            assert_eq!(
                after_active, before_active,
                "{name}/{key} plan active flags changed"
            );
            assert_eq!(
                serde_json::to_value(&binding.outputs)?,
                before_outputs,
                "{name}/{key} outputs changed"
            );
            assert_eq!(
                serde_json::to_value(&binding.inputs)?,
                before_inputs,
                "{name}/{key} inputs changed"
            );
            let snapshot = ws.current_project.as_ref().unwrap();
            session.execute(SaveProject, &snapshot.workflow_patch(&graph), |_| {})?;
            ws = session
                .execute(RunWorkflow, &request, |_| {})?
                .workspace
                .unwrap();
            assert_eq!(
                ws.current_project.as_ref().unwrap().latest().unwrap()["status"],
                "completed",
                "{name}/{key} run"
            );
            let actual_value = session.call(
                LoadResult,
                &json!({"project_id":project,"key":result_key}),
                |_| {},
            )?;
            assert_eq!(
                checkpoint(&ws)?,
                baseline_key,
                "{name}/{key} changed cache identity"
            );
            assert_eq!(&ws.workflow().unwrap().node(&id).unwrap().config[*key], alt);
            let actual_rows = serde_json::to_vec(&actual_value["rows"])?;
            assert_eq!(
                actual_rows, baseline_rows,
                "{name}/{key} changed workflow result table"
            );
        }
    }
    assert_eq!(checks, 31);
    let reopened = session
        .execute(OpenProject, &json!({"project_id":project}), |_| {})?
        .workspace
        .context("reopen failed")?;
    let latest = reopened
        .current_project
        .as_ref()
        .unwrap()
        .latest()
        .context("missing latest run")?;
    assert_eq!(latest["status"], "completed");
    assert_eq!(
        reopened
            .current_project
            .as_ref()
            .unwrap()
            .workflow()
            .unwrap()
            .nodes
            .len(),
        nodes.len() + 1
    );
    Ok(())
}
