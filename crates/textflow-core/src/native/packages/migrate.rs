//! Explicit, copy-only migration. All SQLite connections, schema changes and
//! manifest rewrites target the unpublished copy, never the selected source.
mod database;
mod dictionary;
#[cfg(test)]
mod tests;
mod workflow;

use super::{Task, Transfer, accept, checked_name, files, projects, store};
use crate::{
    engine::Config,
    model::{field, rows},
    native_index,
    repository::file,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) fn legacy(m: &Value) -> bool {
    m["schema_version"] != "2.0.0"
        || m["dictionary_set"]["storage"] != "project.db"
        || m["results"]["storage"] != "project.db"
        || !m["document_count"].is_u64()
        || !m["run_count"].is_u64()
        || !m["workflow_definitions"].is_array()
        || !m["run_history"].is_array()
}

// A read-only SQLite connection can still create -wal/-shm. Copy the closed
// database as a regular file instead, checking for concurrent writes.
fn snapshot(dir: &Path) -> Result<Vec<(u64, SystemTime)>> {
    for name in ["project.db-wal", "project.db-journal"] {
        let path = dir.join(name);
        if path.try_exists()? {
            let info = path.symlink_metadata()?;
            ensure!(
                info.is_file() && info.len() == 0,
                "项目有未合并的数据库日志，请在原版本中关闭项目后再迁移"
            );
        }
    }
    let mut state = vec![];
    for name in ["project.json", "project.db", "metadata/corpus.json"] {
        let path = dir.join(name);
        if path.try_exists()? {
            let meta = path.symlink_metadata()?;
            ensure!(meta.is_file(), "项目包含无效文件 {name}");
            state.push((meta.len(), meta.modified()?));
        }
    }
    Ok(state)
}

