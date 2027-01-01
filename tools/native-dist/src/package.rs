use super::*;
use object::{Architecture, Object, read::pe::PeFile64};
use regex::Regex;
use std::io::{BufWriter, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) mod examples;

pub(super) const KEYWORD_CSV: &str = "keywords-windows-x64.csv";
const KEYWORD_LINK: &str = "../tools/inference-bench/results/keywords-windows-x64.csv";

// For a new benchmark, use cargo xtask summarize-keywords, review the
// aggregate-only output for paths, document text and other private values,
// then update this SHA-256 over the UTF-8 file with LF line endings.
pub(super) fn check_keyword_csv(bytes: &[u8]) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(bytes);
    ensure!(
        hex(hash) == "9cf6c5df48e85be14b13ce1c42c339c570e2d1444850406e35f5e848979343ef",
        "Only the reviewed aggregate benchmark is allowed as {KEYWORD_CSV}"
    );
    Ok(())
}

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
        // Keep the original non-model allowance. Only reviewed model paths
        // with their exact catalogued sizes can consume the extra budget.
        if name.starts_with(textflow_models::BUNDLED_DIR) {
            bundles::check_entry(&name, item.size())?;
        } else {
            total = total
                .checked_add(item.size())
                .context("ZIP entry size overflow")?;
            ensure!(total <= 512 * 1024 * 1024, "Oversized release ZIP");
        }
        let file = destination.join(name);
        fs::create_dir_all(file.parent().context("Missing ZIP parent")?)?;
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
    let summary = fs::read_to_string(root.join("docs").join(KEYWORD_LINK))
        .with_context(|| format!("Missing or invalid source for {KEYWORD_CSV}"))?
        .replace("\r\n", "\n");
    check_keyword_csv(summary.as_bytes())?;
    fs::write(app.join(KEYWORD_CSV), summary)?;
    let mut names = BTreeMap::from([
        ("compute.md", "COMPUTE.md"),
        ("tts.md", "TTS.md"),
        ("consumer-source.md", "CONSUMER-SOURCE.md"),
        ("workshop-sources.md", "WORKSHOP-SOURCES.md"),
        ("workflow-parameters.md", "WORKFLOW-PARAMETERS.md"),
        ("word-analysis.md", "WORD-ANALYSIS.md"),
        ("cluster-topics.md", "CLUSTER-TOPICS.md"),
        ("model-review.md", "MODEL-REVIEW.md"),
        ("cpu-inference.md", "CPU-INFERENCE.md"),
        ("native-engine.md", "ENGINE.md"),
        ("resources.md", "RESOURCES.md"),
        ("current-status.md", "LIMITS.md"),
        ("model-center.md", "MODELS.md"),
        ("semantic.md", "SEMANTIC.md"),
        ("semantic-algorithms.md", "VECTORS.md"),
        ("semantic-research.md", "RESEARCH.md"),
        ("yake.md", "YAKE.md"),
        ("keywords-graph.md", "KEYWORDS-GRAPH.md"),
        ("keywords-terms.md", "KEYWORDS-TERMS.md"),
        ("benchmark-keywords.md", "KEYWORDS-BENCHMARK.md"),
        ("regex.md", "REGEX.md"),
        ("migration.md", "MIGRATION.md"),
        ("wasm.md", "WASM.md"),
    ]);
    if desktop {
        names.insert("native-start.md", "START.md");
        names.insert("first-analysis.md", "FIRST-ANALYSIS.md");
        names.insert("tutorial-samples.md", "TUTORIAL-SAMPLES.md");
        names.insert("reference-data.md", "REFERENCE-DATA.md");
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
            } else if *source == "benchmark-keywords.md"
                && dest == KEYWORD_LINK
                && m.get(3).is_none()
            {
                copy.push_str(&format!("[{}]({KEYWORD_CSV})", &m[1]));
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

fn copy_studio_resources(root: &Path, folder: &Path) -> Result<()> {
    let data = root.join("resources");
    for item in resources::validate(&data)? {
        let dest = folder.join("resources").join(&item);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(data.join(item), dest)?;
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
    fs::copy(root.join("LICENSE"), folder.join("LICENSE"))?;
    for (name, contents) in examples::files(root)? {
        fs::write(folder.join(name), contents)?;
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
        copy_studio_resources(root, &folder)?;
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

#[derive(Default)]
pub(super) struct Options {
    pub(super) output_dir: Option<PathBuf>,
    installer: Option<PathBuf>,
    standalone_compute: bool,
}

impl Options {
    pub(super) fn parse(flags: &[std::ffi::OsString]) -> Result<Self> {
        let mut options = Self::default();
        let mut args = flags.iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--output-dir") if options.output_dir.is_none() => {
                    let dir = args
                        .next()
                        .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
                        .context("--output-dir requires a directory")?;
                    options.output_dir = Some(std::path::absolute(dir)?);
                }
                Some("--installer") if options.installer.is_none() => {
                    let path = args
                        .next()
                        .context("--installer requires a path to makensis")?;
                    ensure!(
                        !path.is_empty() && !path.to_string_lossy().starts_with("--"),
                        "--installer requires a path to makensis"
                    );
                    options.installer = Some(path.into());
                }
                Some("--standalone-compute") if !options.standalone_compute => {
                    options.standalone_compute = true;
                }
                _ => bail!("Unknown or duplicate package option: {arg:?}"),
            }
        }
        Ok(options)
    }

    fn artifacts(&self) -> Vec<&'static str> {
        let mut files = vec![PORTABLE];
        if self.installer.is_some() {
            files.push(SETUP);
        }
        if self.standalone_compute {
            files.push(COMPUTE);
        }
        files
    }
}

