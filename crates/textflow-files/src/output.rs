//! Tabular export. The analysis holds typed tables, not a second JSON tree.
//! Only the current row and the small report previews need materializing.
use super::{CsvOptions, Freeze, WorkbookOptions, value_text};
mod compressed;
mod flat;
use anyhow::{Context, Result, ensure};
pub use flat::Cell;
use rust_xlsxwriter::{Format, Workbook, Worksheet};
use serde::Serialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

type Fetch<'a> = dyn Fn(usize) -> Result<Cow<'a, Value>> + Send + Sync + 'a;
type Stream<'a> = dyn Fn(&mut dyn Write) -> Result<()> + Send + Sync + 'a;
type Checkpoint<'a> = &'a (dyn Fn() -> Result<()> + Sync);
type SharedDigest = std::sync::Arc<std::sync::OnceLock<Result<[u8; 32], String>>>;
const CHECK_INTERVAL: usize = 2048;

// The caller's typed serializer buffers on its side of this interface.
// Check only once per output block, not for every JSON field.
struct Checked<'a>(&'a mut dyn Write, Checkpoint<'a>);
impl Write for Checked<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        (self.1)().map_err(std::io::Error::other)?;
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

// Buffer on the typed side of the stream. Serde writes tiny byte slices for
// JSON separators, numbers, string chunks and field names. Only pass full
// blocks through the erased writer interface.
fn stream<T: Serialize + Sync>(records: &[T], target: &mut dyn Write) -> Result<()> {
    let mut buf = BufWriter::with_capacity(if records.len() < 128 { 4096 } else { 65536 }, target);
    serde_json::to_writer(&mut buf, records)?;
    buf.flush()?;
    Ok(())
}

#[derive(Clone)]
pub struct Sheet<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub fields: Vec<String>,
    /// Display metadata only. It must never affect the row stream or CSV/XLSX identity.
    pub measures: std::sync::Arc<crate::metrics::Measures>,
    pub count: usize,
    row: std::sync::Arc<Fetch<'a>>,
    stream: std::sync::Arc<Stream<'a>>,
    scan: Option<flat::Scan<'a>>,
    pub(crate) chart_rows: std::ops::Range<usize>,
    digest: SharedDigest,
    check: Option<Checkpoint<'a>>,
}

impl<'a> Sheet<'a> {
    /// For fixed-schema serializable structs, use the first row for the header.
    pub fn typed<T: Serialize + Sync>(
        key: &'a str,
        label: &'a str,
        records: &'a [T],
    ) -> Result<Self> {
        let fields = if let Some(row) = records.first() {
            serde_json::to_value(row)?
                .as_object()
                .context("表格行需要具名列")?
                .keys()
                .cloned()
                .collect()
        } else {
            vec![]
        };
        Ok(Self {
            key,
            label,
            measures: crate::metrics::known(key, &fields).into(),
            fields,
            count: records.len(),
            chart_rows: 0..records.len(),
            scan: None,
            check: None,
            digest: Default::default(),
            stream: std::sync::Arc::new(move |writer| stream(records, writer)),
            row: std::sync::Arc::new(move |i| Ok(Cow::Owned(serde_json::to_value(&records[i])?))),
        })
    }
    /// Dynamic tables can have additional fields in later rows.
    pub fn json(key: &'a str, label: &'a str, records: &'a [Value]) -> Result<Self> {
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for row in records {
            for key in row.as_object().context("表格行需要具名列")?.keys() {
                if seen.insert(key) {
                    fields.push(key.clone());
                }
            }
        }
        Ok(Self {
            key,
            label,
            measures: crate::metrics::known(key, &fields).into(),
            fields,
            count: records.len(),
            chart_rows: 0..records.len(),
            scan: None,
            check: None,
            digest: Default::default(),
            stream: std::sync::Arc::new(move |writer| stream(records, writer)),
            row: std::sync::Arc::new(move |i| Ok(Cow::Borrowed(&records[i]))),
        })
    }
    /// Restore the producer's column order, including wholly absent columns.
    /// Old manifests may omit fields that occur in the rows. Keep those at the
    /// end in their original order. Never rewrite the JSON stream or digest.
    pub fn with_declared_columns(mut self, columns: &[String]) -> Self {
        if !columns.is_empty() && columns != self.fields {
            let mut seen = HashSet::new();
            self.fields = columns
                .iter()
                .chain(&self.fields)
                .filter(|key| seen.insert(key.as_str()))
                .cloned()
                .collect();
        }
        self
    }

