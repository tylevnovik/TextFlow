//! Headless measurement of the exact Studio commands, without GPUI, on
//! the bundled NTRS references or a generated benchmark CSV.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};
use textflow_core::{
    engine::{Action, Config, Session},
    table::{Packed, Selection},
};

fn search_id<'a>(ids: impl IntoIterator<Item = &'a Value>, synthetic: bool) -> Result<&'a str> {
    if synthetic {
        return Ok("D000000");
    }
    // Search scans all columns for substrings. A longest NTRS ID cannot be
    // the prefix of another document ID in this particular result.
    let mut target = "";
    for value in ids {
        let id = value.as_str().context("missing document ID")?;
        ensure!(
            id.strip_prefix("NTRS-")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())),
            "unexpected reference document ID: {id}"
        );
        if id.len() > target.len() {
            target = id;
        }
    }
    ensure!(!target.is_empty(), "no reference document rows");
    Ok(target)
}

fn document_metrics<'a>(
    count: usize,
    target: &str,
    id: impl Fn(usize) -> &'a Value,
    select: impl Fn(&mut Selection, &str),
) -> Result<Value> {
    let mut selection = Selection::default();
    selection.sort_by("doc_id");
    let begin = Instant::now();
    select(&mut selection, "");
    let sort_ms = begin.elapsed().as_secs_f64() * 1000.;
    ensure!(
        selection.visible.len() == count
            && selection
                .visible
                .windows(2)
                .all(|ij| id(ij[0]).as_str() >= id(ij[1]).as_str()),
        "missing or unsorted rows"
    );
    let begin = Instant::now();
    select(&mut selection, target);
    let filter_ms = begin.elapsed().as_secs_f64() * 1000.;
    ensure!(
        !selection.visible.is_empty() && selection.visible.iter().all(|&i| id(i) == target),
        "missing or incorrect matches"
    );
    Ok(
        json!({"rows":count,"sort_ms":sort_ms,"search_ms":filter_ms,"search_id":target,"matches":selection.visible.len()}),
    )
}

