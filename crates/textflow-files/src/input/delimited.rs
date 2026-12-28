use super::{BatchHandler, ReadOptions, Table, encoding};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{Cursor, Read},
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

pub(super) fn read(
    path: &Path,
    options: &mut ReadOptions,
    tsv: bool,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
    check: &super::Checkpoint,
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
    let mut input = reader(Cursor::new(data).chain(source), options.delimiter);
    let mut record = csv::StringRecord::new();
    for i in 1..=header {
        check.row(i)?;
        ensure!(
            input
                .read_record(&mut record)
                .with_context(|| format!("请检查第 {i} 行及文件编码"))?,
            "指定的表头行 {header} 超出文件范围"
        );
    }
    let mut result = Table::empty(record.iter().map(str::to_owned).collect())?;
    while input.read_record(&mut record).with_context(|| {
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
