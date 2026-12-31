//! Verify the published Wasm sample across a real project boundary.
use super::*;
use std::{env, fs, path::PathBuf};
use textflow_core::{views::PanelSlot, workflow::Target};

#[test]
#[ignore = "needs bundled mixed sample and TEXTFLOW_TEST_WASM from the Rust SDK"]
fn mixed_plugin_same_cloud_before_and_after_file_and_plugin_boundaries() -> Result<()> {
    let mut source = Case::new()?;
    source.pid = "project-open-mixed-03".into();
    source.open()?;
    let graph = source.ws.workflow().unwrap();
    let freq = graph
        .nodes
        .iter()
        .find(|n| n.node_type == "frequency_statistics")
        .unwrap();
    source.g = graph.for_targets(&[Target::new(freq, "frequency_table")])?;
    let id = freq.node_id.clone();
    verify_export(source, &id, 526)
}

pub(super) fn verify_export(mut source: Case, id: &str, expected: usize) -> Result<()> {
    let csv = source.node("save_csv", json!({}));
    source.wire(id, &csv)?;
    source.run()?;
    let raw = source.stored("frequency_table")?;
    let file = source.ws.active_summary().unwrap().path.join(
        source.ws.current_project.as_ref().unwrap().results["report_files"][0]
            .as_str()
            .unwrap(),
    );
    assert_eq!(raw.len(), expected);
    assert!(
        fs::read_to_string(&file)?
            .trim_start_matches('\u{feff}')
            .starts_with("term,tf,df,")
    );
    let mut c = Case::new()?;
    let path =
        PathBuf::from(env::var_os("TEXTFLOW_TEST_WASM").context("missing term-share module")?);
    let info = c
        .session
        .execute(InspectPlugin, &json!({"path":path}), |_| {})?
        .value;
    assert_eq!(info["manifest"]["id"], "studio.term-share");
    let digest = field(&info, "sha256");
    let kind = format!("wasm_{digest}");
    c.ws = c
        .session
        .execute(InstallPlugin, &json!({"path":path,"sha256":digest}), |_| {})?
        .workspace
        .unwrap();

    assert!(c.ws.corpus.is_empty());
    let input = c.node("table_input", json!({}));
    let preview = c.source_preview(&input, &file)?;
    assert_eq!(preview["info"]["row_count"], raw.len());
    c.store_source(&preview, "snapshot")?;
    assert!(file.starts_with(source._temp.path()), "{file:?}");
    fs::remove_file(&file)?;
    drop(source);
    assert!(!file.exists());

    let integer = c.node(
        "convert_column",
        json!({"field":"tf","data_type":"integer"}),
    );
    c.wire(&input, &integer)?;
    let plugin = c.node(&kind, json!({"min_tf":1,"show_count":true}));
    c.wire(&integer, &plugin)?;
    let mut slots = vec![];
    let svg = c.node("save_svg", json!({}));
    let mut outputs = vec![];
    for (src, weight, kind, port, caption) in [
        (&input, "tf", "word_cloud", "term_cloud", "原表次数"),
        (
            &input,
            "df",
            "ranking_chart",
            "term_ranking",
            "原表覆盖文献",
        ),
        (&plugin, "tf", "word_cloud", "term_cloud", "插件保留的次数"),
        (
            &plugin,
            "share_percent",
            "ranking_chart",
            "term_ranking",
            "占筛选前总次数的百分比",
        ),
    ] {
        let map = c.node("map_terms", json!({"weight_field":weight}));
        c.wire(src, &map)?;
        let fig = c.node(kind, json!({"view_title":weight,"view_limit":15}));
        c.edge(&map, "weighted_terms", &fig, "terms_in")?;
        c.edge(&fig, port, &svg, "render_in")?;
        slots.push(PanelSlot {
            source: fig.clone(),
            caption: caption.into(),
        });
        outputs.push((fig, port));
    }
    let panel = c.node(
        "compose_report",
        json!({"panel_layout":PanelSlot::encode(&slots)?}),
    );
    for (fig, port) in outputs {
        c.edge(&fig, port, &panel, "figures_in")?;
    }
    let html = c.node("save_html_report", json!({}));
    c.edge(&panel, "report_panels", &html, "report_in")?;
    let total = raw.iter().map(|r| r["tf"].as_u64().unwrap()).sum::<u64>();
    for pass in 1..=2 {
        c.run()?;
        c.open()?;
        assert_eq!(c.last()["status"], "completed", "{:?}", c.last()["errors"]);
        let transformed = c.stored("wasm_table")?;
        assert_eq!(transformed.len(), raw.len());
        for (old, new) in raw.iter().zip(&transformed) {
            let share = (old["tf"].as_f64().unwrap() * 10000. / total as f64).round() / 100.;
            assert_eq!(
                new,
                &json!({"term":old["term"],"tf":old["tf"],"share_percent":share})
            );
        }
        let direct = c.stored("term_cloud")?;
        let repeated = c.stored("term_cloud__2")?;
        assert_eq!(direct.len(), 15);
        assert_eq!(direct, repeated);
        for (out, source, metric) in [
            ("term_cloud", &raw, "tf"),
            ("term_ranking", &raw, "df"),
            ("term_ranking__2", &transformed, "share_percent"),
        ] {
            let mut ranked: Vec<_> = source
                .iter()
                .map(|r| (field(r, "term"), r[metric].as_f64().unwrap()))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
            let visible = c.stored(out)?;
            assert_eq!(visible.len(), 15);
            for (row, (word, number)) in visible.iter().zip(ranked) {
                assert_eq!(row["term"], word);
                assert_eq!(row["weight"], number);
                assert_eq!(row["layout_status"], "已排入");
            }
        }
        eprintln!(
            "pass={pass}, terms={expected}, total={total}, highest tf={}, df={}, percent={}",
            direct[0]["weight"],
            c.stored("term_ranking")?[0]["weight"],
            c.stored("term_ranking__2")?[0]["weight"]
        );
        for (key, source) in [
            ("term_cloud", "source_rows"),
            ("term_cloud__2", "wasm_table"),
        ] {
            let request =
                json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":key,"index":0});
            let trace = c.session.execute(TraceEvidence, &request, |_| {})?.value;
            assert_eq!(trace["documents"], 0);
            assert_eq!(trace["row_count"], 1);
            assert_eq!(rows(&trace["steps"]).last().unwrap()["key"], source);
            let restored: Value = serde_json::from_str(field(&trace["rows"][0], "record"))?;
            assert_eq!(restored["term"], direct[0]["term"]);
            assert_eq!(
                field(&restored, "tf")
                    .parse::<f64>()
                    .ok()
                    .or_else(|| restored["tf"].as_f64()),
                direct[0]["weight"].as_f64()
            );
            if source == "wasm_table" {
                assert!(
                    rows(&trace["notes"])
                        .iter()
                        .any(|s| s.as_str().unwrap().contains("插件"))
                );
            }
        }
        let base = &c.ws.active_summary().unwrap().path;
        let mut drawings = vec![];
        let files = rows(&c.ws.current_project.as_ref().unwrap().results["report_files"]);
        assert_eq!(files.len(), 5);
        for item in files {
            let path = base.join(item.as_str().unwrap());
            let content = fs::read_to_string(&path)?;
            if path.extension().unwrap() == "svg" {
                if content.contains(">tf</text>") {
                    drawings.push(content);
                }
            } else {
                for slot in &slots {
                    assert!(content.contains(&slot.caption));
                }
            }
        }
        assert_eq!(drawings.len(), 2);
        assert_eq!(drawings[0], drawings[1]);
    }
    Ok(())
}