fn table_metrics(packed: Option<&Packed>, value: &Value, synthetic: bool) -> Result<Value> {
    let mut data = if let Some(table) = packed {
        let (ids, _) = table.column("doc_id").context("missing doc_id column")?;
        document_metrics(
            table.len(),
            search_id(ids, synthetic)?,
            |i| table.cell(i, "doc_id"),
            |sel, query| table.select(sel, query, None),
        )?
    } else {
        let rows = value["rows"].as_array().context("missing results")?;
        // The small reference tables normally stay below the packed threshold.
        if !synthetic && rows.first().is_some_and(|r| r.get("doc_id").is_some()) {
            document_metrics(
                rows.len(),
                search_id(rows.iter().map(|r| &r["doc_id"]), false)?,
                |i| &rows[i]["doc_id"],
                |sel, query| sel.rebuild(rows, query, &[], |_| true),
            )?
        } else {
            json!({"rows":rows.len()})
        }
    };
    data["packed"] = packed.is_some().into();
    Ok(data)
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let resources = PathBuf::from(
        args.next()
            .context("provide a Rust package resources directory")?,
    )
    .canonicalize()?;
    let workspace = PathBuf::from(args.next().context("provide a new workspace below TEMP")?);
    ensure!(
        workspace.is_absolute()
            && !workspace.exists()
            && workspace
                .parent()
                .context("missing parent")?
                .canonicalize()?
                .starts_with(env::temp_dir().canonicalize()?),
        "use a fresh scratch workspace"
    );
    ensure!(
        resources.join("native-catalog.json").is_file(),
        "missing catalog"
    );
    let mut session = Session::new(Config {
        resources,
        workspace: workspace.clone(),
    });
    let mut projects = vec![];
    let mut synthetic = None;
    for line in io::stdin().lines() {
        let input: Value = serde_json::from_str(&line?)?;
        let payload = &input["payload"];
        let start = Instant::now();
        let data = match input["action"].as_str() {
            Some("native-index") => {
                let ws = session
                    .execute(Action::LoadWorkspace, &json!({}), |_| {})?
                    .workspace
                    .unwrap();
                ensure!(
                    ws.recent_projects.len() == 3,
                    "expected three NTRS reference projects"
                );
                projects = ws.recent_projects.iter().map(|p| p.id.clone()).collect();
                json!({"recent_projects":ws.recent_projects.iter().map(|p|json!({"name":p.name,"id":p.id,"path":p.path,"document_count":p.document_count})).collect::<Vec<_>>()})
            }
            Some("open-project") => {
                ensure!(
                    projects.iter().any(|s| payload["project_id"] == *s),
                    "unknown project"
                );
                session.execute(Action::OpenProject, payload, |_| {})?.value
            }
            Some("import-synthetic") => {
                let csv = workspace.parent().unwrap().join("synthetic.csv");
                ensure!(
                    csv.is_file() && !csv.symlink_metadata()?.is_symlink(),
                    "missing generated input"
                );
                let ws = session
                    .execute(
                        Action::CreateProject,
                        &json!({"name":"合成语料压测"}),
                        |_| {},
                    )?
                    .workspace
                    .unwrap();
                let pr = ws.current_project.as_ref().unwrap();
                let rec = ws
                    .recent_projects
                    .iter()
                    .find(|r| r.id == pr.id)
                    .context("missing new project")?;
                projects.push(pr.id.clone());
                synthetic = Some(pr.id.clone());
                let begin = Instant::now();
                let mut request = json!({"project_id":pr.id,"import_template":pr.import_template,"file_paths":[csv]});
                let preview = session
                    .execute(Action::InspectSources, &request, |_| {})?
                    .value;
                ensure!(
                    preview["samples"][0]["count"] == payload["rows"],
                    "unexpected preview count"
                );
                request["previewed"] = true.into();
                request["readers"] = json!([preview["samples"][0]["reader"]]);
                let preview_ms = begin.elapsed().as_secs_f64() * 1000.;
                let begin = Instant::now();
                let import = session.execute(Action::ImportProjectFiles, &request, |_| {})?;
                ensure!(
                    import.value["imported_documents"] == payload["rows"]
                        && import.value["skipped_rows"] == 0,
                    "unexpected document count"
                );
                json!({"name":pr.name,"id":pr.id,"path":rec.path,"document_count":payload["rows"],"preview_ms":preview_ms,"import_ms":begin.elapsed().as_secs_f64()*1000.})
            }
            Some("change-one") => {
                let key = synthetic
                    .as_ref()
                    .context("Generate a synthetic project first")?;
                ensure!(
                    payload["project_id"] == *key,
                    "Can only edit a generated benchmark corpus"
                );
                session.execute(Action::UpdateCorpusDocument,&json!({"project_id":key,"document":{
                    "doc_id":"D000000","raw_text":"知识传播与公共政策。交通政策分析与技术创新。 tfeditprobe tfeditprobe term0001 term0003"
                }}),|_|{})?;
                json!("D000000")
            }
            Some("load-results") => {
                ensure!(
                    projects.iter().any(|s| payload["project_id"] == *s),
                    "unknown project"
                );
                let result = session.execute(Action::LoadResult, payload, |_| {})?;
                let load_ms = start.elapsed().as_secs_f64() * 1000.;
                let benchmark = synthetic
                    .as_ref()
                    .is_some_and(|p| payload["project_id"] == *p);
                let mut data = table_metrics(result.packed.as_deref(), &result.value, benchmark)?;
                data["load_table_ms"] = load_ms.into();
                data
            }
            Some("export-history") => {
                ensure!(
                    synthetic
                        .as_ref()
                        .is_some_and(|p| payload["project_id"] == *p)
                        && payload["from_snapshot"] == true,
                    "Only benchmark saved runs of a generated project"
                );
                session
                    .execute(Action::ExportProject, payload, |_| {})?
                    .value
            }
            Some("run-workflow") => {
                ensure!(
                    projects.iter().any(|s| payload["project_id"] == *s),
                    "unknown project"
                );
                session.call(Action::RunWorkflow, payload, |_| {})?
            }
            Some("refresh") => {
                let ws = session
                    .execute(Action::LoadWorkspace, &json!({}), |_| {})?
                    .workspace
                    .unwrap();
                json!(ws.corpus.len())
            }
            _ => anyhow::bail!("unexpected measurement action"),
        };
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let packet = json!({"id":input["id"],"event":"result","data":data,"rust_ms":ms});
        println!("{packet}");
        io::stdout().flush()?;
    }
    Ok(())
}

#[test]
fn document_search_uses_the_same_real_id_in_small_and_packed_tables() -> Result<()> {
    let rows = json!([{"doc_id":"NTRS-123"},{"doc_id":"NTRS-1234"},{"doc_id":"NTRS-1234"}]);
    let packed = Packed::decode(&serde_json::to_vec(&rows)?, 3).unwrap();
    let value = json!({"rows":rows});
    for table in [None, Some(&packed)] {
        let data = table_metrics(table, &value, false)?;
        assert_eq!(data["search_id"], "NTRS-1234");
        assert_eq!(data["matches"], 2);
        assert_eq!(data["packed"], table.is_some());
    }
    let generated = Packed::decode(br#"[{"doc_id":"D000000"}]"#, 1).unwrap();
    assert_eq!(
        table_metrics(Some(&generated), &Value::Null, true)?["search_id"],
        "D000000"
    );
    assert!(table_metrics(Some(&generated), &Value::Null, false).is_err());
    Ok(())
}
