//! Export an immutable run without retaining all its decompressed tables.
use super::*;
use crate::output::StreamBook;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub struct StoredTable {
    pub key: String,
    pub label: String,
    pub rows: Vec<Value>,
}
pub trait ArchiveTable {
    fn sheet(&self) -> Result<Sheet<'_>>;
}
impl ArchiveTable for StoredTable {
    fn sheet(&self) -> Result<Sheet<'_>> {
        Sheet::json(&self.key, &self.label, &self.rows)
    }
}

struct Preview {
    data: StoredTable,
    count: usize,
    fields: Vec<String>,
    measures: std::sync::Arc<crate::metrics::Measures>,
}

/// Output state for a single private staging directory. The caller owns
/// decoding, progress and scheduling. Each added sheet can be dropped before
/// reading the next one, retaining only the chart and HTML preview.
pub struct ArchiveWriter<'a> {
    title: &'a str,
    summary: Vec<(&'a str, String)>,
    notes: Vec<String>,
    dir: &'a Path,
    formats: Formats,
    dpi: u32,
    book: Option<StreamBook>,
    charts: Vec<charts::Chart>,
    chart_sources: Vec<String>,
    // Sources needed only for an embedded HTML panel must not turn into
    // extra images or tables in a single-result download.
    inline: Vec<(String, charts::Chart)>,
    pages: Vec<charts::Chart>,
    preview: Vec<Preview>,
    files: Vec<PathBuf>,
    seen: HashSet<String>,
}

