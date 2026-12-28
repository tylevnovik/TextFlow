//! Fast path for long, fixed-schema sheets. The real workbook writer
//! supplies the layout, styles, dimensions, filter, header and footer. Only
//! literal data rows are streamed directly to the deflater. If the layout
//! changes or we find a non-standard cell, discard this unpublished part and
//! use the regular writer. Never translate a write error or stop into a retry.
use super::{Part, Sheet, WorkbookOptions, layout, member, save, styles};
use crate::output::{Cell, MAX_CELL};
use anyhow::Result;
use serde_json::Value;
use std::{
    io::{BufReader, BufWriter, Write},
    ops::Range,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) fn render(
    index: usize,
    table: &Sheet<'_>,
    range: Range<usize>,
    options: WorkbookOptions,
) -> Result<Option<Part>> {
    let count = range.len();
    let mut book = layout(index, table, count, options)?;
    book.workbook
        .worksheets_mut()
        .last_mut()
        .expect("reserved sheet")
        .write_number(count as u32, 0, 1.)?;
    let mut template = ZipArchive::new(BufReader::new(save(&mut book.workbook)?))?;
    let styles = styles(&mut template)?;
    let path = member(index);
    let xml = std::io::read_to_string(template.by_name(path)?)?;
    let last = count + 1;
    let placeholder = format!(r#"<row r="{last}"><c r="A{last}"><v>1</v></c></row>"#);
    let Some((prefix, suffix)) = xml.split_once(&placeholder) else {
        return Ok(None);
    };
    if !prefix.ends_with("</row>") || !suffix.starts_with("</sheetData>") {
        return Ok(None);
    }
    let mut archive = tempfile::tempfile()?;
    let mut dest = BufWriter::with_capacity(131072, &mut archive);
    let mut zip = ZipWriter::new(&mut dest);
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(1));
    zip.start_file("xl/styles.xml", options)?;
    zip.write_all(&styles)?;
    zip.start_file(path, options.large_file(true))?;
    zip.write_all(prefix.as_bytes())?;
    let mut buffer = Vec::with_capacity(131072);
    let mut row = 1;
    let mut supported = true;
    table.visit(range, |cells| {
        if !supported {
            return Ok(());
        }
        row += 1;
        supported = append(&mut buffer, row, cells);
        if buffer.len() >= 65536 {
            zip.write_all(&buffer)?;
            buffer.clear();
        }
        Ok(())
    })?;
    if !supported {
        return Ok(None);
    }
    table.checkpoint()?;
    zip.write_all(&buffer)?;
    zip.write_all(suffix.as_bytes())?;
    zip.finish()?;
    dest.flush()?;
    drop(dest);
    Ok(Some(Part { index, archive }))
}

