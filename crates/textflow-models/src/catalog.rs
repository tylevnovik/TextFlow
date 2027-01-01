//! The catalog is part of the binary. Neither workspace files nor model packages can
//! supply URLs, file paths, labels or execution options.
use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Embedding,
    Sentiment,
    Ner,
    ZeroShot,
    Rerank,
    Speech,
    Acceleration,
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    /// Filename in the local model directory.
    pub name: String,
    /// Original repository-relative path, possibly under onnx/.
    pub remote: String,
    pub repository: String,
    pub revision: String,
    pub size: u64,
    pub sha256: String,
}

impl ModelFile {
    pub fn url(&self) -> String {
        if self.repository == "k2-fsa/sherpa-onnx" {
            return format!(
                "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/{}",
                self.remote
            );
        }
        if self.repository == "di404/lvdou-tts" {
            return format!(
                "https://raw.githubusercontent.com/{}/{}/{}",
                self.repository, self.revision, self.remote
            );
        }
        if self.repository.starts_with("Microsoft.") && !self.repository.contains('/') {
            let package = self.repository.to_ascii_lowercase();
            let version = &self.revision;
            return format!(
                "https://api.nuget.org/v3-flatcontainer/{package}/{version}/{package}.{version}.nupkg"
            );
        }
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repository, self.revision, self.remote
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub task: Task,
    /// Original model, even when an audited conversion lives in a separate repository.
    pub repository: String,
    pub revision: String,
    pub license: String,
    pub languages: String,
    pub description: String,
    pub architecture: String,
    pub format: String,
    pub precision: String,
    pub dimensions: usize,
    pub max_tokens: usize,
    pub pooling: String,
    pub query_prefix: String,
    pub document_prefix: String,
    pub inputs: Vec<String>,
    pub output: String,
    pub labels: Vec<String>,
    pub files: Vec<ModelFile>,
    /// Optional source archives. The files above still pin each extracted byte.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<ModelFile>,
}

impl Model {
    pub fn url(&self) -> String {
        if self.id == crate::SPEECH_ID {
            return format!(
                "https://github.com/{}/tree/{}",
                self.repository, self.revision
            );
        }
        if self.task == Task::Acceleration {
            return format!(
                "https://www.nuget.org/packages/{}/{}",
                self.repository, self.revision
            );
        }
        format!(
            "https://huggingface.co/{}/tree/{}",
            self.repository, self.revision
        )
    }

    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Some installation inputs are local derivatives of a source archive.
    /// Their provenance links must never be used as direct file downloads.
    pub fn offline_only(&self) -> bool {
        matches!(self.id.as_str(), crate::KOKORO_ID | crate::KOKORO_V1_ID)
    }

    /// Files required for staging, including a verified offline import.
    pub fn downloads(&self) -> &[ModelFile] {
        if self.archives.is_empty() {
            &self.files
        } else {
            &self.archives
        }
    }

    pub fn download_bytes(&self) -> u64 {
        self.downloads().iter().map(|f| f.size).sum()
    }

    /// Peak payload bytes during setup. An installed copy is retained until
    /// verification succeeds and is already accounted for by free disk space.
    pub fn staging_bytes(&self) -> u64 {
        let mut peak = self.download_bytes();
        let mut used = peak;
        for package in &self.archives {
            used += self
                .files
                .iter()
                .filter(|f| f.repository == package.repository)
                .map(|f| f.size)
                .sum::<u64>();
            peak = peak.max(used);
            used -= package.size;
        }
        peak
    }

    /// Exact inference contract, including the tokenizer and any converted weights.
    pub fn fingerprint(&self) -> String {
        let encoded = serde_json::to_vec(self).expect("model metadata is serializable");
        hex(&Sha256::digest(encoded))
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(value, "{byte:02x}").expect("writing to a string");
    }
    value
}

pub fn catalog() -> &'static [Model] {
    static CATALOG: LazyLock<Vec<Model>> = LazyLock::new(|| {
        let models: Vec<Model> =
            serde_json::from_str(include_str!("catalog.json")).expect("checked-in model catalog");
        #[cfg(all(windows, target_arch = "x86_64"))]
        let models = {
            let mut models = models;
            models.push(
                serde_json::from_str(include_str!("acceleration.json"))
                    .expect("checked-in acceleration catalog"),
            );
            models
        };
        models
    });
    &CATALOG
}

