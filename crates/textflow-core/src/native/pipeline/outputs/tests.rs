use super::*;
use crate::workflow::{CatalogEntry, Compatibility, Workflow};
use std::collections::HashMap;
use textflow_compute::{Document, Query, analyze, exchange};
use textflow_files::ExportCache;

#[derive(serde::Deserialize)]
struct Catalog {
    node_definitions: Vec<CatalogEntry>,
    port_compatibility: Compatibility,
}

#[test]
fn same_named_sinks_keep_their_own_settings_across_reissue() -> Result<()> {
    let catalog: Catalog = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../resources/native-catalog.json"
    )))?;
    let mut graph = Workflow::default();
    let add = |graph: &mut Workflow, kind: &str, values: &[(&str, &str)]| -> Result<String> {
        let def = catalog
            .node_definitions
            .iter()
            .find(|d| d.kind == kind)
            .unwrap();
        let id = graph.add(def, Default::default());
        let config = &mut graph.node_mut(&id).unwrap().config;
        for &(key, value) in values {
            config[key] = def.value(key, value, &config[key])?;
        }
        Ok(id)
    };
    let source = add(&mut graph, "corpus_input", &[])?;
    let token = add(
        &mut graph,
        "tokenize",
        &[("tokenizer_backend", "character")],
    )?;
    let filter = add(&mut graph, "filter_terms", &[])?;
    let frequency = add(&mut graph, "frequency_statistics", &[])?;
    for (from, port, to, input) in [
        (&source, "corpus", &token, "corpus_in"),
        (&token, "token_corpus", &filter, "token_corpus_in"),
        (
            &filter,
            "filtered_token_corpus",
            &frequency,
            "token_corpus_in",
        ),
    ] {
        graph.connect(from, port, to, input, &catalog.port_compatibility)?;
    }
    let mut sink = |kind, input, values: &[(&str, &str)]| -> Result<String> {
        let id = add(&mut graph, kind, values)?;
        graph.node_mut(&id).unwrap().config["file_prefix"] = json!("同名");
        graph.connect(
            &frequency,
            "frequency_table",
            &id,
            input,
            &catalog.port_compatibility,
        )?;
        Ok(id)
    };
    let csv = sink("save_csv", "table_in", &[])?;
    let plain = sink(
        "save_csv",
        "table_in",
        &[("csv_delimiter", "tab"), ("csv_utf8_bom", "false")],
    )?;
    let book = sink(
        "save_xlsx",
        "table_in",
        &[("xlsx_freeze", "none"), ("xlsx_autofilter", "false")],
    )?;
    let png = sink(
        "save_png",
        "render_in",
        &[("chart_top_n", "15"), ("chart_dpi", "96")],
    )?;
    let small = sink(
        "save_png",
        "render_in",
        &[("chart_top_n", "2"), ("chart_dpi", "96")],
    )?;
    let full = sink("save_html_report", "report_in", &[])?;
    let brief = sink(
        "save_html_report",
        "report_in",
        &[
            ("report_title", "摘要 <A&B>"),
            ("preview_rows", "1"),
            ("include_charts", "false"),
        ],
    )?;
    let disabled = sink("save_csv", "table_in", &[("export_csv", "false")])?;
    let plan = Plan::compile(graph)?;
    let result = analyze(Query {
        options: plan.options.clone(),
        documents: vec![Document {
            doc_id: "item".into(),
            raw_text: Some("alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi".into()),
            ..Default::default()
        }],
        ..Default::default()
    })?;
    assert!(result.tables.frequency_table.len() >= 15);
    let first = tempfile::tempdir()?;
    let repeat = tempfile::tempdir()?;
    let cache = ExportCache::default();
    let control = RunControl::default();
    let report = exchange::analysis_report(&result, "原始标题")?;
    let target = Delivery {
        dir: first.path(),
        run: "original",
        plan: &plan,
        title: report.title,
        scope: "本次筛选 1 篇。",
        cache: &cache,
        control: &control,
    };
    let mut outputs = write(&target, &report, true, &Default::default())?;
    let verify = |dir: &Path, run: &str, exports: &[Export]| -> Result<HashMap<String, Vec<u8>>> {
        let mut files = HashMap::new();
        let mut seen = HashSet::new();
        for export in exports {
            if export.node == disabled {
                assert!(export.files.is_empty());
                continue;
            }
            assert_eq!(export.files.len(), 1);
            assert_eq!(export.table_keys, ["frequency_table"]);
            let path = export.files[0]
                .strip_prefix(&format!("runs/{run}/"))
                .unwrap();
            assert!(seen.insert(path));
            let path = dir.join(path);
            assert!(
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("同名")
            );
            files.insert(export.node.clone(), fs::read(path)?);
        }
        assert_eq!(files.len(), 7);
        assert!(files[&csv].starts_with(b"\xef\xbb\xbf"));
        assert!(
            std::str::from_utf8(&files[&csv])?
                .lines()
                .next()
                .unwrap()
                .contains(',')
        );
        assert!(!files[&plain].starts_with(b"\xef\xbb\xbf"));
        assert!(
            std::str::from_utf8(&files[&plain])?
                .lines()
                .next()
                .unwrap()
                .contains('\t')
        );
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&files[&book]))?;
        let xml = std::io::read_to_string(zip.by_name("xl/worksheets/sheet1.xml")?)?;
        assert!(!xml.contains("<pane ") && !xml.contains("<autoFilter "));
        assert_ne!(files[&png], files[&small]);
        let html = std::str::from_utf8(&files[&full])?;
        assert!(html.contains("<h1>原始标题</h1>") && html.contains("<svg"));
        assert_eq!(html.matches("<tr>").count(), 13);
        let html = std::str::from_utf8(&files[&brief])?;
        assert!(html.contains("<h1>摘要 &lt;A&amp;B&gt;</h1>") && !html.contains("<svg"));
        assert!(html.contains(&format!("运行编号 {run}")));
        assert!(html.contains("项目「原始标题」") && html.contains("本次筛选 1 篇。"));
        assert_eq!(html.matches("<tr>").count(), 2);
        Ok(files)
    };
    let old = verify(first.path(), target.run, &outputs)?;
    let target = Delivery {
        dir: repeat.path(),
        run: "second",
        ..target
    };
    assert!(reissue(
        &target,
        &result,
        "original",
        "original",
        &mut outputs
    )?);
    let new = verify(repeat.path(), target.run, &outputs)?;
    for id in [&csv, &plain, &book, &png, &small] {
        assert_eq!(old[id], new[id]);
    }
    Ok(())
}

