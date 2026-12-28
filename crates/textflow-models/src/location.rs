//! The only saved location is a tiny preference beside the workspace's native
//! settings. Projects, workflows, model manifests and import paths cannot set it.
use std::{
    env, fs,
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    ModelStore,
    store::{check_directory, check_file},
};

const SETTINGS: &str = "native-model-root.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    textflow_model_root: u8,
    directory: Option<PathBuf>,
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// An explicit environment override is never silently changed by the UI.
pub fn has_override() -> bool {
    env_path("TEXTFLOW_MODEL_DIR").is_some()
}

/// Studio, Compute and the inference worker share this resolver. Never use
/// the current directory or the system temporary folder as implicit storage.
pub fn default_workspace() -> Result<PathBuf> {
    if let Some(path) = env_path("TEXTFLOW_WORKSPACE_ROOT") {
        return std::path::absolute(path).context("无法解析工作区路径");
    }
    #[cfg(windows)]
    let base = env_path("LOCALAPPDATA");
    #[cfg(target_os = "macos")]
    let base = env_path("HOME").map(|p| p.join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base =
        env_path("XDG_DATA_HOME").or_else(|| env_path("HOME").map(|p| p.join(".local/share")));
    let base =
        base.context("找不到本地应用数据目录，请检查用户目录或明确设置 TEXTFLOW_WORKSPACE_ROOT。")?;
    ensure!(base.is_absolute(), "本地应用数据目录必须是绝对路径。");
    Ok(base.join("com.textflow.studio"))
}

pub fn default_root() -> Result<PathBuf> {
    if let Some(path) = env_path("TEXTFLOW_MODEL_DIR") {
        return std::path::absolute(path).context("无法解析 TEXTFLOW_MODEL_DIR");
    }
    workspace_root(&default_workspace()?)
}

/// Explicit settings follow the active workspace, never an individual project.
pub fn workspace_root(workspace: &Path) -> Result<PathBuf> {
    if let Some(path) = env_path("TEXTFLOW_MODEL_DIR") {
        return std::path::absolute(path).context("无法解析 TEXTFLOW_MODEL_DIR");
    }
    ensure!(workspace.is_absolute(), "工作区路径无效");
    let saved = read_settings(workspace).with_context(|| {
        format!(
            "无法读取模型库设置 {}，请检查文件或明确设置 TEXTFLOW_MODEL_DIR。",
            workspace.join(SETTINGS).display()
        )
    })?;
    Ok(saved.unwrap_or_else(|| workspace.join("models")))
}

fn allowed(workspace: &Path, path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path.parent().is_some()
            && !path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir)),
        "请选择本机上的完整文件夹路径"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(path.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))),
            "请选择本机盘符下的文件夹，不支持 UNC 或设备路径"
        );
    }
    #[cfg(not(windows))]
    ensure!(
        !path.as_os_str().as_encoded_bytes().starts_with(b"//"),
        "请使用本机文件夹"
    );
    ensure!(
        !path.starts_with(workspace.join("projects")),
        "请将共享模型保存在项目目录以外"
    );
    Ok(())
}

fn read_settings(workspace: &Path) -> Result<Option<PathBuf>> {
    let file = workspace.join(SETTINGS);
    let meta = match fs::symlink_metadata(&file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    check_file(&meta)?;
    ensure!(meta.len() <= 64 * 1024, "模型库位置设置过大");
    let loc: Location = serde_json::from_reader(fs::File::open(&file)?.take(64 * 1024))?;
    ensure!(loc.textflow_model_root == 1, "模型库设置版本无效");
    if let Some(path) = &loc.directory {
        allowed(workspace, path)?
    }
    Ok(loc.directory)
}

/// Called only after the user confirms the exact directory. Selection is
/// reversible; no assets in either the old or new location are moved/removed.
pub fn set_workspace_root(workspace: &Path, directory: Option<&Path>) -> Result<ModelStore> {
    ensure!(
        !has_override(),
        "TEXTFLOW_MODEL_DIR 指定了模型库，请先取消该变量并重启。"
    );
    persist(workspace, directory)
}

fn persist(workspace: &Path, directory: Option<&Path>) -> Result<ModelStore> {
    ensure!(workspace.is_absolute(), "工作区路径无效");
    if let Some(path) = directory {
        allowed(workspace, path)?;
        check_directory(&fs::symlink_metadata(path).context("模型库目录不存在")?)?;
        ensure!(
            !path.join("textflow-model.json").try_exists()?,
            "请选模型库的上级文件夹，不能选单个模型"
        );
    }
    let store = ModelStore::new(directory.map_or_else(|| workspace.join("models"), Path::to_owned));
    store.check_user_location()?;
    store.inventory()?;
    fs::create_dir_all(workspace)?;
    let settings = workspace.join(SETTINGS);
    read_settings(workspace)
        .with_context(|| format!("无法识别现有设置，已保留 {}", settings.display()))?;
    let mut temp = tempfile::NamedTempFile::new_in(workspace)?;
    temp.write_all(&serde_json::to_vec(&Location {
        textflow_model_root: 1,
        directory: directory.map(Path::to_owned),
    })?)?;
    temp.as_file().sync_all()?;
    temp.persist(settings).context("模型库位置设置保存失败")?;
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_restore_and_reopen_never_move_assets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let w = tmp.path().join("测试 workspace");
        let original = w.join("models");
        let target = tmp.path().join("alternate");
        fs::create_dir_all(&original)?;
        fs::create_dir(&target)?;
        fs::write(original.join("existing.txt"), b"original")?;
        fs::write(target.join("unrelated.txt"), b"unrelated")?;
        assert_eq!(persist(&w, Some(&target))?.root(), target);
        assert_eq!(read_settings(&w)?, Some(target.clone()));
        assert_eq!(persist(&w, None)?.root(), original);
        assert!(read_settings(&w)?.is_none());
        assert_eq!(fs::read(original.join("existing.txt"))?, b"original");
        assert_eq!(fs::read(target.join("unrelated.txt"))?, b"unrelated");
        Ok(())
    }

    #[test]
    fn reject_project_relative_missing_or_unrecognised_locations() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let w = tmp.path();
        fs::create_dir_all(w.join("projects/foreign"))?;
        assert!(persist(w, Some(Path::new("../weights"))).is_err());
        assert!(persist(w, Some(&w.join("projects/foreign"))).is_err());
        assert!(persist(w, Some(&w.join("missing"))).is_err());
        #[cfg(windows)]
        assert!(allowed(w, Path::new(r"\\host\share\models")).is_err());
        assert!(!w.join(SETTINGS).exists());
        let forged = b"other data";
        fs::write(w.join(SETTINGS), forged)?;
        assert!(persist(w, None).is_err());
        assert_eq!(fs::read(w.join(SETTINGS))?, forged);
        Ok(())
    }
}
