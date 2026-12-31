use super::*;
use textflow_core::workflow::Target;

fn svg(c: &Case) -> Result<Vec<u8>> {
    let project = c.ws.current_project.as_ref().unwrap();
    let files = rows(&project.results["report_files"]);
    assert_eq!(files.len(), 1);
    Ok(std::fs::read(
        c.ws.active_summary()
            .unwrap()
            .path
            .join(files[0].as_str().unwrap()),
    )?)
}

#[test]
fn cloud_style_reuses_boxes_across_reopen_and_matches_forced_output() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let g = c.ws.workflow().unwrap();
    let freq = g
        .nodes
        .iter()
        .find(|n| n.node_type == "frequency_statistics")
        .unwrap();
    let id = freq.node_id.clone();
    c.g = g.for_targets(&[Target::new(freq, "frequency_table")])?;
    let map = c.node(
        "map_terms",
        json!({"term_field":"term","weight_field":"tf","combine":"sum"}),
    );
    let cloud = c.node("word_cloud", json!({"view_limit":110}));
    let original = c.g.node(&cloud).unwrap().config.clone();
    let out = c.node("save_svg", json!({}));
    c.wire(&id, &map)?;
    c.edge(&map, "weighted_terms", &cloud, "terms_in")?;
    c.edge(&cloud, "term_cloud", &out, "render_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
    assert_eq!(c.record(&cloud)["step_reuse"]["decision"], "computed");
    let first = c.last()["run_id"].clone();
    let initial_svg = svg(&c)?;
    let initial = c.stored("term_cloud")?;
    assert_eq!(initial.len(), 110);
    let layout = |data: &[Value]| {
        data.iter()
            .map(|r| {
                assert!(r["cloud_layout"].is_string());
                (
                    r["term"].clone(),
                    r["cloud_layout"].clone(),
                    r["layout_status"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let base = layout(&initial);
    c.open()?;
    let settings = &mut c.g.node_mut(&cloud).unwrap().config;
    settings["view_title"] = "论文中常见的词".into();
    settings["palette"] = "earth".into();
    settings["figure_width_mm"] = 90.into();
    let custom = settings.clone();
    c.run()?;
    let second = c.last()["run_id"].clone();
    assert_eq!(c.record(&cloud)["reuse_source"], first);
    assert_eq!(
        c.record(&cloud)["step_reuse"],
        json!({"input":true,"calculation":true,"style":false,"previous_run":first,"decision":"restyled"})
    );
    let repainted = c.stored("term_cloud")?;
    assert_eq!(base, layout(&repainted));
    let image = svg(&c)?;
    assert_ne!(initial_svg, image);
    assert!(std::str::from_utf8(&image)?.contains("论文中常见的词"));
    c.g.node_mut(&cloud).unwrap().config = original;
    c.run()?;
    assert_eq!(c.record(&cloud)["step_reuse"]["previous_run"], second);
    assert_eq!(c.record(&cloud)["reuse_source"], first);
    assert_eq!(initial_svg, svg(&c)?);
    c.g.node_mut(&cloud).unwrap().config = custom;
    c.run()?;
    c.ws = c
        .session
        .execute(
            RunWorkflow,
            &json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"full"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    assert_eq!(c.record(&cloud)["step_reuse"]["decision"], "full");
    assert_eq!(image, svg(&c)?);
    assert!(repainted == c.stored("term_cloud")?);
    c.run()?;
    assert_eq!(
        c.record(&cloud)["step_reuse"]["decision"],
        "complete_result"
    );
    assert_eq!(
        c.last()["execution_plan"]["operations"][format!("@{cloud}")]["details"]["checkpoint_decision"],
        "complete_result"
    );
    c.g.node_mut(&cloud).unwrap().config["cloud_seed"] = 37.into();
    c.run()?;
    let change = &c.record(&cloud)["step_reuse"];
    assert_eq!(change["input"], true);
    assert_eq!(change["calculation"], false);
    assert_eq!(change["style"], true);
    assert_eq!(change["decision"], "computed");
    assert!(layout(&c.stored("term_cloud")?) != base);
    c.g.node_mut(&map).unwrap().config["weight_field"] = "df".into();
    c.run()?;
    let change = &c.record(&cloud)["step_reuse"];
    assert_eq!(change["input"], false);
    assert_eq!(change["calculation"], true);
    assert_eq!(change["decision"], "computed");
    Ok(())
}

#[test]
fn ntrs_range_change_is_a_repaint_and_matches_a_fresh_calculation() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let draft = c.ws.workflow().unwrap();
    let year = draft
        .nodes
        .iter()
        .find(|n| n.node_type == "term_year_analysis")
        .unwrap();
    let id = year.node_id.clone();
    c.g = draft.for_targets(&[Target::new(year, "term_year_table")])?;
    let trend = c.node(
        "trend_chart",
        json!({"series_field":"term","series_focus":"laser","view_title":"laser 的年度出现次数"}),
    );
    let out = c.node("save_svg", json!({}));
    c.edge(&id, "term_year_table", &trend, "table_in")?;
    c.edge(&trend, "trend_plot", &out, "render_in")?;
    c.run()?;
    let before = svg(&c)?;
    let prior = c.stored("trend_plot")?;
    assert_eq!(prior.len(), 25);
    c.open()?;
    let settings = &mut c.g.node_mut(&trend).unwrap().config;
    settings["x_range"] = json!("1960..2010");
    settings["y_range"] = json!("0..20");
    c.run()?;
    assert_eq!(c.record(&trend)["step_reuse"]["decision"], "restyled");
    let changed = svg(&c)?;
    assert_ne!(before, changed);
    let html = std::str::from_utf8(&changed)?;
    assert!(html.contains(">1960</text>") && html.contains(">2010</text>"));
    let mut repaint = c.stored("trend_plot")?;
    for (a, b) in repaint.iter_mut().zip(&prior) {
        assert_ne!(a["view_spec"], b["view_spec"]);
        a["view_spec"] = b["view_spec"].clone();
        assert_eq!(a, b);
    }
    let chart = c.stored("trend_plot")?;
    c.ws = c
        .session
        .execute(
            RunWorkflow,
            &json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"full"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    assert_eq!(changed, svg(&c)?);
    assert_eq!(chart, c.stored("trend_plot")?);
    Ok(())
}
