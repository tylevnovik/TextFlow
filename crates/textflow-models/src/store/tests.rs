use super::*;
use std::cell::Cell;

struct Scratch {
    _temp: tempfile::TempDir,
    store: ModelStore,
    source: PathBuf,
    model: Model,
}

impl Scratch {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let store = ModelStore::new(temp.path().join("模型 库"));
        let source = temp.path().join("离线 源");
        fs::create_dir_all(source.join("onnx"))?;
        let mut spec = model("bge-small-zh-v1.5-int8")?.clone();
        for f in &mut spec.files {
            let data = format!(r#"{{"example":"{}"}}"#, f.name);
            fs::write(source.join(&f.remote), data.as_bytes())?;
            f.size = data.len() as u64;
            f.sha256 = crate::catalog::hex(&Sha256::digest(data.as_bytes()));
        }
        Ok(Self {
            _temp: temp,
            store,
            source,
            model: spec,
        })
    }
    fn install(&self) -> Result<PathBuf> {
        self.store
            .install_model(&self.model, Some(&self.source), &mut |_| {}, &|| false)
    }
    fn verify(&self) -> Result<PathBuf> {
        self.store.verify_model(&self.model, &mut |_| {}, &|| false)
    }
    fn status(&self) -> Result<Status> {
        Ok(self
            .store
            .sources()?
            .resolve(&self.model)
            .status(&self.model))
    }
    fn bundle(&mut self) -> Result<PathBuf> {
        let root = self._temp.path().join(BUNDLED_DIR);
        let dir = root.join(&self.model.id);
        fs::create_dir_all(&dir)?;
        for f in &self.model.files {
            fs::copy(self.source.join(&f.remote), dir.join(&f.name))?;
        }
        self.store.bundled = Some(root);
        Ok(dir)
    }
    fn clean(&self) -> Result<()> {
        if self.store.root.exists() {
            for file in fs::read_dir(self.store.root())? {
                assert!(
                    !file?
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".textflow-stage-")
                );
            }
        }
        Ok(())
    }
}

#[test]
fn publication_cancellation_keeps_installed_assets_and_verified_bytes() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let receipt = fs::read(path.join(RECEIPT))?;
    let err = s
        .store
        .stage(&s.model, Some(&s.source), &mut |_| {}, &|| false, &|| {
            bail!("cancel at publication")
        })
        .unwrap_err();
    assert!(err.to_string().contains("publication"));
    assert_eq!(fs::read(path.join(RECEIPT))?, receipt);
    let mut data = HashMap::new();
    s.store
        .read_model(&s.model, &mut |_| {}, &|| false, Some(&mut data), |_| true)?;
    for file in &s.model.files {
        assert_eq!(data[&file.name], fs::read(s.source.join(&file.remote))?);
    }
    s.clean()
}

