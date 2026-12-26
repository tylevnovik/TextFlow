use super::*;
use object::{Architecture, Object, read::pe::PeFile64};
use regex::Regex;
use std::io::{BufWriter, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn check_binary(path: &Path) -> Result<()> {
    let bytes = fs::read(path)?;
    let pe = PeFile64::parse(&*bytes).map_err(|e| anyhow::anyhow!("Invalid PE image: {e}"))?;
    ensure!(
        pe.architecture() == Architecture::X86_64,
        "Expected a Windows x64 executable"
    );
    for symbol in pe.imports().map_err(|e| anyhow::anyhow!("{e}"))? {
        let entry = symbol.map_err(|e| anyhow::anyhow!("{e}"))?;
        let dll = std::str::from_utf8(entry.library())?.to_ascii_lowercase();
        ensure!(
            ![
                "python",
                "vcruntime",
                "msvcp",
                "webview",
                "node.",
                "onnxruntime",
                "directml"
            ]
            .iter()
            .any(|prefix| dll.starts_with(prefix)),
            "{} requires {dll}",
            path.display()
        );
    }
    Ok(())
}

fn archive(source: &Path, path: &Path) -> Result<()> {
    let mut zip = ZipWriter::new(BufWriter::new(fs::File::create_new(path)?));
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(zip::DateTime::default());
    for name in file_list(source)? {
        zip.start_file(to_utf8(&name)?.replace('\\', "/"), options)?;
        io::copy(&mut fs::File::open(source.join(name))?, &mut zip)?;
    }
    zip.finish()?.flush()?;
    let check = tempfile::tempdir()?;
    let dest = check.path().join("contents");
    unpack(path, &dest)?;
    ensure!(
        file_list(&dest)? == file_list(source)?,
        "Incomplete ZIP contents"
    );
    for name in file_list(&dest)? {
        ensure!(
            digest(&source.join(&name))? == digest(&dest.join(&name))?,
            "ZIP round-trip failed for {}",
            name.display()
        );
    }
    Ok(())
}

pub(super) fn unpack(path: &Path, destination: &Path) -> Result<()> {
    let mut archive = ZipArchive::new(fs::File::open(path)?)?;
    fs::create_dir(destination)?;
    let mut total = 0_u64;
    for i in 0..archive.len() {
        let mut item = archive.by_index(i)?;
        let name = item.enclosed_name().context("Unsafe archive path")?;
        ensure!(
            item.is_file()
                && !item.is_symlink()
                && !item.name()?.contains(['\\', ':'])
                && name
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Unexpected archive entry: {}",
            item.name()?
        );
        let file = destination.join(name);
        fs::create_dir_all(file.parent().context("Missing ZIP parent")?)?;
        total = total
            .checked_add(item.size())
            .context("ZIP entry size overflow")?;
        ensure!(total <= 512 * 1024 * 1024, "Oversized release ZIP");
        let bytes = item.size();
        let mut out = fs::File::create_new(&file)?;
        ensure!(
            io::copy(&mut item.by_ref().take(bytes + 1), &mut out)? == bytes,
            "Invalid uncompressed size"
        );
    }
    Ok(())
}

fn ownership(stage: &Path, path: &Path) -> Result<u64> {
    let mut lines = String::from("\u{feff}");
    let mut size = 0;
    let mut dirs = BTreeSet::new();
    for file in file_list(stage)? {
        let text = to_utf8(&file)?;
        ensure!(
            !text.contains(['"', '\r', '\n', '*', '?']),
            "Unsupported installer path: {text}"
        );
        size += stage.join(&file).metadata()?.len();
        lines.push_str(&format!(
            "Delete \"$INSTDIR\\{}\"\n",
            text.replace('/', "\\").replace('$', "$$")
        ));
        for dir in file
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            dirs.insert(dir.to_owned());
        }
    }
    for dir in dirs.iter().rev() {
        lines.push_str(&format!(
            "RMDir \"$INSTDIR\\{}\"\n",
            to_utf8(dir)?.replace('/', "\\").replace('$', "$$")
        ));
    }
    fs::write(path, lines)?;
    Ok(size.div_ceil(1024))
}

