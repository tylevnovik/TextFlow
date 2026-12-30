//! Build a flat Wiki checkout from docs. Preflight all pages before changing any,
//! since this directory can also contain attachments and manually maintained pages.
mod markdown;
#[cfg(test)]
mod tests;

use crate::common::{digest, root};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;
use walkdir::WalkDir;

const DEFAULT_REPO: &str = "tylevnovik/TextFlow";
const INDEX: &str = "docs/README.md";
const SIDEBAR: &str = "_Sidebar.md";
type Pages = BTreeMap<String, String>;

#[derive(clap::Args)]
pub struct Args {
    /// Destination checkout. Defaults to out-wiki at the repository root.
    output: Option<PathBuf>,
    /// Previous source checkout for recognizing older unmarked Wiki pages.
    #[arg(long)]
    previous: Option<PathBuf>,
    /// Remove obsolete generated pages only if their content is unchanged.
    #[arg(long)]
    prune: bool,
}

pub fn run(args: Args) -> Result<()> {
    let repo = env::var("GITHUB_REPOSITORY")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.into());
    let root = root();
    let output = args.output.unwrap_or_else(|| root.join("out-wiki"));
    let info = sync(&root, &output, &repo, args.previous.as_deref(), args.prune)?;
    for warning in info.warnings {
        eprintln!("Missing local link: {warning}");
    }
    println!(
        "Wiki pages {}, updated {}, removed {}.",
        info.pages, info.written, info.removed
    );
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    let body = fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?;
    Ok(body.replace("\r\n", "\n").replace('\r', "\n"))
}

fn fold(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

fn sources(root: &Path) -> Result<Pages> {
    let mut pages = Pages::new();
    let mut names = BTreeSet::from([fold(SIDEBAR)]);
    let invalid = Regex::new(r#"[<>:"\\|?*\x00-\x1f]"#)?;
    for entry in WalkDir::new(root.join("docs")).follow_root_links(false) {
        let entry = entry?;
        let path = entry.path();
        ensure!(
            !entry.path_is_symlink(),
            "Linked docs entry: {}",
            path.display()
        );
        if !entry.file_type().is_file()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            continue;
        }
        let file = path
            .strip_prefix(root)?
            .to_str()
            .context("Invalid Markdown filename")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let name = if file == INDEX {
            "Home.md".to_string()
        } else {
            format!("{}.md", file[5..file.len() - 3].replace('/', "-"))
        };
        ensure!(
            !invalid.is_match(&name) && names.insert(fold(&name)),
            "Unsafe or conflicting wiki page: {name}"
        );
        pages.insert(file, name);
    }
    ensure!(pages.contains_key(INDEX), "Missing {INDEX}");
    Ok(pages)
}

fn render(
    root: &Path,
    repository: &str,
    warnings: &mut BTreeSet<String>,
    legacy: bool,
) -> Result<Pages> {
    let pages = sources(root)?;
    let mut result = Pages::new();
    for (file, name) in &pages {
        let body = read(&root.join(file))?;
        let value = if legacy {
            markdown::previous_body(&body, file, root, &pages)
        } else {
            markdown::rewrite(&body, file, root, &pages, repository, warnings)
        };
        result.insert(name.clone(), value);
    }
    let home = &result["Home.md"];
    let nav = if legacy {
        home.clone()
    } else {
        markdown::sidebar(home, &pages, &result)
    };
    result.insert(SIDEBAR.into(), nav);
    Ok(result)
}

fn mark(name: &str, body: &str) -> String {
    // Sidebar markers have always used Home's key, even for shortened navigation.
    let source = if name == SIDEBAR { "Home.md" } else { name };
    let hash = digest(format!("{source}\0{body}"));
    format!("{body}\n\n<!-- textflow-wiki:v1 {hash} -->\n")
}

fn generated(name: &str, text: &str) -> bool {
    text.rsplit_once("\n\n<!-- textflow-wiki:v1 ")
        .is_some_and(|(body, _)| mark(name, body) == text)
}

fn prepare_output(root: &Path, output: &Path) -> Result<PathBuf> {
    let output = std::path::absolute(output)?;
    let docs = root.join("docs");
    let check = |dir: &Path| {
        ensure!(
            !dir.starts_with(&docs)
                && !docs.starts_with(dir)
                && !dir.starts_with(root.join(".git")),
            "Wiki output overlaps source: {}",
            dir.display()
        );
        Ok(())
    };
    // Resolve existing ancestors before creating directories to catch indirect links.
    let ancestor = output
        .ancestors()
        .find(|p| p.exists())
        .context("No output parent")?;
    let suffix = output.strip_prefix(ancestor)?;
    ensure!(
        !suffix
            .components()
            .any(|c| c == std::path::Component::ParentDir),
        "Ambiguous output path"
    );
    check(&ancestor.canonicalize()?.join(suffix))?;
    fs::create_dir_all(&output)?;
    ensure!(!output.is_symlink(), "Linked wiki output");
    let output = output.canonicalize()?;
    check(&output)?;
    Ok(output)
}

#[cfg(windows)]
fn single_link(path: &Path) -> Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // std's Windows MetadataExt::number_of_links is still unstable.
    let file = fs::File::open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the owned file keeps the handle valid and info is writable for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(info.nNumberOfLinks == 1)
}

