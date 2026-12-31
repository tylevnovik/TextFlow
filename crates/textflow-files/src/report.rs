mod options;
mod panels;
pub use panels::{PanelComposition, PanelFigure, ReportPanel};
mod reissue;
use crate::{
    Sheet,
    cache::{ExportCache, Fingerprint},
    charts::{self, clip, escape},
    output::{csv_with_options, workbook_with_options},
    value_text,
};
use anyhow::{Result, ensure};
pub use options::{ChartOptions, CsvOptions, ExportOptions, Freeze, WorkbookOptions};
pub use reissue::{ExportTicket, OutputFile};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

type Available<'a> = dyn Fn() -> Result<Option<u64>> + Sync + 'a;
pub(crate) const PREVIEW_CELL_CHARS: usize = 90;

/// With no live reading keep the existing high-DPI fallback. One slot is
/// always allowed to probe a cache hit, which needs no raster allocation.
fn raster_slots(dpi: u32, workers: usize, available: Option<u64>, needed: u64) -> usize {
    let limit = available.map_or(if dpi <= 420 { 3 } else { 1 }, |free| {
        usize::try_from(free / needed).unwrap_or(usize::MAX)
    });
    limit.min(workers).max(1)
}

// A whole batch of thumbnails can consume less than a single standard
// publication raster. In that case leave scheduling to the pool. Always
// obey the live memory budget, including at non-default print sizes.
fn batch_slots(
    dpi: u32,
    workers: usize,
    share: Option<usize>,
    remaining: usize,
    available: Option<u64>,
    widest: u64,
) -> usize {
    let possible = workers.min(remaining);
    let cap = if widest.saturating_mul(possible as u64) <= charts::png_workspace(320) {
        possible
    } else {
        share.map_or(possible, |n| n.clamp(1, possible))
    };
    raster_slots(dpi, cap, available, widest)
}
#[derive(Default, Clone, Copy)]
pub struct Formats {
    pub csv: bool,
    pub xlsx: bool,
    pub html: bool,
    pub png: bool,
    pub svg: bool,
}
impl Formats {
    pub fn images(self) -> bool {
        self.png || self.svg
    }
    pub fn all() -> Self {
        Self {
            csv: true,
            xlsx: true,
            html: true,
            png: true,
            svg: true,
        }
    }
    pub fn csv() -> Self {
        Self {
            csv: true,
            ..Default::default()
        }
    }
}

pub struct Report<'a> {
    pub title: &'a str,
    pub summary: Vec<(&'a str, String)>,
    pub notes: Vec<String>,
    pub sheets: Vec<Sheet<'a>>,
}

