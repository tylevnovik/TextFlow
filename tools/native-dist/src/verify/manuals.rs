use super::*;
use regex::Regex;

const COMMON: &[&str] = &[
    "ENGINE.md",
    "RESOURCES.md",
    "COMPUTE.md",
    "TTS.md",
    "CONSUMER-SOURCE.md",
    "WORKSHOP-SOURCES.md",
    "WORKFLOW-PARAMETERS.md",
    "WORD-ANALYSIS.md",
    "CLUSTER-TOPICS.md",
    "MODEL-REVIEW.md",
    "CPU-INFERENCE.md",
    "LIMITS.md",
    "YAKE.md",
    "KEYWORDS-GRAPH.md",
    "KEYWORDS-TERMS.md",
    "KEYWORDS-BENCHMARK.md",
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
        let mut linked_summary = false;
        for item in links.captures_iter(source) {
            let link = &item[1];
            if link.starts_with("https://") {
                continue;
            }
            if name == "KEYWORDS-BENCHMARK.md" && link == package::KEYWORD_CSV {
                linked_summary = true;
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
        ensure!(
            name != "KEYWORDS-BENCHMARK.md" || linked_summary,
            "Missing local keyword benchmark link in {name}"
        );
    }
    Ok(())
}

const DESKTOP: &[&str] = &[
    "START.md",
    "TUTORIAL-SAMPLES.md",
    "FIRST-ANALYSIS.md",
    "REFERENCE-DATA.md",
];

fn expected_files(studio: bool, installed: bool) -> BTreeSet<PathBuf> {
    let mut expected: BTreeSet<PathBuf> = [
        "textflow-infer.exe",
        "textflow-compute.exe",
        "LICENSE",
        "THIRD-PARTY-NOTICES.txt",
        "term-share.wasm",
        "example.csv",
        "example.json",
        "example-semantic.json",
        package::KEYWORD_CSV,
        "bundled-models.json",
        "model-licenses/MODEL-NOTICES.txt",
        "model-licenses/MIT.txt",
        "model-licenses/LVDOU.txt",
        "model-licenses/Apache-2.0.txt",
    ]
    .into_iter()
    .chain(COMMON.iter().copied())
    .map(PathBuf::from)
    .collect();
    if studio {
        expected.insert("textflow-studio.exe".into());
        expected.extend(DESKTOP.iter().map(PathBuf::from));
    }
    if installed {
        expected.insert("Uninstall.exe".into());
        expected.insert(".textflow-install.ini".into());
    }
    expected
}

pub(crate) fn check_manuals(directory: &Path, studio: bool) -> Result<()> {
    let summary = fs::read(directory.join(package::KEYWORD_CSV))
        .with_context(|| format!("Missing {}", package::KEYWORD_CSV))?;
    package::check_keyword_csv(&summary)?;
    let mut manuals = BTreeMap::new();
    let desktop = if studio { DESKTOP } else { &[] };
    for &name in COMMON.iter().chain(desktop) {
        let body = fs::read_to_string(directory.join(name))
            .with_context(|| format!("Missing manual {name}"))?;
        manuals.insert(name, body);
    }
    check_links(&manuals)
}

pub(super) fn check(env: &Sandbox<'_>, source: Option<&Path>, installed: bool) -> Result<()> {
    let directory = env.dir;
    let studio = source.is_some();
    let mut expected = expected_files(studio, installed);
    if let Some(root) = source {
        for entry in resources::validate(&root.join("resources"))? {
            let path = Path::new("resources").join(entry);
            ensure!(
                digest(&root.join(&path))? == digest(&directory.join(&path))?,
                "Unexpected teaching resource {}",
                path.display()
            );
            expected.insert(path);
        }
    }
    ensure!(
        !directory.join("engine").exists(),
        "Unexpected engine directory"
    );
    // Only the exact model files checked against the trusted catalog are exempt
    // from the application allow-list. A copy anywhere else fails verification.
    crate::bundles::verify(directory)?;
    let mut actual = file_list(directory)?;
    actual.retain(|file| !file.starts_with(textflow_models::BUNDLED_DIR));
    ensure!(
        actual == expected,
        "Distribution inventory mismatch: {:?}",
        actual
            .symmetric_difference(&expected)
            .take(10)
            .collect::<Vec<_>>()
    );
    let notice = fs::read_to_string(directory.join("THIRD-PARTY-NOTICES.txt"))?;
    ensure!(
        notice.contains("Apache License")
            && notice.contains("rten ")
            && notice.contains("model-licenses/LVDOU.txt")
            && notice.contains("kokoro-multi-lang-v1_1.tar.bz2")
            && notice.contains("kokoro-multi-lang-v1_0.tar.bz2")
            && notice.contains("voices/am_michael.bin")
            && notice.contains("voices/am_fenrir.bin")
            && notice.contains("https://github.com/di404/lvdou-tts/tree/")
            && notice.contains("ORT-LICENSE.txt")
            && notice.contains("ORT-ThirdPartyNotices.txt")
            && notice.contains(textflow_models::acceleration::ID)
            && !notice.contains("DirectML-LICENSE.txt")
            && !notice.contains("CPython 3.")
            && !notice.contains("pyo3 0."),
        "Invalid native third-party inventory"
    );
    check_manuals(directory, studio)?;
    // Verify all three inputs, including every original paragraph and the
    // processing options. The standalone CLI has no Studio resources folder.
    let checkout = workspace::current_root()?;
    for (name, contents) in package::examples::files(&checkout)? {
        ensure!(
            fs::read_to_string(directory.join(name))? == contents,
            "Compute example differs from the reviewed source: {name}"
        );
    }
    let sample = read_json(&directory.join("example-semantic.json"))?;
    ensure!(
        sample["documents"]
            .as_array()
            .is_some_and(|docs| docs.len() == 63)
            && sample["options"]["semantic"]["analysis"]["search"] == true
            && sample["options"]["semantic"]["analysis"]["hybrid"] == true,
        "Invalid semantic search example"
    );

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
    fn benchmark_manual_requires_the_exact_local_summary_link() {
        for (text, expected) in [
            ("Summary only", false),
            ("[data](private.csv)", false),
            ("[data](../keywords-windows-x64.csv)", false),
            ("[data](keywords-windows-x64.csv)", true),
        ] {
            let docs = BTreeMap::from([("KEYWORDS-BENCHMARK.md", text.to_owned())]);
            assert_eq!(check_links(&docs).is_ok(), expected, "{text}");
        }
    }
    #[test]
    fn checks_files_regardless_of_case() {
        let expected = expected_files(false, false);
        for bad in [
            "models/a.ONNX",
            "foo/DirectML.DLL",
            "nested/tokenizer.JSON",
            "nested/cache.PYC",
            "x.js",
            "other.CSV",
            "reports/keywords-windows-x64.csv",
            "keywords-windows-x64-local.csv",
            "private.json",
            "textflow-studio.exe",
            "model-licenses/backup.txt",
            "Uninstall.exe",
        ] {
            assert!(!expected.contains(Path::new(bad)));
        }
        assert!(expected.contains(Path::new("term-share.wasm")));
        assert!(expected.contains(Path::new("example.csv")));
        assert!(expected.contains(Path::new(package::KEYWORD_CSV)));
        assert!(expected.contains(Path::new("model-licenses/MIT.txt")));
        assert!(expected_files(true, true).contains(Path::new("Uninstall.exe")));
    }
}