fn manuals(root: &Path, app: &Path, desktop: bool) -> Result<()> {
    let mut names = BTreeMap::from([
        ("compute.md", "COMPUTE.md"),
        ("native-engine.md", "ENGINE.md"),
        ("current-status.md", "LIMITS.md"),
        ("model-center.md", "MODELS.md"),
        ("semantic.md", "SEMANTIC.md"),
        ("semantic-algorithms.md", "VECTORS.md"),
        ("semantic-research.md", "RESEARCH.md"),
        ("yake.md", "YAKE.md"),
        ("regex.md", "REGEX.md"),
        ("migration.md", "MIGRATION.md"),
        ("wasm.md", "WASM.md"),
    ]);
    if desktop {
        names.insert("native-start.md", "START.md");
    }
    let link = Regex::new(r"\[([^\]\n]+)\]\(([^)\n#]+)(#[^)\n]*)?\)")?;
    for (source, target) in &names {
        let source_path = root.join("docs").join(source);
        let text = fs::read_to_string(&source_path)?.replace("\r\n", "\n");
        let mut copy = String::new();
        let mut start = 0;
        for m in link.captures_iter(&text) {
            let full = m.get(0).unwrap();
            let dest = &m[2];
            copy.push_str(&text[start..full.start()]);
            if dest.starts_with("https://") {
                copy.push_str(full.as_str());
            } else if let Some(file) = names.get(dest) {
                copy.push_str(&format!(
                    "[{}]({file}{})",
                    &m[1],
                    m.get(3).map_or("", |s| s.as_str())
                ));
            } else {
                ensure!(
                    root.join("docs").join(dest).exists(),
                    "Broken link in {source}: {dest}"
                );
                let rel = dest
                    .strip_prefix("../")
                    .map_or_else(|| format!("docs/{dest}"), str::to_owned);
                copy.push_str(&format!("《{}》（源码 {rel}）", &m[1]));
            }
            start = full.end();
        }
        copy.push_str(&text[start..]);
        fs::write(app.join(target), copy)?;
    }
    Ok(())
}
fn stage(root: &Path, work: &Path, bin: &Path, wasm: &Path, desktop: bool) -> Result<PathBuf> {
    let kind = if desktop { "studio" } else { "compute" };
    let folder = work.join(kind);
    fs::create_dir(&folder)?;
    for name in [
        "textflow-studio.exe",
        "textflow-compute.exe",
        "textflow-infer.exe",
    ] {
        if !desktop && name == "textflow-studio.exe" {
            continue;
        }
        let source = bin.join(name);
        check_binary(&source).with_context(|| format!("Checking {}", source.display()))?;
        fs::copy(source, folder.join(name))?;
    }
    for (file, name) in [
        ("LICENSE", "LICENSE"),
        ("fixtures/native-smoke.csv", "example.csv"),
        ("fixtures/compute-query.json", "example.json"),
        ("fixtures/semantic-query.json", "example-semantic.json"),
    ] {
        fs::copy(root.join(file), folder.join(name))?;
    }
    ensure!(
        fs::read(wasm)?.starts_with(b"\0asm"),
        "Invalid example plugin"
    );
    fs::copy(wasm, folder.join("term-share.wasm"))?;
    let notice = work.join(format!("{kind}.txt"));
    ensure!(notice.metadata()?.len() > 1024, "Empty third-party notices");
    fs::copy(notice, folder.join("THIRD-PARTY-NOTICES.txt"))?;
    manuals(root, &folder, desktop)?;
    if desktop {
        let data = root.join("resources");
        for item in resources::validate(&data)? {
            let dest = folder.join("resources").join(&item);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(data.join(item), dest)?;
        }
    }
    Ok(folder)
}

fn icon(bin: &Path) -> Result<PathBuf> {
    // Cargo uses either textflow-studio-<hash>/out or textflow-studio/<hash>/out.
    let mut options = Vec::new();
    for item in fs::read_dir(bin.join("build"))? {
        let item = item?;
        if !item
            .file_name()
            .to_string_lossy()
            .starts_with("textflow-studio")
            || !item.file_type()?.is_dir()
        {
            continue;
        }
        let root = item.path();
        for file in file_list(&root)? {
            if file.ends_with("out/textflow.ico") {
                let full = root.join(file);
                options.push((full.metadata()?.modified()?, full));
            }
        }
    }
    Ok(options
        .into_iter()
        .max()
        .context("Missing compiled Studio icon")?
        .1)
}