    /// Project original row numbers in the caller's order. Retain the complete
    /// source schema even if the selected rows have no value in a column.
    /// A scan over the unfiltered backing storage cannot be reused here.
    pub fn select_rows(mut self, rows: &[usize]) -> Result<Self> {
        ensure!(
            !rows.is_empty() && rows.len() <= self.count,
            "请选择有效的数据行"
        );
        let mut seen = HashSet::with_capacity(rows.len());
        for &i in rows {
            ensure!(
                i < self.count && seen.insert(i),
                "选集包含越界或重复行，请重新选择"
            );
        }
        let indices = rows.to_vec();
        let source = self.row;
        let fetch: std::sync::Arc<Fetch<'a>> =
            std::sync::Arc::new(move |i| source(*indices.get(i).context("所选结果行超出范围")?));
        let count = rows.len();
        self.row = fetch.clone();
        self.stream = std::sync::Arc::new(move |target| {
            let mut writer = BufWriter::with_capacity(65536, target);
            writer.write_all(b"[")?;
            for i in 0..count {
                if i > 0 {
                    writer.write_all(b",")?;
                }
                serde_json::to_writer(&mut writer, fetch(i)?.as_ref())?;
            }
            writer.write_all(b"]")?;
            writer.flush()?;
            Ok(())
        });
        self.count = count;
        self.chart_rows = 0..count;
        self.digest = Default::default();
        self.scan = None;
        Ok(self)
    }
    /// Limit chart scans when an upstream typed projection can prove which
    /// rows contribute. Do not trim the report, spreadsheet, audit or digest.
    pub fn with_chart_rows(mut self, rows: std::ops::Range<usize>) -> Self {
        if !rows.is_empty() && rows.end <= self.count {
            self.chart_rows = rows;
        }
        self
    }
    /// SHA-256 of the ordered rows as written to a project, excluding labels.
    pub fn digest(&self) -> Result<[u8; 32]> {
        self.digest
            .get_or_init(|| crate::cache::Fingerprint::sheet(self).map_err(|e| format!("{e:#}")))
            .clone()
            .map_err(anyhow::Error::msg)
    }
    pub fn write_json(&self, target: &mut dyn Write) -> Result<()> {
        if let Some(check) = self.check {
            check()?;
            (self.stream)(&mut Checked(target, check))
        } else {
            (self.stream)(target)
        }
    }
    /// Attach a request-local cancellation check before sharing this table
    /// with the JSON archive, CSV, Excel and report writers.
    pub fn set_checkpoint(&mut self, check: Checkpoint<'a>) {
        self.check = Some(check);
    }
    pub(crate) fn checkpoint(&self) -> Result<()> {
        if let Some(check) = self.check {
            check()?;
        }
        Ok(())
    }

    /// Attach the same digest used by CSV/XLSX when compressing a table.
    /// Independent producers may race, but never wait on another Rayon job.
    pub fn write_hashed_json(&self, target: &mut dyn Write) -> Result<[u8; 32]> {
        if self.digest.get().is_some() {
            self.write_json(target)?;
            return self.digest();
        }
        let digest = crate::cache::Fingerprint::write_sheet(self, target)?;
        let _ = self.digest.set(Ok(digest));
        Ok(digest)
    }
    pub fn row(&self, i: usize) -> Result<Cow<'a, Value>> {
        ensure!(i < self.count, "表格索引超出范围");
        if i.is_multiple_of(CHECK_INTERVAL) {
            self.checkpoint()?;
        }
        (self.row)(i)
    }
}

