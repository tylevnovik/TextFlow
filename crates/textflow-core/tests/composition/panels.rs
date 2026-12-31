use super::*;
use textflow_core::workflow::Target;

fn browser(c: &Case) -> Result<String> {
    let project = c.ws.current_project.as_ref().unwrap();
    let files = rows(&project.results["report_files"]);
    let file = files
        .iter()
        .filter_map(Value::as_str)
        .find(|f| f.ends_with(".html"))
        .context("missing report")?;
    Ok(std::fs::read_to_string(
        c.ws.active_summary().unwrap().path.join(file),
    )?)
}
#[test]
fn independent_and_linked_ntrs_panels_keep_inputs_and_recover_scales_on_reissue() -> Result<()> {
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
    let compose = c.node(
        "compose_report",
        json!({"view_title":"两词的年度次数","section_note":"只统计所选 NASA 论文。"}),
    );
    let out = c.node("save_html_report", json!({}));
    for term in ["laser", "optical"] {
        let t = c.node(
            "trend_chart",
            json!({"series_field":"term","series_focus":term,"view_title":term}),
        );
        c.edge(&id, "term_year_table", &t, "table_in")?;
        c.edge(&t, "trend_plot", &compose, "figures_in")?;
    }
    c.edge(&compose, "report_panels", &out, "report_in")?;
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    let before = [c.stored("trend_plot")?, c.stored("trend_plot__2")?];
    assert!(before.iter().all(|r| r.len() > 1));
    assert!(!browser(&c)?.contains("class=\"series-key\""));
    let cfg = &mut c.g.node_mut(&compose).unwrap().config;
    cfg["panel_axes"] = "both".into();
    cfg["common_legend"] = true.into();
    c.run()?;
    assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
    assert!(before == [c.stored("trend_plot")?, c.stored("trend_plot__2")?]);
    let p = c.stored("report_panels")?;
    let note = field(&p[0], "scale_summary");
    assert!(
        note.contains("共用横轴")
            && note.contains("共用纵轴")
            && note.contains("共用图例 · 2 个系列"),
        "{note}"
    );
    assert_eq!(p[0]["scale_summary"], p[1]["scale_summary"]);
    println!("{note} · {} / {} points", before[0].len(), before[1].len());
    let check = |html: &str| -> String {
        let start = html
            .split_once("class=\"shared-scale\"")
            .unwrap()
            .1
            .split("<h2>结果表")
            .next()
            .unwrap();
        assert!(start.contains(note));
        assert_eq!(start.matches("class=\"series-key\"").count(), 1);
        let figures = start
            .split("<figure>")
            .skip(1)
            .map(|x| x.split("</figure>").next().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(figures.len(), 2);
        assert!(figures[0].contains("#1662b3") && !figures[0].contains("#098477"));
        assert!(figures[1].contains("#098477") && !figures[1].contains("#1662b3"));
        let ticks = |s: &str| {
            s.split("<text ")
                .filter_map(|p| p.split_once('>'))
                .filter_map(|(_, t)| t.split_once('<'))
                .filter_map(|(v, _)| v.parse::<f64>().ok())
                .collect::<Vec<_>>()
        };
        assert!(ticks(figures[0]).len() >= 10);
        assert_eq!(ticks(figures[0]), ticks(figures[1]));
        start.split("<div class=\"plots").next().unwrap().to_owned()
    };
    let first = check(&browser(&c)?);
    let run = c.last()["run_id"].clone();
    c.open()?;
    let request = json!({"project_id":c.pid,"scope":"rebuild","formats":["html"],"run_id":run});
    let r = c.session.execute(ExportProject, &request, |_| {})?.value;
    let rebuilt = std::fs::read_to_string(field(&r["files"][0], "path"))?;
    assert_eq!(first, check(&rebuilt));
    Ok(())
}

#[test]
fn comparison_requires_meaning_and_detects_incompatible_counts_after_aliases() -> Result<()> {
    let mut c = Case::new()?;
    let root = c.node("corpus_input", json!({}));
    let tokenize = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &tokenize, "corpus_in")?;
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&tokenize, "token_corpus", &freq, "token_corpus_in")?;
    let compose = c.node("compose_report", json!({"panel_axes":"y"}));
    let mut last = String::new();
    let mut second = String::new();
    for k in ["tf", "df"] {
        last = c.node(
            "select_columns",
            json!({"columns":format!("term,{k}=数量")}),
        );
        c.wire(&freq, &last)?;
        second = c.node(
            "value_chart",
            json!({"measure_field":"数量","label_field":"term"}),
        );
        c.wire(&last, &second)?;
        c.edge(&second, "value_plot", &compose, "figures_in")?;
    }
    let fail = |c: &Case, word: &str| {
        let error = c.ws.inspect_workflow(&c.g).unwrap_err();
        assert!(error.message.contains(word), "{error:?}");
    };
    fail(&c, "比较依据");
    c.g.node_mut(&compose).unwrap().config["comparison_basis"] =
        "即使改名也不能把次数和篇数等同".into();
    fail(&c, "统计口径");
    c.g.node_mut(&last).unwrap().config["columns"] = "term,tf=数量".into();
    c.ws.inspect_workflow(&c.g).unwrap();
    c.g.node_mut(&second).unwrap().config["y_range"] = "0..100".into();
    fail(&c, "范围");
    c.g.node_mut(&second).unwrap().config["y_range"] = "".into();
    c.g.node_mut(&compose).unwrap().config["panel_axes"] = "x".into();
    fail(&c, "横轴");
    c.g.node_mut(&compose).unwrap().config["panel_axes"] = "independent".into();
    c.g.node_mut(&compose).unwrap().config["common_legend"] = true.into();
    fail(&c, "系列列");
    Ok(())
}