#[test]
fn check_peak_bytes_before_downloading() -> Result<()> {
    let s = Scratch::new()?;
    assert!(s.store.free_bytes().is_some());
    assert!(!s.store.root().exists());
    for m in catalog() {
        assert!(m.staging_bytes() >= m.download_bytes());
        assert_eq!(
            m.staging_bytes() > m.download_bytes(),
            !m.archives.is_empty()
        );
        assert!(check_space(m, Some(m.staging_bytes() - 1)).is_err());
        check_space(m, Some(m.staging_bytes()))?;
        check_space(m, None)?;
    }
    Ok(())
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn acceleration_checks_archives_and_extracted_bytes_and_keeps_only_licensed_assets() -> Result<()> {
    use zip::{ZipWriter, write::SimpleFileOptions};
    let tmp = tempfile::tempdir()?;
    let store = ModelStore::new(tmp.path().join("model-store"));
    let source = tmp.path().join("packages");
    fs::create_dir(&source)?;
    let mut spec = model(crate::acceleration::ID)?.clone();
    assert_eq!(spec.archives.len(), 1);
    assert_eq!(spec.archives[0].repository, "Microsoft.ML.OnnxRuntime");
    assert!(
        model(crate::acceleration::RETIRED_ID)
            .unwrap_err()
            .to_string()
            .contains(crate::acceleration::ID)
    );
    for pkg in &mut spec.archives {
        let archive = source.join(&pkg.name);
        let mut writer = ZipWriter::new(File::create_new(&archive)?);
        let options = SimpleFileOptions::default();
        for f in spec
            .files
            .iter_mut()
            .filter(|f| f.repository == pkg.repository)
        {
            writer.start_file(&f.remote, options)?;
            writer.write_all(f.name.as_bytes())?;
            f.size = f.name.len() as u64;
            f.sha256 = crate::catalog::hex(&Sha256::digest(f.name.as_bytes()));
        }
        writer.start_file("unrequested.dll", options)?;
        writer.write_all(b"ignore me")?;
        writer.finish()?;
        let bytes = fs::read(archive)?;
        pkg.size = bytes.len() as u64;
        pkg.sha256 = crate::catalog::hex(&Sha256::digest(bytes));
    }
    let install = |m: &Model| store.install_model(m, Some(&source), &mut |_| {}, &|| false);
    let mut bad = spec.clone();
    bad.archives[0].sha256 = "00".repeat(32);
    assert!(format!("{:#}", install(&bad).unwrap_err()).contains("SHA-256"));
    let mut bad = spec.clone();
    bad.files[0].sha256 = "00".repeat(32);
    assert!(format!("{:#}", install(&bad).unwrap_err()).contains("SHA-256"));
    assert!(!store.path(&spec.id)?.exists());
    let dest = install(&spec)?;
    assert_eq!(fs::read_dir(&dest)?.count(), spec.files.len() + 1);
    for f in &spec.files {
        assert_eq!(fs::read(dest.join(&f.name))?, f.name.as_bytes());
    }
    // A self-consistent fixture must never be accepted as the real DLL pair.
    assert!(crate::acceleration::verified_runtime(&store).is_err());
    assert!(dest.join("ORT-LICENSE.txt").is_file());
    assert!(!dest.join("DirectML.dll").exists());
    assert!(!dest.join("unrequested.dll").exists());
    Ok(())
}

#[test]
fn inventory_is_read_only_and_unknown_ids_are_rejected() -> Result<()> {
    let s = Scratch::new()?;
    let list = s.store.inventory()?;
    assert_eq!(list.len(), catalog().len());
    assert!(
        list.iter()
            .all(|st| st.state == State::Missing && st.bytes == 0)
    );
    for id in [
        "",
        "..",
        "https://huggingface.co",
        "/model.onnx",
        "../bge-small-zh-v1.5",
        "C:\\foo",
    ] {
        assert!(s.store.path(id).is_err());
        assert!(s.store.remove(id).is_err());
        assert!(s.store.install(id, None, &mut |_| {}, &|| false).is_err());
    }
    assert!(s.store.verify(&s.model.id, &mut |_| {}, &|| false).is_err());
    assert!(!s.store.root.exists());
    Ok(())
}

#[test]
fn offline_original_tree_flat_files_and_canonical_exports_work() -> Result<()> {
    let s = Scratch::new()?;
    let selected = s.source.join(&s.model.files[2].remote);
    let mut events = Vec::new();
    let path =
        s.store
            .install_model(&s.model, Some(&selected), &mut |p| events.push(p), &|| {
                false
            })?;
    assert_eq!(s.verify()?, path);
    assert_eq!(s.status()?.state, State::Ready);
    assert_eq!(s.status()?.bytes, s.model.bytes());
    assert_eq!(events[0].done, 0);
    assert!(events.windows(2).all(|p| p[0].done <= p[1].done));
    assert_eq!(events.last().unwrap().done, s.model.bytes());
    assert!(events.iter().all(|e| e.total == s.model.bytes()));
    assert_eq!(fs::read(path.join("model.onnx"))?, fs::read(&selected)?);
    // One can also select config.json from a previously installed directory.
    let other = ModelStore::new(s.source.join("offline"));
    let roundtrip = other.install_model(
        &s.model,
        Some(&path.join("config.json")),
        &mut |_| {},
        &|| false,
    )?;
    let status = other.sources()?.resolve(&s.model).status(&s.model);
    assert_eq!(status.path, roundtrip);
    assert_eq!(status.state, State::Ready);
    // A browser may save the original basename next to config.json.
    fs::rename(&selected, s.source.join(selected.file_name().unwrap()))?;
    s.install()?;
    assert_eq!(s.verify()?, path);
    s.clean()
}

#[test]
fn bad_import_never_overwrites_a_working_model() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let old = fs::read(path.join(RECEIPT))?;
    let f = &s.model.files[2];
    fs::write(s.source.join(&f.remote), vec![0; f.size as usize])?;
    let error = s.install().unwrap_err();
    assert!(format!("{error:#}").contains("SHA-256"));
    assert_eq!(fs::read(path.join(RECEIPT))?, old);
    fs::write(s.source.join(&f.remote), [1, 2])?;
    assert!(s.install().is_err());
    assert_eq!(s.verify()?, path);
    s.clean()
}

