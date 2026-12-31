use super::*;
use textflow_core::workflow::Target;

#[test]
fn ntrs_standardize_before_display_and_trace_denominators() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let draft = c.ws.workflow().unwrap();
    let year = draft
        .nodes
        .iter()
        .find(|n| n.node_type == "term_year_analysis")
        .unwrap();
    let year_id = year.node_id.clone();
    c.g = draft.for_targets(&[Target::new(year, "term_year_table")])?;
    let scale=c.node("standardize_values",json!({"group_by":"term","value_field":"tf_in_year","scale_method":"population","new_field":"z"}));
    let selected=c.node("sort_rows",json!({"field":"tf_in_year","direction":"desc","order_type":"numeric","limit":15,"keep_ties":false}));
    let heat=c.node("heatmap_chart",json!({"view_title":"高频词年 · 在本词有记录的年份中比较","measure_field":"z","plot_mode":"standardized","heat_limit":6.0,"plot_missing":"hatch"}));
    let svg = c.node("save_svg", json!({}));
    c.edge(&year_id, "term_year_table", &scale, "table_in")?;
    c.wire(&scale, &selected)?;
    c.wire(&selected, &heat)?;
    c.edge(&heat, "heatmap_plot", &svg, "render_in")?;
    c.run()?;
    assert_eq!(
        c.last()["status"],
        "completed",
        "{:?}",
        c.last()["node_runs"]
    );
    let first = c.last()["run_id"].clone();
    let id = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "standardized_rows")
        .unwrap()["artifact_id"]
        .clone();
    let coded = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["result_key"] == "heatmap_plot")
        .unwrap();
    assert_eq!(coded["metric_codes"]["y"], "population_score");
    assert_eq!(coded["metric_codes"]["weight"], "scale_count");
    let promoted = Workflow::default().branch_from_artifact(
        &c.ws,
        id.as_str().unwrap(),
        None,
        "heatmap_chart",
        Default::default(),
    )?;
    let chart = promoted.draft.node(&promoted.output).unwrap();
    assert_eq!(chart.config["measure_field"], "z");
    assert_eq!(chart.config["plot_mode"], "standardized");
    assert!(promoted.guidance.contains("有效行数"));
    let orig = c.stored("term_year_table")?;
    let normalized = c.stored("standardized_rows")?;
    assert_eq!(orig.len(), 1091);
    assert_eq!(orig.len(), normalized.len());
    let mut undefined = 0;
    for (r, u) in orig.iter().zip(&normalized) {
        assert_eq!(r["year"], u["year"]);
        assert_eq!(r["term"], u["term"]);
        let values: Vec<_> = orig
            .iter()
            .filter(|a| a["term"] == r["term"])
            .map(|r| r["tf_in_year"].as_f64().unwrap())
            .collect();
        let n = values.len() as f64;
        let mean = values.iter().sum::<f64>() / n;
        let std = (values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt();
        assert_eq!(u["z_n"], values.len());
        if std == 0. {
            assert!(u["z"].is_null());
            assert_eq!(u["z_status"], "组内为常量");
            undefined += 1;
        } else {
            let z = (r["tf_in_year"].as_f64().unwrap() - mean) / std;
            assert!((u["z"].as_f64().unwrap() - z).abs() < 1e-12);
        }
    }
    let shown = c.stored("heatmap_plot")?;
    assert_eq!(shown.len(), 15);
    let (index, d) = shown
        .iter()
        .enumerate()
        .find(|(_, d)| d["y"].as_f64().is_some_and(|x| x > 0.))
        .unwrap();
    let term = &d["series"];
    let group = normalized
        .iter()
        .filter(|u| u["term"] == *term)
        .collect::<Vec<_>>();
    let year = field(d, "label").parse::<i32>()?;
    let raw = group.iter().find(|u| u["year"] == year).unwrap();
    assert_eq!(d["y"], raw["z"]);
    assert_eq!(d["weight"], group.len() as f64);
    let path = &c.ws.active_summary().unwrap().path;
    let pr = c.ws.current_project.as_ref().unwrap();
    let svg = std::fs::read_to_string(path.join(pr.results["report_files"][0].as_str().unwrap()))?;
    assert!(svg.contains("总体标准分") && svg.contains("(n=25)") && svg.contains(">-6</text>"));
    let total = group
        .iter()
        .map(|r| r["tf_in_year"].as_u64().unwrap())
        .sum::<u64>();
    let count = group
        .iter()
        .map(|r| r["df_in_year"].as_u64().unwrap())
        .sum::<u64>();
    assert!(group.len() > shown.iter().filter(|r| r["series"] == *term).count());
    eprintln!(
        "NTRS {} undefined of {} rows, {} in {}: {} of {} occurrences in {} years, {} papers",
        undefined,
        orig.len(),
        term,
        d["label"],
        raw["tf_in_year"],
        total,
        group.len(),
        count
    );
    c.g.node_mut(&scale).unwrap().config["scale_method"] = "sample".into();
    c.run()?;
    assert_eq!(c.last()["execution_plan"]["analysis_reuse_source"], first);
    c.open()?;
    assert_eq!(c.stored("standardized_rows")?[0]["z_method"], "sample");
    let mut p =
        json!({"project_id":c.pid,"run_id":first,"result_key":"heatmap_plot","index":index});
    let evidence = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(evidence["occurrences"], raw["tf_in_year"]);
    assert_eq!(evidence["documents"], raw["df_in_year"]);
    assert!(
        rows(&evidence["steps"])
            .iter()
            .any(|r| r["artifact_id"] == id && r["scale_field"] == "z")
    );
    p["mode"] = "scale_scope".into();
    p["scope_id"] = id;
    let group_trace = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    assert_eq!(group_trace["occurrences"], total);
    assert_eq!(group_trace["documents"], count);
    assert!(
        rows(&group_trace["steps"])
            .iter()
            .any(|s| s["key"] == "term_year_table" && s["selected"] == group.len())
    );
    p["sha256"] = group_trace["sha256"].clone();
    c.session.execute(PinEvidence, &p, |_| {})?;
    p["scope_id"] = "missing".into();
    assert!(c.session.execute(TraceEvidence, &p, |_| {}).is_err());
    Ok(())
}