fn build_installer(
    root: &Path,
    studio: &Path,
    bin: &Path,
    output: &Path,
    nsis: &Path,
) -> Result<()> {
    let include = output.join("owned-files.nsh");
    let size = ownership(studio, &include)?;
    let setup_path = output.join(SETUP);
    let compiled_icon = icon(bin)?;
    let status = Command::new(nsis)
        .args(["/V2", "/INPUTCHARSET", "UTF8"])
        .arg(format!("/DVERSION={VERSION}"))
        .arg(format!("/DSTAGE={}", to_utf8(studio)?))
        .arg(format!("/DOUTPUT={}", to_utf8(&setup_path)?))
        .arg(format!("/DICONFILE={}", to_utf8(&compiled_icon)?))
        .arg(format!("/DUNINSTALL_LIST={}", to_utf8(&include)?))
        .arg(format!("/DSIZEKB={size}"))
        .arg(root.join("scripts/installer-native.nsi"))
        .status()?;
    ensure!(status.success(), "NSIS failed: {status}");
    Ok(())
}

pub(super) fn publish(
    root: &Path,
    out: &Path,
    work: &Path,
    bin: &Path,
    wasm: &Path,
    options: &Options,
) -> Result<()> {
    fs::create_dir_all(out)?;
    refuse_extras(out)?;
    let studio = stage(root, work, bin, wasm, true)?;
    // Keep Studio for release capture. Only stage a second model tree on request.
    let scratch = tempfile::tempdir_in(work)?;
    let compute = if options.standalone_compute {
        fs::copy(work.join("compute.txt"), scratch.path().join("compute.txt"))?;
        Some(stage(root, scratch.path(), bin, wasm, false)?)
    } else {
        None
    };
    bundles::stage(work, &studio, compute.as_deref())?;
    let partial = tempfile::Builder::new()
        .prefix(".textflow-staged-")
        .tempdir_in(out)?;
    let zips = || -> Result<()> {
        archive(&studio, &partial.path().join(PORTABLE))?;
        if let Some(cli) = &compute {
            archive(cli, &partial.path().join(COMPUTE))?;
        }
        Ok(())
    };
    if let Some(nsis) = &options.installer {
        std::thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(zips);
            build_installer(root, &studio, bin, partial.path(), nsis)?;
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Archive worker failed"))?
        })?;
    } else {
        zips()?;
    }
    // Write directly on the destination volume and publish only a complete set.
    let artifacts = options.artifacts();
    let expected = hashes(partial.path(), &artifacts)?;
    fs::write(partial.path().join("SHA256SUMS"), manifest(&expected))?;
    for name in artifacts.into_iter().chain(["SHA256SUMS"]) {
        fs::rename(partial.path().join(name), out.join(name))?;
        println!("{}", out.join(name).display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_packages_require_independent_explicit_flags() -> Result<()> {
        let parse =
            |flags: &[&str]| Options::parse(&flags.iter().map(Into::into).collect::<Vec<_>>());
        assert_eq!(parse(&[])?.artifacts(), [PORTABLE]);
        let custom = parse(&["--output-dir", "dist/release candidate"])?;
        assert_eq!(custom.artifacts(), [PORTABLE]);
        assert_eq!(
            custom.output_dir,
            Some(std::path::absolute("dist/release candidate")?)
        );
        let installer = ["--installer", "D:/Program Files/NSIS/makensis.exe"];
        assert_eq!(parse(&installer)?.artifacts(), [PORTABLE, SETUP]);
        assert_eq!(
            parse(&["--standalone-compute"])?.artifacts(),
            [PORTABLE, COMPUTE]
        );
        assert_eq!(
            parse(&["--standalone-compute", installer[0], installer[1]])?.artifacts(),
            ARTIFACTS
        );
        for flags in [
            &["--output-dir"][..],
            &["--output-dir", "--standalone-compute"],
            &["--output-dir", "one", "--output-dir", "two"],
            &["makensis.exe"][..],
            &["--installer"],
            &["--installer", "--standalone-compute"],
            &["--standalone-compute", "--standalone-compute"],
            &["--all"],
        ] {
            assert!(parse(flags).is_err());
        }
        Ok(())
    }

    #[test]
    fn portable_studio_preserves_importable_practice_files() -> Result<()> {
        let root = crate::workspace::current_root()?;
        let tmp = tempfile::tempdir()?;
        let app = tmp.path().join("studio");
        copy_studio_resources(&root, &app)?;
        let zip = tmp.path().join("studio.zip");
        archive(&app, &zip)?;
        let unpacked = tmp.path().join("便携版");
        unpack(&zip, &unpacked)?;
        for file in [
            "transport.csv",
            "batteries.csv",
            "institutions.csv",
            "consumer.csv",
        ] {
            let rel = Path::new("resources/coach").join(file);
            assert_eq!(
                fs::read(unpacked.join(&rel))?,
                fs::read(root.join(&rel))?,
                "{file}"
            );
        }
        Ok(())
    }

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
            crate::verify::check_manuals(temp.path(), desktop)?;
            let cpu = fs::read_to_string(temp.path().join("CPU-INFERENCE.md"))?;
            let resources = fs::read_to_string(temp.path().join("RESOURCES.md"))?;
            assert!(resources.contains("TEXTFLOW_MEMORY_RESERVE_MIB"));
            assert!(
                fs::read_to_string(temp.path().join("COMPUTE.md"))?.contains("](RESOURCES.md)")
            );
            for backend in ["rten_parallel", "specialized", "specialized_q8"] {
                assert!(cpu.contains(&format!("`{backend}`")));
            }
            assert!(
                fs::read_to_string(temp.path().join("COMPUTE.md"))?.contains("](CPU-INFERENCE.md)")
            );
            let compute = fs::read_to_string(temp.path().join("COMPUTE.md"))?;
            assert!(compute.contains("](WORKFLOW-PARAMETERS.md#词频词对和年份)"));
            let tutorial = temp.path().join("TUTORIAL-SAMPLES.md");
            assert_eq!(tutorial.is_file(), desktop);
            if desktop {
                let start = fs::read_to_string(temp.path().join("START.md"))?;
                assert!(start.contains("](TUTORIAL-SAMPLES.md)"));
                assert!(start.contains("](WORKFLOW-PARAMETERS.md)"));
                fs::remove_file(&tutorial)?;
                assert!(crate::verify::check_manuals(temp.path(), desktop).is_err());
                manuals(&root, temp.path(), desktop)?;
            }
            let csv = temp.path().join(KEYWORD_CSV);
            let text = fs::read_to_string(&csv)?;
            assert_eq!(text.lines().count(), 193);
            assert!(!text.contains('\r'));
            assert!(
                fs::read_to_string(temp.path().join("KEYWORDS-BENCHMARK.md"))?
                    .contains(&format!("]({KEYWORD_CSV})"))
            );
            fs::write(&csv, text.replacen("Inspec", "Broken", 1))?;
            assert!(crate::verify::check_manuals(temp.path(), desktop).is_err());
            fs::write(
                &csv,
                format!("{text}private-document,C:\\Users\\example\\notes.txt\n"),
            )?;
            assert!(crate::verify::check_manuals(temp.path(), desktop).is_err());
            fs::remove_file(csv)?;
            assert!(crate::verify::check_manuals(temp.path(), desktop).is_err());
        }
        Ok(())
    }
}
