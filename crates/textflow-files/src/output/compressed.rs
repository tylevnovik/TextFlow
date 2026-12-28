//! A large worksheet containing only literal values and inline strings is a self-contained
//! ZIP entry when its style table matches the parent workbook. Compress
//! such sheets on the same pool that fills them. Retain the original ZIP
//! member order, global sheet names, defined ranges and workbook metadata.
mod inline;
use super::{Sheet, StreamBook, WorkbookOptions, fill};
use anyhow::{Result, ensure};
use rust_xlsxwriter::Workbook;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufReader, BufWriter, Write},
    ops::Range,
};
use zip::{ZipArchive, ZipWriter};

pub(super) const MIN_ROWS: usize = 65_536;

pub(super) struct Part {
    index: usize,
    archive: File,
}

fn save(book: &mut Workbook) -> Result<File> {
    let mut file = tempfile::tempfile()?;
    let mut output = BufWriter::with_capacity(131072, &mut file);
    book.save_to_writer(&mut output)?;
    output.flush()?;
    drop(output);
    Ok(file)
}

fn layout(
    index: usize,
    table: &Sheet<'_>,
    rows: usize,
    options: WorkbookOptions,
) -> Result<StreamBook> {
    let mut part = StreamBook::configured(options);
    part.workbook.set_zip_compression_level(1);
    if index != 0 {
        // Only the first sheet may be marked active by the writer. This
        // empty initial tab never enters the assembled workbook.
        let dummy = super::name("TF_Index", &mut part.used);
        part.workbook
            .add_worksheet_with_constant_memory()?
            .set_name(dummy)?;
    }
    part.reserve(table, rows)?;
    Ok(part)
}

pub(super) fn eligible(table: &Sheet<'_>, count: usize) -> bool {
    count >= MIN_ROWS
        && (1..=26).contains(&table.fields.len())
        && table
            .scan
            .as_ref()
            .is_some_and(|(schema, _)| schema == &table.fields)
}

fn member(index: usize) -> &'static str {
    if index == 0 {
        "xl/worksheets/sheet1.xml"
    } else {
        "xl/worksheets/sheet2.xml"
    }
}

pub(super) fn part(
    index: usize,
    table: &Sheet<'_>,
    range: Range<usize>,
    options: WorkbookOptions,
) -> Result<Part> {
    if eligible(table, range.len())
        && let Some(part) = inline::render(index, table, range.clone(), options)?
    {
        return Ok(part);
    }
    let mut part = layout(index, table, range.len(), options)?;
    fill(
        part.workbook
            .worksheets_mut()
            .last_mut()
            .expect("reserved sheet"),
        table,
        range,
    )?;
    table.checkpoint()?;
    Ok(Part {
        index,
        archive: save(&mut part.workbook)?,
    })
}

fn styles(archive: &mut ZipArchive<BufReader<File>>) -> Result<Vec<u8>> {
    // Do not splice a part if a future layout requires a shared string
    // table, links, or other sheet-scoped relationships.
    ensure!(
        !archive
            .file_names_raw()
            .any(|s| s == b"xl/sharedStrings.xml" || s.starts_with(b"xl/worksheets/_rels/")),
        "工作簿含跨表关联，不能独立压缩"
    );
    let mut buf = Vec::new();
    std::io::copy(&mut archive.by_name("xl/styles.xml")?, &mut buf)?;
    Ok(buf)
}

pub(super) fn assemble(
    book: &mut Workbook,
    parts: Vec<Part>,
    output: &mut BufWriter<&mut File>,
) -> Result<()> {
    let mut pending = parts
        .into_iter()
        .map(|p| (format!("xl/worksheets/sheet{}.xml", p.index + 1), p))
        .collect::<HashMap<_, _>>();
    let mut parent = ZipArchive::new(BufReader::new(save(book)?))?;
    let expected = styles(&mut parent)?;
    let mut writer = ZipWriter::new(output);
    for i in 0..parent.len() {
        let entry = parent.by_index_raw(i)?;
        if let Some(part) = pending.remove(entry.name()?.as_ref()) {
            let mut source = ZipArchive::new(BufReader::new(part.archive))?;
            ensure!(styles(&mut source)? == expected, "工作表格式与工作簿不同");
            let key = member(part.index);
            writer.raw_copy_file_rename(source.by_name(key)?, entry.name()?)?;
        } else {
            writer.raw_copy_file(entry)?;
        }
    }
    ensure!(pending.is_empty(), "工作簿缺少目标工作表");
    writer.finish()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::write_workbook;
    use serde_json::json;
    use std::io::read_to_string;

    #[test]
    fn mixed_sheet_compression_matches_regular_writer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let regular = temp.path().join("regular.xlsx");
        let combined = temp.path().join("combined.xlsx");
        let values = [
            json!({"id":"0012","title":"中文&<>","ok":true,"number":4.12}),
            json!({"id":"－020","title":"=A1","ok":false,"number":null}),
        ];
        let repeat = |key, label| -> Result<_> {
            let mut s = Sheet::json(key, label, &values)?;
            s.count = MIN_ROWS;
            let row = s.row.clone();
            s.row = std::sync::Arc::new(move |i| row(i % 2));
            Ok(s)
        };
        let tables = [
            repeat("a", "TF_Index")?,
            Sheet::json("b", "其他", &values)?,
            repeat("c", "TF_Index")?,
        ];
        write_workbook(&tables, &regular)?;
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()?
            .install(|| -> Result<()> {
                let mut book = StreamBook::new();
                book.add_tables(&tables)?;
                assert_eq!(book.parts.len(), 2);
                book.finish(&combined)
            })?;
        let mut a = ZipArchive::new(File::open(&regular)?)?;
        let mut b = ZipArchive::new(File::open(&combined)?)?;
        assert!(a.file_names_raw().eq(b.file_names_raw()));
        for i in 0..a.len() {
            let entry = a.by_index(i)?;
            let name = entry.name()?.into_owned();
            if name == "docProps/core.xml" {
                continue;
            }
            let content = read_to_string(entry)?;
            let other = read_to_string(b.by_index(i)?)?;
            assert!(content == other, "mismatch for {name}");
        }
        Ok(())
    }
}
