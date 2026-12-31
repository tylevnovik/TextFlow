//! Explicit file selection is the only capability to open a file. Workflows
//! carry opaque, project-local resource ids. The local path grant for a
//! reference lives outside the project, never in portable graphs or backups.
use super::store;
use crate::model::{Progress, field};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use textflow_compute::{
    RunControl,
    frame::{Frame, capacity},
};
use textflow_files::{FileReader, ReadOptions};

const LIMIT: usize = 128 << 20;

/// Enough metadata to explain the source in the plan and the frozen run.
/// Local grant paths, names and cell contents are deliberately excluded.
#[derive(Debug)]
pub(super) struct Description {
    pub kind: &'static str,
    pub rows: Option<u64>,
    pub sha256: Option<String>,
    pub stored: Option<u64>,
}
impl Description {
    pub fn read(record: &Value) -> Self {
        let (kind, stored) = match (field(record, "format"), field(record, "storage")) {
            ("evidence", "snapshot") => ("固定证据", record["snapshot_bytes"].as_u64()),
            (_, "snapshot") => ("项目快照", record["snapshot_bytes"].as_u64()),
            (_, "reference") => ("路径引用 · 运行时校验内容", None),
            _ => ("未识别的项目来源", None),
        };
        Self {
            kind,
            stored,
            rows: record["row_count"].as_u64(),
            sha256: record["sha256"]
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned),
        }
    }
}

pub(super) fn is_input(id: &str) -> bool {
    id.starts_with("table-src-")
}
fn extension(path: &Path) -> Result<String> {
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(
            ext.as_str(),
            "csv" | "tsv" | "json" | "jsonl" | "xlsx" | "xls"
        ),
        "请选择 CSV、TSV、Excel、JSON 或 JSONL 表格"
    );
    Ok(ext)
}
pub(super) fn sha(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes).into())
}
pub(super) fn hex(bytes: [u8; 32]) -> String {
    use std::fmt::Write;
    let mut hash = String::with_capacity(64);
    for byte in bytes {
        write!(hash, "{byte:02x}").unwrap();
    }
    hash
}
fn load(path: &Path, control: &RunControl) -> Result<Vec<u8>> {
    control.check_memory_now()?;
    let mut f = File::open(path).context("找不到输入表格，请检查文件是否移动或重新选择")?;
    let info = f.metadata()?;
    ensure!(
        info.is_file() && (1..=LIMIT as u64).contains(&info.len()),
        "外部表应为不超过 128 MiB 的非空文件"
    );
    let mut data = Vec::with_capacity(info.len() as usize);
    let mut buf = vec![0u8; 128 << 10];
    loop {
        control.check()?;
        let size = f.read(&mut buf)?;
        if size == 0 {
            break;
        }
        ensure!(data.len() + size <= LIMIT, "输入超过 128 MiB");
        data.extend_from_slice(&buf[..size]);
    }
    ensure!(
        data.len() == info.len() as usize,
        "读取期间文件发生变化，请重新预览"
    );
    Ok(data)
}
fn decode(
    bytes: &[u8],
    ext: &str,
    options: ReadOptions,
    control: &RunControl,
) -> Result<(Frame, FileReader)> {
    // The digest and parser consume the very same bytes, including for
    // workbooks. No reopening the path between verification and decoding.
    ensure!(
        extension(Path::new(&format!("input.{ext}")))? == ext,
        "文件格式无效"
    );
    if ext == "xlsx" {
        let size = textflow_files::xlsx_expanded_bytes(std::io::Cursor::new(bytes))?;
        ensure!(size <= 256 << 20, "工作表展开超过 256 MiB，请先缩小范围");
    }
    let mut temp = tempfile::Builder::new()
        .prefix("textflow-table-")
        .suffix(&format!(".{ext}"))
        .tempfile()?;
    temp.write_all(bytes)?;
    temp.flush()?;
    let mut reader = FileReader::new(options);
    let active = control.clone();
    reader.set_checkpoint(move || active.check());
    let mut f = Frame::default();
    let n = reader.visit(temp.path(), |batch| {
        control.check_memory_now()?;
        if f.columns.is_empty() {
            f.columns.clone_from(&batch.fields);
        }
        ensure!(batch.fields == f.columns, "读取时发现不同的表头");
        capacity(f.rows.len() + batch.rows.len(), batch.fields.len())?;
        for row in &batch.rows {
            f.push(batch.record(row), vec![])?;
        }
        Ok(())
    })?;
    ensure!(n > 0 && n == f.rows.len(), "请在列名下方提供数据行");
    f.origins.clear();
    f.check()?;
    Ok((f, reader))
}

