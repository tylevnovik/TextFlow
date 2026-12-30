//! Fast startup for current v2 projects and a sealed teaching template.
//! Migrations are explicit imports. Only readable v2 projects are indexed,
//! without modifying older projects or reseeding an existing workspace.
use crate::{
    engine::Config,
    model::{field, rows},
    repository::file,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir(dst)?;
    let canonical = src.canonicalize()?;
    for child in fs::read_dir(src)? {
        let child = child?;
        let path = child.path();
        let kind = child.file_type()?;
        ensure!(
            !kind.is_symlink() && path.canonicalize()?.parent() == Some(&canonical),
            "教学模板包含异常路径"
        );
        let target = dst.join(child.file_name());
        if kind.is_dir() {
            copy_tree(&path, &target)?;
        } else {
            ensure!(kind.is_file(), "教学模板包含非常规文件");
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn seed_if_absent(workspace: &Path, template: &Path, revision: u64) -> Result<()> {
    let projects = workspace.join("projects");
    if projects.try_exists()? {
        return Ok(());
    }
    let manifest = file(&template.join("bundled_workspace.json"))?;
    ensure!(
        manifest["source_set"] == "nasa-ntrs-public"
            && manifest["seed_format"] == "sqlite-delta-v1"
            && manifest["builtin_samples_revision"] == revision,
        "教学模板格式或版本不匹配，请检查原生资源目录"
    );
    let source = template.join("projects");
    let index = project_summaries(&source, revision)?;
    ensure!(
        index["current_project_id"].is_string()
            && manifest["project_count"] == rows(&index["recent_projects"]).len(),
        "示例项目清单不完整"
    );
    fs::create_dir_all(workspace)?;
    let temp = tempfile::Builder::new()
        .prefix(".tf-seed-")
        .tempdir_in(workspace)?;
    let staged = temp.path().join("projects");
    copy_tree(&source, &staged)?;
    crate::native::expand_teaching(template, &staged)?;
    let rebuilt = project_summaries(&staged, revision)?;
    ensure!(
        rows(&rebuilt["recent_projects"]).len() == rows(&index["recent_projects"]).len(),
        "教学项目还原不完整"
    );
    // The staged tree is on the same filesystem. A partial copy cannot become
    // the active project root. Never merge into an existing project directory.
    if !projects.try_exists()? {
        fs::rename(staged, projects)?;
    }
    Ok(())
}

#[derive(Clone, Deserialize)]
struct Manifest {
    id: String,
    name: String,
    description: String,
    updated_at: String,
    schema_version: String,
    document_count: usize,
    run_count: usize,
    dictionary_set: Option<Storage>,
    results: Option<Storage>,
}

#[derive(Clone, Deserialize)]
struct Storage {
    storage: Option<String>,
}

#[derive(PartialEq, Eq)]
struct ManifestStamp {
    pj_mtime: Option<SystemTime>,
    pj_len: u64,
    db_mtime: Option<SystemTime>,
    db_len: u64,
}

#[derive(Default)]
pub(crate) struct ManifestCache(HashMap<PathBuf, (ManifestStamp, Manifest)>);

impl ManifestCache {
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
    pub(crate) fn invalidate(&mut self, root: &Path) {
        self.0.remove(root);
    }
}

fn manifest_stamp(path: &Path) -> Option<ManifestStamp> {
    if path.join("project.db-wal").exists() || path.join("project.db-journal").exists() {
        return None;
    }
    let pj = fs::metadata(path.join("project.json")).ok()?;
    let db = fs::metadata(path.join("project.db")).ok()?;
    Some(ManifestStamp {
        pj_mtime: pj.modified().ok(),
        pj_len: pj.len(),
        db_mtime: db.modified().ok(),
        db_len: db.len(),
    })
}

fn project_summaries(root: &Path, revision: u64) -> Result<Value> {
    read_index(root, Some(revision), None)
}

/// An absent recent list can be reconstructed from manifests. Do not
/// overwrite a damaged file or upgrade someone else's workspace on read.
pub(crate) fn read_state(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(
            json!({"version":"1.0.0","current_project_id":null,"recent_project_ids":[],"bootstrap_completed":false}),
        );
    }
    ensure!(
        !path.symlink_metadata()?.is_symlink(),
        "工作区索引不能是链接"
    );
    let state = file(path).context("无法读取 workspace.json，请备份工作区后检查该文件")?;
    ensure!(
        state["version"] == "1.0.0",
        "工作区版本不受支持，请先备份原目录，再从单独的工作区迁移旧项目"
    );
    Ok(state)
}

fn read_manifest(root: &Path, path: &Path, live: bool) -> Result<Manifest> {
    ensure!(
        path.canonicalize()?.parent() == Some(root) && !path.symlink_metadata()?.is_symlink(),
        "项目目录指向工作区以外或为链接"
    );
    let manifest = path.join("project.json");
    ensure!(
        manifest.is_file() && !manifest.symlink_metadata()?.is_symlink(),
        "未找到有效的项目描述"
    );
    let read = || -> Result<Manifest> {
        let m: Manifest = serde_json::from_slice(&fs::read(&manifest)?)
            .context("无法读取项目描述，旧项目可通过“迁移旧项目”另存副本")?;
        ensure!(
            m.schema_version == "2.0.0"
                && !m.id.is_empty()
                && [m.dictionary_set.as_ref(), m.results.as_ref()]
                    .into_iter()
                    .all(|s| s.map_or(!live, |s| s.storage.as_deref() == Some("project.db"))),
            "项目存储格式较旧，请通过“迁移旧项目”另存副本"
        );
        Ok(m)
    };
    // Do not open or replay the database of a project that still needs
    // migration. Even a read-only SQLite connection can create WAL files.
    let m = read()?;
    // Resources belong to the installation. Never recover a database there,
    // even if an obsolete template happened to contain a complete database.
    if live {
        ensure!(
            path.join("project.db").is_file(),
            "缺少项目数据库，旧项目可通过“迁移旧项目”另存副本"
        );
        if crate::native::recover(path)? {
            return read();
        }
    }
    Ok(m)
}

fn read_index(
    root: &Path,
    revision: Option<u64>,
    mut cache: Option<&mut ManifestCache>,
) -> Result<Value> {
    let state = read_state(&root.join("workspace.json"))?;
    if let Some(rev) = revision {
        ensure!(
            state["bootstrap_completed"] == true
                && state["builtin_samples_revision"]
                    .as_u64()
                    .is_some_and(|r| r >= rev),
            "需要更新示例项目"
        );
    }
    let mut warnings = Vec::new();
    let paths = fs::read_dir(root)?
        .map(|e| e.map(|p| p.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut paths = paths
        .into_iter()
        .filter(|p| p.is_dir() && p.extension().is_some_and(|e| e == "tfproj"))
        .collect::<Vec<_>>();
    paths.sort();
    let canonical = root.canonicalize()?;
    let mut records = HashMap::new();
    let mut remaining = Vec::new();
    let mut ambiguous = HashSet::new();
    for path in paths {
        let m = if revision.is_none()
            && let Some(c) = cache.as_deref()
            && let Some(stamp) = manifest_stamp(&path)
            && let Some((cached_stamp, cached_m)) = c.0.get(&path)
            && *cached_stamp == stamp
        {
            cached_m.clone()
        } else {
            match read_manifest(&canonical, &path, revision.is_none()) {
                Ok(m) => {
                    if revision.is_none()
                        && let Some(c) = cache.as_deref_mut()
                        && let Some(stamp) = manifest_stamp(&path)
                    {
                        c.0.insert(path.clone(), (stamp, m.clone()));
                    }
                    m
                }
                Err(err) if revision.is_none() => {
                    if let Some(c) = cache.as_deref_mut() {
                        c.0.remove(&path);
                    }
                    warnings.push(format!(
                        "已跳过 {}。{err:#}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    continue;
                }
                Err(err) => return Err(err),
            }
        };
        if records.contains_key(&m.id) || ambiguous.contains(&m.id) {
            ensure!(revision.is_none(), "检测到重复项目编号");
            if ambiguous.insert(m.id.clone()) {
                warnings.push(format!(
                    "项目编号 {} 重复。为避免误改，已隐藏同编号项目。请通过备份导入创建副本。",
                    m.id
                ));
                records.remove(&m.id);
            }
            continue;
        }
        remaining.push((m.updated_at.clone(), m.id.clone()));
        let record = json!({"id":m.id,"name":m.name,"description":m.description,"updated_at":m.updated_at,
            "path":path,"document_count":m.document_count,"run_count":m.run_count});
        records.insert(m.id, record);
    }
    let current = field(&state, "current_project_id");
    let active = if records.contains_key(current) {
        json!(current)
    } else {
        ensure!(
            revision.is_none() || (records.is_empty() && state["current_project_id"].is_null()),
            "需要修复当前项目索引"
        );
        Value::Null
    };
    let mut recent = Vec::new();
    ensure!(
        revision.is_none() || state["recent_project_ids"].is_array(),
        "缺失最近项目"
    );
    for key in rows(&state["recent_project_ids"]) {
        if let Some(record) = key.as_str().and_then(|k| records.remove(k)) {
            recent.push(record);
        } else {
            ensure!(revision.is_none(), "需要整理最近项目");
        }
    }
    remaining.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, id) in remaining {
        if let Some(record) = records.remove(&id) {
            recent.push(record)
        }
    }
    Ok(json!({"recent_projects":recent,"current_project_id":active,"index_warnings":warnings}))
}

pub(crate) fn template(config: &Config) -> PathBuf {
    config.resources.join("bundled_sample_workspace")
}

pub(crate) const BUNDLED: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/native-catalog.json"
));

struct CatalogCache {
    path: PathBuf,
    mtime: SystemTime,
    len: u64,
    value: Value,
}

static CATALOG_CACHE: OnceLock<Mutex<Option<CatalogCache>>> = OnceLock::new();

/// Used by the editor catalog and by headless plan explanations. The latter
/// must also work when a request has no active project or UI.
pub(crate) fn register_nodes(value: &mut Value) -> Result<()> {
    // Compose the built-ins before attaching workspace plugins. The editor,
    // headless clients and experiment validation must share one definition.
    let nodes = value["node_definitions"]
        .as_array_mut()
        .context("无法读取内置节点定义")?;
    // Project-local approvals cannot be inherited from missing tasks.
    for node in nodes
        .iter_mut()
        .filter(|n| n["type"] == "manual_review_gate")
    {
        if let Some(params) = node["params"].as_array_mut() {
            params.retain(|p| p["param_id"] != "on_missing");
        }
        if let Some(layout) = node["ui"]["layout"].as_array_mut() {
            layout.retain(|item| item["config_key"] != "on_missing");
        }
    }
    nodes.extend(crate::semantic_nodes::definitions());
    nodes.extend(crate::workflow::documents::definitions());
    nodes.extend(crate::views::definitions());
    for node in nodes.iter_mut() {
        let kind = field(node, "type").to_owned();
        if let Some(params) = node["params"].as_array_mut() {
            for p in params {
                p["level"] = json!(crate::workflow::parameter_tier(&kind, field(p, "param_id")));
            }
        }
    }
    let mut kinds = HashSet::new();
    for node in nodes {
        let kind = node["type"].as_str().context("内置节点类型缺失")?;
        ensure!(
            !kind.is_empty() && kinds.insert(kind),
            "内置节点类型为空或重复（{kind}）"
        );
    }
    Ok(())
}

pub(crate) fn catalog(config: &Config) -> Result<Value> {
    let catalog = config.resources.join("native-catalog.json");
    let canonical = catalog.canonicalize().ok();
    let meta = fs::metadata(&catalog).ok();
    let stamp = canonical
        .as_ref()
        .zip(meta.as_ref())
        .and_then(|(p, m)| Some((p.clone(), m.modified().ok()?, m.len())));
    if let Some((ref path, mtime, len)) = stamp {
        let cell = CATALOG_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cell.lock()
            && let Some(c) = guard.as_ref()
            && c.path == *path
            && c.mtime == mtime
            && c.len == len
        {
            return Ok(c.value.clone());
        }
    }
    let mut value = file(&catalog)?;
    ensure!(
        value["schema_version"] == "1.0"
            && value["product_version"] == env!("CARGO_PKG_VERSION")
            && !rows(&value["node_definitions"]).is_empty()
            && !rows(&value["profiles"]).is_empty(),
        "目录版本不匹配"
    );
    register_nodes(&mut value)?;
    if let Some((path, mtime, len)) = stamp
        && SystemTime::now()
            .duration_since(mtime)
            .is_ok_and(|age| age >= Duration::from_secs(2))
    {
        let cell = CATALOG_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = cell.lock() {
            *guard = Some(CatalogCache {
                path,
                mtime,
                len,
                value: value.clone(),
            });
        }
    }
    Ok(value)
}

pub(crate) fn load_cached(config: &Config, cache: &mut ManifestCache) -> Result<Value> {
    with_projects(config, cache, catalog(config)?)
}

/// The native UI already consumes typed definitions. Do not repeatedly build
/// and clone the large untyped catalog just to deserialize it back into rows.
/// A different catalog on disk still goes through all normal file validation.
pub(crate) fn workspace_index(config: &Config, cache: &mut ManifestCache) -> Result<(Value, bool)> {
    let path = config.resources.join("native-catalog.json");
    if fs::read(path)?.as_slice() == BUNDLED {
        let header = crate::workflow::registry().header.clone();
        ensure!(
            header["schema_version"] == "1.0"
                && header["product_version"] == env!("CARGO_PKG_VERSION")
                && !rows(&header["profiles"]).is_empty(),
            "目录版本不匹配"
        );
        return Ok((with_projects(config, cache, header)?, true));
    }
    Ok((load_cached(config, cache)?, false))
}
fn with_projects(config: &Config, cache: &mut ManifestCache, mut value: Value) -> Result<Value> {
    let revision = value["builtin_samples_revision"]
        .as_u64()
        .context("示例版本缺失")?;
    seed_if_absent(&config.workspace, &template(config), revision)?;
    let mut index = read_index(&config.workspace.join("projects"), None, Some(cache))?;
    value["index_warnings"] = index["index_warnings"].take();
    value["recent_projects"] = index["recent_projects"].take();
    value["current_project_id"] = index["current_project_id"].take();
    Ok(value)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn load(config: &Config) -> Result<Value> {
    let mut cache = ManifestCache::default();
    load_cached(config, &mut cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_recents_and_bootstrap_are_non_destructive() {
        let root = tempfile::tempdir().unwrap();
        let template = root.path().join("template");
        let dest = root.path().join("workspace");
        let projects = template.join("projects");
        fs::create_dir_all(&projects).unwrap();
        for (id, updated) in [("a", "2020"), ("b", "2019"), ("c", "2024")] {
            let dir = projects.join(format!("{id}.tfproj"));
            fs::create_dir(&dir).unwrap();
            fs::write(
                dir.join("project.json"),
                json!({"id":id,"name":id,"description":"",
                "schema_version":"2.0.0","document_count":1,"run_count":2,"updated_at":updated})
                .to_string(),
            )
            .unwrap();
        }
        let path = template.join("bundled_workspace.json");
        let mut spec = json!({"source_set":"local","project_count":3,"builtin_samples_revision":8});
        fs::write(&path, spec.to_string()).unwrap();
        let state = json!({"version":"1.0.0","bootstrap_completed":true,"builtin_samples_revision":8,
            "current_project_id":"b","recent_project_ids":["b"]});
        fs::write(projects.join("workspace.json"), state.to_string()).unwrap();
        assert!(seed_if_absent(&dest, &template, 8).is_err());
        assert!(!dest.exists());
        spec["source_set"] = json!("nasa-ntrs-public");
        fs::write(&path, spec.to_string()).unwrap();
        assert!(seed_if_absent(&dest, &template, 8).is_err());
        assert!(!dest.exists());
        spec["seed_format"] = json!("sqlite-delta-v1");
        fs::write(&path, spec.to_string()).unwrap();
        // The manifest alone is insufficient. A missing database must not
        // leave a partially seeded workspace behind.
        assert!(seed_if_absent(&dest, &template, 8).is_err());
        let live = dest.join("projects");
        assert!(!live.exists());
        fs::create_dir_all(&dest).unwrap();
        copy_tree(&projects, &live).unwrap();
        let index = project_summaries(&live, 8).unwrap();
        let ids = rows(&index["recent_projects"])
            .iter()
            .map(|s| field(s, "id"))
            .collect::<Vec<_>>();
        assert_eq!(ids, ["b", "c", "a"]);
        assert!(project_summaries(&live, 9).is_err());
        // Publishing the revision-9 resources must never replace an existing
        // revision-8 workspace, even if it still has all three older examples.
        seed_if_absent(&dest, &template, 9).unwrap();
        assert_eq!(project_summaries(&live, 8).unwrap(), index);
        assert_eq!(file(&live.join("workspace.json")).unwrap(), state);
        fs::write(live.join("workspace.json"), "changed").unwrap();
        // Existing workspaces don't need a valid template, even when the
        // resource revision is newer and the live index needs attention.
        seed_if_absent(&dest, &template.join("missing"), 9).unwrap();
        assert_eq!(
            fs::read_to_string(live.join("workspace.json")).unwrap(),
            "changed"
        );
        assert!(project_summaries(&live, 8).is_err());
    }

    #[test]
    fn identical_builtin_catalogs_share_nodes_but_never_workspace_changes() -> Result<()> {
        use crate::engine::{Action::LoadWorkspace, Session};
        use std::borrow::Cow;
        let tmp = tempfile::tempdir()?;
        let cfg = Config {
            workspace: tmp.path().join("ws"),
            resources: tmp.path().to_path_buf(),
        };
        fs::create_dir_all(cfg.workspace.join("projects"))?;
        let path = cfg.resources.join("native-catalog.json");
        fs::write(&path, BUNDLED)?;
        let mut s = Session::new(cfg.clone());
        let mut load = || -> Result<_> {
            Ok(s.execute(LoadWorkspace, &json!({}), |_| {})?
                .workspace
                .unwrap())
        };
        let mut a = load()?;
        let b = load()?;
        assert!(matches!(a.node_definitions, Cow::Borrowed(_)));
        assert_eq!(a.node_definitions.as_ptr(), b.node_definitions.as_ptr());
        let full = catalog(&cfg)?;
        let definitions = rows(&full["node_definitions"]);
        assert_eq!(definitions.len(), a.node_definitions.len());
        for (raw, node) in definitions.iter().zip(a.node_definitions.iter()) {
            assert_eq!(raw["type"], node.kind);
            assert_eq!(raw["title"], node.title);
            assert_eq!(rows(&raw["params"]).len(), node.params.len());
        }
        let original = b.node_definitions[0].title.clone();
        a.node_definitions.to_mut()[0].title = "仅这一份".into();
        assert_eq!(b.node_definitions[0].title, original);
        let mut changed: Value = serde_json::from_slice(BUNDLED)?;
        changed["node_definitions"][0]["title"] = "本地目录".into();
        fs::write(&path, serde_json::to_vec(&changed)?)?;
        let local = load()?;
        assert!(matches!(local.node_definitions, Cow::Owned(_)));
        assert_eq!(local.node_definitions[0].title, "本地目录");
        fs::write(&path, BUNDLED)?;
        assert_eq!(load()?.node_definitions[0].title, original);
        Ok(())
    }

    #[test]
    fn catalog_rejects_conflicts_before_publishing_any_projects() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let config = Config {
            workspace: tmp.path().join("workspace"),
            resources: tmp.path().to_path_buf(),
        };
        let catalog = json!({
            "schema_version":"1.0",
            "product_version":env!("CARGO_PKG_VERSION"),
            "profiles":[{}],
            "node_definitions":[{"type":"semantic_embedding"}],
            "builtin_samples_revision":8
        });
        fs::write(
            config.resources.join("native-catalog.json"),
            catalog.to_string(),
        )?;
        let error = load(&config).unwrap_err().to_string();
        assert!(error.contains("重复") && error.contains("semantic_embedding"));
        assert!(!config.workspace.exists());
        Ok(())
    }
}
