use super::*;
use regex::Regex;

const COMMON: &[&str] = &[
    "ENGINE.md",
    "COMPUTE.md",
    "LIMITS.md",
    "YAKE.md",
    "REGEX.md",
    "MIGRATION.md",
    "WASM.md",
    "MODELS.md",
    "SEMANTIC.md",
    "VECTORS.md",
    "RESEARCH.md",
];

fn check_links(manuals: &BTreeMap<&str, String>) -> Result<()> {
    let links = Regex::new(r"\]\(([^)\n]+)\)")?;
    let headings = Regex::new(r"(?m)^#{1,6}[ \t]+([^\r\n]+)")?;
    let punctuation = Regex::new(r"[^\w -]")?;
    for (&name, source) in manuals {
        ensure!(!source.trim().is_empty(), "Empty manual {name}");
        for item in links.captures_iter(source) {
            let link = &item[1];
            if link.starts_with("https://") {
                continue;
            }
            let (target, anchor) = link.split_once('#').unwrap_or((link, ""));
            let key = if target.is_empty() { name } else { target };
            let body = manuals
                .get(key)
                .with_context(|| format!("Broken link in {name}: {link}"))?;
            if !anchor.is_empty() {
                let found = headings.captures_iter(body).any(|h| {
                    punctuation
                        .replace_all(h[1].trim(), "")
                        .to_lowercase()
                        .replace(' ', "-")
                        == anchor
                });
                ensure!(found, "Missing section in {name}: {link}");
            }
        }
    }
    Ok(())
}

fn allowed(path: &Path) -> bool {
    let filename = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    !matches!(
        extension.as_str(),
        "onnx"
            | "safetensors"
            | "gguf"
            | "ort"
            | "rten"
            | "dll"
            | "py"
            | "pyc"
            | "pyd"
            | "pyw"
            | "js"
            | "mjs"
            | "cjs"
    ) && filename != "tokenizer.json"
}

pub(super) fn check(env: &Sandbox<'_>, studio: bool, installed: bool) -> Result<()> {
    let directory = env.dir;
    let mut expected: BTreeSet<PathBuf> = ["textflow-infer.exe", "textflow-compute.exe"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if studio {
        expected.insert("textflow-studio.exe".into());
    }
    if installed {
        expected.insert("Uninstall.exe".into());
    }
    ensure!(
        !directory.join("engine").exists(),
        "Unexpected engine directory"
    );
    for file in file_list(directory)? {
        ensure!(
            allowed(&file),
            "Unexpected runtime or model asset {}",
            file.display()
        );
        if file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            ensure!(
                expected.remove(&file),
                "Unexpected executable {}",
                file.display()
            );
        }
    }
    ensure!(expected.is_empty(), "Missing executables {expected:?}");
    let notice = fs::read_to_string(directory.join("THIRD-PARTY-NOTICES.txt"))?;
    ensure!(
        notice.contains("Apache License")
            && notice.contains("rten ")
            && notice.contains("DirectML-LICENSE.txt")
            && !notice.contains("CPython 3.")
            && !notice.contains("pyo3 0."),
        "Invalid native third-party inventory"
    );
    let mut manuals = BTreeMap::new();
    for name in COMMON.iter().copied().chain(studio.then_some("START.md")) {
        let body = fs::read_to_string(directory.join(name))
            .with_context(|| format!("Missing manual {name}"))?;
        manuals.insert(name, body);
    }
    check_links(&manuals)?;
    let sample = read_json(&directory.join("example-semantic.json"))?;
    ensure!(
        sample["documents"]
            .as_array()
            .is_some_and(|docs| docs.len() == 12)
            && sample["options"]["semantic"]["analysis"]["search"] == true,
        "Invalid semantic search example"
    );

    // The error must come from the actual inference worker, not a loader failure.
    let worker = env.command(
        &directory.join("textflow-infer.exe"),
        &["--model", "bge-small-zh-v1.5", "--backend", "rten"],
    )?;
    let output = env.execute(worker, &[])?;
    let reply: Value = serde_json::from_slice(&output.stdout).with_context(|| {
        format!(
            "Worker startup: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    ensure!(
        output.status.code() == Some(1)
            && reply["event"] == "error"
            && reply["message"]
                .as_str()
                .is_some_and(|s| s.contains("尚未安装")),
        "Unexpected worker response: {reply}"
    );
    no_models(&env.models())
}

pub(super) fn no_models(path: &Path) -> Result<()> {
    if path.exists() {
        ensure!(
            file_list(path)?.iter().all(|f| allowed(f)),
            "Unexpected download into the test model directory"
        );
    }
    Ok(())
}

pub(super) fn example(dir: &Path, file: &str, section: &str, language: &str) -> Result<String> {
    let manual = fs::read_to_string(dir.join(file))?.replace("\r\n", "\n");
    let code = manual
        .split_once(section)
        .and_then(|(_, text)| text.split_once(&format!("```{language}\n")))
        .and_then(|(_, body)| body.split_once("```"))
        .with_context(|| format!("Missing example in {file}"))?
        .0;
    Ok(code.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_missing_headings_and_manuals() {
        for (link, ok) in [
            ("A.md#示例-a", true),
            ("A.md#示例-b", false),
            ("B.md", false),
            ("../A.md", false),
            ("https://example.com/", true),
        ] {
            let docs = BTreeMap::from([("A.md", format!("## 示例 A\r\n[link]({link})"))]);
            assert_eq!(check_links(&docs).is_ok(), ok, "{link}");
        }
    }
    #[test]
    fn checks_files_regardless_of_case() {
        for bad in [
            "models/a.ONNX",
            "foo/DirectML.DLL",
            "nested/tokenizer.JSON",
            "nested/cache.PYC",
            "x.js",
        ] {
            assert!(!allowed(Path::new(bad)));
        }
        assert!(allowed(Path::new("term-share.wasm")));
    }
}