/// Treat formula-like strings as literal text in spreadsheet-facing CSV/TSV.
pub fn safe_text(s: &str) -> Cow<'_, str> {
    if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
        Cow::Owned(format!("'{s}"))
    } else {
        Cow::Borrowed(s)
    }
}

/// A single record for pasting into a spreadsheet. Keep every value in its
/// own cell even when a TSV reader doesn't recognize CSV quoting.
pub fn clipboard_row<'a>(
    row: &Value,
    fields: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    fn cell(value: &str) -> String {
        safe_text(&value.replace(['\r', '\n', '\t'], " ")).into_owned()
    }
    let (labels, record): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .map(|(key, label)| {
            let value = match &row[key] {
                Value::Number(n) => n.to_string(),
                v => cell(&value_text(v)),
            };
            (cell(label), value)
        })
        .unzip();
    format!("{}\r\n{}", labels.join("\t"), record.join("\t"))
}

#[test]
fn clipboard_preserves_order_and_numeric_cells() {
    let record = serde_json::json!({"x":-2,"=q":"a\t=1\nb","s":" +12", "hidden":42});
    let fields = [("s", "备注"), ("=q", "=q"), ("x", "数字")];
    assert_eq!(
        clipboard_row(&record, fields),
        "备注\t'=q\t数字\r\n' +12\ta =1 b\t-2"
    );
}

pub fn write_csv(sheet: &Sheet<'_>, path: &Path) -> Result<()> {
    csv_with_options(sheet, path, CsvOptions::default())
}

pub(crate) fn csv_with_options(sheet: &Sheet<'_>, path: &Path, options: CsvOptions) -> Result<()> {
    let mut file = BufWriter::new(File::create_new(path)?);
    if options.utf8_bom {
        file.write_all(&[0xef, 0xbb, 0xbf])?;
    }
    let mut output = csv::WriterBuilder::new()
        .delimiter(options.delimiter.byte())
        .from_writer(file);
    for name in &sheet.fields {
        output.write_field(safe_text(name).as_bytes())?;
    }
    output.write_record(None::<&[u8]>)?;
    let mut buffer = Vec::with_capacity(32);
    sheet.visit(0..sheet.count, |row| {
        for cell in row {
            output.write_field(&cell.csv(&mut buffer)?)?;
        }
        output.write_record(None::<&[u8]>)?;
        Ok(())
    })?;
    output.flush()?;
    Ok(())
}

const ROWS_PER_SHEET: usize = 1_048_575;
const MAX_CELL: usize = 32_767;
fn name(label: &str, used: &mut HashSet<String>) -> String {
    let cleaned = label
        .replace(['[', ']', ':', '*', '?', '/', '\\', '\''], " ")
        .trim()
        .to_string();
    let title = if cleaned.is_empty() || cleaned.eq_ignore_ascii_case("History") {
        "数据"
    } else {
        &cleaned
    };
    for i in 1.. {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" {i}")
        };
        let mut base = String::new();
        let mut len = suffix.len();
        for c in title.chars() {
            len += c.len_utf16();
            if len > 31 {
                break;
            }
            base.push(c);
        }
        let text = format!("{}{suffix}", base.trim());
        if used.insert(text.to_lowercase()) {
            return text;
        }
    }
    unreachable!()
}