pub fn model(id: &str) -> Result<&'static Model> {
    if id == crate::acceleration::RETIRED_ID {
        anyhow::bail!(crate::acceleration::MIGRATION);
    }
    catalog()
        .iter()
        .find(|m| m.id == id)
        .ok_or_else(|| anyhow!("不支持的模型编号，请从模型中心选择。"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn safe(s: &str) -> bool {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }

    #[test]
    fn pins_and_paths_are_explicit_and_unique() {
        let mut ids = HashSet::new();
        let mut fingerprints = HashSet::new();
        for model in catalog() {
            assert!(safe(&model.id) && ids.insert(model.id.to_ascii_lowercase()));
            assert!(fingerprints.insert(model.fingerprint()));
            assert!(!model.license.is_empty());
            let mut names = HashSet::new();
            for f in model.files.iter().chain(&model.archives) {
                assert!(safe(&f.name) && names.insert(f.name.to_ascii_lowercase()));
                assert!(f.remote.split('/').all(safe));
                assert_eq!(f.sha256.len(), 64);
                assert!(f.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
                assert!((1..=1024 * 1024 * 1024).contains(&f.size));
                if model.id == crate::KOKORO_ID
                    && matches!(f.name.as_str(), "am_michael.bin" | "am_fenrir.bin")
                {
                    assert_eq!(f.repository, "onnx-community/Kokoro-82M-v1.0-ONNX");
                    assert_eq!(f.revision, "1939ad2a8e416c0acfeecc08a694d14ef25f2231");
                    assert_eq!(f.remote, format!("voices/{}", f.name));
                    assert_eq!(f.size, 510 * 256 * 4);
                    assert!(f.url().starts_with("https://huggingface.co/"));
                } else if model.id == crate::KOKORO_V1_ID {
                    assert_eq!(
                        f.revision,
                        "554078e536e7f426be00f3bda601307dbc26b3baa3607af962abe61fe167c25c"
                    );
                    assert!(
                        f.url()
                            .ends_with("/tts-models/kokoro-multi-lang-v1_0.tar.bz2")
                    );
                } else if model.id == crate::KOKORO_ID {
                    assert_eq!(f.revision.len(), 64);
                    assert!(
                        f.url()
                            .ends_with("/tts-models/kokoro-multi-lang-v1_1.tar.bz2")
                    );
                } else if model.task == Task::Acceleration {
                    assert!(
                        f.url()
                            .starts_with("https://api.nuget.org/v3-flatcontainer/")
                    );
                    assert!(
                        model
                            .archives
                            .iter()
                            .any(|p| p.repository == f.repository && p.revision == f.revision)
                    );
                } else {
                    assert_eq!(f.repository.split('/').count(), 2);
                    assert!(f.repository.split('/').all(safe));
                    assert_eq!(f.revision.len(), 40);
                    assert!(f.revision.bytes().all(|b| b.is_ascii_hexdigit()));
                    if model.task == Task::Speech {
                        assert!(
                            f.url()
                                .starts_with("https://raw.githubusercontent.com/di404/lvdou-tts/")
                        );
                        assert_eq!(f.revision, model.revision);
                    } else {
                        assert!(f.url().starts_with("https://huggingface.co/"));
                    }
                }
            }
            assert!(model.bytes() > 0 && model.download_bytes() > 0);
        }
    }

    #[test]
    fn model_contracts_include_tokenization_and_correct_labels() {
        for m in catalog().iter().filter(|m| m.task != Task::Acceleration) {
            assert!(m.archives.is_empty());
            if m.task == Task::Speech {
                if m.id == crate::KOKORO_V1_ID {
                    assert_eq!(m.labels.len(), 36);
                    assert_eq!(m.files.len(), 6);
                    assert_eq!(m.bytes(), 112_275_228);
                    continue;
                }
                if m.id == crate::KOKORO_ID {
                    assert_eq!(
                        m.labels,
                        [
                            "zf_028",
                            "zm_011",
                            "af_maple",
                            "af_sol",
                            "am_michael",
                            "am_fenrir"
                        ]
                    );
                    assert_eq!(m.files.len(), 7);
                    assert_eq!(m.bytes(), 91_905_601);
                    continue;
                }
                assert_eq!(m.id, crate::SPEECH_ID);
                assert_eq!(
                    m.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
                    ["lvdou.lvd", "g2p.zg2u", "g2p.wasm"]
                );
                assert_eq!(m.output, "pcm_s16le_24000");
                continue;
            }
            assert_eq!(m.format, "onnx");
            assert_eq!(
                m.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
                ["config.json", "tokenizer.json", "model.onnx"]
            );
            assert!(m.max_tokens > 0 && m.dimensions > 0);
            assert_eq!(&m.inputs[..2], ["input_ids", "attention_mask"]);
            if m.architecture == "bert" {
                assert_eq!(m.inputs[2], "token_type_ids");
            }
            if m.task == Task::Embedding {
                assert!(matches!(m.pooling.as_str(), "cls" | "mean"));
                assert_eq!(m.output, "last_hidden_state");
            } else {
                assert_eq!(m.output, "logits");
                assert_eq!(m.dimensions, m.labels.len().max(1));
            }
        }
        assert_eq!(
            model("minilm-xnli").unwrap().labels,
            ["entailment", "neutral", "contradiction"]
        );
        // Dynamic INT8 quantization made labels depend on other rows in a batch.
        let nli = model("minilm-xnli").unwrap();
        assert_eq!(
            (nli.precision.as_str(), nli.files[2].remote.as_str()),
            ("fp32", "onnx/model.onnx")
        );
        assert_eq!(
            model("chinese-sentiment-bert").unwrap().labels,
            ["negative", "positive"]
        );
        assert_eq!(
            model("chinese-ner").unwrap().labels,
            [
                "O", "B-PER", "I-PER", "B-ORG", "I-ORG", "B-LOC", "I-LOC", "B-MISC", "I-MISC"
            ]
        );
        assert_eq!(model("multilingual-e5-small").unwrap().pooling, "mean");
        let base = model("bge-small-zh-v1.5").unwrap();
        let compact = model("bge-small-zh-v1.5-int8").unwrap();
        assert_eq!(base.files[1], compact.files[1]);
        assert_ne!(base.files[2], compact.files[2]);
    }

    #[test]
    fn altered_inference_contract_gets_a_new_fingerprint() {
        let spec = model("bge-small-zh-v1.5").unwrap();
        let mut changed = spec.clone();
        changed.files[1].sha256 = "00".repeat(32);
        assert_ne!(spec.fingerprint(), changed.fingerprint());
        changed = spec.clone();
        changed.query_prefix.clear();
        assert_ne!(spec.fingerprint(), changed.fingerprint());
        changed = spec.clone();
        changed.pooling = "mean".into();
        assert_ne!(spec.fingerprint(), changed.fingerprint());
    }
}
