//! Column inspection is independent of the rows currently loaded in the grid.
//! Resolve comparisons by workflow, node *instance* and output, never by label.
use super::*;
use crate::{
    model::Progress,
    table::profile::{self, Profile},
};

fn previous<'a>(meta: &'a Value, run: &Value, artifact: &Value) -> Option<(&'a Value, &'a Value)> {
    let history = rows(&meta["run_history"]);
    let stop = history.iter().position(|p| p["run_id"] == run["run_id"])?;
    let workflow = run["workflow_id"].as_str()?;
    let id = artifact["node_id"].as_str()?;
    let kind = |r: &Value| {
        rows(&r["node_runs"])
            .iter()
            .find(|n| n["node_id"] == id)
            .map(|n| field(n, "node_type").to_owned())
    };
    let current_kind = kind(run)?;
    if workflow.is_empty() || id.is_empty() || current_kind.is_empty() {
        return None;
    }
    let base = result_base(field(artifact, "result_key"));
    for earlier in history[..stop].iter().rev().filter(|r| {
        r["workflow_id"] == workflow && matches!(field(r, "status"), "completed" | "partial")
    }) {
        if kind(earlier).as_deref() != Some(current_kind.as_str()) {
            continue;
        }
        let mut matches = rows(&earlier["artifacts"]).iter().filter(|a| {
            a["kind"] == "table"
                && a["node_id"] == id
                && result_base(field(a, "result_key")) == base
        });
        if let Some(item) = matches.next() {
            return matches.next().is_none().then_some((earlier, item));
        }
    }
    None
}

fn inspect(
    db: &Connection,
    run: &Value,
    a: &Value,
    task: &mut Task<'_>,
    start: f32,
    span: f32,
) -> Result<Profile> {
    let key = field(a, "result_key");
    let (count, bytes) = table_blob(db, run, key)?;
    let mut input = GzDecoder::new(bytes.as_slice()).take((MAX_ARCHIVE + 1) as u64);
    let cols = profile::scan(&mut input, a, count, task.control, &mut |i| {
        (task.emit)(Progress {
            progress: start + span * i as f32 / count.max(1) as f32,
            message: format!("核对归档表 · {i} / {count} 行"),
            detail: None,
        });
    });
    task.control.check()?;
    ensure!(
        input.limit() > 0,
        "单张归档表解压超过 256 MiB。可先选列、筛选后再查看概况。"
    );
    Ok(Profile {
        run_id: field(run, "run_id").into(),
        result_key: key.into(),
        artifact_id: field(a, "artifact_id").into(),
        rows: count,
        columns: cols.context("读取整表失败，未使用预览推算")?,
        previous: None,
        baseline: None,
    })
}

pub(in crate::native) fn run(
    source: &ProjectSource,
    p: &Value,
    mut task: Task<'_>,
) -> Result<Value> {
    task.step(0.03, "核对运行与表格编号")?;
    let meta = repository::file(&store::child(source.root(), "project.json")?)?;
    let run = find_run(&meta, field(p, "run_id"))?;
    let a = header(run, field(p, "result_key")).context("运行未保存这张表")?;
    ensure!(
        a["artifact_id"].is_string() && a["artifact_id"] == p["artifact_id"],
        "产物与所选运行或表格不一致"
    );
    let prior = previous(&meta, run, a);
    let compare = if let Some(before) = p.get("compare_with") {
        let (old, b) = prior.context("没有可对照的同节点同一输出")?;
        ensure!(b["artifact_id"] == *before, "对照产物不属于本节点上次输出");
        Some((old, b))
    } else {
        None
    };
    let db = source.db()?;
    let mut current = inspect(
        &db,
        run,
        a,
        &mut task,
        0.08,
        if compare.is_some() { 0.43 } else { 0.88 },
    )?;
    current.previous = prior.map(|(_, b)| field(b, "artifact_id").to_owned());
    if let Some((old, b)) = compare {
        task.step(0.51, "读取本节点上次输出")?;
        current.baseline = Some(Box::new(inspect(&db, old, b, &mut task, 0.51, 0.45)?));
    }
    task.step(0.99, "完成整表核对")?;
    let mut result = serde_json::to_value(current)?;
    if let Some(name) = p["selected"].as_str().filter(|s| s.len() <= 1024) {
        result["selected"] = name.into();
    }
    Ok(result)
}
