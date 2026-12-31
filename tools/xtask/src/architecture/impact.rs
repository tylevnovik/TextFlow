//! Read-only, worktree-local context for a coding task. Runtime checks are
//! authored in the nearest AGENTS.md files and are never executed as commands.
use super::{Metadata, Package, metadata};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;
use walkdir::WalkDir;

#[cfg(test)]
mod tests;

const CONTRACTS: &str = "docs/architecture/contracts.md";
const GUIDE_SECTION: &str = "## 开工前核对";
const PREFLIGHT: &str = "docs/architecture/parallel.md#开工前检查";

/// Auxiliary workspaces can consume a product crate (e.g. worker → neural).
/// They must not become permitted product edges in the generated map.
fn auxiliary(root: &Path) -> Result<Vec<PathBuf>> {
    let mut manifests = Vec::new();
    for folder in ["tools", "plugins"] {
        let base = root.join(folder);
        if !base.exists() {
            continue;
        }
        let entries = WalkDir::new(base)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                !name.starts_with('.')
                    && !matches!(
                        name.as_ref(),
                        "target" | "dist" | "deprecated" | "src" | "tests"
                    )
            });
        for entry in entries {
            let entry = entry?;
            if entry.file_type().is_file() && entry.file_name() == "Cargo.toml" {
                let path = entry.path();
                let doc = fs::read_to_string(path)?
                    .parse::<DocumentMut>()
                    .with_context(|| path.display().to_string())?;
                if doc.contains_key("workspace") {
                    manifests.push(entry.into_path());
                }
            }
        }
    }
    manifests.sort();
    Ok(manifests)
}

type Edges = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug, Serialize)]
struct Relations {
    direct: BTreeSet<String>,
    indirect: BTreeSet<String>,
}

impl Relations {
    fn trace(edges: &Edges, name: &str) -> Self {
        let mut direct = edges.get(name).cloned().unwrap_or_default();
        direct.remove(name);
        let mut seen = direct.clone();
        seen.insert(name.to_owned());
        let mut pending: Vec<_> = direct.iter().collect();
        let mut indirect = BTreeSet::new();
        while let Some(node) = pending.pop() {
            if let Some(next) = edges.get(node) {
                for other in next {
                    if seen.insert(other.clone()) {
                        indirect.insert(other.clone());
                        pending.push(other);
                    }
                }
            }
        }
        Self { direct, indirect }
    }
}

fn relative(root: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(root)
        .with_context(|| format!("Outside this checkout: {}", path.display()))?
        .to_str()
        .context("Non-UTF8 path")?
        .replace('\\', "/"))
}

struct Index {
    root: PathBuf,
    // Package name → checkout-relative manifest, including independent tools.
    manifests: BTreeMap<String, String>,
    product: BTreeSet<String>,
    dependencies: Edges,
    consumers: Edges,
}

impl Index {
    fn load(data: Metadata) -> Result<Self> {
        let mut tools = Vec::new();
        for manifest in auxiliary(&data.workspace_root)? {
            tools.extend(metadata(&manifest)?.packages);
        }
        Self::new(data, tools)
    }

    fn new(data: Metadata, tools: Vec<Package>) -> Result<Self> {
        let root = data.workspace_root;
        let product = data.packages.iter().map(|p| p.name.clone()).collect();
        let packages = data.packages.iter().chain(&tools);
        let mut manifests = BTreeMap::new();
        for p in packages.clone() {
            let path = relative(&root, &p.manifest_path)?;
            ensure!(
                manifests.insert(p.name.clone(), path).is_none(),
                "Ambiguous package {}",
                p.name
            );
        }
        let mut dependencies = Edges::new();
        let mut consumers = Edges::new();
        for p in packages {
            for dep in p.local() {
                let expected = manifests.get(&dep.name).with_context(|| {
                    format!("Unindexed local dependency {} → {}", p.name, dep.name)
                })?;
                ensure!(
                    dep.path.as_deref() == root.join(expected).parent(),
                    "Unexpected path for {} → {}",
                    p.name,
                    dep.name
                );
                dependencies
                    .entry(p.name.clone())
                    .or_default()
                    .insert(dep.name.clone());
                consumers
                    .entry(dep.name.clone())
                    .or_default()
                    .insert(p.name.clone());
            }
        }
        Ok(Self {
            root,
            manifests,
            product,
            dependencies,
            consumers,
        })
    }

    fn resolve(&self, target: &str) -> Result<(&str, PathBuf)> {
        for name in [target.to_owned(), format!("textflow-{target}")] {
            if let Some((name, manifest)) = self.manifests.get_key_value(&name) {
                let dir = Path::new(manifest)
                    .parent()
                    .context("Missing package directory")?;
                return Ok((name, dir.to_owned()));
            }
        }
        let path = self.root.join(target).canonicalize().with_context(|| format!(
            "Unknown package or path {target:?}. For a new file, choose an existing parent directory or its package."
        ))?;
        let path = PathBuf::from(relative(&self.root.canonicalize()?, &path)?);
        ensure!(
            !path.components().any(|c| matches!(
                c.as_os_str().to_str(),
                Some("target" | "dist" | "deprecated" | ".git")
            )),
            "Generated or retired path {target:?}. Choose the source package."
        );
        let manifest = path
            .ancestors()
            .map(|dir| dir.join("Cargo.toml"))
            .find(|file| self.root.join(file).is_file());
        let name = self.manifests.iter().find(|(_, file)| Some(Path::new(file)) == manifest.as_deref())
            .map(|(name, _)| name.as_str())
            .with_context(|| format!(
                "No single Cargo package owns {target:?}. Query the affected packages explicitly with --for."
            ))?;
        Ok((name, path))
    }