pub(super) fn publish(
    root: &Path,
    out: &Path,
    work: &Path,
    bin: &Path,
    wasm: &Path,
    nsis: &Path,
) -> Result<()> {
    fs::create_dir_all(out)?;
    refuse_extras(out)?;
    let [setup, portable, cli] = names();
    let studio = stage(root, work, bin, wasm, true)?;
    let compute = stage(root, work, bin, wasm, false)?;
    let include = work.join("owned-files.nsh");
    let size = ownership(&studio, &include)?;
    let setup_path = work.join(&setup);
    let compiled_icon = icon(bin)?;
    let status = Command::new(nsis)
        .args(["/V2", "/INPUTCHARSET", "UTF8"])
        .arg(format!("/DVERSION={VERSION}"))
        .arg(format!("/DSTAGE={}", to_utf8(&studio)?))
        .arg(format!("/DOUTPUT={}", to_utf8(&setup_path)?))
        .arg(format!("/DICONFILE={}", to_utf8(&compiled_icon)?))
        .arg(format!("/DUNINSTALL_LIST={}", to_utf8(&include)?))
        .arg(format!("/DSIZEKB={size}"))
        .arg(root.join("scripts/installer-native.nsi"))
        .status()?;
    ensure!(status.success(), "NSIS failed: {status}");
    archive(&studio, &work.join(&portable))?;
    archive(&compute, &work.join(&cli))?;
    // Validate the complete set on the destination volume before any replacement.
    let expected = hashes(work)?;
    let partial = tempfile::Builder::new()
        .prefix(".textflow-staged-")
        .tempdir_in(out)?;
    for name in names() {
        fs::copy(work.join(&name), partial.path().join(&name))?;
    }
    ensure!(
        hashes(partial.path())? == expected,
        "Copy verification failed"
    );
    fs::write(partial.path().join("SHA256SUMS"), manifest(&expected))?;
    for name in names().into_iter().chain(["SHA256SUMS".into()]) {
        fs::rename(partial.path().join(&name), out.join(&name))?;
        println!("{}", out.join(&name).display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_archive_and_uninstall_are_limited_to_owned_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = tmp.path().join("app");
        let inner = app.join("资源/层");
        fs::create_dir_all(&inner)?;
        fs::write(inner.join("示例 $1.txt"), "传感器")?;
        let include = tmp.path().join("uninstall.nsh");
        assert_eq!(ownership(&app, &include)?, 1);
        let script = fs::read_to_string(include)?;
        assert!(!script.contains("/r"));
        assert_eq!(script.lines().count(), 3);
        assert!(script.lines().next().unwrap().ends_with("示例 $$1.txt\""));
        assert!(script.lines().last().unwrap().ends_with("\\资源\""));
        let zip = tmp.path().join("package.zip");
        archive(&app, &zip)?;
        assert!(check_binary(&zip).is_err());
        let unpacked = tmp.path().join("unpacked");
        unpack(&zip, &unpacked)?;
        assert_eq!(file_list(&app)?, file_list(&unpacked)?);
        assert!(unpack(&zip, &unpacked).is_err());
        Ok(())
    }

    #[test]
    fn refuses_archive_escape() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let zip = tmp.path().join("bad.zip");
        let mut writer = ZipWriter::new(fs::File::create_new(&zip)?);
        writer.start_file("../unexpected", SimpleFileOptions::default())?;
        writer.write_all(b"unexpected")?;
        writer.finish()?;
        assert!(unpack(&zip, &tmp.path().join("output")).is_err());
        assert!(!tmp.path().join("unexpected").exists());
        Ok(())
    }

    #[test]
    fn both_manual_sets_have_valid_sources() -> Result<()> {
        let root = crate::workspace::current_root()?;
        for desktop in [false, true] {
            let temp = tempfile::tempdir()?;
            manuals(&root, temp.path(), desktop)?;
            assert_eq!(file_list(temp.path())?.len(), if desktop { 12 } else { 11 });
        }
        Ok(())
    }
}
