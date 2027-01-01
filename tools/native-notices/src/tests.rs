use super::*;
use serde_json::Value;
use std::{collections::BTreeSet, process::Command};

fn opts(args: &[&str]) -> Result<Options> {
    Options::parse(args.iter().map(OsString::from))
}

#[test]
fn cli_requires_an_explicit_edition_and_destination() {
    for args in [
        vec!["--output", "x"],
        vec!["--edition", "studio"],
        vec!["--edition", "compatibility", "--output", "x"],
        vec![
            "--edition",
            "studio",
            "--output",
            "x",
            "--edition",
            "compute",
        ],
        vec!["--edition", "studio", "--output", "x", "--target", "a/b"],
    ] {
        assert!(opts(&args).is_err());
    }
    let opts = opts(&["--edition", "compute", "--output", "工作目录/notices.txt"]).unwrap();
    assert_eq!(opts.edition, Edition::Compute);
    assert_eq!(opts.target, WINDOWS);
    assert_eq!(opts.output, Path::new("工作目录/notices.txt"));
}

#[test]
fn inference_assets_include_each_source_and_license() {
    let root = crate::workspace::current_root().unwrap();
    let mut lines = Vec::new();
    resources::inference_assets(&root, &mut lines).unwrap();
    let report = lines.join("\n");
    assert!(report.contains("bundled-models.json") && report.contains("model-licenses/"));
    let dir = root.join("crates/textflow-models/src");
    let load =
        |path: &str| serde_json::from_slice::<Value>(&fs::read(dir.join(path)).unwrap()).unwrap();
    let catalog = load("catalog.json");
    let pack = load("acceleration.json");
    for model in catalog.as_array().unwrap() {
        assert!(report.contains(&format!(
            "{}   Original model card license: {}",
            model["id"].as_str().unwrap(),
            model["license"].as_str().unwrap()
        )));
        for f in model["files"].as_array().unwrap() {
            if model["id"] == "kokoro-zh" || model["id"] == "kokoro-v1" {
                assert!(report.contains(if model["id"] == "kokoro-zh" {
                    "tts-models/kokoro-multi-lang-v1_1.tar.bz2"
                } else {
                    "tts-models/kokoro-multi-lang-v1_0.tar.bz2"
                }));
                assert!(report.contains(f["remote"].as_str().unwrap()));
                assert!(report.contains(f["sha256"].as_str().unwrap()));
                assert!(report.contains(f["revision"].as_str().unwrap()));
                continue;
            }
            let link = format!(
                "https://{}/{}/tree/{}",
                if model["id"] == "lvdou-tts" {
                    "github.com"
                } else {
                    "huggingface.co"
                },
                f["repository"].as_str().unwrap(),
                f["revision"].as_str().unwrap()
            );
            assert!(report.contains(&link), "{link}");
            assert!(report.contains(f["sha256"].as_str().unwrap()));
        }
    }
    assert!(report.contains("model-licenses/LVDOU.txt"));
    assert!(!report.contains("huggingface.co/di404/"));
    for f in pack["archives"].as_array().unwrap() {
        let link = format!(
            "https://www.nuget.org/packages/{}/{}",
            f["repository"].as_str().unwrap(),
            f["revision"].as_str().unwrap()
        );
        assert!(report.contains(&link), "{link}");
    }
    for f in pack["files"].as_array().unwrap() {
        assert!(report.contains(f["name"].as_str().unwrap()));
        assert!(report.contains(f["sha256"].as_str().unwrap()));
    }
    assert_eq!(pack["archives"].as_array().unwrap().len(), 1);
    assert_eq!(
        pack["archives"][0]["repository"],
        "Microsoft.ML.OnnxRuntime"
    );
    assert!(report.contains("ort-cpu-x64   MIT"));
    assert!(report.contains("ORT-LICENSE.txt") && report.contains("ORT-ThirdPartyNotices.txt"));
    assert!(!report.to_ascii_lowercase().contains("directml"));
}

fn expected_labels(root: &Path, studio: bool) -> BTreeSet<String> {
    // Do not reuse the generator's release root selection or metadata filter.
    let mut command = Command::new(env!("CARGO"));
    command.current_dir(root).args([
        "tree",
        "--locked",
        "--target",
        WINDOWS,
        "-e",
        "normal",
        "--prefix",
        "none",
        "--color",
        "never",
        "-p",
        "textflow-compute",
        "-p",
        "textflow-infer",
    ]);
    if studio {
        command.args(["-p", "textflow-studio"]);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with("textflow-"))
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap();
            let version = words.next().unwrap().strip_prefix('v').unwrap();
            format!("{name} {version}")
        })
        .collect()
}

#[test]
fn each_native_edition_covers_exactly_the_locked_runtime_graph() {
    let root = opts(&["--output", "unused", "--edition", "studio"])
        .unwrap()
        .root;
    for edition in [Edition::Compute, Edition::Studio] {
        let studio = edition == Edition::Studio;
        let report = generate(&root, edition, WINDOWS).unwrap();
        for absent in [
            "CPython 3.",
            "pyo3 0.",
            "PyInstaller",
            "YAKE! License Agreement",
        ] {
            assert!(!report.contains(absent), "{absent}");
        }
        for present in [
            "Apache License",
            "rten 0.",
            "rten-gemm 0.",
            "tokenizers 0.",
            "ureq 3.",
            "ort-sys 2.",
            "Copyright (c) 2019 Paul Meng",
        ] {
            assert!(report.contains(present), "{present}");
        }
        for studio_only in [
            "Copyright (c) 2026 Taffy Authors",
            "Direct3D 11 renderer patch",
            "GPUI Liquid Glass contributors",
            "Lucide Icons and Contributors",
            "Copyright (c) 2018 THUNLP",
            "Copyright (c) 2015-2017 Nick Galbreath",
            "Copyright (c) 2016 Gene Diaz",
            "Dictionary BYVoid/OpenCC",
        ] {
            assert_eq!(report.contains(studio_only), studio, "{studio_only}");
        }
        let separator = format!("\n{}\n", "=".repeat(76));
        let mut sections = report.split(&separator);
        let index = sections
            .next()
            .unwrap()
            .split_once(&format!("\nRust\n{LINE}\n"))
            .unwrap()
            .1;
        let labels: BTreeSet<String> = index
            .lines()
            .take_while(|l| !l.is_empty())
            .map(|line| line.split_once("   ").unwrap().0.to_owned())
            .collect();
        assert_eq!(labels, expected_labels(&root, studio));
        let mut covered = BTreeSet::new();
        let mut texts = BTreeSet::new();
        for section in sections {
            let (header, license) = section.split_once(&format!("\n{LINE}\n")).unwrap();
            assert!(!license.trim().is_empty() && texts.insert(license.trim()));
            covered.extend(
                header
                    .split(", ")
                    .filter(|name| !name.starts_with("Dictionary "))
                    .map(str::to_owned),
            );
        }
        assert_eq!(covered, labels);
        let manifest: Value = serde_json::from_slice(
            &fs::read(root.join("resources/dictionaries/manifest.json")).unwrap(),
        )
        .unwrap();
        for f in manifest["files"].as_array().unwrap() {
            assert_eq!(report.contains(f["source_url"].as_str().unwrap()), studio);
        }
    }
}