#[test]
fn old_sinks_keep_defaults_and_invalid_saved_settings_have_specific_errors() {
    for (kind, config, hint) in [
        ("save_csv", json!({"csv_delimiter":"auto"}), "字段分隔符"),
        ("save_csv", json!({"csv_utf8_bom":"true"}), "UTF-8 BOM"),
        ("save_xlsx", json!({"xlsx_freeze":"first"}), "冻结窗格"),
        ("save_xlsx", json!({"xlsx_autofilter":0}), "表头筛选"),
        ("save_png", json!({"chart_top_n":16}), "排行榜"),
        ("save_png", json!({"wordcloud_limit":0}), "词云"),
        (
            "save_html_report",
            json!({"report_title":"字".repeat(161)}),
            "报告标题",
        ),
        (
            "save_html_report",
            json!({"preview_rows":1.5}),
            "每表展示行数",
        ),
        (
            "save_html_report",
            json!({"preview_rows":1001}),
            "每表展示行数",
        ),
        (
            "save_html_report",
            json!({"include_charts":"off"}),
            "嵌入图表",
        ),
    ] {
        let mut node = Node {
            node_type: kind.into(),
            label: "输出甲".into(),
            config: json!({}),
            ..Default::default()
        };
        validate_sink(&node, Default::default()).unwrap();
        node.config = config;
        let message = validate_sink(&node, Default::default())
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("输出甲") && message.contains(hint),
            "{message}"
        );
    }
}