fn granted(workspace: &Path, project: &str, id: &str, create: bool) -> Result<PathBuf> {
    let dir = if create {
        store::directory(workspace, "table-access")?
    } else {
        store::child(workspace, "table-access")?
    };
    store::child(
        &dir,
        &format!("{}.json", sha(&serde_json::to_vec(&(project, id))?)),
    )
}

/// Discard only this project's host grants. The external files themselves
/// are never modified by project deletion.
pub(super) fn forget(workspace: &Path, project: &str, manifest: &Value) -> Result<()> {
    for source in crate::model::rows(&manifest["table_sources"]) {
        if source["storage"] == "reference" {
            let path = granted(workspace, project, field(source, "id"), false)?;
            if path.is_file() {
                std::fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

pub(super) fn select(
    workspace: &Path,
    root: &Path,
    request: &Value,
    save: bool,
    control: &RunControl,
    emit: &mut dyn FnMut(Progress),
) -> Result<Value> {
    let control = control.clone().guard_memory();
    let mut task = super::Task::start(&control, emit);
    let pid = field(request, "project_id");
    let node = field(request, "node_id");
    ensure!(!node.is_empty(), "未指定数据表输入节点");
    let original = Path::new(field(request, "path"));
    ensure!(original.is_absolute(), "请先选择本地表格文件");
    let ext = extension(original)?;
    let path = original
        .canonicalize()
        .context("本地文件不再可用，请重新选择")?;
    task.step(0.05, "读取表格并校验内容")?;
    let bytes = load(&path, &control)?;
    let digest = sha(&bytes);
    if save {
        ensure!(
            field(request, "sha256") == digest,
            "文件在预览后已变化，请重新预览再确认"
        );
    }
    let opts = request
        .get("options")
        .map(|o| serde_json::from_value(o.clone()))
        .transpose()?
        .unwrap_or_default();
    task.step(0.25, "检查列名、行数和工作表")?;
    let (f, reader) = decode(&bytes, &ext, opts, &control)?;
    let name = original
        .file_name()
        .and_then(|v| v.to_str())
        .context("文件名不可用")?;
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    for part in bytes.chunks(128 << 10) {
        control.check()?;
        gzip.write_all(part)?;
    }
    let stored = gzip.finish()?;
    let mut info = json!({"filename":name,"format":ext,"sha256":digest,"options":reader.options,"row_count":f.rows.len(),
        "columns":f.columns,"source_bytes":bytes.len(),"snapshot_bytes":stored.len()});
    let binding = store::digest(&info)?;
    if !save {
        task.step(0.96, "准备表格预览")?;
        return Ok(
            json!({"project_id":pid,"node_id":node,"path":original,"info":info,"preview":&f.rows[..5.min(f.rows.len())],
            "sheets":reader.sheets,"binding":binding,"draft":request["draft"]}),
        );
    }
    ensure!(
        request["binding"] == binding,
        "表格或读取设置已变化，请重新预览"
    );
    let mode = request["storage"].as_str().unwrap_or("snapshot");
    ensure!(
        matches!(mode, "snapshot" | "reference"),
        "请选择保存快照或路径引用"
    );
    let id = store::id("table-src");
    info["id"] = id.clone().into();
    info["storage"] = mode.into();
    info["created_at"] = store::now()?.into();
    task.commit("准备保存表格", "记录项目数据源")?;
    save_source(workspace, root, pid, &info, &path, &stored)?;
    Ok(json!({"project_id":pid,"node_id":node,"source":info,"draft":request["draft"]}))
}

/// A host grant must exist before the project can reference it. Roll back
/// only a grant created here, and never roll it back after SQLite committed.
fn save_source(
    workspace: &Path,
    root: &Path,
    project: &str,
    info: &Value,
    original: &Path,
    snapshot: &[u8],
) -> Result<()> {
    let reference = info["storage"] == "reference";
    let mut created = None;
    let result = store::mutate(root, project, |db, m| {
        record(db, m, info, (!reference).then_some(snapshot))?;
        if reference {
            let path = granted(workspace, project, field(info, "id"), true)?;
            store::save_new(
                &path,
                &json!({"path":original,"binding":store::digest(info)?}),
            )?;
            created = Some(path);
        }
        Ok(())
    });
    if let Err(error) = &result
        && !error.is::<crate::outcome::Committed>()
        && let Some(path) = created
        && let Err(io) = std::fs::remove_file(&path)
        && io.kind() != std::io::ErrorKind::NotFound
    {
        return result
            .with_context(|| format!("未能清理本次表格路径授权 {}（{io}）", path.display()));
    }
    result
}

#[cfg(test)]
mod tests;

pub(super) fn read(
    db: &Connection,
    workspace: &Path,
    pid: &str,
    id: &str,
    control: &RunControl,
) -> Result<Frame> {
    ensure!(is_input(id), "表格编号无效");
    let (meta,blob):(String,Option<Vec<u8>>)=db.query_row(
        "SELECT meta_json,snapshot_gz FROM workflow_sources WHERE source_id=?1 AND length(meta_json)<=1048576 AND (snapshot_gz IS NULL OR length(snapshot_gz)<=?2)",
        params![id,(LIMIT+(1<<20)) as i64],|r|Ok((r.get(0)?,r.get(1)?))).context("本项目没有该表格快照，请在数据表输入中重新选择")?;
    let info: Value = serde_json::from_str(&meta)?;
    ensure!(info["id"] == id, "来源编号与记录不一致");
    let bytes = if info["storage"] == "reference" {
        let grant = crate::repository::file(&granted(workspace, pid, id, false)?)
            .context("此电脑尚未关联原文件，请重新选择表格")?;
        ensure!(
            grant["binding"] == store::digest(&info)?,
            "本机文件引用与项目不符，请重新选择"
        );
        load(Path::new(field(&grant, "path")), control)?
    } else {
        let buf = blob.context("缺少文件快照")?;
        let mut raw = vec![];
        GzDecoder::new(buf.as_slice())
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut raw)?;
        raw
    };
    ensure!(
        bytes.len() <= LIMIT
            && info["source_bytes"] == bytes.len()
            && info["sha256"] == sha(&bytes),
        "表格内容校验失败，原文件或快照发生变化。若要使用新版本，请重新预览并确认"
    );
    let mut f = if info["format"] == "evidence" {
        let data: super::evidence::Pinned =
            serde_json::from_slice(&bytes).context("无法读取已固定的证据")?;
        Frame::from_rows(data.rows)?
    } else {
        decode(
            &bytes,
            field(&info, "format"),
            serde_json::from_value(info["options"].clone())?,
            control,
        )?
        .0
    };
    ensure!(
        info["row_count"] == f.rows.len() && info["columns"] == json!(f.columns),
        "读取结果与确认时不同，请重新检查列名和行数"
    );
    f.audit = info;
    Ok(f)
}

pub(super) fn record(
    db: &Connection,
    m: &mut Value,
    info: &Value,
    snapshot: Option<&[u8]>,
) -> Result<()> {
    let id = field(info, "id");
    ensure!(is_input(id), "项目来源编号不正确");
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_sources(
            source_id TEXT PRIMARY KEY,meta_json TEXT NOT NULL, snapshot_gz BLOB);",
    )?;
    db.execute(
        "INSERT INTO workflow_sources(source_id,meta_json,snapshot_gz) VALUES(?1,?2,?3)",
        params![id, info.to_string(), snapshot],
    )?;
    if m.get("table_sources").is_none() {
        m["table_sources"] = json!([]);
    }
    m["table_sources"]
        .as_array_mut()
        .context("项目表格目录已损坏")?
        .push(info.clone());
    Ok(())
}