    fn local_test(&self, name: &str) -> String {
        let manifest = &self.manifests[name];
        if !self.product.contains(name) {
            format!("cargo test --locked --manifest-path {manifest}")
        } else {
            let features = if name == "textflow-studio" {
                " --features capture"
            } else {
                ""
            };
            format!("cargo test --locked -p {name}{features}")
        }
    }

    fn inspect(&self, query: &str) -> Result<Impact> {
        let (name, path) = self.resolve(query)?;
        let consumers = Relations::trace(&self.consumers, name);
        let consumer_tests = consumers
            .direct
            .iter()
            .map(|p| self.local_test(p))
            .collect();
        Ok(Impact {
            target: path.to_str().context("Non-UTF8 target")?.replace('\\', "/"),
            package: name.to_owned(),
            manifest: self.manifests[name].clone(),
            dependencies: Relations::trace(&self.dependencies, name),
            consumers,
            guides: guides(&self.root, &path)?,
            local_test: self.local_test(name),
            consumer_tests,
        })
    }
}

#[derive(Debug, Serialize)]
struct Guide {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<String>,
}

fn guides(root: &Path, target: &Path) -> Result<Vec<Guide>> {
    let mut dir = target.to_path_buf();
    if root.join(target).is_file() {
        // Rust can keep foo.rs next to foo/AGENTS.md.
        let module = target.with_extension("");
        dir = if target.extension().is_some_and(|ext| ext == "rs") && root.join(&module).is_dir() {
            module
        } else {
            target
                .parent()
                .context("Expected a file inside the checkout")?
                .to_path_buf()
        };
    }
    let checkout = root.canonicalize()?;
    let mut result = Vec::new();
    for parent in dir.ancestors() {
        let file = parent.join("AGENTS.md");
        let absolute = root.join(&file);
        if absolute.is_file() {
            // A guide or a sibling module directory may be a symlink.
            let actual = absolute.canonicalize()?;
            ensure!(
                actual.starts_with(&checkout),
                "Guide outside this checkout: {}",
                absolute.display()
            );
            let content = fs::read_to_string(&actual)
                .with_context(|| format!("Reading {}", file.display()))?;
            let mut lines = content.lines();
            let review = lines.find(|s| s.trim() == GUIDE_SECTION).map(|_| {
                lines
                    .map(str::trim)
                    .skip_while(|s| s.is_empty())
                    .take_while(|s| !s.is_empty() && !s.starts_with('#'))
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            ensure!(
                review.as_ref().is_none_or(|s| !s.is_empty()),
                "Empty {GUIDE_SECTION} in {}",
                file.display()
            );
            result.push(Guide {
                path: relative(root, &absolute)?,
                review,
            });
        }
    }
    result.reverse();
    Ok(result)
}

#[derive(Debug, Serialize)]
struct Impact {
    target: String,
    package: String,
    manifest: String,
    dependencies: Relations,
    consumers: Relations,
    guides: Vec<Guide>,
    local_test: String,
    consumer_tests: Vec<String>,
}

#[derive(Serialize)]
struct Report {
    product_map_current: bool,
    targets: Vec<Impact>,
    contracts: &'static str,
    preflight: &'static str,
    before_editing: &'static str,
}

fn list(items: &BTreeSet<String>) -> String {
    if items.is_empty() {
        return "无".to_owned();
    }
    items
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("、")
}

impl Report {
    fn show(&self) {
        println!("本地 Cargo 声明，含条件、可选、构建和测试依赖。运行时约定请对照源码。");
        if !self.product_map_current {
            println!("注意，产品依赖图已过期或缺失。此处按本地清单查询，请先核对差异。");
        }
        for item in &self.targets {
            println!("\n{}  [{}]", item.package, item.target);
            println!("清单  {}", item.manifest);
            println!("直接依赖    {}", list(&item.dependencies.direct));
            println!("间接依赖    {}", list(&item.dependencies.indirect));
            println!("直接使用方  {}", list(&item.consumers.direct));
            println!("间接使用方  {}", list(&item.consumers.indirect));
            for guide in &item.guides {
                println!("阅读  {}", guide.path);
                if let Some(note) = &guide.review {
                    println!("  核对  {note}");
                }
            }
            println!("局部测试  {}", item.local_test);
            for check in &item.consumer_tests {
                println!("接口受影响时选测  {check}");
            }
        }
        println!(
            "\n{}\n步骤  {}\n契约  {}",
            self.before_editing, self.preflight, self.contracts
        );
    }
}

pub(super) fn run(data: Metadata, targets: &[String], current: bool, json: bool) -> Result<()> {
    let index = Index::load(data)?;
    let report = Report {
        product_map_current: current,
        targets: targets
            .iter()
            .map(|s| index.inspect(s))
            .collect::<Result<_>>()?,
        contracts: CONTRACTS,
        preflight: PREFLIGHT,
        before_editing: "修改前复核真实调用和运行时约定，在计划或交接中写明依赖与调用方、可改文件、共享接口负责人和测试命令。依赖关系不授予写入权。",
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        report.show();
    }
    Ok(())
}