impl<'a> Report<'a> {
    pub fn archive<'b>(
        &'b self,
        dir: &'b Path,
        formats: Formats,
        dpi: u32,
    ) -> Result<ArchiveWriter<'b>> {
        ensure!(self.sheets.is_empty(), "已有表格，请仅提供存档数据");
        ensure!(
            !formats.png || (72..=1200).contains(&dpi),
            "图表分辨率应在 72 到 1200 DPI 之间"
        );

        Ok(ArchiveWriter {
            title: self.title,
            summary: self.summary.clone(),
            notes: self.notes.clone(),
            dir,
            formats,
            dpi,
            book: formats.xlsx.then(StreamBook::new),
            charts: vec![],
            chart_sources: vec![],
            inline: vec![],
            pages: vec![],
            preview: vec![],
            files: vec![],
            seen: HashSet::new(),
        })
    }
    /// The caller supplies an empty staging directory and the original data in
    /// table order. Hold one full table plus first-page previews and charts.
    pub fn write_archive<T: ArchiveTable>(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        tables: impl IntoIterator<Item = Result<T>>,
    ) -> Result<Vec<PathBuf>> {
        let mut archive = self.archive(dir, formats, dpi)?;
        for table in tables {
            let table = table?;
            archive.add(table.sheet()?)?;
        }
        archive.finish()
    }
}
impl ArchiveWriter<'_> {
    pub fn add(&mut self, sheet: Sheet<'_>) -> Result<()> {
        let dir = self.dir;
        let formats = self.formats;
        let Self {
            book,
            charts,
            preview,
            files,
            seen,
            ..
        } = self;
        if sheet.count == 0 {
            return Ok(());
        }
        ensure!(
            seen.insert(sheet.key.to_owned()),
            "历史记录包含重名结果表，请在产物列表中分别查看"
        );
        let write_csv = || {
            let view = Report {
                title: sheet.label,
                summary: vec![],
                notes: vec![],
                sheets: vec![sheet.clone()],
            };
            view.write(dir, Formats::csv())
        };
        if formats.csv
            && sheet.count >= 4096
            && rayon::current_thread_index().is_some()
            && rayon::current_num_threads() > 1
            && let Some(workbook) = book.as_mut()
        {
            // Both writers lend cells from the same read-only table. The
            // next table is decoded only when both output jobs have ended.
            let (paths, written) = rayon::join(write_csv, || workbook.add(&sheet));
            files.extend(paths?);
            written?;
        } else {
            if formats.csv {
                files.extend(write_csv()?);
            }
            if let Some(workbook) = book.as_mut() {
                workbook.add(&sheet)?;
            }
        }
        if formats.images() || formats.html {
            let rendered = charts::configured_with_sources(
                std::slice::from_ref(&sheet),
                None,
                ExportOptions::default(),
                formats,
                |_| {},
            )?;
            self.chart_sources
                .extend(rendered.iter().map(|_| sheet.key.to_owned()));
            charts.extend(rendered);
        }
        if formats.html {
            let preview_limit = if ReportPanel::is_sheet(sheet.key) {
                ReportPanel::MAX
            } else {
                ExportOptions::default().preview_rows
            };
            let visible = (0..sheet.count.min(preview_limit))
                .map(|i| Ok(sheet.row(i)?.into_owned()))
                .collect::<Result<Vec<_>>>()?;
            let preview_table = StoredTable {
                key: sheet.key.to_owned(),
                label: sheet.label.to_owned(),
                rows: visible,
            };
            preview.push(Preview {
                data: preview_table,
                count: sheet.count,
                fields: sheet.fields,
                measures: sheet.measures,
            });
        }

        Ok(())
    }
    /// Supply an already verified composition after the selected tables.
    pub fn add_page(&mut self, page: PanelComposition) -> Result<()> {
        if self.formats.html {
            for (key, chart) in page.children() {
                if !self.seen.contains(key) && !self.inline.iter().any(|(k, _)| k == key) {
                    self.inline.push((key.into(), chart.clone()));
                }
            }
        }
        if self.formats.images() {
            let chart = page.finish()?.into_chart();
            ensure!(
                self.seen.contains(&chart.key) && !self.pages.iter().any(|c| c.key == chart.key),
                "组合图与所选的结果表不一致"
            );
            self.pages.push(chart);
        }
        Ok(())
    }
    pub fn finish(self) -> Result<Vec<PathBuf>> {
        self.finish_checked(&|| Ok(()))
    }
    pub fn finish_checked(self, check: &(dyn Fn() -> Result<()> + Sync)) -> Result<Vec<PathBuf>> {
        self.finish_scheduled(check, &|| Ok(None))
    }
    pub fn finish_scheduled(
        self,
        check: &(dyn Fn() -> Result<()> + Sync),
        available: &Available<'_>,
    ) -> Result<Vec<PathBuf>> {
        Ok(self
            .finish_files(check, available)?
            .into_iter()
            .map(|file| file.path)
            .collect())
    }
    /// Keep the actual source of each rendered PNG for the export receipt.
    pub fn finish_files(
        self,
        check: &(dyn Fn() -> Result<()> + Sync),
        available: &Available<'_>,
    ) -> Result<Vec<OutputFile>> {
        let Self {
            book,
            mut charts,
            mut chart_sources,
            inline,
            pages,
            preview,
            mut files,
            seen,
            dir,
            formats,
            dpi,
            ..
        } = self;
        check()?;
        ensure!(
            !seen.is_empty(),
            "所选运行未保留可导出的数据表，请查看运行记录中的产物。"
        );
        if let Some(book) = book {
            let path = dir.join("tables.xlsx");
            book.finish(&path)?;
            files.push(path)
        }
        check()?;
        if formats.html {
            let mut views = vec![];
            let mut counts = HashMap::new();
            for Preview {
                data: table,
                count,
                fields,
                measures,
            } in &preview
            {
                let mut sheet = Sheet::json(&table.key, &table.label, &table.rows)?;
                sheet.fields.clone_from(fields);
                sheet.measures.clone_from(measures);
                counts.insert(table.key.as_str(), *count);
                views.push(sheet);
            }
            let path = dir.join("report.html");
            let report = Report {
                title: self.title,
                summary: self.summary,
                notes: self.notes,
                sheets: views,
            };
            let selected = charts.len();
            for (key, child) in inline {
                charts.push(child);
                chart_sources.push(key);
            }
            report.html(
                &path,
                Some((&charts, &chart_sources)),
                &counts,
                ExportOptions::default().preview_rows,
                None,
            )?;
            charts.truncate(selected);
            chart_sources.truncate(selected);
            files.push(path)
        }
        for chart in pages {
            chart_sources.push(chart.key.clone());
            charts.push(chart);
        }
        check()?;
        let mut files = files
            .into_iter()
            .map(|path| OutputFile::binary(path, None))
            .collect::<Vec<_>>();
        if formats.svg {
            let (svg, _) = Report::svg_files(dir, &charts, &chart_sources, None, check)?;
            files.extend(svg);
        }
        if formats.png {
            let (mut png, _) = Report::png_files(dir, &charts, dpi, None, None, available, check)?;
            Report::bind_chart_sources(&mut png, chart_sources)?;
            files.extend(png);
        }
        check()?;
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn summary_counts_all_rows_and_retains_late_columns() -> Result<()> {
        let root = tempfile::tempdir()?;
        let report = Report {
            title: "存档",
            notes: vec![],
            summary: vec![],
            sheets: vec![],
        };
        let rows = (0..99)
            .map(|i| {
                if i == 98 {
                    json!({"term":"last row","tf":1,"extra":true})
                } else {
                    json!({"term":i.to_string(),"tf":i+2})
                }
            })
            .collect();
        let files = report.write_archive(
            root.path(),
            Formats::all(),
            96,
            [Ok(StoredTable {
                key: "frequency_table".into(),
                label: "词频".into(),
                rows,
            })],
        )?;
        assert_eq!(files.len(), 5);
        let html = std::fs::read_to_string(root.path().join("report.html"))?;
        assert!(
            html.contains("99 行") && html.contains("<th>extra</th>") && !html.contains("last row")
        );
        let csv = std::fs::read_to_string(root.path().join("frequency_table.csv"))?;
        assert!(csv.contains("last row"));
        Ok(())
    }
}
