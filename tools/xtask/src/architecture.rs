//! Check the direction of local edges using Cargo's actual declarations.
//! No build, feature resolution, network access or dependency on Studio.
use crate::common::{cargo, root};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;

mod impact;

const MAP: &str = "docs/architecture/dependencies.md";

#[derive(clap::Args, Default)]
pub struct Args {
    /// Inspect dependencies, consumers and guides for local packages or paths.
    /// Use paths from the checkout root, e.g. --for neural apps/native/src/coach.
    /// Reads live declarations and never rewrites the product map.
    #[arg(long = "for", value_name = "TARGET", num_args = 1.., conflicts_with = "write")]
    targets: Vec<String>,
    /// Print a machine-readable preflight report.
    #[arg(long, requires = "targets")]
    json: bool,
    /// Regenerate the product map after reviewing dependency changes.
    #[arg(long)]
    write: bool,
}

// Allowed direct product dependencies. This is intentionally narrower than
// topological order (Studio must not depend directly on Compute or Infer).
fn allowed(name: &str) -> Result<&'static [&'static str]> {
    Ok(match name {
        "studio" => &["core", "models"],
        "core" => &["compute", "files", "kernels", "models"],
        "compute" => &["files", "kernels", "language", "wasm"],
        "language" => &["models", "neural", "semantic"],
        "infer" => &["models", "neural"],
        "dist" => &["models"],
        "files" | "kernels" | "models" | "neural" | "semantic" | "wasm" => &[],
        _ => bail!(
            "Unclassified workspace package textflow-{name}. Review its ownership in architecture.rs"
        ),
    })
}

#[derive(Deserialize)]
struct Metadata {
    workspace_root: PathBuf,
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    // Cargo preserves the real package name here even when it is renamed.
    name: String,
    path: Option<PathBuf>,
    kind: Option<String>,
    target: Option<String>,
    #[serde(default)]
    optional: bool,
}

impl Package {
    fn local(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies
            .iter()
            .filter(|dep| dep.path.is_some() || dep.name.starts_with("textflow-"))
    }
}

fn short(name: &str) -> Result<&str> {
    name.strip_prefix("textflow-")
        .with_context(|| format!("Unknown member {name}"))
}

fn validate_pins(manifest: &str) -> Result<()> {
    let doc = manifest.parse::<DocumentMut>()?;
    let rev = |item: Option<&toml_edit::Item>| {
        item.and_then(|item| item.get("rev"))
            .and_then(|rev| rev.as_str())
            .map(String::from)
    };
    let ui = rev(doc
        .get("workspace")
        .and_then(|v| v.get("dependencies"))
        .and_then(|v| v.get("gpui-liquid-glass")));
    let renderer = rev(doc
        .get("patch")
        .and_then(|v| v.get("crates-io"))
        .and_then(|v| v.get("gpui_renderer_d3d11")));
    ensure!(
        ui.as_deref()
            .is_some_and(|r| r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()))
            && ui == renderer,
        "Pin gpui-liquid-glass and gpui_renderer_d3d11 to the same full Git revision"
    );
    Ok(())
}

impl Metadata {
    fn render(&self) -> Result<String> {
        let mut packages = BTreeMap::new();
        for package in &self.packages {
            let name = short(&package.name)?;
            allowed(name)?;
            ensure!(
                packages.insert(name, package).is_none(),
                "Duplicate package {name}"
            );
        }
        let mut graph = String::new();
        let mut table = String::new();
        for (&from, package) in &packages {
            let path = package
                .manifest_path
                .strip_prefix(&self.workspace_root)?
                .to_str()
                .context("Non-UTF8 manifest path")?
                .replace('\\', "/");
            ensure!(
                !path.starts_with("deprecated/") && !path.split('/').any(|s| s == ".."),
                "Non-product manifest {path}"
            );
            let mut edges = BTreeSet::new();
            for dep in package.local() {
                let to = short(&dep.name)?;
                let target = packages.get(to).with_context(|| {
                    format!("{} depends on non-member {}", package.name, dep.name)
                })?;
                ensure!(
                    dep.path.as_deref() == target.manifest_path.parent(),
                    "{} must use the workspace copy of {}",
                    package.name,
                    dep.name
                );
                ensure!(
                    allowed(from)?.contains(&to),
                    "Forbidden direct dependency {} -> {} (kind {:?}, target {:?}, optional {}). Review the boundary before editing the allowlist.",
                    package.name,
                    dep.name,
                    dep.kind,
                    dep.target,
                    dep.optional
                );
                edges.insert(to);
            }
            writeln!(graph, "  {from}[\"{}\"]", package.name)?;
            for to in &edges {
                writeln!(graph, "  {from} --> {to}")?;
            }
            let uses = if edges.is_empty() {
                "无".to_owned()
            } else {
                edges.into_iter().collect::<Vec<_>>().join("、")
            };
            writeln!(table, "|[{}](../../{path})|{uses}|", package.name)?;
        }
        Ok(format!(
            "# 产品 workspace 直接依赖\n\n由 `cargo xtask architecture --write` 读取 Cargo 元数据生成。`cargo xtask lint` 检查依赖方向、图与渲染器版本。\n\n箭头从调用方指向直接依赖。合并统计所有目标、特性和依赖类别。外部包、独立工具、进程通信与数据流见[架构地图](../architecture.md)。\n\n```mermaid\nflowchart LR\n{graph}```\n\n|成员清单|直接依赖的本地成员|\n|---|---|\n{table}"
        ))
    }
}