#[test]
fn full_verification_rejects_same_size_tampering_and_repair_restores_it() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let weights = path.join("model.onnx");
    let modified = fs::metadata(&weights)?.modified()?;
    fs::write(&weights, vec![b'z'; s.model.files[2].size as usize])?;
    File::options()
        .write(true)
        .open(&weights)?
        .set_modified(modified)?;
    assert!(s.verify().unwrap_err().to_string().contains("SHA-256"));
    s.install()?;
    assert_eq!(s.verify()?, path);
    fs::remove_file(path.join("tokenizer.json"))?;
    assert_eq!(s.status()?.state, State::Corrupt);
    assert!(s.verify().is_err());
    s.install()?;
    assert_eq!(s.verify()?, path);
    s.clean()
}

#[test]
fn cancellation_and_concurrent_writers_do_not_publish_partial_assets() -> Result<()> {
    let s = Scratch::new()?;
    let lock = s.store.lock()?;
    assert!(s.install().is_err());
    drop(lock);
    let stop = Cell::new(false);
    let cancelled = s.store.install_model(
        &s.model,
        Some(&s.source),
        &mut |p| stop.set(p.done == p.total),
        &|| stop.get(),
    );
    assert!(format!("{:#}", cancelled.unwrap_err()).contains("取消"));
    assert!(!s.store.path(&s.model.id)?.exists());
    s.install()?;
    let v = s.store.verify_model(&s.model, &mut |_| {}, &|| true);
    assert!(v.unwrap_err().to_string().contains("取消"));
    s.clean()
}

#[test]
fn remove_only_touches_owned_assets() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let user = path.join("本人资料.txt");
    fs::write(&user, b"must survive")?;
    fs::create_dir(path.join("folder"))?;
    assert!(s.install().is_err());
    s.store.remove_model(&s.model)?;
    assert_eq!(fs::read(&user)?, b"must survive");
    assert!(path.join("folder").exists());
    assert!(!path.join("model.onnx").exists());
    // An unmarked folder is never assumed to belong to TextFlow.
    fs::write(path.join("model.onnx"), b"not ours")?;
    assert!(s.store.remove_model(&s.model).is_err());
    assert!(s.install().is_err());
    assert_eq!(fs::read(path.join("model.onnx"))?, b"not ours");
    Ok(())
}

#[test]
fn forged_receipt_and_wrong_type_block_removal() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let file = path.join("model.onnx");
    fs::remove_file(&file)?;
    fs::create_dir(&file)?;
    assert!(s.store.remove_model(&s.model).is_err());
    assert!(path.join("config.json").exists());
    fs::remove_dir(&file)?;
    fs::write(
        path.join(RECEIPT),
        r#"{"schema":1,"id":"other","fingerprint":"","modified":[]}"#,
    )?;
    assert!(s.store.remove_model(&s.model).is_err());
    assert!(s.install().is_err());
    assert!(path.join("config.json").exists());
    Ok(())
}

#[test]
fn reader_caps_untrusted_streams_and_polls_between_chunks() -> Result<()> {
    let s = Scratch::new()?;
    let file = &s.model.files[0];
    let mut infinite = std::io::repeat(0);
    let mut dest = Vec::new();
    let e = transfer(file, &mut infinite, &mut dest, &mut |_| {}, &|| false).unwrap_err();
    assert!(e.to_string().contains("大于"));
    assert!(dest.is_empty());
    let e = transfer(file, &mut std::io::empty(), &mut dest, &mut |_| {}, &|| {
        false
    })
    .unwrap_err();
    assert!(e.to_string().contains("不完整"));
    let mut large = file.clone();
    large.size = 64 * 1024 * 1024;
    let stop = Cell::new(false);
    let e = transfer(
        &large,
        &mut infinite,
        &mut dest,
        &mut |n| stop.set(n >= 1024 * 1024),
        &|| stop.get(),
    )
    .unwrap_err();
    assert!(e.to_string().contains("取消"));
    assert_eq!(dest.len(), 1024 * 1024);
    Ok(())
}

