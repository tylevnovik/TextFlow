//! JSONL can acquire new fields on its last line. Discover their union in
//! first-seen order without retaining every document. A full import then
//! fills bounded, rectangular batches from the same verified source copy.
use super::{BatchHandler, ReadOptions, SparseTable, Table, encoding};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::{
    collections::HashSet,
    io::{BufRead, BufReader},
    path::Path,
};

fn scan(
    path: &Path,
    options: &mut ReadOptions,
    check: &super::Checkpoint,
    mut consume: impl FnMut(Map<String, Value>) -> Result<()>,
) -> Result<usize> {
    let mut reader = BufReader::with_capacity(
        64 * 1024,
        encoding::open(path, &mut options.encoding, check)?,
    );
    let mut line = String::new();
    let mut number = 0;
    let mut count = 0;
    loop {
        check.row(number)?;
        line.clear();
        number += 1;
        if reader
            .read_line(&mut line)
            .with_context(|| format!("JSONL 第 {number} 行解码失败"))?
            == 0
        {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let super::UniqueKeyJson(value) =
            serde_json::from_str(&line).with_context(|| format!("JSONL 第 {number} 行解析失败"))?;
        let Value::Object(value) = value else {
            anyhow::bail!("JSONL 第 {number} 行需要一个完整对象");
        };
        consume(value)?;
        count += 1;
    }
    Ok(count)
}
fn project(fields: &[String], mut row: Map<String, Value>) -> Vec<Value> {
    fields
        .iter()
        .map(|f| row.get_mut(f).map(Value::take).unwrap_or_default())
        .collect()
}

/// Sparse projection for callers that map each line straight into a record:
/// keep only the keys present on that line, in first-seen field order, instead
/// of allocating a null cell for every field the file ever mentions.
pub(super) fn sparse(
    path: &Path,
    options: &mut ReadOptions,
    limit: usize,
    check: &super::Checkpoint,
) -> Result<SparseTable> {
    let mut found = HashSet::<String>::new();
    let mut fields = Vec::new();
    let mut rows = Vec::new();
    let count = scan(path, options, check, |row| {
        for key in row.keys() {
            if found.insert(key.clone()) {
                fields.push(key.clone());
            }
        }
        if rows.len() < limit {
            rows.push(row);
        }
        Ok(())
    })?;
    super::validate_fields(&fields)?;
    Ok(SparseTable {
        fields,
        rows,
        count,
    })
}

pub(super) fn read(
    path: &Path,
    options: &mut ReadOptions,
    limit: usize,
    mut batch: Option<&mut BatchHandler<'_>>,
    check: &super::Checkpoint,
) -> Result<Table> {
    let mut found = HashSet::<String>::new();
    let mut keys = Vec::new();
    let mut sample = Vec::new();
    let count = scan(path, options, check, |row| {
        for key in row.keys() {
            if !found.contains(key) {
                found.insert(key.clone());
                keys.push(key.clone());
            }
        }
        if batch.is_none() && sample.len() < limit {
            sample.push(row)
        }
        Ok(())
    })?;
    let mut out = Table::empty(keys)?;
    if batch.is_some() {
        let reread = scan(path, options, check, |row| {
            ensure!(
                row.keys().all(|k| found.contains(k)),
                "读取期间 JSONL 的字段发生变化"
            );
            out.rows.push(project(&out.fields, row));
            out.count += 1;
            out.flush_if_ready(&mut batch)
        })?;
        ensure!(reread == count, "读取期间 JSONL 的记录数发生变化");
    } else {
        out.count = count;
        out.rows = sample
            .into_iter()
            .map(|r| project(&out.fields, r))
            .collect();
    }
    Ok(out)
}