fn map_current(path: &Path, rendered: &str) -> bool {
    fs::read_to_string(path).is_ok_and(|existing| existing.replace("\r\n", "\n") == rendered)
}

fn check_or_write(path: &Path, rendered: &str, write: bool) -> Result<()> {
    if write {
        fs::write(path, rendered)?;
    } else {
        ensure!(
            map_current(path, rendered),
            "{MAP} is missing or stale. Review the manifest changes and run cargo xtask architecture --write"
        );
    }
    Ok(())
}

fn metadata(manifest: &Path) -> Result<Metadata> {
    let output = cargo()
        .args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(manifest)
        .output()?;
    ensure!(
        output.status.success(),
        "cargo metadata failed for {}: {}",
        manifest.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

pub fn run(args: Args) -> Result<()> {
    let dir = root();
    let manifest = dir.join("Cargo.toml");
    validate_pins(&fs::read_to_string(&manifest)?)?;
    let data = metadata(&manifest)?;
    let rendered = data.render()?;
    if !args.targets.is_empty() {
        let current = map_current(&dir.join(MAP), &rendered);
        return impact::run(data, &args.targets, current, args.json);
    }
    check_or_write(&dir.join(MAP), &rendered, args.write)?;
    println!(
        "Verified {} product packages, local dependencies and renderer pins ({MAP}).",
        data.packages.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example(from: &str, to: &str) -> Metadata {
        serde_json::from_value(json!({
            "workspace_root":"checkout",
            "packages":[
                {"name": format!("textflow-{from}"), "manifest_path":format!("checkout/{from}/Cargo.toml"),
                 "dependencies":[{"name": format!("textflow-{to}"),"path":format!("checkout/{to}"),
                    "kind":"dev","optional":true,"target":"cfg(windows)", "rename":"alias"}]},
                {"name": format!("textflow-{to}"), "manifest_path":format!("checkout/{to}/Cargo.toml"),
                 "dependencies":[{"name":"anyhow"}]}
            ]
        })).unwrap()
    }

    #[test]
    fn conditional_renamed_edges_are_guarded_even_for_tests() {
        for (from, to) in [
            ("studio", "compute"),
            ("compute", "core"),
            ("semantic", "infer"),
            ("kernels", "files"),
        ] {
            let err = example(from, to).render().unwrap_err().to_string();
            assert!(
                err.contains("Forbidden") && err.contains("cfg(windows)"),
                "{err}"
            );
        }
        let mut graph = example("language", "semantic");
        graph.packages[0].dependencies[0].path = None;
        assert!(graph.render().is_err());
        graph.packages[0].dependencies[0].path = Some("other/semantic".into());
        assert!(graph.render().is_err());
        assert!(example("unknown", "core").render().is_err());
    }

    #[test]
    fn graph_is_relative_sorted_and_check_mode_never_repairs_drift() -> Result<()> {
        let mut graph = example("studio", "core");
        let first = graph.render()?;
        graph.packages.reverse();
        assert_eq!(first, graph.render()?);
        assert!(first.contains("studio --> core") && !first.contains("checkout"));
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("map.md");
        assert!(check_or_write(&file, &first, false).is_err());
        assert!(!file.exists());
        check_or_write(&file, &first, true)?;
        check_or_write(&file, &first, false)?;
        assert!(check_or_write(&file, "stale", false).is_err());
        assert_eq!(fs::read_to_string(&file)?, first);
        Ok(())
    }

    #[test]
    fn pins_must_both_exist_and_match() {
        let pair = |a: &str, b: &str| {
            format!(
                "[workspace.dependencies]\ngpui-liquid-glass = {{ rev = '{a}' }}\n[patch.crates-io]\ngpui_renderer_d3d11 = {{ rev = '{b}' }}\n"
            )
        };
        let rev = "c".repeat(40);
        assert!(validate_pins("").is_err());
        assert!(validate_pins(&pair("main", "main")).is_err());
        assert!(validate_pins(&pair(&rev, &"a".repeat(40))).is_err());
        assert!(validate_pins(&pair(&rev, &rev)).is_ok());
    }
}
