//! Numeric identifiers are often stored as numbers with a zero-only format.
//! Decode that narrow, unambiguous case without coercing dates, real-valued
//! measurements, or text, and tell the preview which values were affected.
use super::Checkpoint;
use anyhow::{Result, ensure};
use calamine::{Sheets, XlsxCellReader};
use serde_json::Value;
use std::{collections::BTreeMap, fs::File, io::BufReader};

type Input = BufReader<File>;
type Coord = (u32, u32);

pub(super) struct Formats<'a> {
    reader: Option<XlsxCellReader<'a, Input>>,
    widths: Vec<Option<usize>>,
    pending: Option<(Coord, usize)>,
    scanned: usize,
}
impl<'a> Formats<'a> {
    pub(super) fn read(book: &'a mut Sheets<Input>, name: &str) -> Result<Self> {
        let mut s = Self {
            reader: None,
            widths: vec![],
            pending: None,
            scanned: 0,
        };
        if let Sheets::Xlsx(x) = book {
            // Only open a second XML pass for workbooks with such a style.
            // Don't allocate a rectangular range for sparse sheet formatting.
            let cells = x.worksheet_cells_reader(name)?;
            s.widths = cells
                .styles()
                .iter()
                .map(|style| {
                    let code = &style.number_format.as_ref()?.format_code;
                    ((2..=128).contains(&code.len()) && code.bytes().all(|b| b == b'0'))
                        .then_some(code.len())
                })
                .collect();
            if s.widths.iter().any(Option::is_some) {
                s.reader = Some(cells);
            }
        }
        Ok(s)
    }
    pub(super) fn width(&mut self, cell: Coord, check: &Checkpoint) -> Result<Option<usize>> {
        loop {
            if let Some((pos, w)) = self.pending {
                if pos >= cell {
                    return Ok((pos == cell).then_some(w));
                }
                self.pending = None;
            }
            let Some(reader) = self.reader.as_mut() else {
                return Ok(None);
            };
            check.row(self.scanned)?;
            self.scanned += 1;
            let Some((y, x, id)) = reader.next_style_id()? else {
                self.reader = None;
                return Ok(None);
            };
            if let Some(w) = self.widths.get(id).copied().flatten() {
                self.pending = Some(((y, x), w));
            }
        }
    }
}

pub(super) struct Columns {
    widths: Vec<Option<usize>>,
    raw: bool,
}
impl Columns {
    pub(super) fn new(
        fields: &[String],
        configured: &BTreeMap<String, usize>,
        raw: bool,
    ) -> Result<Self> {
        let mut widths = vec![None; fields.len()];
        for (name, w) in configured {
            ensure!((1..=128).contains(w), "「{name}」的补零位数应为 1 到 128");
            let Some(idx) = fields.iter().position(|f| f == name) else {
                anyhow::bail!("找不到要补零的列「{name}」，请核对工作表和表头行")
            };
            widths[idx] = Some(*w);
        }
        Ok(Self { widths, raw })
    }
    pub(super) fn resolve(
        &self,
        index: usize,
        row: usize,
        column: &str,
        raw: Value,
        style: Option<usize>,
        examples: &mut Vec<String>,
    ) -> Result<Value> {
        let explicit = self.widths[index];
        let Some(width) = explicit.or(style) else {
            return Ok(raw);
        };
        if raw.is_null() || raw.is_string() {
            // Text (including a date converted by the workbook reader) must
            // retain its exact contents. Never truncate an existing long code.
            return Ok(raw);
        }
        let Some(number) = raw.as_u64() else {
            ensure!(
                explicit.is_none(),
                "「{column}」中有非正整数或小数，无法作为编号补零"
            );
            return Ok(raw);
        };
        let shown = format!("{number:0width$}");
        let preserve = self.raw && explicit.is_none();
        if examples.len() < 8 && (shown.len() > number.to_string().len() || explicit.is_some()) {
            let label = if explicit.is_some() {
                "指定补零"
            } else {
                "Excel 显示"
            };
            let used = if preserve {
                "保留数值"
            } else {
                "读取为文本"
            };
            examples.push(format!(
                "第 {row} 行「{column}」存储值 {number}，{label} {shown}，{used}"
            ));
        }
        Ok(if preserve { raw } else { shown.into() })
    }
}
