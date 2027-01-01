//! Stage only reviewed inference inputs. Do not copy an entire user model
//! directory, installation receipts, accelerator libraries or arbitrary files.
use super::*;
use textflow_models::{BUNDLED_DIR, Model, ModelStore, Task, catalog};

const MANIFEST: &str = "bundled-models.json";
const LICENSE_DIR: &str = "model-licenses";
const NOTICES: [(&str, &[u8]); 4] = [
    (
        "MODEL-NOTICES.txt",
        include_bytes!("../licenses/MODEL-NOTICES.txt"),
    ),
    ("LVDOU.txt", include_bytes!("../licenses/LVDOU.txt")),
    ("MIT.txt", include_bytes!("../licenses/MIT.txt")),
    (
        "Apache-2.0.txt",
        include_bytes!("../licenses/Apache-2.0.txt"),
    ),
];

// A new entry must be reviewed for redistribution before it can ship.
const APPROVED: [&str; 11] = [
    textflow_models::KOKORO_V1_ID,
    textflow_models::KOKORO_ID,
    textflow_models::SPEECH_ID,
    "bge-small-zh-v1.5",
    "bge-small-zh-v1.5-int8",
    "multilingual-e5-small",
    "bge-m3",
    "chinese-sentiment-bert",
    "chinese-ner",
    "minilm-xnli",
    "mmarco-reranker",
];

fn approved() -> Result<Vec<&'static Model>> {
    let models = catalog()
        .iter()
        .filter(|m| m.task != Task::Acceleration)
        .collect::<Vec<_>>();
    ensure!(
        models.len() == APPROVED.len()
            && APPROVED.iter().all(|id| models.iter().any(|m| m.id == *id)),
        "Review the model catalog and notices before updating bundled models"
    );
    Ok(models)
}

pub(crate) fn check_entry(name: &Path, size: u64) -> Result<()> {
    ensure!(
        approved()?.iter().any(|m| {
            let base = Path::new(BUNDLED_DIR).join(&m.id);
            m.files
                .iter()
                .any(|f| name == base.join(&f.name) && size == f.size)
        }),
        "Unexpected model path or size: {}",
        name.display()
    );
    Ok(())
}

fn manifest_bytes() -> Result<Vec<u8>> {
    let models = approved()?
        .into_iter()
        .map(|m| {
            let files = m
                .files
                .iter()
                .map(|f| {
                    json!({
                        "path":format!("{BUNDLED_DIR}/{}/{}", m.id, f.name),
                        "url":f.url(), "bytes":f.size, "sha256":f.sha256
                    })
                })
                .collect::<Vec<_>>();
            json!({"id":m.id, "source":m.url(), "original_license":m.license,
            "model_sha256":m.fingerprint(), "files":files})
        })
        .collect::<Vec<_>>();
    let mut bytes = serde_json::to_vec_pretty(&json!({"schema":1,"models":models}))?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn stage(work: &Path, studio: &Path, compute: Option<&Path>) -> Result<()> {
    let source = env::var_os("TEXTFLOW_BUNDLE_SOURCE").map(PathBuf::from);
    if let Some(root) = &source {
        ensure!(
            root.is_absolute() && root.is_dir(),
            "TEXTFLOW_BUNDLE_SOURCE must be an absolute directory"
        );
    }
    let scratch = tempfile::tempdir_in(work)?;
    let store = ModelStore::user_only(scratch.path());
    let manifest = manifest_bytes()?;
    for app in std::iter::once(studio).chain(compute) {
        fs::write(app.join(MANIFEST), &manifest)?;
        fs::create_dir(app.join(LICENSE_DIR))?;
        for (name, bytes) in NOTICES {
            fs::write(app.join(LICENSE_DIR).join(name), bytes)?;
        }
    }
    for m in approved()? {
        let local = source.as_ref().map(|root| root.join(&m.id)).or_else(|| {
            m.offline_only().then(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../models")
                    .join(&m.id)
            })
        });
        println!(
            "{} {} ({} bytes)",
            if local.is_some() {
                "Verifying"
            } else {
                "Downloading and verifying"
            },
            m.id,
            m.bytes()
        );
        // install streams and hashes each catalogued byte. An explicitly
        // supplied offline source never falls back to a network download.
        let verified = store
            .install(&m.id, local.as_deref(), &mut |_| {}, &|| false)
            .with_context(|| {
                format!(
                    "Cannot bundle {}. Set TEXTFLOW_BUNDLE_SOURCE to the offline model collection.",
                    m.id
                )
            })?;
        let to = |app: &Path| app.join(BUNDLED_DIR).join(&m.id);
        let first = to(studio);
        let second = compute.map(to);
        fs::create_dir_all(&first)?;
        if let Some(dest) = &second {
            fs::create_dir_all(dest)?;
        }
        for file in &m.files {
            let path = first.join(&file.name);
            fs::rename(verified.join(&file.name), &path)?;
            if let Some(dest) = &second {
                fs::copy(&path, dest.join(&file.name))?;
            }
        }
    }
    Ok(())
}

