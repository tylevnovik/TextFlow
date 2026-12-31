//! Per-output presentation settings. The standalone writer and historical
//! reformatting keep their established defaults when no node supplies settings.
use super::Formats;
use crate::Delimiter;
use anyhow::{Result, ensure};

#[derive(Debug, Clone, Copy)]
pub struct CsvOptions {
    pub delimiter: Delimiter,
    pub utf8_bom: bool,
}
impl Default for CsvOptions {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Comma,
            utf8_bom: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Freeze {
    HeaderAndFirst,
    Header,
    None,
}
#[derive(Debug, Clone, Copy)]
pub struct WorkbookOptions {
    pub freeze: Freeze,
    pub autofilter: bool,
}
impl Default for WorkbookOptions {
    fn default() -> Self {
        Self {
            freeze: Freeze::HeaderAndFirst,
            autofilter: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ChartOptions {
    pub top_n: usize,
    pub wordcloud_limit: usize,
}
impl ChartOptions {
    /// The fixed 1200 by 740 layout must leave room between ranking labels.
    pub const MAX_TOP_N: usize = 15;
}
impl Default for ChartOptions {
    fn default() -> Self {
        Self {
            top_n: 10,
            wordcloud_limit: 52,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    pub csv: CsvOptions,
    pub workbook: WorkbookOptions,
    pub charts: ChartOptions,
    pub preview_rows: usize,
    pub include_charts: bool,
    /// Fair share for large raster batches in a shared worker pool. A scheduling
    /// hint only, never part of the chart fingerprint or the saved settings.
    pub raster_workers: Option<usize>,
}
impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            csv: CsvOptions::default(),
            workbook: WorkbookOptions::default(),
            charts: ChartOptions::default(),
            preview_rows: 12,
            include_charts: true,
            raster_workers: None,
        }
    }
}

impl ExportOptions {
    pub fn validate(self, formats: Formats) -> Result<()> {
        ensure!(
            !formats.csv || self.csv.delimiter != Delimiter::Auto,
            "请选择明确的 CSV 字段分隔符"
        );
        ensure!(
            !formats.html || (1..=1000).contains(&self.preview_rows),
            "每表展示行数应在 1 到 1000 之间"
        );
        if formats.images() || (formats.html && self.include_charts) {
            ensure!(
                (1..=ChartOptions::MAX_TOP_N).contains(&self.charts.top_n),
                "排行榜条目上限应在 1 到 15 之间"
            );
            ensure!(
                (1..=52).contains(&self.charts.wordcloud_limit),
                "词云候选词上限应在 1 到 52 之间"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExportCache, Report, Sheet, charts};
    use serde_json::json;
    use std::{fs, io::read_to_string};

    #[test]
    fn changing_one_format_cannot_reuse_the_wrong_bytes_or_invalidate_the_other() -> Result<()> {
        let rows = [json!({"a":"=FAKE(1)","b":"a,b;c|d\te\n<尾行>"})];
        let report = Report {
            title: "输出",
            notes: vec![],
            summary: vec![],
            sheets: vec![Sheet::json("test", "表", &rows)?],
        };
        let cache = ExportCache::default();
        let write = |options: ExportOptions, expected_hits| -> Result<String> {
            let dir = tempfile::tempdir()?;
            let formats = Formats {
                csv: true,
                xlsx: true,
                ..Default::default()
            };
            let (files, hits) =
                report.write_configured(dir.path(), formats, 96, options, Some(&cache), &|| {
                    Ok(None)
                })?;
            assert_eq!((files.len(), hits), (2, expected_hits));
            let path = dir.path().join("test.csv");
            let bytes = fs::read(&path)?;
            assert_eq!(bytes.starts_with(b"\xef\xbb\xbf"), options.csv.utf8_bom);
            let mut reader = csv::ReaderBuilder::new()
                .delimiter(options.csv.delimiter.byte())
                .from_reader(bytes.as_slice());
            let record = reader.records().next().unwrap()?;
            let mut values = record.iter().collect::<Vec<_>>();
            values.sort_unstable();
            assert_eq!(values, ["'=FAKE(1)", "a,b;c|d\te\n<尾行>"]);
            let mut zip = zip::ZipArchive::new(fs::File::open(dir.path().join("tables.xlsx"))?)?;
            Ok(read_to_string(zip.by_name("xl/worksheets/sheet1.xml")?)?)
        };
        let mut options = ExportOptions::default();
        let original = write(options, 0)?;
        assert!(original.contains("xSplit=\"1\"") && original.contains("ySplit=\"1\""));
        assert!(original.contains("<autoFilter "));
        options.csv.utf8_bom = false;
        assert_eq!(write(options, 1)?, original);
        for delimiter in [Delimiter::Tab, Delimiter::Pipe, Delimiter::Semicolon] {
            options.csv.delimiter = delimiter;
            assert_eq!(write(options, 1)?, original);
        }
        options.workbook.freeze = Freeze::Header;
        let header_only = write(options, 1)?;
        assert!(!header_only.contains("xSplit=") && header_only.contains("ySplit=\"1\""));
        options.workbook.freeze = Freeze::None;
        assert!(!write(options, 1)?.contains("<pane "));
        options.workbook.autofilter = false;
        let unfiltered = write(options, 1)?;
        assert!(!unfiltered.contains("<autoFilter ") && !unfiltered.contains("<pane "));
        assert_eq!(write(options, 2)?, unfiltered);
        assert_eq!(write(ExportOptions::default(), 2)?, original);
        Ok(())
    }

    #[test]
    fn rank_limits_see_late_high_scores_and_do_not_truncate_tables_or_wordcloud_inputs()
    -> Result<()> {
        let values: Vec<_> = (1..=20)
            .map(|i| {
                json!({
                    "term":format!("T{i}"), "tf":i, "rerank_logit":i,
                    "keyword":format!("K{i}"), "scope":"project", "score":i
                })
            })
            .collect();
        let tables = [
            Sheet::json("frequency_table", "词频", &values)?,
            Sheet::json("semantic_rerank", "重排", &values)?,
            Sheet::json("keyword_result", "关键词", &values)?,
        ];
        let options = ChartOptions {
            top_n: 15,
            wordcloud_limit: 2,
        };
        let figures = charts::configured(&tables, None, options)?;
        for chart in &figures[..3] {
            assert_eq!(chart.svg.matches("<title>").count(), 15, "{}", chart.key);
        }
        assert!(figures[0].svg.contains("<title>T20</title>"));
        assert!(!figures[0].svg.contains("<title>T5</title>"));
        assert!(figures[1].svg.contains("前 15 项"));
        assert!(figures[2].svg.contains("<title>K6</title>"));
        if let Some(cloud) = figures.get(3) {
            assert!(cloud.svg.matches("<title>").count() <= 2);
            assert!(!cloud.svg.contains("K18"));
        }
        let report = Report {
            title: "测试",
            summary: vec![],
            notes: vec![],
            sheets: vec![tables[0].clone()],
        };
        let formats = Formats {
            html: true,
            png: true,
            ..Default::default()
        };
        let options = ExportOptions {
            charts: options,
            preview_rows: 18,
            include_charts: false,
            ..Default::default()
        };
        let dir = tempfile::tempdir()?;
        let (files, _) =
            report.write_configured(dir.path(), formats, 96, options, None, &|| Ok(None))?;
        assert_eq!(files.len(), 2);
        let html = fs::read_to_string(dir.path().join("report.html"))?;
        assert_eq!(html.matches("<tr>").count(), 19);
        assert!(!html.contains("<svg") && html.contains("前 18 行") && html.contains("20 行"));
        assert!(dir.path().join("frequency.png").is_file());
        Ok(())
    }
}
