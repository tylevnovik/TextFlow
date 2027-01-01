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
    if matches!(model.id.as_str(), "kokoro-zh" | "kokoro-v1") {
        let mut required = vec![
            "kokoro.tfk",
            "voices.bin",
            "tokens.txt",
            "lexicon-zh.txt",
            "lexicon-us-en.tfe",
        ];
        let (source, archive, hash, changes) = if model.id == "kokoro-zh" {
            required.extend(["am_michael.bin", "am_fenrir.bin"]);
            (
                (
                    "hexgrad/Kokoro-82M-v1.1-zh",
                    "01e7505bd6a7a2ac4975463114c3a7650a9f7218",
                ),
                "kokoro-multi-lang-v1_1.tar.bz2",
                "6875844c082121da6e448dcb1e7f22f579042589e48611907a7d4913e88bed62",
                "Selected zf_028, zm_011, af_maple, af_sol and two English male voices from v1.0. Repacked US lexicon.",
            )
        } else {
            required.push("lexicon-gb-en.tfe");
            (
                (
                    "hexgrad/Kokoro-82M",
                    "f3ff3571791e39611d31c381e3a41a3af07b4987",
                ),
                "kokoro-multi-lang-v1_0.tar.bz2",
                "554078e536e7f426be00f3bda601307dbc26b3baa3607af962abe61fe167c25c",
                "Selected 28 English and 8 Mandarin voices. Repacked US and UK lexicons.",
            )
        };
        ensure!(
            origin == source
                && model.license == "Apache-2.0"
                && model.precision == "w8-fp32"
                && model.files.len() == required.len(),
            "Review Kokoro model origin and license"
        );
        lines.push(format!(
            "{}   Original model card license: {}",
            model.id, model.license
        ));
        lines.push(format!(
            "  https://huggingface.co/{}/tree/{}",
            origin.0, origin.1
        ));
        lines.push(format!("  https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/{archive} SHA-256 {hash}"));
        lines.push(format!(
            "  TextFlow W8 conversion. {changes} See model-licenses/MODEL-NOTICES.txt."
        ));
        for (file, expected) in model.files.iter().zip(required) {
            ensure!(file.name == expected, "Unexpected Kokoro asset");
            if matches!(expected, "am_michael.bin" | "am_fenrir.bin") {
                ensure!(
                    file.source()
                        == (
                            "onnx-community/Kokoro-82M-v1.0-ONNX",
                            "1939ad2a8e416c0acfeecc08a694d14ef25f2231"
                        )
                        && file.remote == format!("voices/{expected}"),
                    "Unreviewed Kokoro voice"
                );
                lines.push(format!(
                    "  https://huggingface.co/{}/resolve/{}/{}",
                    file.repository, file.revision, file.remote
                ));
            } else {
                ensure!(
                    file.source() == ("k2-fsa/sherpa-onnx", hash) && file.remote == archive,
                    "Unreviewed Kokoro input"
                );
            }
            lines.push(file.describe()?);
        }
        return Ok(());
    }
    let speech = model.id == "lvdou-tts";
    let (host, required) = if speech {
        ensure!(
            origin
                == (
                    "di404/lvdou-tts",
                    "385eb2d0e4ef8729466e5b89a149e0821aef1f89"
                )
                && model.license == "仅限非商业用途 · BZNSYP，见 MODEL_LICENSE.md"
                && model.precision == "fp32"
                && model.files.len() == 3
                && model.files.iter().all(|asset| asset.source() == origin),
            "Review the pinned speech model, pronunciation module and license"
        );
        lines.push("Non-commercial weights only. See model-licenses/LVDOU.txt for model terms, MIT source code and dictionary notices.".into());
        ("github.com", ["lvdou.lvd", "g2p.zg2u", "g2p.wasm"])
    } else {
        ensure!(
            matches!(model.license.as_str(), "mit" | "apache-2.0") && !model.precision.is_empty(),
            "Review original model license and precision for {}",
            model.id
        );
        (
            "huggingface.co",
            ["model.onnx", "tokenizer.json", "config.json"],
        )
    };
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
        lines.push(format!("  {prefix}https://{host}/{repo}/tree/{rev}"));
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
    for name in required {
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
        "The optional Windows x64 CPU runtime is installed separately from Microsoft NuGet.".into(),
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
        ensure!(
            repo == "Microsoft.ML.OnnxRuntime",
            "Review acceleration archive {repo} {rev}"
        );
        let required = [
            "ORT-LICENSE.txt",
            "ORT-ThirdPartyNotices.txt",
            "onnxruntime.dll",
            "onnxruntime_providers_shared.dll",
        ];
        ensure!(
            names.len() == required.len(),
            "Unexpected ORT CPU package files"
        );
        for name in required {
            ensure!(names.contains(name), "Missing {name} in {repo} {rev}");
        }
    }
    ensure!(
        sources.len() == 1 && pack.files.iter().all(|f| sources.contains(&f.source())),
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
        for name in ["ORT-LICENSE.txt", "ORT-ThirdPartyNotices.txt"] {
            let mut pack: Download = serde_json::from_str(original).unwrap();
            pack.files.retain(|p| p.name != name);
            assert!(render_acceleration(&pack, &mut vec![]).is_err());
        }
        let mut pack: Download = serde_json::from_str(original).unwrap();
        pack.files[0].revision = "latest".to_owned();
        assert!(render_acceleration(&pack, &mut vec![]).is_err());
    }
    #[test]
    fn speech_requires_separate_license_and_frozen_assets() {
        let mut models: Vec<Download> = serde_json::from_str(include_str!(
            "../../../crates/textflow-models/src/catalog.json"
        ))
        .unwrap();
        let model = models.iter_mut().find(|m| m.id == "lvdou-tts").unwrap();
        let license = std::mem::replace(&mut model.license, "mit".into());
        assert!(render_model(model, &mut vec![]).is_err());
        model.license = license;
        model.files[0].revision = "a".repeat(40);
        assert!(render_model(model, &mut vec![]).is_err());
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