impl Report<'_> {
    /// The caller supplies a fresh staging folder. Keys, not titles or user
    /// content, form filenames. Existing files are never overwritten.
    pub fn write(&self, dir: &Path, formats: Formats) -> Result<Vec<PathBuf>> {
        self.write_scaled(dir, formats, 320)
    }
    pub fn write_scaled(&self, dir: &Path, formats: Formats, dpi: u32) -> Result<Vec<PathBuf>> {
        self.write_reusing(dir, formats, dpi, None)
            .map(|(paths, _)| paths)
    }

    /// Reuse only fully matching file contents, always in a new directory.
    /// HTML carries per-run details and is regenerated on each write.
    pub fn write_reusing(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        cache: Option<&ExportCache>,
    ) -> Result<(Vec<PathBuf>, usize)> {
        self.write_prepared(dir, formats, dpi, cache)
            .map(|(files, hits)| (files.into_iter().map(|f| f.path).collect(), hits))
    }
    /// Also return session-scoped references to reproducible file contents.
    pub fn write_prepared(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        cache: Option<&ExportCache>,
    ) -> Result<(Vec<OutputFile>, usize)> {
        self.write_scheduled(dir, formats, dpi, cache, &|| Ok(None))
    }
    /// The host has already subtracted its system reserve. Refresh between
    /// raster groups since other output formats may be running concurrently.
    pub fn write_scheduled(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        cache: Option<&ExportCache>,
        available: &Available<'_>,
    ) -> Result<(Vec<OutputFile>, usize)> {
        self.write_configured(
            dir,
            formats,
            dpi,
            ExportOptions::default(),
            cache,
            available,
        )
    }
    /// Write one node's output with its own formatting and cache identity.
    pub fn write_configured(
        &self,
        dir: &Path,
        formats: Formats,
        dpi: u32,
        options: ExportOptions,
        cache: Option<&ExportCache>,
        available: &Available<'_>,
    ) -> Result<(Vec<OutputFile>, usize)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        options.validate(formats)?;
        let hits = AtomicUsize::new(0);
        ensure!(
            !formats.png || (72..=1200).contains(&dpi),
            "图表分辨率应在 72 到 1200 DPI 之间"
        );
        // Never create a separate global Rayon pool. Keep HTML and PNG in one
        // branch so they share a single chart layout and typography pass.
        let parallel = rayon::current_thread_index().is_some();
        let mut files = Vec::new();
        if parallel
            && (formats.csv as usize
                + formats.xlsx as usize
                + (formats.html || formats.images()) as usize)
                > 1
        {
            use rayon::prelude::*;
            let work = [
                Formats {
                    csv: formats.csv,
                    ..Default::default()
                },
                Formats {
                    xlsx: formats.xlsx,
                    ..Default::default()
                },
                Formats {
                    png: formats.png,
                    svg: formats.svg,
                    html: formats.html,
                    ..Default::default()
                },
            ];
            let results = work
                .into_par_iter()
                .map(|fmt| self.write_configured(dir, fmt, dpi, options, cache, available))
                .collect::<Result<Vec<_>>>()?;
            let mut total = 0;
            for (paths, n) in results {
                files.extend(paths);
                total += n
            }
            return Ok((files, total));
        }
        if formats.csv {
            // The cache lives for one worker session. Include all per-format
            // settings in both its layout hint and complete data fingerprint.
            let tag = format!("csv:{:?}", options.csv);
            let save = |&table: &&Sheet<'_>| -> Result<OutputFile> {
                table.checkpoint()?;
                ensure!(
                    !table.key.is_empty()
                        && table
                            .key
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
                    "无效表格标识"
                );
                let path = dir.join(format!("{}.csv", table.key));
                let mut ticket = None;
                if let Some(cache) = cache.filter(|_| table.count <= 4_000_000) {
                    let (key, hit) =
                        cache.tabular(&tag, std::slice::from_ref(table), &path, || {
                            csv_with_options(table, &path, options.csv)
                        })?;
                    ticket = Some(key);
                    if hit {
                        hits.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    csv_with_options(table, &path, options.csv)?;
                }
                Ok(OutputFile::binary(path, ticket))
            };
            let tables = self
                .sheets
                .iter()
                .filter(|s| s.count > 0)
                .collect::<Vec<_>>();
            if parallel && tables.len() > 2 {
                use rayon::prelude::*;
                files.extend(tables.par_iter().map(save).collect::<Result<Vec<_>>>()?);
            } else {
                for sheet in &tables {
                    files.push(save(sheet)?)
                }
            }
        }
        if formats.xlsx {
            for table in &self.sheets {
                table.checkpoint()?;
            }
            let path = dir.join("tables.xlsx");
            let mut ticket = None;
            if let Some(cache) =
                cache.filter(|_| self.sheets.iter().map(|s| s.count).sum::<usize>() <= 6_000_000)
            {
                let tag = format!("xlsx:{:?}", options.workbook);
                let (key, hit) = cache.tabular(&tag, &self.sheets, &path, || {
                    workbook_with_options(&self.sheets, &path, options.workbook)
                })?;
                ticket = Some(key);
                if hit {
                    hits.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                workbook_with_options(&self.sheets, &path, options.workbook)?;
            }
            files.push(OutputFile::binary(path, ticket));
        }
        if formats.html || formats.images() {
            let mut sources = vec![];
            let charts = if formats.images() || options.include_charts {
                charts::configured_with_sources(&self.sheets, cache, options, formats, |key| {
                    sources.push(key.to_owned());
                })?
            } else {
                vec![]
            };
            if formats.html {
                let path = dir.join("report.html");
                let embedded = options
                    .include_charts
                    .then_some((&charts[..], &sources[..]));
                let ticket = self.html(
                    &path,
                    embedded,
                    &Default::default(),
                    options.preview_rows,
                    cache,
                )?;
                files.push(OutputFile {
                    path,
                    ticket,
                    chart_table: None,
                });
            }
            if formats.svg {
                let (svg, n) = Self::svg_files(dir, &charts, &sources, cache, &|| {
                    for s in &self.sheets {
                        s.checkpoint()?;
                    }
                    Ok(())
                })?;
                hits.fetch_add(n, Ordering::Relaxed);
                files.extend(svg);
            }
            if formats.png {
                let (mut png, n) = Self::png_files(
                    dir,
                    &charts,
                    dpi,
                    cache,
                    options.raster_workers,
                    available,
                    &|| {
                        for sheet in &self.sheets {
                            sheet.checkpoint()?;
                        }
                        Ok(())
                    },
                )?;
                hits.fetch_add(n, Ordering::Relaxed);
                Self::bind_chart_sources(&mut png, sources)?;
                files.extend(png);
            }
        }
        Ok((files, hits.into_inner()))
    }
    // png_files preserves chart order across parallel batches. A single
    // source may produce zero, one, or several differently named images.
    fn bind_chart_sources(png: &mut [OutputFile], sources: Vec<String>) -> Result<()> {
        ensure!(png.len() == sources.len(), "图表与数据表清单不一致");
        for (file, key) in png.iter_mut().zip(sources) {
            file.chart_table = Some(key);
        }
        Ok(())
    }
    fn svg_files(
        dir: &Path,
        charts: &[charts::Chart],
        sources: &[String],
        cache: Option<&ExportCache>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Vec<OutputFile>, usize)> {
        ensure!(charts.len() == sources.len(), "图表与数据表清单不一致");
        let mut files = Vec::with_capacity(charts.len());
        let mut reused = 0;
        for (chart, source) in charts.iter().zip(sources) {
            check()?;
            let path = dir.join(format!("{}.svg", chart.key));
            let render = || -> Result<()> {
                File::create_new(&path)?.write_all(chart.svg.as_bytes())?;
                Ok(())
            };
            let ticket = if let Some(cache) = cache {
                let key = Fingerprint::svg(&chart.svg);
                reused += usize::from(cache.write(key, &path, render)?);
                Some(key)
            } else {
                render()?;
                None
            };
            let mut file = OutputFile::binary(path, ticket);
            file.chart_table = Some(source.clone());
            files.push(file);
        }
        Ok((files, reused))
    }
    fn png_files(
        dir: &Path,
        charts: &[charts::Chart],
        dpi: u32,
        cache: Option<&ExportCache>,
        worker_limit: Option<usize>,
        available: &Available<'_>,
        check: &(dyn Fn() -> Result<()> + Sync),
    ) -> Result<(Vec<OutputFile>, usize)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut files = Vec::new();
        let hits = AtomicUsize::new(0);
        let draw = |chart: &charts::Chart| -> Result<OutputFile> {
            check()?;
            let path = dir.join(format!("{}.png", chart.key));
            let render = || {
                if let Some(bytes) = available()? {
                    let needed = chart.workspace(dpi);
                    ensure!(
                        bytes >= needed,
                        "绘制一张 {dpi} DPI 图表预计需要 {} MiB，扣除系统预留后只剩 {} MiB。请释放内存或降低导出分辨率。",
                        needed.div_ceil(1 << 20),
                        bytes / (1 << 20)
                    );
                }
                charts::png(chart, &path, dpi)
            };
            let mut ticket = None;
            if let Some(cache) = cache {
                let key = Fingerprint::png(&chart.svg, dpi);
                ticket = Some(key);
                if cache.write(key, &path, render)? {
                    hits.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                render()?;
            }
            Ok(OutputFile::binary(path, ticket))
        };
        // Stay inside the caller's pool. Never start the global pool.
        let workers = rayon::current_thread_index().map_or(1, |_| rayon::current_num_threads());
        let mut pending = charts;
        while !pending.is_empty() {
            // Upper bound across just this prospective batch. A wide print
            // in the queue must not overcommit memory held by its siblings.
            let widest = pending
                .iter()
                .take(workers)
                .map(|c| c.workspace(dpi))
                .max()
                .unwrap_or(1);
            let slots = batch_slots(
                dpi,
                workers,
                worker_limit,
                pending.len(),
                available()?,
                widest,
            );
            let (group, rest) = pending.split_at(slots);
            if let [one] = group {
                files.push(draw(one)?);
            } else {
                use rayon::prelude::*;
                files.extend(group.par_iter().map(draw).collect::<Result<Vec<_>>>()?);
            }
            pending = rest;
        }

        Ok((files, hits.into_inner()))
    }
    fn html_header(&self, file: &mut impl Write, panels: bool) -> Result<()> {
        let title = escape(self.title);
        write!(
            file,
            r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>{title} · TextFlow Studio</title><style>{}</style></head><body><main>
<header><div class="brand"><i></i> TextFlow Studio</div><h1>{title}</h1><dl>"#,
            include_str!("report.css")
        )?;
        for (field, value) in &self.summary {
            write!(
                file,
                "<div><dt>{}</dt><dd>{}</dd></div>",
                escape(field),
                escape(value)
            )?;
        }
        write!(file, "</dl></header>")?;
        if !self.notes.is_empty() {
            // The warning on an explicitly confirmed partial run always
            // remains visible. Native details works offline without scripts.
            let collapse = panels && !self.notes.iter().any(|n| n.contains("部分完成"));
            if collapse {
                write!(
                    file,
                    r#"<details class="notes run"><summary>运行信息和分析说明</summary>"#
                )?;
            } else {
                write!(file, "<section class=\"notes\"><h2>分析说明</h2>")?;
            }
            for note in &self.notes {
                write!(file, "<p>{}</p>", escape(note))?;
            }
            write!(
                file,
                "{}",
                if collapse { "</details>" } else { "</section>" }
            )?;
        }
        Ok(())
    }

    fn html(
        &self,
        path: &Path,
        figures: Option<(&[charts::Chart], &[String])>,
        counts: &std::collections::HashMap<&str, usize>,
        preview_rows: usize,
        cache: Option<&ExportCache>,
    ) -> Result<Option<ExportTicket>> {
        let mut header = BufWriter::new(File::create_new(path)?);
        let panels = self.sheets.iter().any(|s| ReportPanel::is_sheet(s.key));
        self.html_header(&mut header, panels)?;
        // Keep only the body. Notes, timing and title belong to one run.
        let limit = if cache.is_some() {
            crate::cache::MAX_ITEM
        } else {
            0
        };
        let mut file = BufWriter::new(crate::LimitedCopy::new(header, limit));
        if let Some((charts, sources)) = figures {
            panels::write(&mut file, &self.sheets, charts, sources)?;
        }
        write!(
            file,
            "<h2>结果表</h2><p>每张表展示前 {preview_rows} 行，长文本在此处省略。表头右侧显示完整行数。</p>"
        )?;
        for (index, table) in self.sheets.iter().filter(|t| t.count > 0).enumerate() {
            write!(
                file,
                "<section id=\"data-{index}\"><div class=\"cap\"><h3>{}</h3><b>{} 行</b></div><div class=\"scroll\" tabindex=\"0\"><table><thead><tr>",
                escape(table.label),
                counts.get(table.key).copied().unwrap_or(table.count)
            )?;
            let plot = charts::figure::scene::table_fields(table.key, &table.row(0)?["view_spec"]);
            let all;
            let fields = if plot.is_empty() {
                all = table
                    .fields
                    .iter()
                    .map(|k| (k.as_str(), k.as_str()))
                    .collect::<Vec<_>>();
                all.as_slice()
            } else {
                plot
            };
            for &(_, name) in fields {
                write!(file, "<th>{}</th>", escape(name))?;
            }
            write!(file, "</tr></thead><tbody>")?;
            for i in 0..table.count.min(preview_rows) {
                let row = table.row(i)?;
                write!(file, "<tr>")?;
                for &(key, _) in fields {
                    let cell = &row[key];
                    let v = if let Some(x) = cell.as_f64().filter(|_| cell.is_f64()) {
                        format!("{x:.6}")
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_string()
                    } else {
                        value_text(cell)
                    };
                    write!(file, "<td>{}</td>", escape(&clip(&v, PREVIEW_CELL_CHARS)))?;
                }
                write!(file, "</tr>")?;
            }
            write!(file, "</tbody></table></div>")?;
            if fields
                .iter()
                .any(|(key, _)| table.measures.contains_key(*key))
            {
                write!(
                    file,
                    "<details class=\"metrics\"><summary>指标、单位与分母</summary><dl>"
                )?;
                for &(key, _) in fields {
                    if let Some(metric) = table.measures.get(key) {
                        write!(
                            file,
                            "<dt>{}</dt><dd>{}</dd>",
                            escape(key),
                            escape(&metric.explanation())
                        )?;
                    }
                }
                write!(file, "</dl></details>")?;
            }
            write!(file, "</section>")?;
        }
        writeln!(
            file,
            "<footer>TextFlow Studio · 离线分析报告</footer></main></body></html>"
        )?;
        file.flush()?;
        Ok(ExportTicket::html(file.get_mut().take(), cache, panels))
    }
}

