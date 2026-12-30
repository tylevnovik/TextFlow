//! Developer tooling only. The desktop and compute executables do not link this crate.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
};

mod bundles;
mod package;
mod resources;
mod verify;
#[path = "../../workspace.rs"]
mod workspace;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> Result<()> {
    let workspace = workspace::current_root()?;
    let root = workspace.as_path();
    let out = root.join("dist/native");
    ensure!(
        read_json(&root.join("textflow.config.json"))?["product"]["version"] == VERSION,
        "Product version is out of sync"
    );
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.first().and_then(|v| v.to_str()) {
        Some("resources") if args.len() == 1 => {
            let files = resources::validate(&root.join("resources"))?;
            println!(
                "Verified {} files, including four practice CSVs, three teaching projects and the native node catalog.",
                files.len()
            );
        }
        Some("package") if args.len() >= 4 => {
            let options = package::Options::parse(&args[4..])?;
            package::publish(
                root,
                options.output_dir.as_deref().unwrap_or(&out),
                Path::new(&args[1]),
                Path::new(&args[2]),
                Path::new(&args[3]),
                &options,
            )?;
        }
        Some("verify") if args.len() <= 3 => {
            let dir = args.get(1).map(Path::new).unwrap_or(&out);
            let report = verify::run(root, dir)?;
            let encoded = serde_json::to_string_pretty(&report)? + "\n";
            if let Some(file) = args.get(2) {
                fs::write(file, &encoded)?;
            }
            println!("{encoded}");
        }
        _ => bail!(
            "Usage: textflow-dist resources | package STAGE BINARIES PLUGIN [--output-dir DIRECTORY] [--installer MAKENSIS] [--standalone-compute] | verify [DIRECTORY [REPORT.json]]"
        ),
    }
    Ok(())
}

fn read_json(file: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(file).with_context(|| format!("Read {}", file.display()))?)
        .with_context(|| format!("Invalid JSON in {}", file.display()))
}

fn hex(hash: Sha256) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

fn digest(path: &Path) -> Result<String> {
    let mut data = fs::File::open(path).with_context(|| format!("Hash {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buf = [0_u8; 65536];
    loop {
        let n = data.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(hash))
}

fn file_list(root: &Path) -> Result<BTreeSet<PathBuf>> {
    fn visit(dir: &Path, files: &mut BTreeSet<PathBuf>, rel: &Path) -> Result<()> {
        let parent = dir.canonicalize()?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            ensure!(
                !kind.is_symlink() && path.canonicalize()?.parent() == Some(&parent),
                "Unsafe link {}",
                path.display()
            );
            let name = rel.join(entry.file_name());
            if kind.is_dir() {
                visit(&path, files, &name)?;
            } else {
                ensure!(kind.is_file(), "Unsupported entry {}", path.display());
                files.insert(name);
            }
        }
        Ok(())
    }
    let mut files = BTreeSet::new();
    visit(root, &mut files, Path::new(""))?;
    Ok(files)
}

fn to_utf8(p: &Path) -> Result<&str> {
    p.to_str().context("A distribution filename is not UTF-8")
}

const PORTABLE: &str = concat!(
    "TextFlow-Studio-",
    env!("CARGO_PKG_VERSION"),
    "-windows-x64-portable.zip"
);
const SETUP: &str = concat!(
    "TextFlow-Studio-",
    env!("CARGO_PKG_VERSION"),
    "-windows-x64-setup.exe"
);
const COMPUTE: &str = concat!(
    "TextFlow-Compute-",
    env!("CARGO_PKG_VERSION"),
    "-windows-x64.zip"
);
const ARTIFACTS: [&str; 3] = [PORTABLE, SETUP, COMPUTE];

fn hashes(dir: &Path, names: &[&str]) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    for &name in names {
        let path = dir.join(name);
        let stat = path.symlink_metadata()?;
        ensure!(
            stat.is_file() && stat.len() > 0,
            "Invalid release file: {name}"
        );
        files.insert(name.to_owned(), digest(&path)?);
    }
    Ok(files)
}

fn manifest(sums: &BTreeMap<String, String>) -> String {
    sums.iter()
        .map(|(name, hash)| format!("{hash}  {name}\n"))
        .collect()
}

fn refuse_extras(dir: &Path) -> Result<()> {
    for child in fs::read_dir(dir)? {
        let child = child?;
        if child.file_type()?.is_dir() {
            continue;
        }
        let name = child.file_name();
        let name = name.to_string_lossy();
        if name.to_ascii_lowercase().ends_with(".zip")
            || name.to_ascii_lowercase().ends_with(".exe")
        {
            ensure!(
                ARTIFACTS.contains(&name.as_ref()),
                "Unexpected release artifact {name}. Move older builds out of {} first.",
                dir.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_build_output_follows_the_current_checkout() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(tmp.path().join("textflow.config.json"), b"{}")?;
        for name in ["first", "second"] {
            let root = tmp.path().join(name);
            let folder = root.join("tools/native-dist");
            fs::create_dir_all(&folder)?;
            fs::write(root.join("Cargo.toml"), b"")?;
            fs::write(root.join("textflow.config.json"), b"{}")?;
            assert!(workspace::root_from(&folder).is_none());
            fs::write(folder.join("Cargo.toml"), b"")?;
            assert_eq!(workspace::root_from(&folder), Some(root.as_path()));
            assert_eq!(workspace::root_from(&root), Some(root.as_path()));
            let nested = root.join("partial");
            fs::create_dir(&nested)?;
            fs::write(nested.join("textflow.config.json"), b"{}")?;
            assert!(workspace::root_from(&nested).is_none());
        }
        assert!(workspace::root_from(tmp.path()).is_none());
        Ok(())
    }

    #[test]
    fn rejects_previous_or_unlisted_packages() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for name in ARTIFACTS {
            fs::write(tmp.path().join(name), b"test")?;
        }
        refuse_extras(tmp.path())?;
        let list = manifest(&hashes(tmp.path(), &ARTIFACTS)?);
        assert_eq!(list.lines().count(), 3);
        fs::write(tmp.path().join("obsolete.ZIP"), b"old")?;
        assert!(refuse_extras(tmp.path()).is_err());
        Ok(())
    }
}
