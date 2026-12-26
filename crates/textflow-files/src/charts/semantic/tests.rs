use crate::{Formats, Report, Sheet, StoredTable, charts::build};
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;

fn charts(table: &str, rows: &[Value]) -> Result<Vec<super::Chart>> {
    build(&[Sheet::json(table, "复核 & 对照", rows)?], None)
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
