//! Headless measurement of the exact Studio commands, without GPUI, on
//! generated teaching data or synthetic CSV only.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};
use textflow_core::engine::{Action, Config, Session};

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
                    "expected three teaching projects"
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
                if let Some(table) = result.packed {
                    let mut selection = textflow_core::table::Selection::default();
                    selection.sort_by("doc_id");
                    let begin = Instant::now();
                    table.select(&mut selection, "", None);
                    let sort_ms = begin.elapsed().as_secs_f64() * 1000.;
                    ensure!(
                        selection.visible.len() == table.len()
                            && selection
                                .visible
                                .windows(2)
                                .all(|ij| table.cell(ij[0], "doc_id").as_str()
                                    >= table.cell(ij[1], "doc_id").as_str()),
                        "missing or unsorted rows"
                    );
                    let begin = Instant::now();
                    table.select(&mut selection, "D000000", None);
                    let filter_ms = begin.elapsed().as_secs_f64() * 1000.;
                    ensure!(
                        !selection.visible.is_empty()
                            && selection
                                .visible
                                .iter()
                                .all(|&i| table.cell(i, "doc_id") == "D000000"),
                        "missing or incorrect matches"
                    );
                    json!({"rows":table.len(),"packed":true,"load_table_ms":load_ms,"sort_ms":sort_ms,"search_ms":filter_ms,"matches":selection.visible.len()})
                } else {
                    json!({"rows":result.value["rows"].as_array().context("missing results")?.len(),"packed":false,"load_table_ms":load_ms})
                }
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
