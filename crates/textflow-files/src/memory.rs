//! Input estimates from metadata only. No cells are decoded here.
use anyhow::Result;
use std::io::{Read, Seek};

/// A workbook reader loads common tables and one worksheet at a time.
/// Before parsing the workbook we don't know which part the sheet name
/// maps to, so use the largest one. ZIP sizes are estimates, not limits
/// on the dense cell range, shared-string references or Rust allocations.
pub fn xlsx_expanded_bytes(input: impl Read + Seek) -> Result<u64> {
    let mut archive = zip::ZipArchive::new(input)?;
    let mut common = 0u64;
    let mut largest = 0u64;
    for i in 0..archive.len() {
        let member = archive.by_index_raw(i)?;
        let name = member.name()?.to_ascii_lowercase();
        if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
            largest = largest.max(member.size());
        } else if matches!(
            name.as_str(),
            "xl/sharedstrings.xml"
                | "xl/styles.xml"
                | "xl/workbook.xml"
                | "xl/_rels/workbook.xml.rels"
        ) {
            common = common.saturating_add(member.size());
        }
    }
    Ok(common.saturating_add(largest))
}

#[test]
fn estimates_one_expanded_sheet_and_shared_tables_without_media() -> Result<()> {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, n) in [
        ("xl/worksheets/sheet1.xml", 32_000),
        ("xl/worksheets/sheet2.xml", 12_000),
        ("xl/sharedStrings.xml", 800),
        ("xl/styles.xml", 200),
        ("xl/media/image.png", 40_000),
    ] {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(name, options)?;
        zip.write_all(&vec![b'a'; n])?;
    }
    let archive = zip.finish()?;
    assert!(archive.get_ref().len() < 32_000);
    assert_eq!(xlsx_expanded_bytes(archive)?, 33_000);
    Ok(())
}