fn regular_page(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(meta.nlink() == 1)
    }
    #[cfg(windows)]
    single_link(path)
}

#[derive(Debug)]
struct Report {
    pages: usize,
    written: usize,
    removed: usize,
    warnings: BTreeSet<String>,
}

fn sync(
    root: &Path,
    output: &Path,
    repository: &str,
    previous: Option<&Path>,
    prune: bool,
) -> Result<Report> {
    ensure!(
        Regex::new(r"^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$")?.is_match(repository),
        "Expected owner/repository"
    );
    let root = root.canonicalize()?;
    let mut warnings = BTreeSet::new();
    let current = render(&root, repository, &mut warnings, false)?;
    let before = previous.unwrap_or(&root).canonicalize()?;
    let legacy = render(&before, repository, &mut warnings, true)?;
    let output = prepare_output(&root, output)?;
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(&output)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid output filename"))?;
        let key = fold(&name);
        if key.ends_with(".md") {
            ensure!(
                files.insert(key, name.clone()).is_none(),
                "Conflicting output pages: {name}"
            );
        }
    }

    let mut changes = Vec::new();
    let mut stale = Vec::new();
    for (name, body) in &current {
        let path = output.join(name);
        let content = mark(name, body);
        let old = files.get(&fold(name));
        if let Some(old) = old {
            ensure!(old == name, "Conflicting output page: {old}");
            ensure!(regular_page(&path)?, "Unsafe wiki file: {name}");
            let text = read(&path)?;
            if text == content {
                continue;
            }
            ensure!(
                generated(name, &text) || legacy.get(name) == Some(&text) || &text == body,
                "Refusing to overwrite an unrelated or edited wiki page: {name}"
            );
        }
        changes.push((path, content, old.is_some()));
    }
    if prune {
        for name in files.values() {
            let path = output.join(name);
            if current.contains_key(name) || !regular_page(&path)? {
                continue;
            }
            let text = read(&path)?;
            if generated(name, &text) || legacy.get(name) == Some(&text) {
                stale.push(path);
            }
        }
    }
    for (path, content, replace) in &changes {
        let mut tmp = tempfile::NamedTempFile::new_in(&output)?;
        tmp.write_all(content.as_bytes())?;
        if *replace {
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
    }
    for path in &stale {
        fs::remove_file(path)?;
    }
    Ok(Report {
        pages: current.len(),
        written: changes.len(),
        removed: stale.len(),
        warnings,
    })
}
