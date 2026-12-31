use super::scope::text;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Serialize)]
pub(super) struct Paths {
    pub database: PathBuf,
    pub markdown: PathBuf,
    pub html: PathBuf,
    pub updates: PathBuf,
}

pub(super) struct Workspace {
    pub root: PathBuf,
    pub paths: Paths,
}

pub(super) struct Actor {
    pub name: String,
    pub branch: String,
    pub head: String,
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let result = Command::new("git")
        .current_dir(root)
        .arg("rev-parse")
        .args(args)
        .output()
        .context("Starting Git for the shared task board")?;
    ensure!(
        result.status.success(),
        "git rev-parse failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    let line = String::from_utf8(result.stdout)?;
    let line = line.trim_end_matches(['\r', '\n']);
    ensure!(
        !line.is_empty() && !line.contains(['\r', '\n']),
        "Expected one Git value"
    );
    Ok(line.to_owned())
}

impl Workspace {
    pub fn discover() -> Result<Self> {
        // Never fall back to the checkout where the tool was compiled. An older
        // branch may invoke the newer tool via an absolute --manifest-path.
        let root = PathBuf::from(git(&env::current_dir()?, &["--show-toplevel"])?);
        ensure!(
            root.join("textflow.config.json").is_file()
                && root.join("Cargo.toml").is_file()
                && root.join("tools/native-dist/Cargo.toml").is_file(),
            "Run the board inside a TextFlow worktree"
        );
        let common = PathBuf::from(git(&root, &["--path-format=absolute", "--git-common-dir"])?);
        ensure!(
            common.is_absolute() && common.is_dir(),
            "Missing common Git directory"
        );
        let dir = common
            .components()
            .collect::<PathBuf>()
            .join("textflow-board");
        ensure!(!dir.is_symlink(), "Refusing a redirected board directory");
        let paths = Paths {
            database: dir.join("board.sqlite3"),
            markdown: dir.join("BOARD.md"),
            html: dir.join("index.html"),
            updates: dir.join("updates.js"),
        };
        Ok(Self { root, paths })
    }

    pub fn actor(&self, explicit: Option<String>) -> Result<Actor> {
        let name = explicit
            .or_else(|| env::var("TEXTFLOW_AGENT").ok())
            .context(
                "Set TEXTFLOW_AGENT or pass --agent NAME to record who is making the change",
            )?;
        Ok(Actor {
            name: text(&name, "--agent", 80)?,
            branch: git(&self.root, &["--abbrev-ref", "HEAD"])?,
            head: self.commit("HEAD")?,
        })
    }

    pub fn commit(&self, revision: &str) -> Result<String> {
        let revision = text(revision, "Git revision", 256)?;
        git(
            &self.root,
            &[
                "--verify",
                "--end-of-options",
                &format!("{revision}^{{commit}}"),
            ],
        )
        .with_context(|| format!("Unknown local commit {revision:?}"))
    }
}
