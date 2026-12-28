//! Product resources are read only from versioned manifests. Building notices
//! requires no model installation, cloud API or user's data directory.
use crate::{LINE, licenses::Inventory};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use std::{collections::BTreeSet, fs, path::Path};

fn manifest<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("Parsing {}", path.display()))
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    remote: String,
    repository: String,
    revision: String,
    size: u64,
    sha256: String,
}
impl Asset {
    fn source(&self) -> (&str, &str) {
        (&self.repository, &self.revision)
    }
    fn describe(&self) -> Result<String> {
        ensure!(
            self.size > 0
                && !self.name.is_empty()
                && !self.remote.is_empty()
                && hex(&self.sha256, 64),
            "Invalid file metadata for {}",
            self.name
        );
        Ok(format!(
            "  {} ({} bytes) SHA-256 {} from {}/{}",
            self.name, self.size, self.sha256, self.repository, self.remote
        ))
    }
}

#[derive(Deserialize)]
struct Download {
    id: String,
    license: String,
    precision: String,
    repository: String,
    revision: String,
    files: Vec<Asset>,
    #[serde(default)]
    archives: Vec<Asset>,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn render_model(model: &Download, lines: &mut Vec<String>) -> Result<()> {
    let origin = (model.repository.as_str(), model.revision.as_str());
    ensure!(
        matches!(model.license.as_str(), "mit" | "apache-2.0") && !model.precision.is_empty(),
        "Review original model license and precision for {}",
        model.id
    );
    lines.push(format!(
        "{}   Original model card license: {}",
        model.id, model.license
    ));
    let mut sources: BTreeSet<_> = model.files.iter().map(Asset::source).collect();
    sources.remove(&origin);
    for (repo, rev) in std::iter::once(origin).chain(sources) {
        ensure!(
            repo.contains('/') && hex(rev, 40),
            "Unpinned model source for {}",
            model.id
        );
        let prefix = if (repo, rev) == origin {
            ""
        } else {
            "Conversion: "
        };
        lines.push(format!(
            "  {prefix}https://huggingface.co/{repo}/tree/{rev}"
        ));
    }
    lines.push(format!("  Precision {}", model.precision));
    let mut names = BTreeSet::new();
    for asset in &model.files {
        ensure!(
            names.insert(asset.name.as_str()),
            "Duplicate asset for {}",
            model.id
        );
        lines.push(asset.describe()?);
    }
    for name in ["model.onnx", "tokenizer.json", "config.json"] {
        ensure!(names.contains(name), "Missing {name} for {}", model.id);
    }
    Ok(())
}

fn render_acceleration(pack: &Download, lines: &mut Vec<String>) -> Result<()> {
    ensure!(
        !pack.license.is_empty() && !pack.archives.is_empty(),
        "Missing acceleration metadata"
    );
    lines.extend([
        String::new(),
        format!("{}   {}", pack.id, pack.license),
        "The optional Windows acceleration package carries separate Microsoft terms. Read the"
            .into(),
        "DirectML software license, including the data collection section in 2(a), before use."
            .into(),
        "The following files accompany the libraries in the installed acceleration directory."
            .into(),
    ]);
    let mut sources = BTreeSet::new();
    for archive in &pack.archives {
        let (repo, rev) = archive.source();
        ensure!(
            !rev.is_empty() && sources.insert((repo, rev)),
            "Invalid acceleration archive {repo} {rev}"
        );
        lines.push(format!("  https://www.nuget.org/packages/{repo}/{rev}"));
        lines.push(archive.describe()?);
        let mut names = BTreeSet::new();
        for asset in pack.files.iter().filter(|a| a.source() == (repo, rev)) {
            ensure!(
                names.insert(asset.name.as_str()),
                "Duplicate file in {repo}"
            );
            lines.push(asset.describe()?);
        }
        let required: &[&str] = match repo {
            "Microsoft.ML.OnnxRuntime.DirectML" => &[
                "ORT-LICENSE.txt",
                "ORT-ThirdPartyNotices.txt",
                "onnxruntime.dll",
            ],
            "Microsoft.AI.DirectML" => &[
                "DirectML-LICENSE.txt",
                "DirectML-LICENSE-CODE.txt",
                "DirectML-ThirdPartyNotices.txt",
                "DirectML.dll",
            ],
            _ => bail!("Review acceleration archive {repo} {rev}"),
        };
        for &name in required {
            ensure!(names.contains(name), "Missing {name} in {repo} {rev}");
        }
    }
    ensure!(
        sources.len() == 2 && pack.files.iter().all(|f| sources.contains(&f.source())),
        "Unmatched acceleration files"
    );
    lines.push(String::new());
    Ok(())
}

pub fn inference_assets(root: &Path, lines: &mut Vec<String>) -> Result<()> {
    let dir = root.join("crates/textflow-models/src");
    let catalog: Vec<Download> = manifest(&dir.join("catalog.json"))?;
    let pack: Download = manifest(&dir.join("acceleration.json"))?;
    lines.extend([
        "Bundled models and optional acceleration / 内置模型与可选加速库".into(),LINE.into(),
        "随包模型的来源及许可见 bundled-models.json 和 model-licenses/。Microsoft 加速库按需安装。".into(),
        "See bundled-models.json and model-licenses/ for model sources and notices.".into(),
        "Microsoft inference DLLs are optional and distributed separately.".into(),
        "License identifiers below describe the original model cards. For conversion provenance and".into(),
        "terms see the linked repositories at the exact revisions used by the catalog.".into(),
        String::new()
    ]);
    let mut ids = BTreeSet::new();
    ensure!(!catalog.is_empty(), "Empty model catalog");
    for model in &catalog {
        ensure!(
            !model.id.is_empty() && ids.insert(&model.id),
            "Invalid model ID {}",
            model.id
        );
        render_model(model, lines)?;
    }
    render_acceleration(&pack, lines)
}

#[derive(Deserialize)]
struct Dictionaries {
    files: Vec<Dictionary>,
}
#[derive(Deserialize)]
struct Dictionary {
    relative_path: String,
    source_url: String,
    size_bytes: u64,
}

fn dictionary_repo(url: &str) -> Result<&str> {
    let (name, path) = url
        .strip_prefix("https://raw.githubusercontent.com/")
        .and_then(|s| s.split_once("/master/"))
        .context("Unknown dictionary source")?;
    ensure!(!path.is_empty(), "Missing dictionary path");
    Ok(name)
}

pub fn dictionaries(root: &Path, inventory: &mut Inventory, lines: &mut Vec<String>) -> Result<()> {
    let data: Dictionaries = manifest(&root.join("resources/dictionaries/manifest.json"))?;
    ensure!(!data.files.is_empty(), "Missing dictionary sources");
    lines.extend(["Dictionary source files".into(), LINE.into()]);
    let mut repos = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for file in &data.files {
        ensure!(
            file.size_bytes > 0
                && !file.relative_path.is_empty()
                && paths.insert(&file.relative_path),
            "Invalid dictionary entry {}",
            file.relative_path
        );
        repos.insert(dictionary_repo(&file.source_url)?);
        lines.push(format!("{}   {}", file.relative_path, file.source_url));
    }
    lines.extend([
        String::new(),
        "Dictionary licenses (upstream LICENSE blob IDs)".into(),
        LINE.into(),
    ]);
    for repo in repos {
        let (blob, authors) = match repo {
            "stopwords-iso/stopwords-en" | "stopwords-iso/stopwords-zh" => (
                "866a3b472efcbcceec95baf84dc2447b92d2ca82",
                Some("Copyright (c) 2016 Gene Diaz"),
            ),
            "thunlp/THUOCL" => (
                "968c114bb4e6b605b2e984833d89a3895d1ed2b7",
                Some("Copyright (c) 2018 THUNLP"),
            ),
            "client9/misspell" => (
                "423e1f9e0f9b5944e36e1f19a389dc96be616b9c",
                Some("Copyright (c) 2015-2017 Nick Galbreath"),
            ),
            "BYVoid/OpenCC" => ("9f7a310eb2b143dfc4b73551ea60ca17eb2b981f", None),
            _ => bail!("Review dictionary license for {repo}"),
        };
        let label = format!("Dictionary {repo}");
        let license = if let Some(text) = authors {
            inventory.add_mit(&label, text);
            "MIT"
        } else {
            inventory.add_apache(&label);
            "Apache-2.0"
        };
        lines.push(format!("{repo}   {license}   LICENSE blob {blob}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_missing_or_wrong_revision_notices() {
        let original = include_str!("../../../crates/textflow-models/src/acceleration.json");
        for name in ["DirectML-LICENSE-CODE.txt", "ORT-ThirdPartyNotices.txt"] {
            let mut pack: Download = serde_json::from_str(original).unwrap();
            pack.files.retain(|p| p.name != name);
            assert!(render_acceleration(&pack, &mut vec![]).is_err());
        }
        let mut pack: Download = serde_json::from_str(original).unwrap();
        pack.files[0].revision = "latest".to_owned();
        assert!(render_acceleration(&pack, &mut vec![]).is_err());
    }
    #[test]
    fn rejects_unpinned_model_sources() {
        let original = include_str!("../../../crates/textflow-models/src/catalog.json");
        let mut models: Vec<Download> = serde_json::from_str(original).unwrap();
        let model = &mut models[0];
        model.files[0].revision = "main".to_owned();
        assert!(render_model(model, &mut vec![]).is_err());
    }
}
