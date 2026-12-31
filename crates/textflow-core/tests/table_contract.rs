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
