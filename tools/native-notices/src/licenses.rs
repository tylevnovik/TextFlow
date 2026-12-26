use crate::{LINE, cargo::Package};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

// These .crate archives omit the repository-level MIT license. Only reuse
// the checked template for known versions with the audited attribution.
fn mit_notice(label: &str) -> Option<(&'static str, &'static str)> {
    match label {
        "jieba-rs 0.12.1" | "jieba-macros 0.12.1" => Some((
            "https://github.com/messense/jieba-rs/blob/29fc82bf60d4787cdff292ce7f99c0e46726129f/LICENSE",
            "Copyright (c) 2018 - 2019 messense\nCopyright (c) 2019 Paul Meng",
        )),
        "taffy 0.16.1" => Some((
            "https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE",
            "Copyright (c) 2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors",
        )),
        "seahash 4.1.0" => Some((
            "https://docs.rs/crate/seahash/4.1.0/source/Cargo.toml",
            "Package authors listed in Cargo.toml: ticki and Tom Almeida",
        )),
        _ => None,
    }
}

fn normalize(text: &str) -> String {
    text.trim_start_matches('\u{feff}')
        .trim()
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn read(path: &Path) -> Result<String> {
    let text = normalize(
        &fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?,
    );
    ensure!(
        !text.is_empty() && !text.contains('\0'),
        "Invalid notice {}",
        path.display()
    );
    Ok(text)
}

fn checked(text: &str, expected: &str, license: &str) -> Result<()> {
    use std::fmt::Write;
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(text) {
        write!(hash, "{byte:02x}")?;
    }
    ensure!(
        hash == expected,
        "{license} license template changed, recheck upstream text"
    );
    Ok(())
}

fn package_files(package: &Package) -> Result<BTreeSet<PathBuf>> {
    let dir = package.dir()?;
    let mut files = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !["license", "licence", "copyright", "notice", "copying"]
            .iter()
            .any(|s| name.starts_with(s))
        {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            files.insert(path);
        } else if path.is_dir() {
            for sub in fs::read_dir(path)? {
                let file = sub?.path();
                if file.is_file() {
                    files.insert(file);
                }
            }
        }
    }
    if let Some(extra) = &package.license_file {
        files.insert(dir.join(extra));
    }
    let extra: &[&str] = match package.name.as_str() {
        "zhhz" => &["data/UPSTREAM"],
        "gpui-liquid-glass" => &["LICENSE", "NOTICE", "docs/LICENSE-LUCIDE"],
        "gpui_renderer_d3d11" => &["README.md", "LICENSE-APACHE"],
        _ => &[],
    };
    files.extend(extra.iter().map(|p| dir.join(p)));
    Ok(files)
}

fn glass_source(source: Option<&str>, is_renderer: bool, renderer: Option<&str>) -> Result<String> {
    const REPO: &str = "https://github.com/tylevnovik/gpui-liquid-glass";
    let (pin, revision) = source
        .and_then(|url| url.strip_prefix("git+"))
        .and_then(|url| url.split_once('#'))
        .context("Missing GPUI git source")?;
    ensure!(
        revision.len() == 40
            && revision.bytes().all(|b| b.is_ascii_hexdigit())
            && pin == format!("{REPO}?rev={revision}"),
        "GPUI must use an exact revision of {REPO}"
    );
    let url = format!("{REPO}/tree/{revision}");
    let renderer_url = format!("{url}/vendor/gpui_renderer_d3d11");
    if let Some(renderer) = renderer {
        ensure!(
            renderer == renderer_url,
            "GPUI and renderer revisions differ"
        );
    }
    Ok(if is_renderer { renderer_url } else { url })
}

fn source(package: &Package, renderer: Option<&str>) -> Result<String> {
    if matches!(
        package.name.as_str(),
        "gpui-liquid-glass" | "gpui_renderer_d3d11"
    ) {
        return glass_source(
            package.source.as_deref(),
            package.name == "gpui_renderer_d3d11",
            renderer,
        );
    }
    Ok(package.repository.clone().unwrap_or_else(|| {
        format!(
            "https://crates.io/crates/{}/{}",
            package.name, package.version
        )
    }))
}

pub struct Inventory {
    // Content, rather than a filename or host-dependent absolute path, is
    // the deduplication key. Every label using the text is preserved.
    notices: BTreeMap<String, BTreeSet<String>>,
    mit: String,
    apache: String,
    shared: BTreeMap<(String, String), PathBuf>,
    renderer: Option<String>,
}

