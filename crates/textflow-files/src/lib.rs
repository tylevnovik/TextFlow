//! Shared, offline file readers and reports for the standalone and project engines.
#![forbid(unsafe_code)]
pub mod audio;
mod limited;
pub use limited::LimitedCopy;
mod instance;
pub use instance::split_result_key;
mod memory;
pub use memory::xlsx_expanded_bytes;
mod input;
pub use input::{
    Delimiter, FileReader, ReadOptions, SparseTable, Table, TextEncoding, TextUnit, UniqueKeyJson,
    YearValue, from_json, from_json_within, read, sparse_json, sparse_jsonl, value_text, visit,
    year, year_value,
};
pub mod metrics;
mod output;
pub use output::safe_text as spreadsheet_text;
pub use output::{Cell, Sheet, clipboard_row, write_csv, write_workbook};
mod cache;
pub use cache::ExportCache;
mod charts;
pub use charts::figure;
pub use charts::{png_workspace, png_workspace_for, warm_fonts};
mod report;
use anyhow::{Context, Result, ensure};
pub use report::{
    ArchiveTable, ArchiveWriter, ChartOptions, CsvOptions, ExportOptions, ExportTicket, Formats,
    Freeze, OutputFile, PanelComposition, PanelFigure, Report, ReportPanel, StoredTable,
    WorkbookOptions,
};
use std::{fs, path::Path};

/// A failed write never leaves a partial result at the requested path, and
/// a concurrent creator wins over this writer rather than losing its file.
pub fn publish_file(
    destination: &Path,
    build: impl FnOnce(&mut dyn std::io::Write) -> Result<()>,
) -> Result<()> {
    use std::io::{BufWriter, Write};
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(
        !destination.try_exists()?,
        "输出文件已存在，请指定新的文件名"
    );
    let mut file = tempfile::Builder::new()
        .prefix(".textflow-")
        .tempfile_in(parent)?;
    {
        let mut out = BufWriter::with_capacity(65536, &mut file);
        build(&mut out)?;
        out.flush()?;
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(destination)
        .context("无法保存输出文件，请检查目录和文件名")?;
    Ok(())
}

/// Keep partial exports and newly created projects invisible to the index.
/// Staging next to the destination makes the final rename local to one volume.
pub fn publish<T>(destination: &Path, build: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(!destination.try_exists()?, "输出目录已存在，请指定新的目录");
    let folder = tempfile::Builder::new()
        .prefix(".textflow-")
        .tempdir_in(parent)
        .context("无法创建暂存目录")?;
    let output = build(folder.path())?;
    ensure!(!destination.try_exists()?, "输出目录已被占用");
    fs::rename(folder.path(), destination).context("无法保存完整目录")?;
    let _ = folder.keep();
    Ok(output)
}

#[test]
fn staging_preserves_existing_data_and_cleans_up_after_failure() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("output");
    let broken = publish::<()>(&dir, |stage| {
        fs::write(stage.join("test"), "first")?;
        anyhow::bail!("simulated write error")
    });
    assert!(broken.is_err());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    publish(&dir, |stage| Ok(fs::write(stage.join("test"), "second")?)).unwrap();
    assert!(publish(&dir, |_| Ok(())).is_err());
    assert_eq!(fs::read_to_string(dir.join("test")).unwrap(), "second");
}
#[test]
fn publishing_fails_closed_on_partial_write_and_destination_race() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let path = scratch.path().join("result.json");
    assert!(
        publish_file(&path, |out| {
            out.write_all(b"incomplete")?;
            anyhow::bail!("simulated failure")
        })
        .is_err()
    );
    assert_eq!(fs::read_dir(scratch.path())?.count(), 0);
    assert!(
        publish_file(&path, |out| {
            out.write_all(b"new")?;
            fs::write(&path, "other")?;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(fs::read_to_string(&path)?, "other");
    assert_eq!(fs::read_dir(scratch.path())?.count(), 1);
    Ok(())
}
