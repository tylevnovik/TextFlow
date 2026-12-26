//! Locate the active checkout when multiple worktrees reuse CARGO_TARGET_DIR.
use anyhow::{Context, Result};
use std::{
    env,
    path::{Path, PathBuf},
};

pub fn root_from(start: &Path) -> Option<&Path> {
    // Do not walk past a partial nested checkout into a different project.
    let root = start
        .ancestors()
        .find(|dir| dir.join("textflow.config.json").is_file())?;
    (root.join("Cargo.toml").is_file() && root.join("tools/native-dist/Cargo.toml").is_file())
        .then_some(root)
}

pub fn current_root() -> Result<PathBuf> {
    // A cached executable can contain the manifest path of a previous
    // checkout. Resolve the workspace at invocation time, or fail closed.
    let cwd = env::current_dir()?;
    let manifest = env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from);
    root_from(&cwd)
        .or_else(|| manifest.as_deref().and_then(root_from))
        .map(Path::to_path_buf)
        .context("Run from a TextFlow checkout or use its Cargo manifest")
}
