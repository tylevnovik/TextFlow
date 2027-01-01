//! Build the inventory from Cargo's exact release graph and local manifests.
//! This standalone tool never loads an installed model, DLL or project.
#![forbid(unsafe_code)]

mod cargo;
mod licenses;
mod resources;
#[path = "../../workspace.rs"]
mod workspace;

use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

const USAGE: &str = "textflow-native-notices --edition studio|compute --output <file> [--target <triple>] [--root <repository>]";
const WINDOWS: &str = "x86_64-pc-windows-msvc";
const LINE: &str = "----------------------------------------------------------------------------";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edition {
    Studio,
    Compute,
}

impl Edition {
    fn title(self) -> &'static str {
        match self {
            Self::Studio => "TextFlow Studio",
            Self::Compute => "TextFlow Compute",
        }
    }

    fn roots(self) -> &'static [&'static str] {
        match self {
            Self::Studio => &["textflow-compute", "textflow-infer", "textflow-studio"],
            Self::Compute => &["textflow-compute", "textflow-infer"],
        }
    }
}

#[derive(Debug)]
struct Options {
    edition: Edition,
    output: PathBuf,
    root: PathBuf,
    target: String,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let (mut edition, mut output, mut root, mut target) = (None, None, None, None);
        while let Some(flag) = args.next() {
            let value = args
                .next()
                .with_context(|| format!("Missing argument for {flag:?}"))?;
            ensure!(
                !value.is_empty() && !value.to_string_lossy().starts_with("--"),
                "Missing argument for {flag:?}"
            );
            match flag.to_str() {
                Some("--edition") if edition.is_none() => {
                    edition = Some(match value.to_str() {
                        Some("studio") => Edition::Studio,
                        Some("compute") => Edition::Compute,
                        _ => bail!("Unknown native edition {value:?}"),
                    })
                }
                Some("--output") if output.is_none() => output = Some(PathBuf::from(value)),
                Some("--root") if root.is_none() => root = Some(PathBuf::from(value)),
                Some("--target") if target.is_none() => {
                    let triple = value
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Invalid target"))?;
                    ensure!(
                        triple
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
                        "Invalid target"
                    );
                    target = Some(triple);
                }
                _ => bail!("Unexpected or repeated flag {flag:?}"),
            }
        }
        let project = match root {
            Some(root) => root,
            None => workspace::current_root()?,
        };
        Ok(Self {
            edition: edition.context("Missing --edition")?,
            output: output.context("Missing --output")?,
            root: project,
            target: target.unwrap_or_else(|| WINDOWS.to_owned()),
        })
    }
}

fn generate(root: &Path, edition: Edition, target: &str) -> Result<String> {
    let packages = cargo::release_packages(root, edition, target)?;
    let mut inventory = licenses::Inventory::new(&packages)?;
    let mut lines=vec![
        format!("{} — Third-party software",edition.title()),
        String::new(),
        "The application license applies to TextFlow code. Third-party components retain their own licenses.".into(),
        format!("Target {target}. Runtime dependency roots include {}.",edition.roots().join(", ")),
        "This inventory follows the locked Cargo graph. Identical license texts are printed once.".into(),
        "Both editions include RTen, Rust bindings for ONNX Runtime and a local model manager.".into(),
        "Model weights are bundled. Microsoft inference libraries are optional downloads.".into(),
        String::new()
    ];
    if edition == Edition::Studio {
        lines.extend([
            "Desktop rendering / 桌面渲染".into(),LINE.into(),
            "TextFlow Studio uses GPUI Liquid Glass with a modified GPUI Direct3D 11 renderer.".into(),
            "TextFlow modifies rounded rectangles, inner borders, masks and glass normals in the Windows shaders for continuous corners.".into(),
            "See the pinned revision, patch description, upstream license and Lucide/Feather icon notices below.".into(),
            "References in upstream notices to demo artwork or a Web view also cover other library targets.".into(),
            String::new()
        ]);
    }
    resources::inference_assets(root, &mut lines)?;
    lines.push("Rust".into());
    lines.push(LINE.into());
    for package in &packages {
        lines.push(inventory.collect(package)?);
    }
    lines.push(String::new());
    if edition == Edition::Studio {
        resources::dictionaries(root, &mut inventory, &mut lines)?;
    }
    inventory.append(&mut lines);
    Ok(lines.join("\n") + "\n")
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return Ok(());
    }
    let options = Options::parse(args).context(USAGE)?;
    let root = options
        .root
        .canonicalize()
        .context("Missing project root")?;
    let report = generate(&root, options.edition, &options.target)?;
    if let Some(parent) = options
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(&options.output, &report)
        .with_context(|| format!("Writing {}", options.output.display()))?;
    println!(
        "{} · {} bytes · {}",
        options.edition.title(),
        report.len(),
        options.output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
