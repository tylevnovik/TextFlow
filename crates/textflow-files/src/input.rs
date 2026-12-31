use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, Reader, open_workbook_auto};
use serde_json::{Map, Value, json};
use std::{collections::HashSet, path::Path};
mod delimited;
mod encoding;
mod json_lines;
mod records;
mod zeroes;
pub use delimited::Delimiter;
pub use encoding::TextEncoding;
pub use records::{TextUnit, UniqueKeyJson};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// File-specific input choices. Reading resolves auto fields in place so a
/// preview can be replayed with the same sheet, encoding and header.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadOptions {
    pub encoding: TextEncoding,
    pub delimiter: Delimiter,
    pub worksheet: Option<String>,
    pub header_row: Option<usize>,
    /// TXT: one file is one document unless explicitly split.
    #[serde(skip_serializing_if = "TextUnit::is_file")]
    pub text_unit: TextUnit,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_separator: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub filename_as_title: bool,
    /// JSON object path or JSON Pointer to a collection of records.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_path: Option<String>,
    /// Preserve the underlying value even for cells formatted as 00000.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub raw_numbers: bool,
    /// Per-column explicit widths, including workbooks without styles.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub code_widths: std::collections::BTreeMap<String, usize>,
}

#[derive(Default, Clone)]
struct Checkpoint(Option<std::sync::Arc<dyn Fn() -> Result<()> + Send + Sync>>);
impl Checkpoint {
    fn check(&self) -> Result<()> {
        if let Some(f) = &self.0 {
            f()?;
        }
        Ok(())
    }
    fn row(&self, n: usize) -> Result<()> {
        if n.is_multiple_of(512) {
            self.check()?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct FileReader {
    checkpoint: Checkpoint,
    pub options: ReadOptions,
    pub sheets: Vec<String>,
    /// A stored TXT copy may have a different file name from the selected file.
    pub text_title: Option<String>,
    /// Bounded suggestions for the interactive preview, not saved as options.
    pub record_paths: Vec<(String, usize)>,
    pub format_examples: Vec<String>,
}
impl FileReader {
    /// Called at block boundaries and between batches. Errors propagate to
    /// the transaction owner, including errors encountered during a preview.
    pub fn set_checkpoint(&mut self, check: impl Fn() -> Result<()> + Send + Sync + 'static) {
        self.checkpoint = Checkpoint(Some(std::sync::Arc::new(check)));
    }
    pub fn new(options: ReadOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }
}

/// A compact rectangular sample. The reader counts all records but materializes
/// at most the requested number of rows. Fields occur once per table.
#[derive(Debug)]
pub struct Table {
    pub fields: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub count: usize,
}

impl Table {
    fn empty(fields: Vec<String>) -> Result<Self> {
        ensure!(!fields.is_empty(), "没有找到表头");
        let mut seen = HashSet::new();
        for (i, f) in fields.iter().enumerate() {
            ensure!(!f.trim().is_empty(), "表头第 {} 列缺少名称", i + 1);
            ensure!(seen.insert(f), "重复列名「{f}」，请先修改列名");
        }
        Ok(Self {
            fields,
            rows: vec![],
            count: 0,
        })
    }
    /// Keep a cap on both row and cell counts for very wide documents.
    fn flush_if_ready(&mut self, batch: &mut Option<&mut BatchHandler<'_>>) -> Result<()> {
        if let Some(f) = batch
            && self.rows.len() >= (65536 / self.fields.len()).clamp(1, 512)
        {
            f(self)?;
            self.rows.clear();
        }
        Ok(())
    }

    pub fn record(&self, row: &[Value]) -> Value {
        Value::Object(
            self.fields
                .iter()
                .cloned()
                .zip(row.iter().cloned())
                .collect(),
        )
    }
}
/// JSON records kept in their original sparse shape: a row stores only the
/// keys written for it, instead of allocating a null cell for every column in
/// the union of fields. Callers that map records directly to documents avoid
/// the rectangular cost of [`Table`].
#[derive(Debug)]
pub struct SparseTable {
    /// Union of keys in first-seen order.
    pub fields: Vec<String>,
    pub rows: Vec<Map<String, Value>>,
    pub count: usize,
}

/// Read a JSON value in the same shapes as [`from_json`] without densifying
/// rows. Only the first `limit` records are retained; `count` reports the
/// total number of records.
pub fn sparse_json(v: Value, limit: usize) -> Result<SparseTable> {
    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    let (rows, count) = match v {
        Value::Array(rows) => {
            let total = rows.len();
            let mut out = Vec::with_capacity(total.min(limit));
            for (i, row) in rows.into_iter().enumerate() {
                let Value::Object(map) = row else {
                    bail!("JSON 第 {} 条记录不是对象", i + 1);
                };
                for key in map.keys() {
                    if seen.insert(key.clone()) {
                        fields.push(key.clone());
                    }
                }
                if out.len() < limit {
                    out.push(map);
                }
            }
            (out, total)
        }
        Value::Object(mut map) if !map.is_empty() && map.values().all(Value::is_array) => {
            let n = map.values().next().unwrap().as_array().unwrap().len();
            ensure!(
                map.values()
                    .all(|v| v.as_array().is_some_and(|a| a.len() == n)),
                "JSON 各列长度不同"
            );
            for key in map.keys() {
                if seen.insert(key.clone()) {
                    fields.push(key.clone());
                }
            }
            let mut out = Vec::with_capacity(n.min(limit));
            for i in 0..n.min(limit) {
                out.push(
                    map.iter_mut()
                        .map(|(k, v)| (k.clone(), v[i].take()))
                        .collect(),
                );
            }
            (out, n)
        }
        Value::Object(map) => {
            for key in map.keys() {
                fields.push(key.clone());
            }
            (vec![map], 1)
        }
        _ => bail!("JSON 需要对象或对象数组"),
    };
    validate_fields(&fields)?;
    Ok(SparseTable {
        fields,
        rows,
        count,
    })
}

/// Columnar JSON keeps one cell per row and column, so every key is explicit
/// even when its value is null.
fn validate_fields(fields: &[String]) -> Result<()> {
    ensure!(!fields.is_empty(), "没有找到表头");
    let mut seen = HashSet::new();
    for (i, f) in fields.iter().enumerate() {
        ensure!(!f.trim().is_empty(), "表头第 {} 列缺少名称", i + 1);
        ensure!(seen.insert(f), "重复列名「{f}」，请先修改列名");
    }
    Ok(())
}

/// Read JSONL records without filling absent keys with null cells.
pub fn sparse_jsonl(path: &Path, limit: usize) -> Result<SparseTable> {
    let mut options = ReadOptions::default();
    json_lines::sparse(path, &mut options, limit, &Checkpoint::default())
}

pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}

/// How a value in a year column is understood. Non-empty input that cannot
/// be confirmed is reported separately from an absent value so callers can
/// keep the original text and warn instead of silently counting it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum YearValue {
    /// Absent, null or blank text: no year and no warning.
    Empty,
    /// A confirmed year in 1..=9999.
    Year(i64),
    /// Non-empty input that is not a supported year or calendar date.
    Unrecognized,
}

fn year_in_range(n: i64) -> YearValue {
    if (1..=9999).contains(&n) {
        YearValue::Year(n)
    } else {
        YearValue::Unrecognized
    }
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn valid_date(year: i64, month: i64, day: i64) -> Option<i64> {
    ((1..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day))
    .then_some(year)
}

fn parse_date(s: &str) -> Option<i64> {
    // A time of day may follow the date.
    let date = s.split(['T', ' ']).next().unwrap_or(s);
    if let Some((year, rest)) = date.split_once('年') {
        if !(1..=4).contains(&year.len()) || !year.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year: i64 = year.parse().ok()?;
        let rest = rest.strip_suffix('日').unwrap_or(rest);
        if rest.is_empty() {
            return valid_date(year, 1, 1);
        }
        let (month, day) = match rest.split_once('月') {
            Some((month, "")) => (month, "1"),
            Some((month, day)) => (month, day),
            None => return None,
        };
        let month: i64 = month.parse().ok()?;
        let day: i64 = day.parse().ok()?;
        return valid_date(year, month, day);
    }
    let sep = match (date.contains('-'), date.contains('/')) {
        (true, false) => '-',
        (false, true) => '/',
        _ => return None,
    };
    let numeric = |part: &str| -> Option<i64> {
        (!part.is_empty() && part.len() <= 4 && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let parts: Vec<&str> = date.split(sep).collect();
    match parts.as_slice() {
        [year, month] if year.len() == 4 => valid_date(numeric(year)?, numeric(month)?, 1),
        [a, b, c] => {
            if a.len() == 4 {
                valid_date(numeric(a)?, numeric(b)?, numeric(c)?)
            } else if c.len() == 4 {
                valid_date(numeric(c)?, numeric(a)?, numeric(b)?)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_compact_date(s: &str) -> Option<i64> {
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[4..6].parse().ok()?;
    let day: i64 = s[6..8].parse().ok()?;
    valid_date(year, month, day)
}

/// One year contract for imports, manual edits, raw tables and normalization:
/// - integers and integral numbers 1..=9999, including 2024.0
/// - decimal strings with a zero fraction such as "2024.0"
/// - calendar dates `YYYY-MM-DD`, `YYYY/MM/DD`, `MM/DD/YYYY`, `YYYY-MM`,
///   `YYYY年M月D日` / `YYYY年M月`, optionally followed by a time of day
/// - compact `YYYYMMDD` strings only when they name a real calendar date
///
/// Fractions (`2024.5`), zero, negatives, values above 9999 and malformed
/// dates are Unrecognized; they never yield an out-of-range year.
pub fn year_value(v: &Value) -> YearValue {
    match v {
        Value::Null => YearValue::Empty,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return year_in_range(i);
            }
            if let Some(u) = n.as_u64() {
                return i64::try_from(u).map_or(YearValue::Unrecognized, year_in_range);
            }
            match n.as_f64() {
                Some(f) if f.is_finite() && f.fract() == 0.0 && (1.0..=9999.0).contains(&f) => {
                    YearValue::Year(f as i64)
                }
                _ => YearValue::Unrecognized,
            }
        }
        Value::String(text) => {
            let s = text.trim();
            if s.is_empty() {
                return YearValue::Empty;
            }
            if let Some((whole, fraction)) = s.split_once('.') {
                if whole.is_empty()
                    || fraction.is_empty()
                    || !whole.bytes().all(|b| b.is_ascii_digit())
                    || !fraction.bytes().all(|b| b == b'0')
                {
                    return YearValue::Unrecognized;
                }
                return whole
                    .parse::<i64>()
                    .map_or(YearValue::Unrecognized, year_in_range);
            }
            if s.bytes().all(|b| b.is_ascii_digit()) {
                if s.len() == 8 {
                    return parse_compact_date(s).map_or(YearValue::Unrecognized, YearValue::Year);
                }
                return s
                    .parse::<i64>()
                    .map_or(YearValue::Unrecognized, year_in_range);
            }
            parse_date(s).map_or(YearValue::Unrecognized, YearValue::Year)
        }
        _ => YearValue::Unrecognized,
    }
}

/// Confirmed year of a value, or `None` for empty or unrecognized input.
pub fn year(v: &Value) -> Option<i64> {
    match year_value(v) {
        YearValue::Year(y) => Some(y),
        _ => None,
    }
}

type BatchHandler<'a> = dyn FnMut(&Table) -> Result<()> + 'a;

fn cell(v: &Data) -> Result<Value> {
    Ok(match v {
        Data::Int(n) => json!(n),
        Data::Bool(b) => json!(b),
        Data::Float(n) if n.fract() == 0. && n.abs() < 9007199254740992. => json!(*n as i64),
        Data::Float(n) => json!(n),
        Data::Empty => Value::Null,
        Data::DateTime(d) if d.is_datetime() => {
            let (y, m, d, h, minute, s, ms) = d.to_ymd_hms_milli();
            let date = format!("{y:04}-{m:02}-{d:02}");
            if (h, minute, s, ms) == (0, 0, 0, 0) {
                date.into()
            } else {
                format!("{date}T{h:02}:{minute:02}:{s:02}.{ms:03}").into()
            }
        }
        Data::Error(e) => bail!("工作表中存在错误值 {e}"),
        _ => v.to_string().into(),
    })
}

fn workbook(
    path: &Path,
    reader: &mut FileReader,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
) -> Result<Table> {
    let mut book = open_workbook_auto(path).context("无法打开 Excel 文件")?;
    reader.sheets = book.sheet_names().to_vec();
    let options = &mut reader.options;
    let first = reader.sheets.first().context("请添加工作表")?;
    let name = options.worksheet.get_or_insert_with(|| first.clone());
    ensure!(reader.sheets.contains(name), "找不到工作表「{name}」");
    let range = book
        .worksheet_range(name)
        .with_context(|| format!("无法读取工作表「{name}」"))?;
    let (first_row, first_column) = range.start().context("该工作表为空，请更换工作表")?;
    let start = first_row as usize + 1;
    let header = *options.header_row.get_or_insert(start);
    ensure!(
        (start..start + range.height()).contains(&header),
        "表头应在工作表的第 {start} 到 {} 行之间",
        start + range.height() - 1
    );
    let mut rows = range.rows().skip(header - start);
    let names = rows.next().context("缺少表头")?;
    // A description above the header may occupy columns outside the data.
    let blank =
        |v: &Data| matches!(v, Data::Empty) || matches!(v,Data::String(s) if s.trim().is_empty());
    let begin = names
        .iter()
        .position(|v| !blank(v))
        .context("表头没有列名")?;
    let end = names.iter().rposition(|v| !blank(v)).unwrap() + 1;
    let fields = names[begin..end]
        .iter()
        .map(|v| cell(v).map(|v| value_text(&v)))
        .collect::<Result<_>>()?;
    let mut out = Table::empty(fields)?;
    let mut formats = zeroes::Formats::read(&mut book, name)?;
    let columns = zeroes::Columns::new(&out.fields, &options.code_widths, options.raw_numbers)?;
    for (idx, row) in rows.enumerate() {
        reader.checkpoint.row(idx)?;
        let line = header + idx + 1;
        ensure!(
            row[..begin].iter().all(blank) && row[end..].iter().all(blank),
            "第 {line} 行有数据位于表头之外，请核对表头行"
        );
        let data = &row[begin..end];
        if out.count < limit {
            out.rows.push(
                data.iter()
                    .enumerate()
                    .map(|(j, value)| {
                        let col = first_column as usize + begin + j;
                        let width =
                            formats.width((line as u32 - 1, col as u32), &reader.checkpoint)?;
                        columns
                            .resolve(
                                j,
                                line,
                                &out.fields[j],
                                cell(value)?,
                                width,
                                &mut reader.format_examples,
                            )
                            .with_context(|| format!("工作表第 {line} 行，第 {} 列", begin + j + 1))
                    })
                    .collect::<Result<_>>()?,
            );
        } else if data.iter().any(|v| matches!(v, Data::Error(_))) {
            anyhow::bail!("工作表第 {line} 行存在错误值")
        }
        out.count += 1;
        out.flush_if_ready(&mut batch)?;
    }
    Ok(out)
}

/// Accept JSON row records or named column arrays. Preserve JSON types in extra metadata.
pub fn from_json(v: Value, limit: usize) -> Result<Table> {
    from_json_within(v, limit, None)
}

/// Rectangular JSON materialization with an optional cell-slot budget. A
/// sparse array becomes rows × columns cells with null fills; when the caller
/// knows the remaining memory it can reject an oversized expansion before any
/// rows are allocated. Prefer [`sparse_json`] when rows map straight to
/// records.
pub fn from_json_within(v: Value, limit: usize, budget: Option<u64>) -> Result<Table> {
    object_table(v, limit, None, &Checkpoint::default(), budget)
}

fn check_dense_budget(rows: usize, fields: usize, budget: Option<u64>) -> Result<()> {
    let Some(budget) = budget else { return Ok(()) };
    let bytes = (rows as u64)
        .saturating_mul(fields as u64)
        .saturating_mul(size_of::<Value>() as u64);
    ensure!(
        bytes <= budget,
        "JSON 展开为 {rows} 行 × {fields} 列至少需要 {bytes} 字节，超过可用内存预算 {budget} 字节。请拆分文件，或改用 JSONL 分批读取。"
    );
    Ok(())
}

fn object_table(
    v: Value,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
    check: &Checkpoint,
    budget: Option<u64>,
) -> Result<Table> {
    let rows = match v {
        Value::Array(rows) => rows,
        Value::Object(mut map) if !map.is_empty() && map.values().all(Value::is_array) => {
            let n = map.values().next().unwrap().as_array().unwrap().len();
            ensure!(
                map.values()
                    .all(|v| v.as_array().is_some_and(|a| a.len() == n)),
                "JSON 各列长度不同"
            );
            let mut out = Table::empty(map.keys().cloned().collect())?;
            check_dense_budget(n.min(limit), out.fields.len(), budget)?;
            for i in 0..n.min(limit) {
                check.row(i)?;
                out.rows
                    .push(map.values_mut().map(|v| v[i].take()).collect());
                out.count += 1;
                out.flush_if_ready(&mut batch)?;
            }
            out.count = n;
            return Ok(out);
        }
        Value::Object(map) => vec![Value::Object(map)],
        _ => bail!("JSON 需要对象或对象数组"),
    };
    let mut fields = Vec::new();
    let mut seen = HashSet::new();
    for (i, row) in rows.iter().enumerate() {
        check.row(i)?;
        for key in row
            .as_object()
            .with_context(|| format!("JSON 第 {} 条记录不是对象", i + 1))?
            .keys()
        {
            if seen.insert(key) {
                fields.push(key.clone());
            }
        }
    }
    let mut out = Table::empty(fields)?;
    let total = rows.len();
    check_dense_budget(total.min(limit), out.fields.len(), budget)?;
    for mut r in rows.into_iter().take(limit) {
        check.row(out.count)?;
        out.rows.push(
            out.fields
                .iter()
                .map(|k| r.get_mut(k).map(Value::take).unwrap_or_default())
                .collect(),
        );
        out.count += 1;
        out.flush_if_ready(&mut batch)?;
    }
    out.count = total;
    Ok(out)
}

/// CSV/TSV and JSONL stream through bounded batches. Excel and ordinary
/// JSON require a sheet or object in memory, but convert it in batches.
pub fn visit(path: &Path, batch: impl FnMut(&Table) -> Result<()>) -> Result<usize> {
    FileReader::default().visit(path, batch)
}
pub fn read(path: &Path, limit: usize) -> Result<Table> {
    FileReader::default().read(path, limit)
}
impl FileReader {
    pub fn visit(
        &mut self,
        path: &Path,
        mut batch: impl FnMut(&Table) -> Result<()>,
    ) -> Result<usize> {
        let table = self.parse(path, usize::MAX, Some(&mut batch))?;
        if !table.rows.is_empty() {
            batch(&table)?
        }
        Ok(table.count)
    }
    pub fn read(&mut self, path: &Path, limit: usize) -> Result<Table> {
        self.parse(path, limit, None)
    }
    fn parse(
        &mut self,
        path: &Path,
        limit: usize,
        batch: Option<&mut BatchHandler<'_>>,
    ) -> Result<Table> {
        self.sheets.clear();
        self.record_paths.clear();
        self.format_examples.clear();
        self.checkpoint.check()?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let sheet = matches!(ext.as_str(), "xlsx" | "xls");
        let csv = matches!(ext.as_str(), "csv" | "tsv");
        self.options.validate_format(&ext, sheet)?;
        ensure!(
            self.options
                .header_row
                .is_none_or(|n| (1..=1048576).contains(&n)),
            "表头行应在 1 到 1048576 之间"
        );
        ensure!(
            sheet || self.options.worksheet.is_none(),
            "只有工作簿可以指定工作表"
        );
        ensure!(
            !sheet || self.options.encoding == TextEncoding::Auto,
            "工作簿使用内置编码"
        );
        ensure!(
            csv || self.options.delimiter == Delimiter::Auto,
            "仅 CSV、TSV 可指定分隔符"
        );
        ensure!(
            csv || sheet || self.options.header_row.is_none(),
            "此格式没有表头选项"
        );
        let read_file = || -> Result<Table> {
            match ext.as_str() {
                "csv" | "tsv" => delimited::read(
                    path,
                    &mut self.options,
                    ext == "tsv",
                    limit,
                    batch,
                    &self.checkpoint,
                ),
                "xlsx" | "xls" => workbook(path, self, limit, batch),
                "jsonl" => {
                    json_lines::read(path, &mut self.options, limit, batch, &self.checkpoint)
                }
                "txt" | "json" => {
                    let mut input =
                        encoding::open(path, &mut self.options.encoding, &self.checkpoint)?;
                    let mut bytes = Vec::new();
                    loop {
                        self.checkpoint.check()?;
                        let n = input
                            .by_ref()
                            .take(1024 * 1024)
                            .read_to_end(&mut bytes)
                            .context("读取文本失败，请检查文件编码")?;
                        if n < 1024 * 1024 {
                            break;
                        }
                    }
                    let source =
                        String::from_utf8(bytes).context("读取文本失败，请检查文件编码")?;
                    if ext == "json" {
                        let UniqueKeyJson(mut v) = serde_json::from_str(&source)?;
                        drop(source);
                        self.record_paths = records::paths(&v);
                        let records = records::select(&mut v, self.options.json_path.as_deref())?;
                        drop(v);
                        return object_table(records, limit, batch, &self.checkpoint, None);
                    }
                    let title = self.text_title.clone().unwrap_or_else(|| {
                        path.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    });
                    records::text(
                        &self.options,
                        &source,
                        title,
                        limit,
                        batch,
                        &self.checkpoint,
                    )
                }
                _ => bail!("支持 TXT、CSV、TSV、XLSX、XLS、JSON 和 JSONL"),
            }
        };
        let result = read_file().with_context(|| format!("读取 {} 失败", path.display()));
        self.checkpoint.check()?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;
    #[test]
    fn csv_counts_rows_preserves_zeroes_and_reports_bad_columns() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("示例.csv");
        fs::write(&p, "\u{feff}id,text\r\n001,\"one\nline\"\r\n002,second").unwrap();
        let t = read(&p, 1).unwrap();
        assert_eq!(t.count, 2);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.record(&t.rows[0]), json!({"id":"001","text":"one\nline"}));
        for bad in ["a,a\n1,2", "a,\n1,2", "a,b\n1,2\n3"] {
            fs::write(&p, bad).unwrap();
            assert!(read(&p, 1).is_err());
        }
    }
    #[test]
    fn batches_stream_in_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("n.tsv");
        fs::write(
            &path,
            format!(
                "id\n{}",
                (0..1240).map(|i| format!("{i}\n")).collect::<String>()
            ),
        )
        .unwrap();
        let mut n = 0;
        let count = visit(&path, |t| {
            assert!(t.rows.len() <= 512);
            for row in &t.rows {
                assert_eq!(row[0], n.to_string());
                n += 1;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!((n, count), (1240, 1240));
    }
    #[test]
    fn sparse_json_preserves_tail_keys_nulls_nesting_and_row_order() {
        let rows = json!([
            {"id":"a","text":"first","k1":"shared"},
            {"id":"b","text":"second","none":null,"nested":{"tags":["x","y"]}},
            {"id":"c","text":"third","tail":"late"}
        ]);
        let all = sparse_json(rows.clone(), usize::MAX).unwrap();
        assert_eq!(all.fields, ["id", "text", "k1", "none", "nested", "tail"]);
        assert_eq!(all.count, 3);
        assert_eq!(
            all.rows.iter().map(|r| r["id"].clone()).collect::<Vec<_>>(),
            vec![json!("a"), json!("b"), json!("c")]
        );
        assert!(!all.rows[0].contains_key("secret"));
        assert!(!all.rows[0].contains_key("tail"));
        assert!(all.rows[1].contains_key("none") && all.rows[1]["none"].is_null());
        assert_eq!(all.rows[1]["nested"], json!({"tags":["x","y"]}));
        assert_eq!(all.rows[2]["tail"], "late");
        let one = sparse_json(rows, 1).unwrap();
        assert_eq!(one.count, 3);
        assert_eq!(one.rows.len(), 1);
        assert_eq!(one.fields.last().unwrap(), "tail");
        assert!(sparse_json(json!(["not", "object"]), 10).is_err());
        assert!(sparse_json(json!([]), 10).is_err());
        assert!(sparse_json(json!({"a":[1],"b":[2]}), 10).is_ok());
        assert!(sparse_json(json!({"a":[1],"b":[]}), 10).is_err());
    }
    #[test]
    fn sparse_jsonl_keeps_the_tail_field_order_and_explicit_nulls() {
        let dir = tempdir().unwrap();
        let p = dir.path().join("rows.jsonl");
        fs::write(
            &p,
            "{\"id\":\"a\",\"text\":\"one\",\"k\":\"v\"}\n\n{\"id\":\"b\",\"text\":\"two\",\"none\":null,\"nested\":{\"n\":[1]}}\n{\"id\":\"c\",\"text\":\"three\",\"tail\":\"late\"}\n",
        )
        .unwrap();
        let all = sparse_jsonl(&p, usize::MAX).unwrap();
        assert_eq!(all.fields, ["id", "text", "k", "none", "nested", "tail"]);
        assert_eq!(all.count, 3);
        assert_eq!(all.rows[0]["id"], "a");
        assert!(!all.rows[0].contains_key("tail"));
        assert!(all.rows[1].contains_key("none") && all.rows[1]["none"].is_null());
        assert_eq!(all.rows[2]["tail"], "late");
        let limited = sparse_jsonl(&p, 2).unwrap();
        assert_eq!((limited.count, limited.rows.len()), (3, 2));
    }
    #[test]
    fn rectangular_json_expansion_checks_the_cell_budget_first() {
        let mut row = serde_json::Map::new();
        row.insert("text".into(), json!("body"));
        let rows: Vec<Value> = (0..800)
            .map(|i| {
                let mut r = row.clone();
                r.insert(format!("k{i:04}"), json!(i));
                Value::Object(r)
            })
            .collect();
        let budget = 1024u64;
        let error =
            from_json_within(Value::Array(rows.clone()), usize::MAX, Some(budget)).unwrap_err();
        assert!(error.to_string().contains("800 行 × 801 列"), "{error}");
        assert!(error.to_string().contains("超过可用内存预算"), "{error}");
        let table = from_json_within(Value::Array(rows), usize::MAX, Some(u64::MAX)).unwrap();
        assert_eq!((table.rows.len(), table.fields.len()), (800, 801));
    }
    #[test]
    fn typed_json_hidden_fields_and_years() {
        let t = from_json(json!([{"title":"one"},{"tags":["word"],"year":2019}]), 2).unwrap();
        assert_eq!(t.fields, ["title", "tags", "year"]);
        assert_eq!(t.rows[1], vec![Value::Null, json!(["word"]), json!(2019)]);
        assert_eq!(
            from_json(json!({"one":[1,2],"two":[3,4]}), 1)
                .unwrap()
                .count,
            2
        );
        assert!(from_json(json!({"a":[1],"b":[]}), 100).is_err());
        assert_eq!(year(&json!("2021-02-12")), Some(2021));
        assert_eq!(year(&json!("12/31/2018")), Some(2018));
        assert_eq!(year(&json!("无日期")), None);
        for (value, expected) in [
            (json!(2024), Some(2024)),
            (json!(2024.0), Some(2024)),
            (json!("2024.0"), Some(2024)),
            (json!(" 2024 "), Some(2024)),
            (json!("20240601"), Some(2024)),
            (json!("2024-06-01"), Some(2024)),
            (json!("2024/06/01"), Some(2024)),
            (json!("2024-06"), Some(2024)),
            (json!("2024-06-01T12:30:00Z"), Some(2024)),
            (json!("2024年6月1日"), Some(2024)),
            (json!("2024年6月"), Some(2024)),
            (json!("9999"), Some(9999)),
            (json!("0001"), Some(1)),
            (json!("2024.5"), None),
            (json!(2024.5), None),
            (json!("2024-02-30"), None),
            (json!("20241301"), None),
            (json!(0), None),
            (json!(10000), None),
            (json!("202406"), None),
            (json!(""), None),
            (Value::Null, None),
        ] {
            assert_eq!(year(&value), expected, "{value}");
        }
        assert_eq!(year_value(&json!("2024.5")), YearValue::Unrecognized);
        assert_eq!(year_value(&json!("  ")), YearValue::Empty);
        assert_eq!(year_value(&json!("2024-02-30")), YearValue::Unrecognized);
        assert_eq!(year_value(&json!("20240601")), YearValue::Year(2024));
    }
}
#[cfg(test)]
#[path = "input/tests.rs"]
mod reader_tests;