fn check_directory(path: &Path, expected: &BTreeSet<PathBuf>) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && file_list(path)? == *expected,
        "Missing or unexpected files in {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn verify(dir: &Path) -> Result<()> {
    ensure!(
        fs::read(dir.join(MANIFEST))? == manifest_bytes()?,
        "Incorrect bundled model manifest"
    );
    let licenses = dir.join(LICENSE_DIR);
    check_directory(
        &licenses,
        &NOTICES
            .iter()
            .map(|(name, _)| PathBuf::from(name))
            .collect(),
    )?;
    for (name, bytes) in NOTICES {
        ensure!(
            fs::read(licenses.join(name))? == bytes,
            "Incorrect model license: {name}"
        );
    }
    let root = dir.join(BUNDLED_DIR);
    let models = approved()?;
    let expected = models
        .iter()
        .flat_map(|m| m.files.iter().map(|f| Path::new(&m.id).join(&f.name)))
        .collect();
    check_directory(&root, &expected)?;
    for m in models {
        for file in &m.files {
            let path = root.join(&m.id).join(&file.name);
            ensure!(
                path.metadata()?.len() == file.size && digest(&path)? == file.sha256,
                "Incorrect bundled file: {}/{}",
                m.id,
                file.name
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_models_only_and_no_local_paths() -> Result<()> {
        let manifest: Value = serde_json::from_slice(&manifest_bytes()?)?;
        let models = manifest["models"].as_array().unwrap();
        assert_eq!(models.len(), 11);
        let text = std::str::from_utf8(NOTICES[0].1)?;
        for model in models {
            let id = model["id"].as_str().unwrap();
            assert!(APPROVED.contains(&id) && text.contains(id));
            let files = model["files"].as_array().unwrap();
            assert_eq!(
                files.len(),
                if id == textflow_models::KOKORO_ID {
                    7
                } else if id == textflow_models::KOKORO_V1_ID {
                    6
                } else {
                    3
                }
            );
            for f in files {
                assert!(f["url"].as_str().unwrap().starts_with(
                    if textflow_models::model(id)?.offline_only()
                        && !f["path"].as_str().unwrap().contains("/am_")
                    {
                        "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/"
                    } else if id == textflow_models::SPEECH_ID {
                        "https://raw.githubusercontent.com/di404/lvdou-tts/"
                    } else {
                        "https://huggingface.co/"
                    }
                ));
                assert!(
                    f["path"]
                        .as_str()
                        .unwrap()
                        .starts_with(&format!("bundled-models/{id}/"))
                );
                assert_eq!(f["sha256"].as_str().unwrap().len(), 64);
            }
        }
        Ok(())
    }

    #[test]
    fn archive_allowance_requires_reviewed_file_and_exact_size() -> Result<()> {
        let spec = approved()?[0];
        let file = &spec.files[0];
        let path = Path::new(BUNDLED_DIR).join(&spec.id).join(&file.name);
        check_entry(&path, file.size)?;
        assert!(check_entry(&path, file.size + 1).is_err());
        assert!(check_entry(&path.with_file_name("private.csv"), file.size).is_err());
        Ok(())
    }

    #[test]
    fn extra_and_missing_files_are_rejected() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let expected = BTreeSet::from([PathBuf::from("model.onnx")]);
        assert!(check_directory(tmp.path(), &expected).is_err());
        fs::write(tmp.path().join("model.onnx"), "example")?;
        check_directory(tmp.path(), &expected)?;
        fs::write(tmp.path().join("textflow-model.json"), "receipt")?;
        assert!(check_directory(tmp.path(), &expected).is_err());
        Ok(())
    }
}
