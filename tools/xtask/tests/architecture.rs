//! Exercise the actual CLI in a disposable checkout with no product build.
use std::{fs, process::Command};

use anyhow::Result;
use serde_json::{Value, json};

#[test]
fn preflight_uses_live_manifests_without_repairing_the_map() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_textflow-xtask"))
            .current_dir(root)
            .arg("architecture")
            .args(args)
            .output()
    };
    fs::write(root.join("textflow.config.json"), "{}")?;
    let pin = format!("git='file:///unavailable', rev='{}'", "c".repeat(40));
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[workspace]\nmembers=['tools/native-dist','models']\nresolver='3'\n\
         [workspace.dependencies]\ngpui-liquid-glass={{ {pin} }}\n\
         [patch.crates-io]\ngpui_renderer_d3d11={{ {pin} }}\n"
        ),
    )?;
    for (dir, name) in [("tools/native-dist", "dist"), ("models", "models")] {
        fs::create_dir_all(root.join(dir).join("src"))?;
        fs::write(root.join(dir).join("src/lib.rs"), "")?;
        fs::write(
            root.join(dir).join("Cargo.toml"),
            format!("[package]\nname='textflow-{name}'\nversion='0.0.0'\nedition='2024'\n"),
        )?;
    }
    fs::create_dir_all(root.join("docs/architecture"))?;
    let map = root.join("docs/architecture/dependencies.md");
    assert!(run(&["--write"])?.status.success());
    let original = fs::read(&map)?;
    let manifest = root.join("tools/native-dist/Cargo.toml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)?
            + "[target.'cfg(windows)'.dev-dependencies]\nalias={package='textflow-models',path='../../models'}\n",
    )?;

    let output = run(&[
        "--for",
        "models",
        "--for",
        "tools/native-dist/src/lib.rs",
        "--json",
    ])?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["product_map_current"], false);
    assert_eq!(
        report["targets"][0]["consumers"]["direct"],
        json!(["textflow-dist"])
    );
    assert_eq!(
        report["targets"][1]["dependencies"]["direct"],
        json!(["textflow-models"])
    );
    assert!(!run(&[])?.status.success());
    let invalid = run(&["--for", "models", "missing", "--json"])?;
    assert!(!invalid.status.success() && invalid.stdout.is_empty());
    assert!(!run(&["--for", "models", "--write"])?.status.success());
    assert_eq!(fs::read(&map)?, original);
    Ok(())
}
