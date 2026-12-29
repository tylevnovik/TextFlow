use anyhow::Result;
use std::fs;
use textflow_compute::{Cooccurrence, Keyword, Tables, exchange};
use textflow_files::{Formats, Report, Sheet};

fn html<'a>(sheets: Vec<Sheet<'a>>) -> Result<String> {
    let folder = tempfile::tempdir()?;
    let report = Report {
        title: "测试",
        summary: vec![],
        notes: vec![],
        sheets,
    };
    report.write(
        folder.path(),
        Formats {
            html: true,
            ..Default::default()
        },
    )?;
    Ok(fs::read_to_string(folder.path().join("report.html"))?)
}

fn check(t: &Tables) -> Result<()> {
    let optimized = exchange::sheets(t)?;
    let reference = vec![
        Sheet::typed(
            "cooccurrence_table",
            exchange::table_label("cooccurrence_table"),
            &t.cooccurrence_table,
        )?,
        Sheet::typed(
            "keyword_result",
            exchange::table_label("keyword_result"),
            &t.keyword_result,
        )?,
    ];
    for full in &reference {
        let fast = optimized.iter().find(|s| s.key == full.key).unwrap();
        assert_eq!((full.count, full.digest()?), (fast.count, fast.digest()?));
        assert_eq!(full.row(full.count - 1)?, fast.row(full.count - 1)?);
    }
    assert_eq!(html(reference)?, html(optimized)?);
    Ok(())
}

#[test]
fn chart_projections_keep_ties_and_unsorted_custom_data() -> Result<()> {
    let mut t = Tables {
        cooccurrence_table: (0..150)
            .map(|i| Cooccurrence {
                term_a: format!("a{i}").into(),
                term_b: format!("b{i}").into(),
                cooccurrence_count: 100 - i / 2,
                score: 0.1,
                ..Default::default()
            })
            .collect(),
        keyword_result: (0..42)
            .map(|i| Keyword {
                scope: "doc",
                keyword: format!("word{}", i % 5).into(),
                doc_id: Some(format!("{i}").into()),
                score: 0.3,
                rank: i,
                source_fields: "filtered_tokens",
                document_count: None,
            })
            .collect(),
        ..Tables::default()
    };
    check(&t)?;
    t.keyword_result.push(Keyword {
        scope: "project",
        keyword: "first".into(),
        doc_id: None,
        score: 0.4,
        rank: 1,
        source_fields: "filtered_tokens",
        document_count: Some(1),
    });
    check(&t)?;
    t.cooccurrence_table.reverse();
    check(&t)?;
    t.keyword_result.last_mut().unwrap().score = 0.;
    check(&t)
}
