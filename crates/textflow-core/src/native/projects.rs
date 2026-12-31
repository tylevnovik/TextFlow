use super::store::{self, atomic, child, directory, id, now};
use crate::{
    engine::Config,
    model::{field, rows},
    repository::file,
    workflow::Workflow,
};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

mod empty;

pub(super) fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().to_lowercase().chars().take(65) {
        if c.is_alphanumeric() || c == '_' {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-');
    if s.is_empty() {
        "textflow-project".to_owned()
    } else if matches!(s, "con" | "nul" | "prn" | "aux")
        || s.strip_prefix("com")
            .or_else(|| s.strip_prefix("lpt"))
            .is_some_and(|n| n.chars().count() == 1 && n.chars().next().unwrap().is_numeric())
    {
        format!("tf-{s}")
    } else {
        s.to_owned()
    }
}

pub(super) fn destination(root: &Path, name: &str) -> Result<PathBuf> {
    let base = slug(name);
    for i in 1..=100000 {
        let name = if i == 1 {
            format!("{base}.tfproj")
        } else {
            format!("{base}-{i}.tfproj")
        };
        let path = child(root, &name)?;
        if !path.try_exists()? {
            return Ok(path);
        }
    }
    anyhow::bail!("同名项目过多，请重新命名")
}

pub(super) fn find(root: &Path, project_id: &str) -> Result<PathBuf> {
    ensure!(!project_id.is_empty(), "请先打开项目");
    let mut target = None;
    for record in fs::read_dir(root)? {
        let record = record?;
        if !record.file_type()?.is_dir() || record.path().extension().is_none_or(|e| e != "tfproj")
        {
            continue;
        }
        let path = child(
            root,
            record.file_name().to_str().context("项目目录名称无效")?,
        )?;
        let manifest = child(&path, "project.json")?;
        if manifest.is_file() && file(&manifest).is_ok_and(|m| m["id"] == project_id) {
            ensure!(target.is_none(), "项目编号重复，操作已取消");
            target = Some(path);
        }
    }
    let path = target.context("未找到项目，请刷新工作区")?;
    store::recover_locked(&path)?;
    Ok(path)
}

pub(super) fn remember(root: &Path, key: &str, remove: bool) -> Result<()> {
    let path = child(root, "workspace.json")?;
    let mut state = crate::native_index::read_state(&path)?;
    if state["recent_project_ids"].is_null() {
        state["recent_project_ids"] = json!([]);
    }
    let current = state["current_project_id"].clone();
    let recent = state["recent_project_ids"]
        .as_array_mut()
        .context("工作区缺少最近项目")?;
    recent.retain(|s| s != key);
    if !remove {
        recent.insert(0, key.into());
    }
    let next = if !remove {
        key.into()
    } else if current == key {
        recent.first().cloned().unwrap_or(Value::Null)
    } else {
        current
    };
    state["current_project_id"] = next;
    atomic(&path, &state)
}

pub(super) fn layout(dir: &Path) -> Result<()> {
    for sub in [
        "corpus",
        "metadata",
        "runs",
        "exports",
        "cache",
        "dictionaries",
    ] {
        directory(dir, sub)?;
    }
    directory(&dir.join("corpus"), "imported")?;
    Ok(())
}

/// Only fresh bundled seeds are subject to the source checks. Existing projects
/// may still contain older sample data or records imported by the user.
fn check_seed_documents(db: &rusqlite::Connection, expected: &Value) -> Result<()> {
    let (total, verified): (i64, i64) = db.query_row(
        "SELECT count(*), count(DISTINCT doc_id) FILTER (
            WHERE id = doc_id AND doc_id GLOB 'NTRS-[0-9]*'
              AND substr(doc_id, 6) NOT GLOB '*[^0-9]*'
              AND source_profile IN ('ntrs-paper', 'ntrs-patent')
              AND CASE WHEN json_valid(extra_metadata_json)
                  THEN json_extract(extra_metadata_json, '$.source_url') END
                  = 'https://ntrs.nasa.gov/citations/' || substr(doc_id, 6)
        ) FROM main.corpus_documents",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    ensure!(total > 0 && *expected == total, "示例语料数不一致");
    ensure!(verified == total, "示例题录编号或来源链接无效");
    Ok(())
}

/// Assemble the three reference databases in the unpublished staging tree.
/// One immutable template supplies the common dictionary. No hard links:
/// the projects must be completely independent once the tree is published.
pub(crate) fn expand_teaching(template: &Path, staged: &Path) -> Result<()> {
    let mut source = GzDecoder::new(File::open(template.join("blank/project.db.gz"))?);
    let mut base = tempfile::NamedTempFile::new_in(staged.parent().context("示例临时目录无效")?)?;
    io::copy(&mut source, base.as_file_mut())?;
    base.as_file().sync_all()?;
    for item in fs::read_dir(staged)? {
        let item = item?;
        let project = item.path();
        if !item.file_type()?.is_dir() || project.extension().is_none_or(|v| v != "tfproj") {
            continue;
        }
        let m = file(&child(&project, "project.json")?)?;
        store::validate(&m)?;
        let db_file = child(&project, "project.db")?;
        let seed = child(&project, "seed.db")?;
        ensure!(
            !db_file.try_exists()? && seed.is_file(),
            "教学数据缺失或模板结构无效"
        );
        layout(&project)?;
        fs::copy(base.path(), &db_file)?;
        {
            let mut db = store::connect(&project, true)?;
            db.execute(
                "ATTACH DATABASE ?1 AS seed",
                [seed.to_str().context("教学项目路径无效")?],
            )?;
            let tx = db.transaction()?;
            let tables:i64=tx.query_row("SELECT count(*) FROM seed.sqlite_schema WHERE type='table' AND name IN ('corpus_documents','dictionary_entries','result_tables')",[],|r|r.get(0))?;
            ensure!(tables == 3, "教学项目缺少语料或词表数据");
            tx.execute_batch("DELETE FROM main.result_tables;
                INSERT INTO main.corpus_documents SELECT * FROM seed.corpus_documents;
                INSERT OR REPLACE INTO main.dictionary_entries SELECT * FROM seed.dictionary_entries;
                INSERT INTO main.result_tables SELECT * FROM seed.result_tables;")?;
            check_seed_documents(&tx, &m["document_count"])?;
            tx.commit()?;
        }
        fs::remove_file(seed)?;
    }
    Ok(())
}

pub(super) fn identity(m: &mut Value, path: &Path, name: &str) -> Result<()> {
    let key = id("project");
    let timestamp = now()?;
    m["created_at"] = timestamp.clone().into();
    m["updated_at"] = timestamp.into();
    m["id"] = key.clone().into();
    m["name"] = name.into();
    m["paths"]["root"] = format!(
        "projects/{}",
        path.file_name().context("项目名称无效")?.to_string_lossy()
    )
    .into();
    for key_name in [
        "run_history",
        "review_tasks",
        "corpus_resources",
        "corpus_views",
        "experiment_specs",
        "ingestion_specs",
    ] {
        if let Some(list) = m[key_name].as_array_mut() {
            for entry in list.iter_mut().filter(|v| v.get("project_id").is_some()) {
                entry["project_id"] = key.clone().into();
            }
        }
    }
    Ok(())
}

pub(super) fn summary(dir: &Path, m: &Value) -> Value {
    json!({"id":m["id"],"name":m["name"],"description":m["description"],"updated_at":m["updated_at"],
            "path":dir,"document_count":m["document_count"],"run_count":m["run_count"]})
}

pub(super) fn create(cfg: &Config, projects: &Path, p: &Value) -> Result<Value> {
    let name = field(p, "name").trim();
    ensure!(!name.is_empty(), "请填写项目名称");
    let empty = match p.get("empty") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().context("空白项目选项应为布尔值")?,
    };
    ensure!(
        !empty || p["template_id"].is_null(),
        "空白项目不能同时应用项目模板"
    );
    let dest = destination(projects, name)?;
    let source = crate::native_index::template(cfg).join("blank");
    let mut m = file(&source.join("project.json")).context("请重新生成空白项目模板")?;
    store::validate(&m)?;
    ensure!(
        m["document_count"] == 0 && m["run_count"] == 0 && rows(&m["source_files"]).is_empty(),
        "空白项目模板包含数据"
    );
    identity(&mut m, &dest, name)?;
    m["description"] = field(p, "description").trim().into();
    if empty {
        empty::prepare(&mut m)?;
    }
    let stamp = m["created_at"].clone();
    for wf in m["workflow_definitions"]
        .as_array_mut()
        .context("模板缺少工作流")?
    {
        wf["created_at"] = stamp.clone();
        wf["updated_at"] = stamp.clone();
        wf["meta"]["execution_profile"] = "rust-v1".into();
    }
    let template = if let Some(key) = p["template_id"].as_str() {
        Some(super::templates::load(&cfg.workspace, key, true)?)
    } else {
        None
    };
    textflow_files::publish(&dest, |dir| {
        layout(dir)?;
        if empty {
            empty::database(dir, &mut m)?;
        } else {
            let mut input = GzDecoder::new(File::open(source.join("project.db.gz"))?);
            let mut output = File::create_new(dir.join("project.db"))?;
            io::copy(&mut input, &mut output)?;
            output.sync_all()?;
        }
        let db = store::connect(dir, false)?;
        ensure!(
            db.query_row("SELECT COUNT(*) FROM corpus_documents", [], |r| r
                .get::<_, i64>(0))?
                == 0,
            "默认数据库包含文档"
        );
        drop(db);
        if let Some(t) = &template {
            super::templates::apply(dir, &mut m, t)?;
        }
        store::metadata(dir, &m)?;
        atomic(&dir.join("project.json"), &m)
    })?;
    remember(projects, field(&m, "id"), false).context(crate::outcome::Committed(
        "操作已提交，项目已创建。请刷新工作区",
    ))?;
    Ok(summary(&dest, &m))
}

pub(super) fn save(
    db_dir: &Path,
    p: &Value,
    session: &mut super::WorkflowSession,
) -> Result<Value> {
    let project_id = field(p, "id");
    let edit = |m: &mut Value| {
        let project_rules = m["settings"]["dictionary_baseline"] == "project";
        for (key, v) in p.as_object().context("请检查项目设置")? {
            match key.as_str() {
                "id" => continue,
                "name" => ensure!(
                    v.as_str().is_some_and(|s| !s.trim().is_empty()),
                    "请填写项目名称"
                ),
                "description" => ensure!(v.is_string(), "项目说明格式错误"),
                "workflow_definitions" => {
                    let _: Vec<Workflow> = serde_json::from_value(v.clone())?;
                }
                "active_workflow_id" => ensure!(v.is_string(), "工作流标识无效"),
                "import_template" | "settings" => ensure!(v.is_object(), "项目设置无效"),
                _ => anyhow::bail!("不能在此处修改 {key}"),
            }
            m[key] = v.clone();
        }
        if project_rules {
            m["settings"]["dictionary_baseline"] = "project".into();
        }
        ensure!(
            rows(&m["workflow_definitions"])
                .iter()
                .any(|w| w["workflow_id"] == m["active_workflow_id"]),
            "请选择有效工作流"
        );
        Ok(summary(db_dir, m))
    };
    if p.as_object().is_some_and(|v| {
        v.keys().all(|k| {
            matches!(
                k.as_str(),
                "id" | "workflow_definitions" | "active_workflow_id"
            )
        })
    }) {
        session.save_graph(db_dir, project_id, edit)
    } else {
        store::mutate(db_dir, project_id, |_, m| edit(m))
    }
}

pub(super) fn open(projects: &Path, key: &str) -> Result<Value> {
    let root = find(projects, key)?;
    let m = file(&root.join("project.json"))?;
    store::validate(&m)?;
    remember(projects, key, false)?;
    Ok(summary(&root, &m))
}

pub(super) fn remove(projects: &Path, key: &str) -> Result<Value> {
    let root = find(projects, key)?;
    let manifest = file(&root.join("project.json"))?;
    let workspace = projects.parent().context("项目区无效")?;
    ensure!(
        root.canonicalize()?.parent() == Some(projects.canonicalize()?.as_path())
            && root.extension().is_some_and(|s| s == "tfproj")
            && manifest["id"] == key,
        "删除路径不是所选项目"
    );
    // First detach atomically. Roll back if recents could not be committed.
    let deleted = projects.join(id(".removed"));
    fs::rename(&root, &deleted).context("项目仍在使用中，无法删除")?;
    if let Err(e) = remember(projects, key, true) {
        fs::rename(&deleted, &root).context("无法恢复项目目录，请检查工作区")?;
        return Err(e);
    }
    ensure!(
        deleted.canonicalize()?.parent() == Some(projects.canonicalize()?.as_path()),
        "清理目录超出项目区"
    );
    fs::remove_dir_all(&deleted).context(crate::outcome::Committed(
        "操作已提交，项目已移出列表，残余文件仍在使用",
    ))?;
    super::pipeline::attempts::forget(workspace, key).context(crate::outcome::Committed(
        "操作已提交，未能清理本机尝试记录",
    ))?;
    super::table_source::forget(workspace, key, &manifest).context(crate::outcome::Committed(
        "操作已提交，未能清理本机表格路径引用",
    ))?;
    Ok(json!({"project_id":key,"deleted_path":root}))
}

#[test]
fn normal_names_and_windows_devices() {
    assert_eq!(slug("  /城市 (v2)  "), "城市-v2");
    assert_eq!(slug("COM1"), "tf-com1");
    assert_eq!(slug("..\\.."), "textflow-project");
}

#[test]
fn fresh_seeds_require_unique_ids_and_matching_source_urls() -> Result<()> {
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute(
        "CREATE TABLE corpus_documents(id, doc_id, source_profile, extra_metadata_json)",
        [],
    )?;
    let insert = |row: i64, id: &str, citation: &str| {
        db.execute(
            "INSERT OR REPLACE INTO corpus_documents(rowid,id,doc_id,source_profile,extra_metadata_json)
             VALUES (?1,?2,?2,'ntrs-paper',json_object('source_url','https://ntrs.nasa.gov/citations/' || ?3))",
            rusqlite::params![row, id, citation],
        )
    };
    insert(1, "NTRS-123", "123")?;
    check_seed_documents(&db, &json!(1))?;
    assert!(check_seed_documents(&db, &json!(2)).is_err());
    insert(2, "NTRS-123", "123")?;
    assert!(check_seed_documents(&db, &json!(2)).is_err());
    insert(2, "NTRS-456", "123")?;
    assert!(check_seed_documents(&db, &json!(2)).is_err());
    insert(2, "NTRS-456", "456")?;
    check_seed_documents(&db, &json!(2))?;
    insert(2, "NTRS-45X", "45X")?;
    assert!(check_seed_documents(&db, &json!(2)).is_err());
    Ok(())
}