#[cfg(unix)]
#[test]
fn redirecting_a_directory_or_file_outside_the_store_is_refused() -> Result<()> {
    let s = Scratch::new()?;
    fs::create_dir_all(s.store.root())?;
    let path = s.store.path(&s.model.id)?;
    std::os::unix::fs::symlink(&s.source, &path)?;
    assert!(s.install().is_err());
    assert!(s.store.remove_model(&s.model).is_err());
    fs::remove_file(&path)?;
    s.install()?;
    fs::remove_file(path.join("config.json"))?;
    std::os::unix::fs::symlink(s.source.join("config.json"), path.join("config.json"))?;
    assert!(s.verify().is_err());
    assert!(s.install().is_err());
    assert!(s.store.remove_model(&s.model).is_err());
    assert!(s.source.join("config.json").is_file());
    Ok(())
}

#[test]
fn separate_loads_still_check_their_exact_file_bytes() -> Result<()> {
    let s = Scratch::new()?;
    let path = s.install()?;
    let load = |include: fn(&str) -> bool| -> Result<_> {
        let mut files = HashMap::new();
        s.store
            .read_model(&s.model, &mut |_| {}, &|| false, Some(&mut files), include)?;
        Ok(files)
    };
    let tokenizer = load(|name| name != "model.onnx")?;
    let model = load(|name| name == "model.onnx")?;
    assert_eq!(tokenizer.len() + model.len(), s.model.files.len());
    assert_eq!(model.len(), 1);
    for file in &s.model.files {
        let file_path = path.join(&file.name);
        let mut bytes = fs::read(&file_path)?;
        let selected = if file.name == "model.onnx" {
            &model
        } else {
            &tokenizer
        };
        assert_eq!(selected[&file.name], bytes);
        bytes[0] ^= 1;
        fs::write(&file_path, &bytes)?;
        let result = if file.name == "model.onnx" {
            load(|name| name == "model.onnx")
        } else {
            load(|name| name != "model.onnx")
        };
        assert!(result.unwrap_err().to_string().contains("SHA-256"));
        fs::write(&file_path, &selected[&file.name])?;
    }
    Ok(())
}

#[test]
fn bundle_needs_no_receipt_or_writable_workspace_but_always_checks_loaded_bytes() -> Result<()> {
    let mut s = Scratch::new()?;
    let dir = s.bundle()?;
    let weights = dir.join("model.onnx");
    assert_eq!(s.store.path(&s.model.id)?, dir);
    assert_eq!(s.verify()?, dir);
    let status = s.status()?;
    assert!(status.bundled);
    assert_eq!(status.state, State::Ready);
    assert_eq!(status.bytes, s.model.bytes());
    assert!(
        s.store
            .remove(&s.model.id)
            .unwrap_err()
            .to_string()
            .contains("只读")
    );
    assert!(!s.store.root().exists());
    assert!(!dir.join(RECEIPT).exists());
    let load = || -> Result<_> {
        let mut files = HashMap::new();
        s.store
            .read_model(&s.model, &mut |_| {}, &|| false, Some(&mut files), |name| {
                name == "model.onnx"
            })?;
        Ok(files)
    };
    let mut bytes = fs::read(&weights)?;
    assert_eq!(load()?["model.onnx"], bytes);
    bytes[0] ^= 1;
    fs::write(&weights, &bytes)?;
    assert_eq!(s.status()?.state, State::Ready);
    assert!(s.verify().unwrap_err().to_string().contains("SHA-256"));
    assert!(load().unwrap_err().to_string().contains("SHA-256"));
    fs::remove_file(&weights)?;
    fs::create_dir(&weights)?;
    assert_eq!(s.status()?.state, State::Corrupt);
    assert!(load().is_err());
    assert!(!s.store.root().exists());
    Ok(())
}