fn append(out: &mut Vec<u8>, row: usize, cells: &[Cell<'_>]) -> bool {
    let mut row_number = itoa::Buffer::new();
    let row = row_number.format(row).as_bytes();
    out.extend_from_slice(b"<row r=\"");
    out.extend_from_slice(row);
    out.extend_from_slice(b"\">");
    let start = out.len();
    for (column, cell) in cells.iter().enumerate() {
        let open = |out: &mut Vec<u8>| {
            out.extend_from_slice(b"<c r=\"");
            out.push(b'A' + column as u8);
            out.extend_from_slice(row);
        };
        let text = match cell {
            Cell::Text(s) => *s,
            Cell::Json(value) => match value.as_ref() {
                Value::String(s) => s,
                Value::Null => continue,
                Value::Number(v) => {
                    open(out);
                    out.extend_from_slice(b"\"><v>");
                    if let Some(n) = v
                        .as_i64()
                        .filter(|x| x.unsigned_abs() < 1_000_000_000_000_000)
                    {
                        out.extend_from_slice(itoa::Buffer::new().format(n).as_bytes())
                    } else if let Some(n) = v.as_f64().filter(|n| n.abs() < 1e15) {
                        write!(out, "{n}").expect("Vec writer")
                    } else {
                        return false;
                    }
                    out.extend_from_slice(b"</v></c>");
                    continue;
                }
                _ => return false,
            },
        };
        if text.is_empty() {
            continue;
        }
        // Reserve Excel escape sequences, control characters and long
        // UTF-16 cells for the standard writer. Treat formulas as text.
        if text.len() > MAX_CELL || text.contains("_x") {
            return false;
        }
        open(out);
        out.extend_from_slice(b"\" t=\"inlineStr\"><is><t");
        if text.starts_with([' ', '\t', '\n']) || text.ends_with([' ', '\t', '\n']) {
            out.extend_from_slice(b" xml:space=\"preserve\"");
        }
        out.push(b'>');
        let bytes = text.as_bytes();
        let mut from = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let entity: &[u8] = match b {
                b'&' => b"&amp;",
                b'<' => b"&lt;",
                b'>' => b"&gt;",
                b'\t' | b'\n' => continue,
                0..=31 => return false,
                0xef if bytes[i..].starts_with(b"\xef\xbf\xbe")
                    || bytes[i..].starts_with(b"\xef\xbf\xbf") =>
                {
                    return false;
                }
                _ => continue,
            };
            out.extend_from_slice(&bytes[from..i]);
            out.extend_from_slice(entity);
            from = i + 1;
        }
        out.extend_from_slice(&bytes[from..]);
        out.extend_from_slice(b"</t></is></c>");
    }
    if out.len() == start {
        return false;
    }
    out.extend_from_slice(b"</row>");
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{StreamBook, fill};
    use serde::Serialize;
    use std::io::read_to_string;

    #[derive(Serialize, Copy, Clone)]
    struct Observation<'a> {
        id: &'a str,
        title: &'a str,
        year: i32,
        score: f64,
    }
    fn sheet<'a>(data: &'a [Observation<'a>]) -> Result<Sheet<'a>> {
        Sheet::flat(
            "obs",
            "测量",
            data,
            ["id", "title", "year", "score"],
            |r| {
                [
                    Cell::Text(r.id),
                    Cell::Text(r.title),
                    Cell::number(r.year),
                    Cell::number(r.score),
                ]
            },
        )
    }

    #[test]
    fn deflated_rows_match_inline_text_and_floats_including_split_pages() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let data = [
            Observation {
                id: "0001",
                title: "开头",
                year: 2024,
                score: 1.,
            },
            Observation {
                id: "=HYPERLINK()",
                title: " <研 & 究>！\t",
                year: -5,
                score: 0.125,
            },
            Observation {
                id: "测试-42",
                title: "\n第二行\n",
                year: 0,
                score: -0.,
            },
            Observation {
                id: " https://example.org ",
                title: "",
                year: 2098,
                score: 0.0000000000002,
            },
            Observation {
                id: "x",
                title: "文本，🛤️",
                year: 121,
                score: 0.1 + 0.2,
            },
        ];
        let table = sheet(&data)?;
        let mut reference = StreamBook::new();
        let mut streamed = StreamBook::new();
        for (index, range) in [0..data.len(), 2..data.len()].into_iter().enumerate() {
            reference.reserve(&table, range.len())?;
            streamed.reserve(&table, range.len())?;
            fill(
                reference.workbook.worksheets_mut().last_mut().unwrap(),
                &table,
                range.clone(),
            )?;
            streamed
                .parts
                .push(render(index, &table, range, streamed.options)?.expect("streamed sheet"));
        }
        let (a, b) = (temp.path().join("a.xlsx"), temp.path().join("b.xlsx"));
        reference.finish(&a)?;
        streamed.finish(&b)?;
        let mut a = ZipArchive::new(std::fs::File::open(&a)?)?;
        let mut b = ZipArchive::new(std::fs::File::open(&b)?)?;
        assert!(a.file_names_raw().eq(b.file_names_raw()));
        for i in 0..a.len() {
            let entry = a.by_index(i)?;
            let name = entry.name()?.into_owned();
            if name != "docProps/core.xml" {
                assert_eq!(
                    read_to_string(entry)?,
                    read_to_string(b.by_index(i)?)?,
                    "{name}"
                );
            }
        }
        Ok(())
    }
    #[test]
    fn compressed_templates_preserve_the_parent_workbook_settings() -> Result<()> {
        let data = [Observation {
            id: "001",
            title: "alpha",
            year: 2026,
            score: 1.0,
        }];
        let table = sheet(&data)?;
        let options = WorkbookOptions {
            freeze: crate::Freeze::Header,
            autofilter: false,
        };
        for part in [
            render(0, &table, 0..1, options)?.expect("fast template"),
            super::super::part(0, &table, 0..1, options)?,
        ] {
            let mut zip = ZipArchive::new(BufReader::new(part.archive))?;
            let xml = read_to_string(zip.by_name(member(0))?)?;
            assert!(xml.contains("ySplit=\"1\"") && !xml.contains("xSplit="));
            assert!(!xml.contains("<autoFilter "));
        }
        Ok(())
    }

    #[test]
    fn fallback_and_cancellation_are_distinct() -> Result<()> {
        for title in ["_x001A_", "\rX", "A\u{7}B"] {
            let data = [Observation {
                id: "id",
                title,
                year: 1,
                score: 0.5,
            }];
            assert!(render(0, &sheet(&data)?, 0..1, WorkbookOptions::default())?.is_none());
        }
        let data = [Observation {
            id: "id",
            title: "标题",
            year: 1,
            score: 0.5,
        }];
        let mut table = sheet(&data)?;
        table.set_checkpoint(&|| anyhow::bail!("cancelled"));
        assert_eq!(
            render(0, &table, 0..1, WorkbookOptions::default())
                .err()
                .unwrap()
                .to_string(),
            "cancelled"
        );
        Ok(())
    }
}