fn write_cell(sheet: &mut Worksheet, r: u32, c: u16, cell: &Cell<'_>) -> Result<()> {
    let v = match cell {
        Cell::Text(s) => return write_text(sheet, r, c, s),
        Cell::Json(v) => v.as_ref(),
    };
    match v {
        Value::Null => (),
        Value::Bool(b) => {
            sheet.write_boolean(r, c, *b)?;
        }
        Value::Number(n) if n.as_f64().is_some_and(|s| s.is_finite() && s.abs() < 1e15) => {
            sheet.write_number(r, c, n.as_f64().unwrap())?;
        }
        _ => {
            let text = if let Some(s) = v.as_str() {
                Cow::Borrowed(s)
            } else {
                Cow::Owned(value_text(v))
            };
            write_text(sheet, r, c, &text)?;
        }
    }
    Ok(())
}

fn write_text(sheet: &mut Worksheet, r: u32, c: u16, text: &str) -> Result<()> {
    ensure!(
        text.len() <= MAX_CELL || text.encode_utf16().count() <= MAX_CELL,
        "第 {} 行第 {} 列的文本超过 Excel 单元格上限，请改用 CSV 或 JSON",
        r + 1,
        c + 1
    );
    // Never interpret user text as a formula, link or number.
    sheet.write_string(r, c, text)?;
    Ok(())
}

