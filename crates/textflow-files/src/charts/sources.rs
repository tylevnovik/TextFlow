use super::*;
use crate::{ExportCache, OutputFile, Report};
use serde_json::json;
use std::fs;

#[test]
fn receipts_follow_rendered_images_across_instances_cache_and_archive() -> Result<()> {
    let rank = [json!({"term":"Delta", "weight":3, "view_title":"Rank", "view_spec":"{}"})];
    let terms = [json!({"scope":"project","keyword":"Alpha","score":7})];
    let freq = [json!({"term":"Beta","tf":8})];
    let mut report = Report {
        title: "来源",
        summary: vec![],
        notes: vec![],
        sheets: vec![
            Sheet::json("term_ranking__3", "甲", &rank)?,
            Sheet::json("frequency_table", "无行", &[])?,
            Sheet::json("keyword_result__2", "项目关键词", &terms)?,
            Sheet::json("frequency_table__2", "无数值", &rank)?,
            Sheet::json("term_ranking", "乙", &rank)?,
            Sheet::json("plugin__2", "外部表", &freq)?,
            Sheet::json("frequency_table__02", "非规范编号", &freq)?,
            Sheet::json("frequency_table__4", "词频", &freq)?,
        ],
    };
    let formats = Formats {
        svg: true,
        png: true,
        html: true,
        ..Default::default()
    };
    let mut expected = BTreeMap::from([
        ("term_ranking__3", "term_ranking__3"),
        ("project_keywords__2", "keyword_result__2"),
        ("term_ranking", "term_ranking"),
        ("frequency__4", "frequency_table__4"),
    ]);
    // A headless machine without usable fonts may legitimately omit the cloud.
    if keywords::cloud(&[("Alpha".into(), 7.)])?.is_some() {
        expected.insert("keyword_wordcloud__2", "keyword_result__2");
    }
    let check = |files: &[OutputFile]| -> Result<()> {
        assert_eq!(files.len(), 1 + 2 * expected.len());
        let mut unique = std::collections::HashSet::new();
        for file in files {
            let name = file.path.file_name().unwrap();
            assert!(unique.insert(name) && file.path.is_file());
            if name == "report.html" {
                assert!(file.chart_table.is_none());
                assert_eq!(
                    fs::read_to_string(&file.path)?.matches("<svg ").count(),
                    expected.len()
                );
            } else {
                let stem = file.path.file_stem().unwrap().to_str().unwrap();
                assert_eq!(file.chart_table.as_deref(), Some(expected[stem]));
            }
        }
        Ok(())
    };

    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let saved = tempfile::tempdir()?;
    let mut cache = ExportCache::default();
    cache.begin("a", false);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
    let (files, _) =
        pool.install(|| report.write_prepared(first.path(), formats, 96, Some(&cache)))?;
    check(&files)?;
    cache.begin("a", true);
    report.sheets.reverse();
    let (files, hits) = pool.install(|| {
        report.write_scheduled(second.path(), formats, 96, Some(&cache), &|| Ok(Some(0)))
    })?;
    assert_eq!(hits, expected.len() * 2);
    check(&files)?;

    let meta = Report {
        title: report.title,
        summary: vec![],
        notes: vec![],
        sheets: vec![],
    };
    let mut archive = meta.archive(saved.path(), formats, 96)?;
    for sheet in report.sheets {
        archive.add(sheet)?;
    }
    check(&archive.finish_files(&|| Ok(()), &|| Ok(None))?)?;
    for ext in ["png", "svg"] {
        let bytes = |name: &str| fs::read(first.path().join(format!("{name}.{ext}")));
        assert_eq!(bytes("term_ranking")?, bytes("term_ranking__3")?);
        for stem in expected.keys() {
            for folder in [&second, &saved] {
                assert_eq!(
                    bytes(stem)?,
                    fs::read(folder.path().join(format!("{stem}.{ext}")))?
                );
            }
        }
    }
    Ok(())
}

#[test]
fn only_canonical_instances_inherit_scene_columns_and_measures() {
    use crate::ReportPanel;
    use crate::metrics::{self, Metric};
    let rows = [json!({"term":"Delta", "weight":3, "view_title":"Rank", "view_spec":"{}"})];
    for (suffix, valid) in [
        ("", true),
        ("__2", true),
        ("__1", false),
        ("__02", false),
        ("__+2", false),
        ("__2__3", false),
    ] {
        let key = format!("term_ranking{suffix}");
        assert_eq!(figure::scene::draw(&key, &rows).is_ok(), valid);
        assert_eq!(
            !figure::scene::table_fields(&key, &rows[0]["view_spec"]).is_empty(),
            valid
        );
        assert_eq!(
            metrics::builtin(&key, "weight"),
            valid.then_some(Metric::MappedWeight)
        );
        assert_eq!(
            ReportPanel::is_sheet(&format!("report_panels{suffix}")),
            valid
        );
    }
    assert!(metrics::builtin("plugin__2", "weight").is_none());
}
