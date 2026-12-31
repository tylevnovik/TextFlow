use super::*;
use textflow_core::workflow::{RECIPES, Target};

#[test]
fn ntrs_timeline_keeps_one_model_tracks_the_denominator_and_skips_empty_years() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let draft = c.ws.workflow().unwrap();
    let source = draft.timeline_source("")?.unwrap();
    let recipe = RECIPES.iter().find(|r| r.key == "topic_timeline").unwrap();
    let fitted = draft.for_targets(&[Target::new(source, "document_topic_table")])?;
    let mut fork = fitted.clone();
    let mut duplicate = source.clone();
    duplicate.node_id = "other".into();
    fork.nodes.push(duplicate);
    assert!(
        fork.insert_recipe(&c.ws, recipe, Default::default())
            .is_err()
    );
    let (using, part) = fork.insert_recipe_from(&c.ws, recipe, Default::default(), "other")?;
    assert!(
        using
            .edges
            .iter()
            .any(|e| e.from_node == "other" && e.to_node == part.nodes[0])
    );
    let (g, part) = fitted.insert_recipe(&c.ws, recipe, Default::default())?;
    assert_eq!(part.nodes.len(), 5);
    assert_eq!(
        g.nodes
            .iter()
            .filter(|n| n.node_type == "topic_modeling")
            .count(),
        1
    );
    assert!(
        g.edges
            .iter()
            .any(|e| e.from_node == source.node_id && e.to_node == part.nodes[0])
    );
    c.g = g;
    let svg = c.node("save_svg", json!({}));
    for chart in &part.nodes[3..] {
        c.edge(chart, "trend_plot", &svg, "render_in")?;
    }
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    let files = rows(&c.ws.current_project.as_ref().unwrap().results["report_files"]);
    assert_eq!(files.len(), 2);
    for path in files {
        let data = std::fs::read_to_string(
            c.ws.active_summary()
                .unwrap()
                .path
                .join(path.as_str().unwrap()),
        )?;
        assert_eq!(data.matches("补零 · 当年有其他系列记录").count(), 45);
        assert_eq!(data.matches(r#"stroke-width="3.5""#).count(), 100);
    }
    c.open()?;
    let docs = c.stored("document_topic_table")?;
    let counts = c.stored("grouped_rows")?;
    let normalized = c.stored("standardized_rows")?;
    assert_eq!(docs.len(), 180);
    assert_eq!(counts.len(), 67);
    assert_eq!(normalized.len(), 67);
    let mut proportions = 0;
    for key in ["trend_plot", "trend_plot__2"] {
        let series = c.stored(key)?;
        assert_eq!(series.len(), 112);
        assert_eq!(series.iter().filter(|r| r["missing"] == true).count(), 45);
        let is_share = series.iter().all(|r| r["weight"].as_f64().unwrap() <= 1.);
        proportions += usize::from(is_share);
        for year in 1973..=2002 {
            let points = series
                .iter()
                .filter(|r| r["x"] == year as f64)
                .collect::<Vec<_>>();
            if matches!(year, 1981 | 2001) {
                assert!(points.is_empty());
                continue;
            }
            assert_eq!(points.len(), 4);
            let total = docs.iter().filter(|v| v["year"] == year).count();
            if year == 1991 {
                assert_eq!(total, 18);
            }
            for point in points {
                let tag = field(point, "series")
                    .split_once(" · ")
                    .unwrap()
                    .0
                    .parse::<usize>()?;
                let n = docs
                    .iter()
                    .filter(|v| v["year"] == year && v["topic_id"] == tag)
                    .count();
                if year == 1991 {
                    assert_eq!(n, [10, 2, 5, 1][tag]);
                }
                let expected = if is_share {
                    n as f64 / total as f64
                } else {
                    n as f64
                };
                assert!((point["weight"].as_f64().unwrap() - expected).abs() < 1e-10);
                assert_eq!(point["missing"], n == 0);
                assert_eq!(point["raw_value"].is_null(), n == 0);
            }
        }
        let imputed = series.iter().position(|r| r["missing"] == true).unwrap();
        let arg = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":key,"index":imputed});
        let empty = c.session.execute(TraceEvidence, &arg, |_| {})?.value;
        assert_eq!(empty["documents"], 0);
        assert_eq!(empty["row_count"], 0);
        assert!(empty["notes"].to_string().contains("没有贡献行"));
        let i = series
            .iter()
            .position(|r| r["label"] == "1991" && field(r, "series").starts_with("0 · "))
            .unwrap();
        let arg =
            json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":key,"index":i});
        let trace = c.session.execute(TraceEvidence, &arg, |_| {})?.value;
        assert_eq!(trace["documents"], 10, "{trace}");
        if is_share {
            let mut group = arg;
            group["mode"] = "scale_scope".into();
            group["scope_id"] = rows(&trace["steps"])
                .iter()
                .find(|s| s["scale_field"] == "share")
                .unwrap()["artifact_id"]
                .clone();
            let trace = c.session.execute(TraceEvidence, &group, |_| {})?.value;
            assert_eq!(trace["documents"], 18, "{trace}");
        }
    }
    assert_eq!(proportions, 1);
    Ok(())
}