/// Stream to a temporary file, leaving no partial workbook on error. A table
/// with more rows than Excel allows is split across numbered worksheets.
pub fn write_workbook(tables: &[Sheet<'_>], path: &Path) -> Result<()> {
    workbook_with_options(tables, path, WorkbookOptions::default())
}

pub(crate) fn workbook_with_options(
    tables: &[Sheet<'_>],
    path: &Path,
    options: WorkbookOptions,
) -> Result<()> {
    ensure!(!path.exists(), "目标工作簿已存在");
    let mut book = StreamBook::configured(options);
    book.add_tables(tables)?;
    for t in tables {
        t.checkpoint()?;
    }
    book.finish(path)
}

/// Accept one decompressed project table at a time. Completed sheet rows
/// already reside in the streaming writer's temporary files.
pub(crate) struct StreamBook {
    workbook: Workbook,
    options: WorkbookOptions,
    used: HashSet<String>,
    header: Format,
    parts: Vec<compressed::Part>,
}
impl StreamBook {
    pub(crate) fn new() -> Self {
        Self::configured(WorkbookOptions::default())
    }
    fn configured(options: WorkbookOptions) -> Self {
        let header = Format::new()
            .set_bold()
            .set_font_color(0xffffff)
            .set_background_color(0x1550a4);
        Self {
            workbook: Workbook::new(),
            options,
            used: HashSet::new(),
            header,
            parts: vec![],
        }
    }
    pub(crate) fn add(&mut self, table: &Sheet<'_>) -> Result<()> {
        self.add_tables(std::slice::from_ref(table))
    }
    fn add_tables(&mut self, tables: &[Sheet<'_>]) -> Result<()> {
        let first = self.workbook.worksheets().len();
        let mut jobs = Vec::new();
        let total = tables.iter().map(|s| s.count).sum::<usize>();
        if total >= 20_000 {
            self.workbook.set_zip_compression_level(1);
        }
        // Create headers, validate names and reserve workbook positions on
        // one thread. Each worksheet then owns its own on-disk row writer.
        for table in tables.iter().filter(|s| s.count > 0) {
            for start in (0..table.count).step_by(ROWS_PER_SHEET) {
                let end = (start + ROWS_PER_SHEET).min(table.count);
                self.reserve(table, end - start)?;
                jobs.push((table, start..end));
            }
        }
        let options = self.options;
        let sheets = &mut self.workbook.worksheets_mut()[first..];
        if jobs.len() > 1 && total >= 4096 && rayon::current_thread_index().is_some() {
            use rayon::prelude::*;
            let compress = rayon::current_num_threads() > 1
                && jobs
                    .iter()
                    .filter(|(_, r)| r.len() >= compressed::MIN_ROWS)
                    .nth(1)
                    .is_some();
            let parts = sheets
                .par_iter_mut()
                .zip(jobs.into_par_iter())
                .enumerate()
                .map(|(offset, (sheet, (table, range)))| {
                    if (compress && range.len() >= compressed::MIN_ROWS)
                        || compressed::eligible(table, range.len())
                    {
                        compressed::part(first + offset, table, range, options).map(Some)
                    } else {
                        fill(sheet, table, range).map(|_| None)
                    }
                })
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            self.parts.extend(parts.into_iter().flatten());
            Ok(())
        } else {
            for (offset, (sheet, (table, range))) in sheets.iter_mut().zip(jobs).enumerate() {
                if compressed::eligible(table, range.len()) {
                    self.parts
                        .push(compressed::part(first + offset, table, range, options)?);
                } else {
                    fill(sheet, table, range)?;
                }
            }
            Ok(())
        }
    }
    fn reserve(&mut self, table: &Sheet<'_>, count: usize) -> Result<()> {
        let Self {
            workbook,
            used,
            header,
            ..
        } = self;
        ensure!(
            !table.fields.is_empty() && table.fields.len() <= 16384,
            "工作表列数需要在 1 至 16384 之间"
        );
        let sheet = workbook.add_worksheet_with_constant_memory()?;
        sheet
            .set_name(name(table.label, used))?
            .set_tab_color(0x1476e6);
        match self.options.freeze {
            Freeze::HeaderAndFirst => {
                sheet.set_freeze_panes(1, 1)?;
            }
            Freeze::Header => {
                sheet.set_freeze_panes(1, 0)?;
            }
            Freeze::None => {}
        }
        sheet.set_row_height(0, 24.)?;
        for (c, key) in table.fields.iter().enumerate() {
            let width = match key.as_str() {
                "raw_text" | "title" | "title_a" | "title_b" | "filtered_tokens" | "top_terms"
                | "message" | "text" => 52.,
                "term" | "term_a" | "term_b" | "source" | "institution" | "keyword" | "doc_id"
                | "topic_label" => 28.,
                _ => (key.chars().count() as f64 + 6.).clamp(15., 40.),
            };
            sheet.set_column_width(c as u16, width)?;
            sheet.write_string_with_format(0, c as u16, key, header)?;
        }
        if self.options.autofilter {
            sheet.autofilter(0, 0, count as u32, table.fields.len() as u16 - 1)?;
        }
        Ok(())
    }
    pub(crate) fn finish(self, path: &Path) -> Result<()> {
        let Self {
            mut workbook,
            used,
            parts,
            ..
        } = self;
        if used.is_empty() {
            workbook.add_worksheet().set_name("说明")?.write_string(
                0,
                0,
                "本次运行没有可导出的数据",
            )?;
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut output = BufWriter::with_capacity(131072, temp.as_file_mut());
        if parts.is_empty() {
            workbook.save_to_writer(&mut output)?;
        } else {
            compressed::assemble(&mut workbook, parts, &mut output)?;
        }
        output.flush()?;
        drop(output);
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

fn fill(sheet: &mut Worksheet, table: &Sheet<'_>, range: std::ops::Range<usize>) -> Result<()> {
    let mut r = 0;
    table.visit(range, |row| {
        r += 1;
        for (c, cell) in row.iter().enumerate() {
            write_cell(sheet, r, c as u16, cell)
                .with_context(|| format!("写入「{}」失败", table.label))?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn selected_rows_freeze_order_reset_cached_digest_and_keep_nullable_fields() -> Result<()> {
        let rows = [
            json!({"id":"01","score":null}),
            json!({"id":"02","extra":"seen only outside selection"}),
            json!({"id":"03","score":4.0}),
        ];
        let full = Sheet::json("k", "表", &rows)?.with_chart_rows(1..3);
        let original = full.digest()?;
        for invalid in [&[][..], &[0, 0], &[3]] {
            assert!(full.clone().select_rows(invalid).is_err());
        }
        let subset = full.clone().select_rows(&[2, 0])?;
        assert_eq!(subset.fields, full.fields);
        assert_eq!(subset.chart_rows, 0..2);
        assert!(subset.row(2).is_err());
        let mut json = vec![];
        let selected = subset.write_hashed_json(&mut json)?;
        assert_eq!(subset.digest()?, selected);
        assert_ne!(selected, original);
        assert_ne!(selected, full.clone().select_rows(&[0, 2])?.digest()?);
        assert_eq!(
            serde_json::from_slice::<Value>(&json)?,
            json!([rows[2], rows[0]])
        );
        assert_eq!(full.digest()?, original);
        Ok(())
    }

    #[test]
    fn spreadsheet_preserves_ids_types_and_literals() {
        let temp = tempfile::tempdir().unwrap();
        let xlsx = temp.path().join("年鉴.xlsx");
        let csv = temp.path().join("年鉴.csv");
        let rows = [
            json!({"doc_id":"001","title":"=1+1","year":2021,"new":true}),
            json!({"title":"  @hello","year":null,"late":-1.2}),
        ];
        let tables = [
            Sheet::json("p", "文档/与[标题]", &rows).unwrap(),
            Sheet::json("p", "文档/与[标题]", &rows).unwrap(),
        ];
        write_workbook(&tables, &xlsx).unwrap();
        assert!(write_workbook(&tables, &xlsx).is_err());
        let t = crate::read(&xlsx, 10).unwrap();
        assert_eq!(t.fields, ["doc_id", "title", "year", "new", "late"]);
        assert_eq!(
            t.rows[0],
            vec![
                json!("001"),
                json!("=1+1"),
                json!(2021),
                json!(true),
                Value::Null
            ]
        );
        assert_eq!(t.rows[1][4], json!(-1.2));
        let mut archive = zip::ZipArchive::new(File::open(&xlsx).unwrap()).unwrap();
        let xml =
            std::io::read_to_string(archive.by_name("xl/worksheets/sheet1.xml").unwrap()).unwrap();
        assert!(!xml.contains("<f>"));
        assert!(xml.contains("autoFilter") && xml.contains("frozen"));
        assert!(archive.by_name("xl/worksheets/sheet2.xml").is_ok());
        write_csv(&tables[0], &csv).unwrap();
        assert!(fs::read_to_string(csv).unwrap().contains("001,'=1+1"));
    }
    #[test]
    fn parallel_workbook_keeps_sheet_order_types_and_headers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("first.xlsx");
        let other = temp.path().join("parallel.xlsx");
        let data = (0..7200)
            .map(|i| json!({"year":i,"id":format!("编号{i:05}"),"ok":i%2==0}))
            .collect::<Vec<_>>();
        let mut reversed = data.clone();
        reversed.reverse();
        let tables = [
            Sheet::json("a", "年度", &data)?,
            Sheet::json("b", "年度", &reversed)?,
            Sheet::json("c", "机构", &data)?,
        ];
        write_workbook(&tables, &first)?;
        rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()?
            .install(|| write_workbook(&tables, &other))?;
        let mut a = zip::ZipArchive::new(File::open(first)?)?;
        let mut b = zip::ZipArchive::new(File::open(other)?)?;
        for name in [
            "xl/workbook.xml",
            "xl/styles.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
            "xl/worksheets/sheet3.xml",
        ] {
            let xml = std::io::read_to_string(a.by_name(name)?)?;
            assert_eq!(xml, std::io::read_to_string(b.by_name(name)?)?);
            if name.contains("worksheets") {
                assert_eq!(xml.matches("<row ").count(), 7201);
            }
        }
        Ok(())
    }
    #[test]
    fn no_partial_workbook_after_cell_error() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("records.xlsx");
        let r = [json!({"raw_text":"语".repeat(32768)})];
        assert!(write_workbook(&[Sheet::json("a", "test", &r).unwrap()], &path).is_err());
        assert!(!path.exists());
    }
}