#[test]
fn user_copy_takes_precedence_even_when_damaged_until_removed() -> Result<()> {
    let mut s = Scratch::new()?;
    let bundle = s.bundle()?;
    let local = s.install()?;
    assert_eq!(s.verify()?, local);
    assert_eq!(s.store.path(&s.model.id)?, local);
    assert!(!s.status()?.bundled);
    fs::remove_file(local.join("tokenizer.json"))?;
    assert_eq!(s.status()?.state, State::Corrupt);
    assert!(s.verify().is_err());
    s.store.remove_model(&s.model)?;
    assert_eq!(s.verify()?, bundle);
    assert!(s.status()?.bundled);
    fs::create_dir(&local)?;
    assert!(!s.status()?.bundled);
    assert!(s.verify().is_err());
    assert!(s.store.remove_model(&s.model).is_err());
    Ok(())
}

#[test]
fn selecting_the_bundle_cannot_turn_it_into_a_writable_store() -> Result<()> {
    let mut s = Scratch::new()?;
    let dir = s.bundle()?;
    let root = dir.parent().unwrap();
    let nested = dir.join("other");
    let alias = root.with_file_name(BUNDLED_DIR.to_ascii_uppercase());
    if alias.is_dir() {
        s.store.root = alias;
        assert!(s.store.check_user_location().is_err());
        assert_eq!(s.verify()?, dir);
    }
    for selection in [root, dir.as_path(), nested.as_path(), &root.canonicalize()?] {
        s.store.root = selection.to_path_buf();
        assert!(s.install().is_err());
        assert!(s.store.remove_model(&s.model).is_err());
        assert!(!selection.join(".textflow-models.lock").exists());
        assert_eq!(s.verify()?, dir);
    }
    assert!(!nested.exists());
    // Even a matching folder in the bundle never supplies executable code.
    let mut fake = s.model.clone();
    fake.task = crate::Task::Acceleration;
    assert!(s.store.installed(&fake).is_err());
    assert_eq!(
        s.store.sources()?.resolve(&fake).status(&fake).state,
        State::Missing
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn bundle_rejects_links_at_every_level() -> Result<()> {
    use std::os::unix::fs::symlink;
    let mut s = Scratch::new()?;
    let dir = s.bundle()?;
    let root = dir.parent().unwrap();
    let file = dir.join("config.json");
    fs::remove_file(&file)?;
    symlink(s.source.join("config.json"), &file)?;
    assert_eq!(s.status()?.state, State::Corrupt);
    assert!(s.verify().is_err());
    fs::rename(&dir, root.join("backup"))?;
    symlink(&s.source, &dir)?;
    assert_eq!(s.status()?.state, State::Corrupt);
    assert!(s.verify().is_err());
    let alias = s.source.join("alias");
    symlink(root, &alias)?;
    s.store.root = alias.join("subdirectory");
    assert!(s.install().is_err());
    s.store.bundled = Some(alias);
    assert!(s.verify().is_err());
    Ok(())
}

#[test]
fn verified_read() -> Result<()> {
    let src = tempfile::tempdir()?;
    let path = src.path().join("weights");
    let data = vec![42; BUFFER_SIZE * 9 + 11];
    let mut spec = model("bge-small-zh-v1.5-int8")?.files[0].clone();
    spec.size = data.len() as u64;
    spec.sha256 = crate::catalog::hex(&Sha256::digest(&data));
    fs::write(&path, &data)?;
    let mut events = vec![];
    let loaded = verified_bytes(
        &spec,
        &mut File::open(&path)?,
        &mut |v| events.push(v),
        &|| false,
    )?;
    assert_eq!(data, loaded);
    assert_eq!(events, [1 << 20, spec.size]);
    assert!(verified_bytes(&spec, &mut File::open(&path)?, &mut |_| {}, &|| true).is_err());
    for n in [data.len() - 1, data.len(), data.len() + 1] {
        fs::write(&path, vec![if n == data.len() { 43 } else { 42 }; n])?;
        assert!(verified_bytes(&spec, &mut File::open(&path)?, &mut |_| {}, &|| false).is_err());
    }
    Ok(())
}
