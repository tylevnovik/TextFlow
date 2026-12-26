//! Cargo tree selects the exact edition and target. Metadata then identifies
//! registry / git packages without guessing paths in a local Cargo cache.
use crate::Edition;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize, Debug)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub license: Option<String>,
    pub license_file: Option<PathBuf>,
    pub manifest_path: PathBuf,
    pub repository: Option<String>,
    pub source: Option<String>,
}

impl Package {
    pub fn label(&self) -> String {
        format!("{} {}", self.name, self.version)
    }
    pub fn dir(&self) -> Result<&Path> {
        self.manifest_path
            .parent()
            .context("Cargo package directory missing")
    }
}

#[derive(Deserialize)]
struct Metadata {
    workspace_members: BTreeSet<String>,
    packages: Vec<Package>,
}

fn cargo(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(args)
        .output()
        .context("Unable to start Cargo")?;
    ensure!(
        output.status.success(),
        "cargo {} failed\n{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn identities(tree: &str, edition: Edition) -> Result<BTreeSet<String>> {
    let mut labels = BTreeSet::new();
    let mut names = BTreeSet::new();
    for line in tree.lines().filter(|s| !s.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let name = fields.next().context("Missing crate name")?;
        let version = fields
            .next()
            .and_then(|f| f.strip_prefix('v'))
            .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
            .with_context(|| format!("Unrecognized cargo tree line {line:?}"))?;
        ensure!(
            name != "pyo3" && !name.starts_with("pyo3-"),
            "Unexpected bridge dependency {name} in native build"
        );
        names.insert(name);
        labels.insert(format!("{name} {version}"));
    }
    for required in edition.roots().iter().copied().chain(["textflow-models"]) {
        ensure!(
            names.contains(required),
            "Missing release component {required}"
        );
    }
    ensure!(
        edition == Edition::Studio || !names.contains("textflow-studio"),
        "Unexpected Studio dependency in Compute"
    );
    Ok(labels)
}

fn select(metadata: Metadata, labels: BTreeSet<String>) -> Result<Vec<Package>> {
    let mut entries = BTreeMap::new();
    for package in metadata.packages {
        let key = package.label();
        if labels.contains(&key) {
            ensure!(
                entries.insert(key.clone(), package).is_none(),
                "Ambiguous Cargo package {key}"
            );
        }
    }
    let mut result = Vec::new();
    for key in labels {
        let package = entries
            .remove(&key)
            .with_context(|| format!("Missing Cargo package {key}"))?;
        if !metadata.workspace_members.contains(&package.id) {
            result.push(package)
        }
    }
    result.sort_by_cached_key(|p| p.label().to_ascii_lowercase());
    Ok(result)
}

pub fn release_packages(root: &Path, edition: Edition, target: &str) -> Result<Vec<Package>> {
    let mut args = vec![
        "tree", "--locked", "--target", target, "--edges", "normal", "--prefix", "none",
        "--format", "{p}", "--color", "never",
    ];
    for &name in edition.roots() {
        args.extend(["--package", name])
    }
    let labels = identities(std::str::from_utf8(&cargo(root, &args)?)?, edition)?;
    let json = cargo(
        root,
        &[
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            target,
        ],
    )?;
    select(
        serde_json::from_slice(&json).context("Parsing cargo metadata")?,
        labels,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = "textflow-compute v1.0\ntextflow-infer v1.0\ntextflow-models v1.0\n";
    #[test]
    fn checks_edition_and_normal_dependencies() {
        assert_eq!(
            identities(&format!("{BASE}dep v3.1\ndep v3.1 (*)"), Edition::Compute)
                .unwrap()
                .len(),
            4
        );
        assert!(identities(BASE, Edition::Studio).is_err());
        for unexpected in [
            "pyo3 v1.0",
            "pyo3-ffi v1.0",
            "textflow-studio v1.0",
            "bad line",
        ] {
            assert!(identities(&format!("{BASE}{unexpected}"), Edition::Compute).is_err());
        }
    }
    #[test]
    fn fails_on_missing_or_ambiguous_identities() {
        let one =
            serde_json::json!({"id":"a","name":"a","version":"1.0","manifest_path":"x/Cargo.toml"});
        for packages in [vec![], vec![&one, &one]] {
            let metadata = serde_json::from_value(
                serde_json::json!({"workspace_members":[],"packages":packages}),
            )
            .unwrap();
            assert!(select(metadata, ["a 1.0".to_owned()].into()).is_err());
        }
    }
}