impl Inventory {
    pub fn new(packages: &[Package]) -> Result<Self> {
        let template = |name: &str, file: &str| -> Result<String> {
            let dir = packages
                .iter()
                .find(|p| p.name == name)
                .with_context(|| format!("Missing {name} license source"))?
                .dir()?;
            read(&dir.join(file))
        };
        let mit = template("ureq", "LICENSE-MIT")?;
        let (_, tail) = mit
            .split_once("Permission is hereby granted")
            .context("Unexpected MIT template")?;
        checked(
            tail,
            "681b9ca823c63ec86ac27cb3557ca4e077a3696b7e9765ffe638b54742769d60",
            "MIT",
        )?;
        let apache = template("tokenizers", "LICENSE")?;
        checked(
            &apache,
            "283ea6cc2997a1a70da0049e09adf9317bb60ca1b51279b65196b83a69e1996b",
            "Apache-2.0",
        )?;
        let mut shared = BTreeMap::new();
        for p in packages {
            if p.license.as_deref() == Some("MIT")
                && let Some(repo) = &p.repository
            {
                let license = p.dir()?.join("LICENSE");
                if license.is_file() {
                    shared.insert((repo.clone(), p.version.clone()), license);
                }
            }
        }
        Ok(Self {
            notices: BTreeMap::new(),
            mit: format!("Permission is hereby granted{tail}"),
            apache,
            shared,
            renderer: packages
                .iter()
                .find(|p| p.name == "gpui_renderer_d3d11")
                .map(|p| source(p, None))
                .transpose()?,
        })
    }

    fn add(&mut self, label: &str, text: String) {
        self.notices.entry(text).or_default().insert(label.into());
    }
    pub fn add_mit(&mut self, label: &str, authors: &str) {
        self.add(label, format!("MIT License\n\n{authors}\n\n{}", self.mit))
    }
    pub fn add_apache(&mut self, label: &str) {
        self.add(label, self.apache.clone())
    }

    pub fn collect(&mut self, package: &Package) -> Result<String> {
        let label = package.label();
        let mut files = package_files(package)?;
        let mut url = source(package, self.renderer.as_deref())?;
        let mut spdx = package.license.as_deref().unwrap_or("See license file");
        if spdx == "MIT"
            && files.is_empty()
            && let Some(repo) = &package.repository
            && let Some(shared) = self.shared.get(&(repo.clone(), package.version.clone()))
        {
            files.insert(shared.clone());
        }
        let standard = files.iter().any(|p| {
            p.file_name().is_some_and(|name| {
                matches!(
                    name.to_string_lossy().to_ascii_lowercase().as_str(),
                    "license" | "license-apache" | "license-apache.txt"
                )
            })
        });
        if spdx.contains("Apache-2.0") && !standard {
            self.add_apache(&label);
        }
        if let Some((link, authors)) = mit_notice(&label) {
            ensure!(spdx == "MIT", "Unexpected license change for {label}");
            url = link.to_owned();
            self.add_mit(&label, authors);
        }
        if spdx.len() > 130 || spdx.contains('\n') {
            self.add(&label, normalize(spdx));
            spdx = "See license text";
        }
        for path in files {
            self.add(&label, read(&path)?);
        }
        ensure!(
            self.notices.values().any(|labels| labels.contains(&label)),
            "No license text for {label}. Review upstream before release."
        );
        Ok(format!("{label}   {spdx}   {url}"))
    }

    pub fn append(self, lines: &mut Vec<String>) {
        let mut groups = self
            .notices
            .into_iter()
            .map(|(text, labels)| {
                let mut labels: Vec<_> = labels.into_iter().collect();
                labels.sort_by_cached_key(|s| s.to_ascii_lowercase());
                (labels[0].to_ascii_lowercase(), text, labels.join(", "))
            })
            .collect::<Vec<_>>();
        groups.sort_unstable();
        for (_, text, labels) in groups {
            lines.extend([
                String::new(),
                "=".repeat(LINE.len()),
                labels,
                LINE.into(),
                text,
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_glass_git_pin_and_renderer_revision() {
        let base = "https://github.com/tylevnovik/gpui-liquid-glass";
        let revision = "0123456789abcdef0123456789abcdef01234567";
        let source = format!("git+{base}?rev={revision}#{revision}");
        let expected = format!("{base}/tree/{revision}");
        let renderer = format!("{expected}/vendor/gpui_renderer_d3d11");
        assert_eq!(glass_source(Some(&source), true, None).unwrap(), renderer);
        assert_eq!(
            glass_source(Some(&source), false, Some(&renderer)).unwrap(),
            expected
        );
        assert!(glass_source(Some(&source), false, Some("different revision")).is_err());
        assert!(glass_source(None, false, None).is_err());
        for invalid in [
            format!("git+{base}?branch=main#{revision}"),
            format!("git+{base}?rev=main#{revision}"),
            format!("git+{base}?rev=abcd#abcd"),
            source.replace("tylevnovik", "other"),
        ] {
            assert!(glass_source(Some(&invalid), false, None).is_err());
        }
    }
    #[test]
    fn normalized_notices_and_audited_versions() {
        assert_eq!(normalize("\u{feff}  a\r\nb\rc \r\n"), "a\nb\nc");
        assert!(mit_notice("jieba-rs 0.12.1").is_some());
        assert!(mit_notice("jieba-rs 0.13.0").is_none());
        assert!(checked("tampered", "invalid", "MIT").is_err());
    }
}
