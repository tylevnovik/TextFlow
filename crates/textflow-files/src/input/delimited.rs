use super::{BatchHandler, Checkpoint, ReadOptions, Table, encoding};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{self, Cursor, Read},
    path::Path,
};

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Delimiter {
    #[default]
    Auto,
    Comma,
    Tab,
    Semicolon,
    Pipe,
}
impl Delimiter {
    pub(crate) fn byte(self) -> u8 {
        match self {
            Self::Comma | Self::Auto => b',',
            Self::Tab => b'\t',
            Self::Semicolon => b';',
            Self::Pipe => b'|',
        }
    }
}
const CHOICES: [Delimiter; 4] = [
    Delimiter::Comma,
    Delimiter::Tab,
    Delimiter::Semicolon,
    Delimiter::Pipe,
];
const SAMPLE: u64 = 64 * 1024;

fn reader<R: Read>(r: R, d: Delimiter) -> csv::Reader<R> {
    csv::ReaderBuilder::new()
        .delimiter(d.byte())
        .has_headers(false)
        .flexible(true)
        .from_reader(r)
}

/// Parse candidate records with the real CSV quoting rules. Prefer the file
/// extension on ties, and require matching data rows to override it.
fn detect(data: &[u8], fallback: Delimiter, header: usize) -> Delimiter {
    let mut best = (0, 0, 0, fallback);
    for sep in CHOICES {
        let mut r = reader(data, sep);
        let mut records = r.byte_records().skip(header - 1);
        let Some(Ok(fields)) = records.next() else {
            continue;
        };
        if fields.len() < 2 {
            continue;
        }
        let mut same = 0;
        let mut different = 0;
        for row in records.take(12).flatten() {
            if row.len() == fields.len() {
                same += 1
            } else {
                different += 1
            }
        }
        if (same == 0 || different > same) && fallback != sep {
            continue;
        }
        let score = (
            same * 2 - different,
            i32::from(fallback == sep),
            fields.len(),
        );
        if score > (best.0, best.1, best.2) {
            best = (score.0, score.1, score.2, sep)
        }
    }
    best.3
}

#[derive(PartialEq, Eq)]
enum FieldState {
    Start,
    Unquoted,
    Quoted,
    AfterQuote,
}

/// The CSV reader accepts EOF inside a quoted field. Follow its quote
/// transitions on the decoded stream and reject that one state at real EOF.
/// Leave delimiter detection permissive because its sample can end mid-field.
struct QuoteCheck<'a, R> {
    source: R,
    delimiter: u8,
    check: &'a Checkpoint,
    check_error: Option<anyhow::Error>,
    state: FieldState,
    line: usize,
    record_line: usize,
    previous_cr: bool,
    first_block: bool,
}
impl<R: Read> QuoteCheck<'_, R> {
    fn scan(&mut self, data: &[u8]) {
        use FieldState::*;
        // Match csv's optional UTF-8 BOM handling at the start of its input.
        let data = if std::mem::take(&mut self.first_block) {
            data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)
        } else {
            data
        };
        for &byte in data {
            let line_break = matches!(byte, b'\r' | b'\n');
            if line_break && !(self.previous_cr && byte == b'\n') {
                self.line += 1;
            }
            self.previous_cr = byte == b'\r';
            self.state = match self.state {
                Quoted if byte == b'"' => AfterQuote,
                Quoted => Quoted,
                AfterQuote if byte == b'"' => Quoted,
                _ if line_break => {
                    self.record_line = self.line;
                    Start
                }
                _ if byte == self.delimiter => Start,
                Start if byte == b'"' => Quoted,
                _ => Unquoted,
            };
        }
    }
}
impl<R: Read> Read for QuoteCheck<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Err(error) = self.check.check() {
            // csv's I/O error does not expose the original error in its chain.
            self.check_error = Some(error);
            return Err(io::Error::other("读取已中断"));
        }
        let n = self.source.read(buf)?;
        if n == 0 && self.state == FieldState::Quoted {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("第 {} 行开始的记录有未闭合的双引号", self.record_line),
            ));
        }
        self.scan(&buf[..n]);
        Ok(n)
    }
}

fn read_record<R: Read>(
    input: &mut csv::Reader<QuoteCheck<'_, R>>,
    record: &mut csv::StringRecord,
) -> Result<bool> {
    let result = input.read_record(record);
    if let Some(error) = input.get_mut().check_error.take() {
        return Err(error);
    }
    Ok(result?)
}

pub(super) fn read(
    path: &Path,
    options: &mut ReadOptions,
    tsv: bool,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
    check: &Checkpoint,
) -> Result<Table> {
    let mut source = encoding::open(path, &mut options.encoding, check)?;
    let mut data = Vec::new();
    source.by_ref().take(SAMPLE).read_to_end(&mut data)?;
    let first = data
        .split(|c| matches!(c, b'\r' | b'\n'))
        .next()
        .unwrap_or_default();
    let hint = if first.len() == 5 && first[..4].eq_ignore_ascii_case(b"sep=") {
        CHOICES.into_iter().find(|d| first[4] == d.byte())
    } else {
        None
    };
    let header = *options
        .header_row
        .get_or_insert(if hint.is_some() { 2 } else { 1 });
    if options.delimiter == Delimiter::Auto {
        let fallback = if tsv {
            Delimiter::Tab
        } else {
            Delimiter::Comma
        };
        options.delimiter = hint.unwrap_or_else(|| detect(&data, fallback, header));
    }
    let validated = QuoteCheck {
        source: Cursor::new(data).chain(source),
        delimiter: options.delimiter.byte(),
        check,
        check_error: None,
        state: FieldState::Start,
        line: 1,
        record_line: 1,
        previous_cr: false,
        first_block: true,
    };
    let mut input = reader(validated, options.delimiter);
    let mut record = csv::StringRecord::new();
    for i in 1..=header {
        check.row(i)?;
        ensure!(
            read_record(&mut input, &mut record)
                .with_context(|| format!("请检查第 {i} 行及文件编码"))?,
            "指定的表头行 {header} 超出文件范围"
        );
    }
    let mut result = Table::empty(record.iter().map(str::to_owned).collect())?;
    while read_record(&mut input, &mut record).with_context(|| {
        format!(
            "第 {} 条记录读取失败，请检查编码及引号",
            header + result.count + 1
        )
    })? {
        ensure!(
            record.len() == result.fields.len(),
            "第 {} 条记录有 {} 列，表头有 {} 列。请检查分隔符、表头行及引号",
            header + result.count + 1,
            record.len(),
            result.fields.len()
        );
        if result.count < limit {
            result.rows.push(record.iter().map(Value::from).collect());
        }
        result.count += 1;
        check.row(result.count)?;
        result.flush_if_ready(&mut batch)?;
    }
    if !result.rows.is_empty()
        && let Some(f) = batch.as_mut()
    {
        f(&result)?;
        result.rows.clear();
    }
    Ok(result)
}
