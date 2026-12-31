//! Opaque, best-effort references to bytes held by ExportCache. They do
//! not own any user data or point to paths in a previously published run.
use super::*;
use crate::cache::Key;

pub struct OutputFile {
    pub path: PathBuf,
    pub ticket: Option<ExportTicket>,
    pub chart_table: Option<String>,
}
impl OutputFile {
    pub(super) fn image(path: PathBuf, key: Option<Key>, source_key: &str) -> Self {
        Self {
            chart_table: Some(source_key.to_owned()),
            ..Self::binary(path, key)
        }
    }

    pub(super) fn binary(path: PathBuf, key: Option<Key>) -> Self {
        Self {
            path,
            ticket: key.map(|key| ExportTicket {
                key,
                html: false,
                panels: false,
            }),
            chart_table: None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ExportTicket {
    key: Key,
    html: bool,
    panels: bool,
}
impl ExportTicket {
    /// Only use after establishing an exact input and plan match. False
    /// means eviction or a failed integrity check. Then regenerate normally.
    pub fn restore(&self, cache: &ExportCache, path: &Path, meta: &Report<'_>) -> Result<bool> {
        if self.html {
            let Some(body) = cache.lookup(self.key) else {
                return Ok(false);
            };
            let mut file = BufWriter::new(File::create_new(path)?);
            meta.html_header(&mut file, self.panels)?;
            file.write_all(&body)?;
            file.flush()?;
            Ok(true)
        } else {
            cache.restore(self.key, path)
        }
    }
}

impl ExportTicket {
    pub(super) fn html(
        body: Option<Box<[u8]>>,
        cache: Option<&ExportCache>,
        panels: bool,
    ) -> Option<Self> {
        Some(ExportTicket {
            key: cache?.remember_html_body(body?)?,
            html: true,
            panels,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reissue_from_private_bytes_rebuilds_the_html_header() -> Result<()> {
        let origin = tempfile::tempdir()?;
        let copy = tempfile::tempdir()?;
        let mut cache = ExportCache::default();
        cache.begin("a", false);
        let rows = [serde_json::json!({"term":"<记录>","tf":11})];
        let mut sheet = Report {
            title: "首轮",
            summary: vec![("耗时", "63 ms".into())],
            notes: vec!["run_A".into()],
            sheets: vec![Sheet::json("frequency_table", "词频", &rows)?],
        };
        let (files, _) = sheet.write_prepared(origin.path(), Formats::all(), 140, Some(&cache))?;
        assert_eq!(files.len(), 5);
        sheet.title = "使用缓存";
        sheet.summary = vec![("耗时", "0 ms".into())];
        sheet.notes = vec!["run_B <x>".into()];
        sheet.sheets.clear();
        for file in &files {
            let ticket = file.ticket.expect("cacheable output");
            let path = copy.path().join(file.path.file_name().unwrap());
            let data = fs::read(&file.path)?;
            fs::write(&file.path, b"edited")?;
            assert!(ticket.restore(&cache, &path, &sheet)?);
            if path.extension().unwrap() == "html" {
                let html = fs::read_to_string(&path)?;
                for s in [
                    "run_B &lt;x&gt;",
                    "使用缓存",
                    "0 ms",
                    "&lt;记录&gt;",
                    "<svg",
                ] {
                    assert!(html.contains(s), "{s}")
                }
                for s in ["run_A", "首轮", "63 ms"] {
                    assert!(!html.contains(s))
                }
            } else {
                assert_eq!(data, fs::read(&path)?);
            }
            assert!(ticket.restore(&cache, &path, &sheet).is_err());
            assert_eq!(fs::read(&file.path)?, b"edited");
        }
        cache.begin("b", true);
        for file in files {
            let path = copy.path().join("empty");
            assert!(!file.ticket.unwrap().restore(&cache, &path, &sheet)?);
            assert!(!path.exists());
        }
        Ok(())
    }
}