pub(super) fn copy_source(input: &Path, stage: &Path, task: &mut Task<'_>) -> Result<()> {
    let dir = if input.is_dir() {
        input
    } else {
        input.parent().context("无法定位旧项目目录")?
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    ensure!(
        dir.is_dir() && !dir.symlink_metadata()?.is_symlink(),
        "请选择旧项目目录或 project.json"
    );
    let root = dir.canonicalize()?;
    ensure!(
        !stage.canonicalize()?.starts_with(&root),
        "无法迁移整个工作区，请选择单个项目"
    );
    ensure!(
        root.join("project.json").is_file(),
        "旧项目目录缺少 project.json"
    );
    task.step(0.01, "核对原项目文件")?;
    let before = snapshot(&root)?;
    let mut paths = vec![];
    files(&root, Path::new(""), &mut paths, false, task.control)?;
    let mut bytes = Transfer::new(
        paths.iter().map(|(_, n)| u128::from(*n)).sum(),
        0.01,
        "复制旧项目",
    );
    for (rel, length) in paths {
        task.control.check()?;
        checked_name(&rel.to_str().context("旧项目文件名无效")?.replace('\\', "/"))?;
        let out = stage.join(&rel);
        fs::create_dir_all(out.parent().context("项目目录无效")?)?;
        bytes.copy(
            task,
            File::open(root.join(rel))?,
            File::create_new(out)?,
            length,
        )?;
    }
    ensure!(
        before == snapshot(&root)?,
        "复制期间原项目发生更改，请先关闭原项目"
    );
    Ok(())
}

fn fresh_file(dir: &Path, stem: &str) -> Result<PathBuf> {
    let rel = PathBuf::from(format!("{stem}.json"));
    if dir.join(&rel).try_exists()? {
        Ok(PathBuf::from(format!("{}.json", store::id(stem))))
    } else {
        Ok(rel)
    }
}

fn merge_manifest(dir: &Path, old: &mut Value, m: &mut Value) -> Result<()> {
    for k in ["import_template", "corpus_views", "ingestion_specs"] {
        let path = dir.join(format!("metadata/{k}.json"));
        if path.try_exists()? {
            old[k] = file(&path)?;
        }
    }
    for k in [
        "description",
        "source_files",
        "corpus_resources",
        "corpus_views",
        "ingestion_specs",
        "review_tasks",
        "experiment_specs",
        "shared_resource_refs",
        "run_history",
        "import_template",
    ] {
        if !old[k].is_null() {
            ensure!(
                m[k].is_array() == old[k].is_array() && m[k].is_object() == old[k].is_object(),
                "旧项目字段 {k} 格式有误"
            );
            m[k] = old[k].take();
        }
    }
    if let Some(settings) = old["settings"].as_object_mut() {
        m["settings"]
            .as_object_mut()
            .context("空白项目设置无效")?
            .append(settings);
    }
    m["run_count"] = rows(&m["run_history"]).len().into();
    Ok(())
}

fn blank_project(blank: &Path) -> Result<Value> {
    let m =
        file(&blank.join("project.json")).context("未找到有效的空白项目模板，请检查安装资源")?;
    store::validate(&m)?;
    ensure!(
        m["document_count"] == 0
            && m["run_count"] == 0
            && rows(&m["source_files"]).is_empty()
            && !rows(&m["workflow_definitions"]).is_empty(),
        "空白项目模板含有数据或缺少默认工作流"
    );
    Ok(m)
}

pub(super) fn publish(
    cfg: &Config,
    projects: &Path,
    stage: tempfile::TempDir,
    mut old: Value,
    task: &mut Task<'_>,
) -> Result<Value> {
    let name = field(&old, "name").trim();
    ensure!(
        !name.is_empty() && !field(&old, "id").trim().is_empty(),
        "原项目缺少名称或编号"
    );
    ensure!(
        old["schema_version"].is_null()
            || matches!(field(&old, "schema_version"), "1.0.0" | "2.0.0"),
        "无法迁移未知版本的项目"
    );
    let name = format!("{name} 迁移副本");
    let dest = projects::destination(projects, &name)?;
    let state = native_index::read_state(&projects.join("workspace.json"))?;
    ensure!(
        state["recent_project_ids"].is_null() || state["recent_project_ids"].is_array(),
        "工作区最近项目列表无效，未添加迁移副本"
    );
    let dir = stage.path();
    let mut warnings = Vec::new();
    task.step(0.875, "转换旧项目语料、词典和结果")?;
    projects::layout(dir)?;
    let blank = native_index::template(cfg).join("blank");
    let mut m = blank_project(&blank)?;
    let default_workflows = m["workflow_definitions"].take();
    merge_manifest(dir, &mut old, &mut m)?;
    workflow::convert(dir, &mut old, &mut m, default_workflows, &mut warnings)?;
    let converted = database::convert(dir, &blank, &mut old, &mut m, &mut warnings, task.control);
    // SQLite's progress callback reports an interrupt as a database error.
    // Surface the user's Stop request in the same way as file-copy cancellation.
    task.control.check()?;
    let counts = converted?;
    let source = fresh_file(dir, "metadata/migration-source")?;
    fs::rename(dir.join("project.json"), dir.join(&source))?;
    accept(dir, &dest, &mut m, Some(&name), task)?;
    let path = fresh_file(dir, "migration")?;
    let absolute_report = std::path::absolute(dest.join(&path))?;
    let mut report = json!({
        "from":counts.from,"schema_version":old["schema_version"],"source_id":old["id"],"source_name":old["name"],
        "to":"2.0.0","project_id":m["id"],"migrated_at":m["created_at"],"original_manifest":source,
        "documents":m["document_count"],"dictionary_entries":counts.entries,"result_tables":counts.results,
        "runs":m["run_count"],"artifacts":counts.artifacts,"workflows":rows(&m["workflow_definitions"]).len(),
        "execution_profile":"rust-v1","warnings":warnings,"relative_report":path
    });
    store::save_new(&dir.join(&path), &report)?;
    task.commit("核对迁移结果", "发布迁移副本")?;
    fs::rename(dir, &dest)?;
    let _ = stage.keep();
    projects::remember(projects, field(&m, "id"), false).context(crate::outcome::Committed(
        "操作已提交，迁移完成，请刷新项目列表",
    ))?;
    report["report"] = json!(absolute_report);
    let mut out = projects::summary(&dest, &m);
    out["migration"] = report;
    Ok(out)
}
