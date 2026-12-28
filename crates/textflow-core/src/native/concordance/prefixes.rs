//! A retained token stream can feed both phrase rankers and legacy counts.
//! Store the split separately so every table and export keeps its old schema.
use super::{Words, phrases, store};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, bufread::GzDecoder, write::GzEncoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};
use textflow_compute::{Report, excludes_appended_ngrams, result_base};

fn path(dir: &Path, stream: &str) -> Result<PathBuf> {
    // Derive the name from the table key, never from a path in project.json.
    store::child(dir, &format!("{stream}.keyword-prefixes.gz"))
}

/// Version 1 has one little-endian u64 per archived token row, in table order.
/// An empty prefix is meaningful when only generated terms survived filtering.
pub(in crate::native) fn save(dir: &Path, report: &Report, trace: &mut Value) -> Result<()> {
    for (stream, lengths) in &report.keyword_prefixes {
        let file = File::create_new(path(dir, stream)?)?;
        let mut out = BufWriter::new(GzEncoder::new(file, Compression::fast()));
        let mut hash = Sha256::new();
        for &end in lengths {
            let bytes = u64::try_from(end)?.to_le_bytes();
            hash.update(bytes);
            out.write_all(&bytes)?;
        }
        let file = out.into_inner().map_err(|e| e.into_error())?.finish()?;
        let digest: [u8; 32] = hash.finalize().into();
        trace["keyword_prefixes"][stream] = json!({
            "version":1, "rows":lengths.len(), "bytes":file.metadata()?.len(), "sha256":digest
        });
    }
    Ok(())
}

pub(super) fn apply(
    dir: &Path,
    plan: &Value,
    key: &str,
    stream: &str,
    words: &mut [Words],
) -> Result<()> {
    // Older runs have no snapshot marker. Preserve their original behavior:
    // underscores alone cannot distinguish protected terms from generated ones.
    if plan.get("keyword_prefixes").is_none()
        || !phrases::details(plan, key).is_some_and(excludes_appended_ngrams)
    {
        return Ok(());
    }
    let meta = &plan["keyword_prefixes"][stream];
    ensure!(
        meta["version"] == 1 && meta["rows"] == words.len(),
        "关键词词序快照版本或文档数不匹配"
    );
    let file = File::open(path(dir, stream)?).context("找不到关键词词序快照")?;
    let info = file.metadata()?;
    let size = info.len();
    // Bound both compressed and decoded data by the actual table, independent
    // of the snapshot metadata. Allow gzip headers even for a one-row stream.
    let cap = (words.len() as u64).saturating_mul(16).saturating_add(128);
    ensure!(
        info.is_file() && size <= cap && meta["bytes"] == size,
        "关键词词序快照大小异常"
    );
    let mut decoder = BufReader::new(GzDecoder::new(BufReader::new(file)));
    let mut hash = Sha256::new();
    let mut bytes = [0; 8];
    for row in words {
        decoder
            .read_exact(&mut bytes)
            .context("关键词词序快照不完整")?;
        hash.update(bytes);
        let end = usize::try_from(u64::from_le_bytes(bytes))?;
        ensure!(end <= row.filtered_tokens.len(), "关键词词序超出分词表范围");
        row.filtered_tokens.truncate(end);
    }
    let digest: [u8; 32] = hash.finalize().into();
    ensure!(
        decoder.fill_buf()?.is_empty()
            && decoder.into_inner().into_inner().fill_buf()?.is_empty()
            && meta["sha256"] == json!(digest),
        "关键词词序快照校验失败"
    );
    Ok(())
}

/// Quick statistics expose the main projections only. Borrow the original
/// slices so looking up a single document never copies all its siblings.
pub(crate) fn quick<'a>(
    report: &'a Report,
    key: &str,
) -> Result<impl Iterator<Item = (&'a str, &'a [String])> + 'a> {
    let table = &report.tables.filtered_documents;
    let owner = phrases::operation(key)
        .filter(|_| key == result_base(key))
        .and_then(|op| report.operations.get(op))
        .and_then(|op| match op.details["shared_with"].as_str() {
            Some(id) => report.operations.get(id),
            None => Some(op),
        });
    let lengths = if owner.is_some_and(|op| excludes_appended_ngrams(&op.details)) {
        let ends = report
            .keyword_prefixes
            .get("filtered_documents")
            .context("缺少关键词词序")?;
        ensure!(
            ends.len() == table.len()
                && table
                    .iter()
                    .zip(ends)
                    .all(|(row, &end)| end <= row.filtered_tokens.len()),
            "关键词词序与分词表不匹配"
        );
        Some(ends)
    } else {
        None
    };
    Ok(table.iter().enumerate().map(move |(i, row)| {
        let tokens = row.filtered_tokens.as_slice();
        (
            row.doc_id.as_ref(),
            lengths.map_or(tokens, |ends| &tokens[..ends[i]]),
        )
    }))
}
