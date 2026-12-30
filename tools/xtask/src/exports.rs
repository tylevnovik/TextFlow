//! Match semantic exports to the JSON run using the XLSX relationship IDs,
//! not the physical order of worksheets. XML parsing forbids DTDs by default.
use crate::{archive::read_zip, common::csv_rows};
use anyhow::{Context, Result, ensure};
use roxmltree::Document;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, str};

fn sheet_counts(zip: &[u8]) -> Result<BTreeMap<String, usize>> {
    let mut parts = BTreeMap::new();
    read_zip(zip, |name, data| {
        if name.starts_with("xl/") && (name.ends_with(".xml") || name.ends_with(".rels")) {
            parts.insert(name.to_owned(), str::from_utf8(data)?.to_owned());
        }
        Ok(())
    })?;
    let part = |name: &str| -> Result<_> {
        Ok(Document::parse(
            parts.get(name).with_context(|| format!("Missing {name}"))?,
        )?)
    };
    let book = part("xl/workbook.xml")?;
    let links = part("xl/_rels/workbook.xml.rels")?;
    let mut targets = BTreeMap::new();
    for link in links
        .descendants()
        .filter(|n| n.has_tag_name("Relationship"))
    {
        let id = link.attribute("Id").context("Missing relationship ID")?;
        let path = link
            .attribute("Target")
            .context("Missing worksheet target")?;
        ensure!(
            targets.insert(id, path).is_none(),
            "Duplicate workbook relationship {id}"
        );
    }
    let mut counts = BTreeMap::new();
    for sheet in book.descendants().filter(|n| n.has_tag_name("sheet")) {
        let name = sheet.attribute("name").context("Missing worksheet name")?;
        let id = sheet
            .attribute((
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                "id",
            ))
            .context("Missing sheet relationship")?;
        let path = targets.get(id).context("Broken sheet relationship")?;
        let path = path
            .strip_prefix('/')
            .map(str::to_owned)
            .unwrap_or_else(|| format!("xl/{path}"));
        let data = part(&path)?;
        let rows = data
            .descendants()
            .filter(|n| n.has_tag_name("sheetData"))
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name("row"))
            .count();
        let count = rows.checked_sub(1).context("Missing worksheet header")?;
        ensure!(
            counts.insert(name.to_owned(), count).is_none(),
            "Duplicate sheet {name}"
        );
    }
    Ok(counts)
}

pub fn validate(folder: &Path, tables: &Value, model: &str) -> Result<Value> {
    let mut count = 0;
    let pattern = regex::Regex::new("^(semantic|research)_[a-z0-9_]+$")?;
    for (name, rows) in tables.as_object().context("Missing export tables")? {
        let rows = rows.as_array().context("Missing rows")?;
        if rows.is_empty() {
            continue;
        }
        ensure!(pattern.is_match(name), "Invalid table name");
        let records = csv_rows(&fs::read(folder.join(format!("{name}.csv")))?)?;
        ensure!(records.len() == rows.len(), "{name} CSV count");
        for (record, row) in records.iter().zip(rows) {
            for key in [
                "doc_id",
                "unit_id",
                "source_doc_id",
                "target_doc_id",
                "vector",
            ] {
                if let Some(v) = row.get(key) {
                    let expected = v
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string());
                    ensure!(record[key] == expected, "{name} CSV/JSON mismatch in {key}");
                }
            }
        }
        count += 1;
    }
    let counts = sheet_counts(&fs::read(folder.join("tables.xlsx"))?)?;
    ensure!(counts.len() >= count, "Missing spreadsheets");
    for (key, title) in [
        ("embedding", "文本向量"),
        ("ner", "命名实体识别"),
        ("projection", "语义地图"),
        ("rerank", "相关性重排"),
    ] {
        let rows = tables[format!("semantic_{key}")]
            .as_array()
            .context("Missing result table")?;
        ensure!(
            counts.get(title) == Some(&rows.len()),
            "{title} XLSX/JSON count"
        );
    }
    let html = fs::read_to_string(folder.join("report.html"))?.to_lowercase();
    for label in [
        "<html",
        "语义地图",
        "命名实体识别",
        model,
        "bm25",
        "hnsw",
        "因果",
        "近邻",
    ] {
        ensure!(
            html.contains(label),
            "HTML missing recorded method or caveat: {label}"
        );
    }
    let mut png = 0;
    for file in fs::read_dir(folder)? {
        let path = file?.path();
        if path.extension().is_some_and(|ext| ext == "png") {
            let bytes = fs::read(path)?;
            ensure!(
                bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.ends_with(b"IEND\xaeB\x60\x82"),
                "Invalid PNG"
            );
            png += 1;
        }
    }
    ensure!(png > 0, "Missing PNG charts");
    Ok(json!({"semantic_csv":count,"sheets":counts.len(),"png":png,"html":true,"json":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_counts_resolve_relationships_and_reject_missing_or_unsafe_parts() -> Result<()> {
        let build = |worksheet: &[u8]| {
            crate::archive::tests::zip(&[
            ("xl/workbook.xml", br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="results" r:id="rId3"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="rId3" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#),
            ("xl/worksheets/sheet2.xml",worksheet)
        ],zip::CompressionMethod::Deflated)
        };
        let data = build(b"<worksheet><sheetData><row/><row/><row/></sheetData></worksheet>")?;
        assert_eq!(sheet_counts(&data)?["results"], 2);
        for bad in [
            b"<sheetData/>".as_slice(),
            b"<!DOCTYPE x [<!ENTITY a 'a'>]><sheetData><row/></sheetData>",
        ] {
            assert!(sheet_counts(&build(bad)?).is_err());
        }
        Ok(())
    }
}
