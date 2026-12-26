mod reissue;
use crate::{
    Sheet,
    cache::{ExportCache, Fingerprint},
    charts::{self, clip, escape},
    value_text, write_csv, write_workbook,
};
use anyhow::{Result, ensure};
pub use reissue::{ExportTicket, OutputFile};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Default, Clone, Copy)]
pub struct Formats {
    pub csv: bool,
    pub xlsx: bool,
    pub html: bool,
    pub png: bool,
}
impl Formats {
    pub fn all() -> Self {
        Self {
            csv: true,
            xlsx: true,
            html: true,
            png: true,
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
        use std::sync::atomic::{AtomicUsize, Ordering};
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
                + (formats.html || formats.png) as usize)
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
                    html: formats.html,
                    ..Default::default()
                },
            ];
            let results = work
                .into_par_iter()
                .map(|fmt| self.write_prepared(dir, fmt, dpi, cache))
                .collect::<Result<Vec<_>>>()?;
            let mut total = 0;
            for (paths, n) in results {
                files.extend(paths);
                total += n
            }
            return Ok((files, total));
        }
        if formats.csv {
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
                        cache.tabular("csv", std::slice::from_ref(table), &path, || {
                            write_csv(table, &path)
                        })?;
                    ticket = Some(key);
                    if hit {
                        hits.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    write_csv(table, &path)?;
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
                let (key, hit) = cache.tabular("xlsx", &self.sheets, &path, || {
                    write_workbook(&self.sheets, &path)
                })?;
                ticket = Some(key);
                if hit {
                    hits.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                write_workbook(&self.sheets, &path)?;
            }
            files.push(OutputFile::binary(path, ticket));
        }
        if formats.html || formats.png {
            let charts = charts::build(&self.sheets, cache)?;
            if formats.html {
                let path = dir.join("report.html");
                let ticket = self.html(&path, &charts, &Default::default(), cache)?;
                files.push(OutputFile { path, ticket });
            }
            if formats.png {
                let (png, n) = Self::png_files(dir, &charts, dpi, cache, &|| {
                    for sheet in &self.sheets {
                        sheet.checkpoint()?;
                    }
                    Ok(())
                })?;
                hits.fetch_add(n, Ordering::Relaxed);
                files.extend(png);
            }
        }
        Ok((files, hits.into_inner()))
    }
    fn png_files(
        dir: &Path,
        charts: &[charts::Chart],
        dpi: u32,
        cache: Option<&ExportCache>,
        check: &(dyn Fn() -> Result<()> + Sync),
    ) -> Result<(Vec<OutputFile>, usize)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut files = Vec::new();
        let hits = AtomicUsize::new(0);
        let draw = |chart: &charts::Chart| -> Result<OutputFile> {
            check()?;
            let path = dir.join(format!("{}.png", chart.key));
            let mut ticket = None;
            if let Some(cache) = cache {
                let key = Fingerprint::png(&chart.svg, dpi);
                ticket = Some(key);
                if cache.write(key, &path, || charts::png(chart, &path, dpi))? {
                    hits.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                charts::png(chart, &path, dpi)?;
            }
            Ok(OutputFile::binary(path, ticket))
        };
        // Only fan out inside the caller's pool. Do not start Rayon's
        // global pool. Bound transient RGBA allocations for high DPI.
        if rayon::current_thread_index().is_some() && dpi <= 420 && charts.len() > 1 {
            use rayon::prelude::*;
            for group in charts.chunks(3) {
                files.extend(group.par_iter().map(draw).collect::<Result<Vec<_>>>()?);
            }
        } else {
            for chart in charts {
                files.push(draw(chart)?);
            }
        }

        Ok((files, hits.into_inner()))
    }
    fn html_header(&self, file: &mut impl Write) -> Result<()> {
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
            write!(file, "<section class=\"notes\"><h2>分析说明</h2>")?;
            for note in &self.notes {
                write!(file, "<p>{}</p>", escape(note))?;
            }
            write!(file, "</section>")?;
        }
        Ok(())
    }

    fn html(
        &self,
        path: &Path,
        charts: &[charts::Chart],
        counts: &std::collections::HashMap<&str, usize>,
        cache: Option<&ExportCache>,
    ) -> Result<Option<ExportTicket>> {
        let mut header = BufWriter::new(File::create_new(path)?);
        self.html_header(&mut header)?;
        // Keep only the body. Notes, timing and title belong to one run.
        let limit = if cache.is_some() {
            crate::cache::MAX_ITEM
        } else {
            0
        };
        let mut file = BufWriter::new(crate::LimitedCopy::new(header, limit));
        if !charts.is_empty() {
            write!(file, "<div class=\"plots\">")?;
            for chart in charts {
                write!(file, "<figure>{}</figure>", chart.svg)?;
            }
            write!(file, "</div>")?;
        }
        write!(
            file,
            "<h2>结果表</h2><p>每张表展示前 12 行，长文本在此处省略。表头右侧显示完整行数。</p>"
        )?;
        for table in self.sheets.iter().filter(|t| t.count > 0) {
            write!(
                file,
                "<section><div class=\"cap\"><h3>{}</h3><b>{} 行</b></div><div class=\"scroll\" tabindex=\"0\"><table><thead><tr>",
                escape(table.label),
                counts.get(table.key).copied().unwrap_or(table.count)
            )?;
            for name in &table.fields {
                write!(file, "<th>{}</th>", escape(name))?;
            }
            write!(file, "</tr></thead><tbody>")?;
            for i in 0..table.count.min(12) {
                let row = table.row(i)?;
                write!(file, "<tr>")?;
                for key in &table.fields {
                    let cell = &row[key];
                    let v = if let Some(x) = cell.as_f64().filter(|_| cell.is_f64()) {
                        format!("{x:.6}")
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_string()
                    } else {
                        value_text(cell)
                    };
                    write!(file, "<td>{}</td>", escape(&clip(&v, 90)))?;
                }
                write!(file, "</tr>")?;
            }
            write!(file, "</tbody></table></div></section>")?;
        }
        writeln!(
            file,
            "<footer>TextFlow Studio · 离线分析报告</footer></main></body></html>"
        )?;
        file.flush()?;
        Ok(ExportTicket::html(file.get_mut().take(), cache))
    }
}

mod saved;
pub use saved::{ArchiveTable, ArchiveWriter, StoredTable};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
            3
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
            2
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
        assert_eq!(exported.len(), 4);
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