mod saved;
pub use saved::{ArchiveTable, ArchiveWriter, StoredTable};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn raster_width_follows_dpi_and_available_bytes_and_preserves_cache_hits() -> Result<()> {
        let frame = charts::png_workspace(320);
        let small = charts::png_workspace(96);
        assert_eq!(batch_slots(320, 4, Some(2), 5, Some(frame * 10), frame), 2);
        assert_eq!(batch_slots(320, 4, None, 5, Some(frame * 10), frame), 4);
        assert_eq!(batch_slots(96, 4, Some(2), 5, Some(frame * 10), small), 4);
        assert_eq!(batch_slots(96, 4, Some(2), 5, Some(small), small), 1);
        assert_eq!(batch_slots(96, 4, Some(2), 5, Some(frame * 10), frame), 2);
        assert_eq!(frame, 1800 * 1110 * 8 + (1 << 20));
        assert_eq!(
            raster_slots(320, 16, Some(frame * 11), charts::png_workspace(320)),
            11
        );
        assert_eq!(
            raster_slots(320, 4, Some(frame * 11), charts::png_workspace(320)),
            4
        );
        assert_eq!(
            raster_slots(320, 16, Some(frame * 3 - 1), charts::png_workspace(320)),
            2
        );
        assert_eq!(
            raster_slots(1200, 16, Some(frame * 11), charts::png_workspace(1200)),
            1
        );
        assert_eq!(raster_slots(320, 16, None, charts::png_workspace(320)), 3);
        assert_eq!(raster_slots(1200, 16, None, charts::png_workspace(1200)), 1);
        let d = tempfile::tempdir()?;
        let rows = [json!({"term":"统计","tf":12})];
        let table = Report {
            title: "分析",
            summary: vec![],
            notes: vec![],
            sheets: vec![Sheet::json("frequency_table", "词频", &rows)?],
        };
        let format = Formats {
            png: true,
            ..Default::default()
        };
        let mut cache = ExportCache::default();
        cache.begin("doc", false);
        let denied = table.write_scheduled(d.path(), format, 100, Some(&cache), &|| Ok(Some(0)));
        assert!(denied.err().is_some_and(|e| e.to_string().contains("DPI")));
        assert!(d.path().read_dir()?.next().is_none());
        let (files, hits) = table.write_scheduled(d.path(), format, 100, Some(&cache), &|| {
            Ok(Some(charts::png_workspace(100)))
        })?;
        assert_eq!((files.len(), hits), (1, 0));
        cache.begin("doc", true);
        let other = tempfile::tempdir()?;
        let (copied, hits) =
            table.write_scheduled(other.path(), format, 100, Some(&cache), &|| Ok(Some(0)))?;
        assert_eq!(hits, 1);
        assert_eq!(
            std::fs::read(&files[0].path)?,
            std::fs::read(&copied[0].path)?
        );
        Ok(())
    }
    #[test]
    fn cache_follows_actual_data_and_never_reopens_user_files() -> Result<()> {
        use std::fs;
        let root = tempfile::tempdir()?;
        let dir = |name: &str| -> Result<PathBuf> {
            let p = root.path().join(name);
            fs::create_dir(&p)?;
            Ok(p)
        };
        let mut cache = ExportCache::default();
        cache.begin("a", false);
        let entries = [json!({"term":"城市","tf":11})];
        let changed = [json!({"term":"知识","tf":11})];
        let mut v = Report {
            title: "论文",
            summary: vec![],
            notes: vec!["初次运行".into()],
            sheets: vec![Sheet::json("frequency_table", "词频", &entries)?],
        };
        let first = dir("one")?;
        assert_eq!(
            v.write_reusing(&first, Formats::all(), 160, Some(&cache))?
                .1,
            0
        );
        let path = first.join("frequency_table.csv");
        let original = fs::read(&path)?;
        fs::write(&path, "手工修改")?;
        cache.begin("a", true);
        let next = dir("two")?;
        v.notes = vec!["再次运行".into()];
        assert_eq!(
            v.write_reusing(&next, Formats::all(), 160, Some(&cache))?.1,
            4
        );
        assert_eq!(fs::read(next.join("frequency_table.csv"))?, original);
        assert_eq!(fs::read_to_string(&path)?, "手工修改");
        let html = fs::read_to_string(next.join("report.html"))?;
        assert!(html.contains("再次运行") && !html.contains("初次运行"));
        assert!(
            v.write_reusing(&next, Formats::all(), 160, Some(&cache))
                .is_err()
        );
        assert_eq!(
            v.write_reusing(&dir("three")?, Formats::all(), 240, Some(&cache))?
                .1,
            3
        );
        v.sheets = vec![Sheet::json("frequency_table", "词频", &changed)?];
        assert_eq!(
            v.write_reusing(&dir("four")?, Formats::all(), 240, Some(&cache))?
                .1,
            0
        );
        cache.begin("b", true);
        assert_eq!(
            v.write_reusing(&dir("five")?, Formats::csv(), 240, Some(&cache))?
                .1,
            0
        );
        Ok(())
    }
    #[test]
    fn native_reports_are_local_escaped_and_have_all_formats() {
        let path = tempfile::tempdir().unwrap();
        let entries = [json!({"term":"<script>x</script>&中文","tf":23})];
        let view = Report {
            title: "城市 & 技术",
            summary: vec![("语料", "14".into())],
            notes: vec!["<img onerror=1>".into()],
            sheets: vec![Sheet::json("frequency_table", "词频", &entries).unwrap()],
        };
        let exported = view.write(path.path(), Formats::all()).unwrap();
        assert_eq!(exported.len(), 5);
        let html = std::fs::read_to_string(path.path().join("report.html")).unwrap();
        assert!(html.contains("&amp;中文") && html.contains("<svg") && html.contains("&lt;img"));
        assert!(!html.contains("<script>") && !html.contains("<img "));
        let png = std::fs::read(path.path().join("frequency.png")).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(view.write(path.path(), Formats::all()).is_err());
        let scaled = tempfile::tempdir().unwrap();
        let fmt = Formats {
            png: true,
            ..Default::default()
        };
        view.write_scaled(scaled.path(), fmt, 160).unwrap();
        let bytes = std::fs::read(scaled.path().join("frequency.png")).unwrap();
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 900);
        let info = bytes.windows(4).position(|chunk| chunk == b"pHYs").unwrap();
        assert_eq!(
            u32::from_be_bytes(bytes[info + 4..info + 8].try_into().unwrap()),
            6299
        );
        assert!(view.write_scaled(scaled.path(), fmt, 20000).is_err());
        let invalid = Report {
            title: "",
            summary: vec![],
            notes: vec![],
            sheets: vec![Sheet::json("../outside", "bad", &entries).unwrap()],
        };
        assert!(invalid.write(path.path(), Formats::csv()).is_err());
    }
}
