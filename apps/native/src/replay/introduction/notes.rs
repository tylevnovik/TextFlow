//! Personal replays use a local compilation of public excerpts, distinct from
//! each full course CSV and from the consumer-law file used in the short case.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;
use textflow_core::{
    concordance::Concordance,
    model::{Workspace, field, rows},
};

pub const TERM: &str = "乘客";
pub const TITLE: &str = "《城市轨道交通运营管理规定》第三条";
pub const BODY: &str = "城市轨道交通运营管理应当遵循";
const MATCHES: [(&str, usize); 4] = [
    ("NOTE-T03", 2),
    ("NOTE-T04", 1),
    ("NOTE-T05", 2),
    ("NOTE-T06", 2),
];

fn excerpts() -> Result<Vec<[String; 5]>> {
    let mut records = Vec::with_capacity(18);
    for (prefix, bytes) in [
        (
            "T",
            include_bytes!("../../../../../resources/coach/transport.csv").as_slice(),
        ),
        (
            "P",
            include_bytes!("../../../../../resources/coach/batteries.csv").as_slice(),
        ),
        (
            "R",
            include_bytes!("../../../../../resources/coach/institutions.csv").as_slice(),
        ),
    ] {
        let mut reader = csv::Reader::from_reader(bytes);
        ensure!(
            reader
                .headers()?
                .iter()
                .eq(["编号", "标题", "摘要", "年份", "机构"]),
            "unexpected public excerpt columns"
        );
        for (i, row) in reader.records().take(6).enumerate() {
            let row = row?;
            ensure!(
                row[0] == format!("{prefix}{:02}", i + 1),
                "unexpected public excerpt ID"
            );
            records.push([
                format!("NOTE-{}", &row[0]),
                row[1].to_owned(),
                row[2].to_owned(),
                row[3].to_owned(),
                row[4].to_owned(),
            ]);
        }
    }
    ensure!(
        records.len() == 18,
        "expected six excerpts from each source"
    );
    Ok(records)
}

pub fn write(path: &Path) -> Result<()> {
    let records = excerpts()?;
    let mut file = csv::Writer::from_path(path)?;
    file.write_record(["id", "title", "text", "year", "institution"])?;
    for row in records {
        file.write_record(row)?;
    }
    file.flush()?;
    Ok(())
}

pub fn preview(preview: &Value) -> bool {
    let [sample] = rows(&preview["samples"]) else {
        return false;
    };
    let first = &sample["examples"][0];
    sample["count"] == 18
        && first["mapped"]["doc_id"] == "NOTE-T01"
        && first["mapped"]["title"] == TITLE
        && field(&first["mapped"], "raw_text").contains(BODY)
        && first["text_sources"] == serde_json::json!(["title", "text"])
}

pub fn check_import(ws: &Workspace, path: &Path) -> Result<()> {
    let project = ws
        .current_project
        .as_ref()
        .context("missing personal project")?;
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid notes filename")?;
    ensure!(
        matches!(project.source_files.as_slice(), [source] if source["name"] == name && source["row_count"] == 18)
            && ws.corpus.len() == 18,
        "expected only the selected personal file"
    );
    for (doc, [id, title, text, year, institution]) in ws.corpus.iter().zip(excerpts()?) {
        ensure!(
            doc["doc_id"] == id
                && doc["title"] == title
                && doc["raw_text"] == format!("{title}\n\n{text}")
                && doc["year"] == year.parse::<u64>()?
                && doc["institution"] == institution
                && doc["extra_metadata"]["_source_file_name"] == name,
            "imported document {id} does not match its selected source row"
        );
    }
    Ok(())
}

pub fn first_frequency(row: &Value) -> bool {
    row["term"] == "城市" && row["tf"] == 33 && row["df"] == 12
}

pub fn evidence(data: &Concordance, docs: &[Value]) -> bool {
    data.target.term == TERM
        && data.occurrences == 7
        && data.documents.len() == MATCHES.len()
        && MATCHES.iter().all(|&(id, hits)| {
            data.documents.iter().any(|d| {
                d.id == id
                    && d.positions.len() == hits
                    && d.original.matches(TERM).count() == hits
                    && docs.iter().any(|doc| {
                        doc["doc_id"] == id
                            && doc["title"] == d.title
                            && doc["raw_text"] == d.original
                    })
            })
        })
}

#[test]
fn passenger_hits_are_from_four_selected_transport_articles() -> Result<()> {
    let rows = excerpts()?;
    let hits = rows
        .iter()
        .filter_map(|[id, title, text, _, _]| {
            let count = title.matches(TERM).count() + text.matches(TERM).count();
            (count > 0).then_some((id.as_str(), count))
        })
        .collect::<Vec<_>>();
    assert_eq!(hits, MATCHES);
    Ok(())
}
