use crate::{
    ExportOptions, Formats, Report, Sheet, StoredTable,
    charts::{build, render_charts},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;

fn charts(table: &str, rows: &[Value]) -> Result<Vec<super::Chart>> {
    build(&[Sheet::json(table, "复核 & 对照", rows)?], None)
}

#[test]
fn html_limits_document_labels_without_changing_the_ranking_or_png() -> Result<()> {
    let options = ExportOptions {
        preview_rows: 1,
        ..Default::default()
    };
    let fmt = Formats {
        png: true,
        html: true,
        ..Default::default()
    };
    let rows = [
        json!({"doc_id":"可见", "score":0.1, "token_estimate":5, "similarity":0.1,
            "source_unit_id":"A","target_unit_id":"B"}),
        json!({"doc_id":"保密甲", "title":"保密标题", "score":0.95, "token_estimate":7, "similarity":0.95,
            "source_unit_id":"保密节点", "source_title":"保密中心", "target_unit_id":"保密乙", "target_title":"保密端点"}),
        json!({"doc_id":"保密甲", "snippet":"保密片段", "score":0.8, "token_estimate":11, "similarity":0.8,
            "source_unit_id":"保密节点", "target_unit_id":"保密丙"}),
    ];
    for (key, expected) in [
        ("semantic_search__2", "0.95000"),
        ("semantic_embedding", ">18</text>"),
        ("semantic_neighbors", "0.9500"),
        ("semantic_duplicates", "0.9500"),
    ] {
        let tables = [Sheet::json(key, "复核 & 对照", &rows)?];
        let output = render_charts(&tables, None, options, fmt)?;
        assert_eq!(output[0].source_key, key);
        let chart = &output[0].chart;
        let html = chart.embedded();
        assert!(
            html.contains(expected) && html.contains("原表第 2 行"),
            "{key}"
        );
        assert!(!html.contains("保密"), "{key}");
        assert!(chart.svg.contains("保密"), "{key}");
        assert_eq!(chart.svg, charts(key, &rows)?[0].svg, "{key}");
        let with_svg = render_charts(
            &tables,
            None,
            options,
            Formats {
                svg: true,
                html: true,
                ..Default::default()
            },
        )?;
        assert_eq!(with_svg[0].source_key, key);
        assert_eq!(with_svg[0].chart.svg, chart.svg);
        assert_eq!(with_svg[0].chart.embedded(), html);
        if key.ends_with("__2") {
            assert!(html.contains("复核 &amp; 对照") && html.contains("可见"));
        }
    }
    Ok(())
}

#[test]
fn svg_does_not_restore_suffixes_omitted_from_html_cells() -> Result<()> {
    let long_id = format!("{}密尾", "编".repeat(crate::report::PREVIEW_CELL_CHARS));
    let title = format!("{}密尾", " ".repeat(crate::report::PREVIEW_CELL_CHARS));
    let records = [json!({
        "doc_id":long_id, "title":title, "x":1, "y":2, "score":0.8, "token_estimate":20,
        "source_doc_id":long_id, "target_doc_id":"乙", "similarity":0.8,
    })];
    for key in [
        "semantic_search",
        "semantic_projection",
        "semantic_embedding",
        "semantic_neighbors",
        "research_transfer",
    ] {
        let output = render_charts(
            &[Sheet::json(key, key, &records)?],
            None,
            ExportOptions::default(),
            Formats {
                html: true,
                png: true,
                ..Default::default()
            },
        )?;
        assert!(!output[0].chart.embedded().contains("密尾"), "{key}");
        assert_eq!(output[0].chart.svg, charts(key, &records)?[0].svg);
    }
    Ok(())
}

#[test]
fn report_previews_keep_all_points_but_no_hidden_titles_in_svg() -> Result<()> {
    let key = "semantic_projection";
    let rows = (1..=20)
        .map(|i| {
            json!({
                "unit_id": format!("ID-{i:02}"), "title": format!("标题-{i:02}"),
                "x": i, "y": i * 2, "cluster_id": 1,
            })
        })
        .collect::<Vec<_>>();
    let report = Report {
        title: "复核",
        summary: vec![],
        notes: vec![],
        sheets: vec![Sheet::json(key, key, &rows)?],
    };
    let fmt = Formats {
        html: true,
        ..Default::default()
    };
    let direct = tempfile::tempdir()?;
    let archived = tempfile::tempdir()?;
    report.write_configured(
        direct.path(),
        fmt,
        96,
        ExportOptions {
            preview_rows: 1,
            ..Default::default()
        },
        None,
        &|| Ok(None),
    )?;
    Report {
        sheets: vec![],
        ..report
    }
    .write_archive(
        archived.path(),
        fmt,
        96,
        [Ok(StoredTable {
            key: key.into(),
            label: key.into(),
            rows: rows.clone(),
        })],
    )?;
    for (dir, rows_shown) in [(direct.path(), 1), (archived.path(), 12)] {
        let html = fs::read_to_string(dir.join("report.html"))?;
        assert_eq!(html.matches("fill-opacity").count(), 20);
        assert!(html.contains("原表第 20 行") && html.contains("20 行</b>"));
        for i in 1..=20 {
            assert_eq!(html.contains(&format!("ID-{i:02}")), i <= rows_shown);
            assert_eq!(html.contains(&format!("标题-{i:02}")), i <= rows_shown);
        }
    }
    Ok(())
}

#[test]
fn search_charts_label_the_actual_score_and_explain_fallback() -> Result<()> {
    let mut values = [json!({"doc_id":"A", "query":"<问>&", "score":0.032786885,
        "search_method":"bm25_rrf","hybrid_requested":true,"lexical_matches":1})];
    let svg = &charts("semantic_search", &values)?[0].svg;
    assert!(svg.contains("排名融合分（RRF）") && svg.contains("0.03279"));
    assert!(svg.contains("&lt;问&gt;&amp;") && !svg.contains("<问>"));
    values[0]["search_method"] = json!("cosine");
    values[0]["lexical_matches"] = json!(0);
    values[0]["rerank_logit"] = json!(1.5);
    assert!(
        charts("semantic_search", &values)?[0]
            .svg
            .contains("回退到余弦相似度")
    );
    assert!(
        charts("semantic_rerank", &values)?[0]
            .svg
            .contains("初排回退到余弦")
    );
    values[0]["hybrid_requested"] = json!(false);
    let svg = &charts("semantic_search", &values)?[0].svg;
    assert!(svg.contains("余弦相似度") && !svg.contains("回退"));
    Ok(())
}

fn edges() -> Vec<Value> {
    (2..=11)
        .map(|i| {
            json!({
                "source_doc_id":"doc","source_unit_id":"doc#1",
                "target_doc_id":"doc","target_unit_id":format!("doc#{i}"),
                "source_title":"方向 A", "target_title":"方向 B",
                "similarity":i as f64 / 12.,
            })
        })
        .collect()
}

#[test]
fn chunk_network_preserves_unit_suffix_sorts_and_takes_highest_degree() -> Result<()> {
    let short = super::geometry::short_id("12345678#233");
    assert!(short.ends_with("#233") && short.chars().count() <= 10);
    assert!(super::score_caption(&"W".repeat(30)).chars().count() <= 19);
    let mut rows = edges();
    rows.push(json!({"source_unit_id":"alone","target_unit_id":"alone","similarity":1}));
    for key in ["semantic_neighbors", "semantic_duplicates"] {
        let chart = &charts(key, &rows)?[0];
        assert_eq!(chart.key, key);
        assert!(chart.svg.contains("8 / 10 条关系") && chart.svg.contains(">doc#1</text>"));
        assert!(chart.svg.contains(">doc#11</text>") && !chart.svg.contains(">doc#2</text>"));
        assert!(chart.svg.contains("0.9167"));
        assert!(!chart.svg.contains("alone"));
    }
    Ok(())
}

#[test]
fn projection_distinguishes_unassigned_topics_and_escapes_labels() -> Result<()> {
    let rows = [
        json!({"unit_id":"A&1", "title":"</title><script>", "x":0., "y":0., "method":"umap", "topic_id":-1}),
        json!({"doc_id":"B", "x":0., "y":0., "topic_id":2}),
    ];
    let chart = &charts("semantic_projection__2", &rows)?[0];
    assert_eq!(chart.key, "semantic_projection__2");
    let svg = &chart.svg;
    for text in [
        "复核 &amp; 对照",
        "A&amp;1",
        "&lt;/title&gt;&lt;script&gt;",
        "UMAP",
        "未归组",
        "主题 2",
        "cx=\"473.00\"",
    ] {
        assert!(svg.contains(text), "{text}");
    }
    assert!(!svg.contains("<script>"));
    let single = [json!({"x":1,"y":2,"doc_id":"A","method":"pca"})];
    let svg = &charts("semantic_projection", &single)?[0].svg;
    assert!(svg.contains("全部") && svg.contains("PCA"));
    assert!(charts("semantic_projection", &[json!({"x":null,"y":2})])?.is_empty());
    assert!(charts("semantic_../input", &single)?.is_empty());
    Ok(())
}

#[test]
fn large_projection_limits_geometry_not_legend_counts() -> Result<()> {
    let source = vec![json!({"doc_id":"X","x":1,"y":2,"cluster_id":1}); 6001];
    let chart = &charts("semantic_projection", &source)?[0];
    assert_eq!(chart.svg.matches("fill-opacity").count(), 3001);
    assert!(chart.svg.contains(">6001</text>") && chart.svg.contains("每 2 项取一点"));
    Ok(())
}

#[test]
fn signed_and_categorical_charts_do_not_drop_zero_or_fabricate_missing_scores() -> Result<()> {
    let values = [
        json!({"doc_id":"A","rerank_logit":-2.5}),
        json!({"doc_id":"B","rerank_logit":0}),
    ];
    let svg = &charts("semantic_rerank", &values)?[0].svg;
    assert!(svg.contains("-2.5000") && svg.contains(">0.0000") && svg.contains("#C55167"));
    assert!(charts("research_novelty", &[json!({"novelty": null})])?.is_empty());
    let labels = [
        json!({"topic_id":-1}),
        json!({"topic_id":3,"label":"A & B"}),
        json!({"topic_id":3,"label":"A & B"}),
    ];
    let svg = &charts("semantic_topics", &labels)?[0].svg;
    assert!(svg.contains("未归入主题") && svg.contains("A &amp; B") && svg.contains(">2</text>"));
    Ok(())
}

#[test]
fn current_and_archived_semantic_reports_generate_the_same_png() -> Result<()> {
    let rows = edges();
    let points = vec![
        json!({"unit_id":"S#1","x":1,"y":-2,"title":"<script>","cluster_id":1}),
        json!({"unit_id":"S#2","x":-1,"y":2,"cluster_id":2}),
    ];
    let scores = vec![
        json!({"doc_id":"A","rerank_logit":-0.2}),
        json!({"doc_id":"B","rerank_logit":0.8}),
    ];
    let tables = [
        ("semantic_projection", points),
        ("semantic_neighbors", rows),
        ("semantic_rerank", scores),
    ];
    let fmt = Formats {
        png: true,
        html: true,
        ..Default::default()
    };
    let view = Report {
        title: "复核",
        summary: vec![],
        notes: vec![],
        sheets: tables
            .iter()
            .map(|(k, v)| Sheet::json(k, k, v))
            .collect::<Result<_>>()?,
    };
    let direct = tempfile::tempdir()?;
    let archived = tempfile::tempdir()?;
    let paths = view.write_scaled(direct.path(), fmt, 96)?;
    let stream = tables.iter().map(|(k, v)| {
        Ok(StoredTable {
            key: k.to_string(),
            label: k.to_string(),
            rows: v.clone(),
        })
    });
    let from_disk = Report {
        sheets: vec![],
        ..view
    }
    .write_archive(archived.path(), fmt, 96, stream)?;
    assert_eq!(paths.len(), 4);
    assert_eq!(from_disk.len(), 4);
    for (k, _) in &tables {
        let name = format!("{k}.png");
        let png = fs::read(direct.path().join(&name))?;
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 540);
        assert_eq!(png, fs::read(archived.path().join(&name))?);
    }
    for dir in [direct.path(), archived.path()] {
        let html = fs::read_to_string(dir.join("report.html"))?;
        assert!(!html.contains("<script>") && html.contains("&lt;script&gt;"));
        assert_eq!(html.matches("<svg").count(), 3);
        assert!(
            html.contains("语义地图") && html.contains("语义近邻网络") && html.contains("-0.2000")
        );
    }
    Ok(())
}
