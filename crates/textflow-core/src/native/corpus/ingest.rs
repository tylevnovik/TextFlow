//! Pipeline independent work without sharing a database connection across
//! threads. The reader owns the parser. The caller owns the transaction.
use super::{Mapping, readers::Request, stem};
use crate::native::mapping::Mapped;
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde_json::Value;
use std::{path::Path, sync::mpsc, thread};
use textflow_compute::RunControl;
use textflow_files::{FileReader, ReadOptions, Table};
use textflow_kernels::runtime;

/// Compute row-local values in parallel. Keep the SQLite transaction, first
/// winner of each duplicate, and issue numbering in the original row order.
fn mapped(
    t: &Table,
    plan: &Mapping,
    title: &str,
    mut save: impl FnMut(Mapped) -> Result<()>,
) -> Result<()> {
    let parallel = t.rows.len() >= 96
        && runtime::threads() > 1
        && t.rows
            .iter()
            .flatten()
            .try_fold(0usize, |n, v| match v {
                Value::Object(_) | Value::Array(_) => None,
                Value::String(s) => n.checked_add(s.len()).filter(|sum| *sum <= 8 * 1024 * 1024),
                _ => Some(n),
            })
            .is_some();
    if parallel {
        let rows: Vec<_> = runtime::install(|| {
            t.rows
                .par_iter()
                .with_min_len(16)
                .map(|row| plan.map(row, title))
                .collect()
        });
        for row in rows {
            save(row)?;
        }
    } else {
        for row in &t.rows {
            save(plan.map(row, title))?;
        }
    }
    Ok(())
}

fn visit(
    request: &Request,
    copy: &Path,
    template: &Value,
    title: &str,
    control: &RunControl,
    mut accept: impl FnMut(&Table, &Mapping) -> Result<()>,
) -> Result<ReadOptions> {
    let mut reader = FileReader::new(request.options.clone());
    reader.text_title = Some(title.to_string());
    let token = control.clone();
    reader.set_checkpoint(move || token.check());
    let mut plan = None;
    reader.visit(copy, |t| {
        if plan.is_none() {
            plan = Some(Mapping::compile(&t.fields, template)?);
        }
        accept(t, plan.as_ref().unwrap())
    })?;
    Ok(reader.options)
}

pub(super) fn ingest(
    request: &Request,
    copy: &Path,
    template: &Value,
    control: &RunControl,
    mut save: impl FnMut(Mapped) -> Result<()>,
) -> Result<ReadOptions> {
    let title = stem(&request.path)?;
    let pipe = copy
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "csv" | "tsv" | "jsonl"))
        && copy.metadata()?.len() >= 1024 * 1024
        && runtime::threads() > 1;
    if !pipe {
        return visit(request, copy, template, title, control, |t, map| {
            mapped(t, map, title, &mut save)
        });
    }
    thread::scope(|scope| -> Result<_> {
        // Rendezvous rather than an unbounded queue. The producer can be at
        // most one batch ahead of the current SQLite write.
        let (tx, rx) = mpsc::sync_channel::<Vec<Mapped>>(0);
        let worker = thread::Builder::new()
            .name("textflow-import".into())
            .spawn_scoped(
                scope,
                runtime::bind_pool(move || {
                    visit(request, copy, template, title, control, |t, plan| {
                        let mut rows = Vec::with_capacity(t.rows.len());
                        mapped(t, plan, title, |doc| {
                            rows.push(doc);
                            Ok(())
                        })?;
                        tx.send(rows).map_err(|_| anyhow::anyhow!("写入已停止"))
                    })
                }),
            )?;
        // Dropping rx before joining wakes a blocked producer on failure.
        let saved = rx.into_iter().flatten().try_for_each(&mut save);
        let result = worker
            .join()
            .map_err(|_| anyhow::anyhow!("读取任务意外退出"))?;
        saved?;
        result
    })
    .context("分批导入失败")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Action::*, Config, Session};
    use anyhow::ensure;
    use serde_json::json;
    use std::{fmt::Write as _, fs};

    #[test]
    fn unclosed_quote_in_a_later_source_rolls_back_the_batch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session = Session::new(Config::for_workspace(dir.path().join("workspace"))?);
        let mut call = |action, payload: &Value| session.execute(action, payload, |_| {});
        call(LoadWorkspace, &json!({}))?;
        let created = call(CreateProject, &json!({"name":"引号导入回归","empty":true}))?
            .workspace
            .unwrap();
        let project = created.current_project.unwrap();
        let root = &created
            .recent_projects
            .iter()
            .find(|p| p.id == project.id)
            .unwrap()
            .path;
        let manifest = fs::read(root.join("project.json"))?;
        let good_path = dir.path().join("good.csv");
        let bad_path = dir.path().join("late.tsv");
        let good = "id,raw_text\r\nfirst,\"one\r\ntwo \"\"quoted\"\"\"\r\n";
        fs::write(&good_path, good)?;
        let mut late = String::from("id\traw_text\r\n");
        let body = "正文".repeat(352);
        for row in 0..512 {
            write!(late, "{row}\t{body}{row}\r\n")?;
        }
        assert!(late.len() > 1024 * 1024);
        late.push_str("512\t\"\r\n513\tlater");
        fs::write(&bad_path, late)?;
        let request = json!({
            "project_id":project.id,
            "file_paths":[good_path,bad_path],
            "interactive":true,
            "import_template":{"field_mappings":[
                {"source_field":"id","target_field":"doc_id"},
                {"source_field":"raw_text","target_field":"raw_text"}
            ]}
        });
        let preview = call(InspectSources, &request)?.value;
        let expected = "第 514 行开始的记录有未闭合的双引号";
        assert_eq!(preview["samples"][0]["count"], 1);
        assert_eq!(
            preview["samples"][0]["examples"][0]["source"]["raw_text"],
            "one\r\ntwo \"quoted\""
        );
        let diagnosis = preview["samples"][1]["error"].as_str().unwrap();
        assert!(diagnosis.contains(expected), "{diagnosis}");
        let table_failure = call(
            InspectTableSource,
            &json!({"project_id":project.id,"node_id":"table","path":bad_path}),
        )
        .err()
        .context("invalid table source previewed")?;
        assert!(
            format!("{table_failure:#}").contains(expected),
            "{table_failure:#}"
        );

        let failure = call(ImportProjectFiles, &request)
            .err()
            .context("invalid batch imported")?;
        assert!(format!("{failure:#}").contains(expected), "{failure:#}");
        assert!(!failure.is::<crate::outcome::Committed>());
        assert_eq!(fs::read(root.join("project.json"))?, manifest);
        assert_eq!(fs::read_dir(root.join("corpus/imported"))?.count(), 0);
        let reopened = call(LoadWorkspace, &json!({}))?.workspace.unwrap();
        assert!(reopened.corpus.is_empty());
        assert!(reopened.current_project.unwrap().source_files.is_empty());

        let mut retry = request;
        retry["file_paths"] = json!([good_path]);
        retry["readers"] = json!([preview["samples"][0]["reader"]]);
        retry["previewed"] = true.into();
        let imported = call(ImportProjectFiles, &retry)?.workspace.unwrap();
        assert_eq!(imported.corpus.len(), 1);
        assert_eq!(imported.corpus[0]["doc_id"], "first");
        assert_eq!(imported.corpus[0]["raw_text"], "one\r\ntwo \"quoted\"");
        assert_eq!(
            fs::read(root.join("corpus/imported/good.csv"))?,
            good.as_bytes()
        );
        Ok(())
    }

    #[test]
    fn a_failed_sqlite_sink_releases_the_reader_and_a_late_reader_error_reaches_the_writer()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("大文件.csv");
        let data = "数据".repeat(132);
        let mut csv = String::from("id,raw_text\n");
        for i in 0..1550 {
            csv.push_str(&format!("{i},{data}{i}\n"));
        }
        assert!(csv.len() > 1024 * 1024);
        std::fs::write(&path, &csv)?;
        let req = Request {
            path: path.clone(),
            options: Default::default(),
            sha256: None,
            count: None,
        };
        let mut n = 0;
        let err = ingest(&req, &path, &json!({}), &RunControl::default(), |_| {
            n += 1;
            ensure!(n < 27, "writer rejected row 27");
            Ok(())
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("writer rejected row 27"),
            "{err:#}"
        );
        assert_eq!(n, 27);
        csv.push_str("broken\n");
        std::fs::write(&path, csv)?;
        let mut accepted = 0;
        let err = ingest(&req, &path, &json!({}), &RunControl::default(), |r| {
            assert_eq!(r.doc["raw_text"], format!("{data}{accepted}"));
            accepted += 1;
            Ok(())
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("表头有 2 列"), "{err:#}");
        assert_eq!(accepted, 1536);
        Ok(())
    }

    #[test]
    fn projected_rows_have_a_single_consistent_order_and_stop_at_the_first_error() -> Result<()> {
        let table = Table {
            fields: vec!["raw_text".into(), "value".into()],
            rows: (0..512)
                .map(|i| vec![json!(format!("段落{i}")), json!(i)])
                .collect(),
            count: 512,
        };
        let mapper = Mapping::compile(&table.fields, &json!({}))?;
        let mut n = 0;
        let result = mapped(&table, &mapper, "文集", |row| {
            assert_eq!(row.doc, mapper.map(&table.rows[n], "文集").doc);
            ensure!(n != 332, "stop");
            n += 1;
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "stop");
        assert_eq!(n, 332);
        Ok(())
    }
}
