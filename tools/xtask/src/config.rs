//! textflow.config.json owns the product version. Check all prerequisites
//! before updating either of the files derived from it.
use crate::common::{load, root};
use anyhow::{Context, Result, ensure};
use std::{fs, io::Write, path::Path};
use toml_edit::DocumentMut;

pub fn run(sync: bool) -> Result<()> {
    configure(&root(), sync)
}

fn configure(dir: &Path, sync: bool) -> Result<()> {
    let product = &load(dir.join("textflow.config.json"))?["product"];
    let name = product["name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .context("Missing product name")?;
    let version = product["version"]
        .as_str()
        .context("Missing product version")?;
    ensure!(
        product["identifier"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        "Missing product identifier"
    );
    ensure!(
        version.split('.').count() == 3
            && version
                .split('.')
                .all(|s| { s.parse::<u16>().is_ok_and(|n| n.to_string() == s) }),
        "Expected a three-part Windows version (0..65535 per part)"
    );
    let mut catalog = load(dir.join("resources/native-catalog.json"))?;
    let manifest = load(dir.join("resources/bundled_sample_workspace/bundled_workspace.json"))?;
    ensure!(
        catalog["builtin_samples_revision"].is_u64()
            && catalog["builtin_samples_revision"] == manifest["builtin_samples_revision"]
            && manifest["seed_format"] == "sqlite-delta-v1"
            && manifest["source_set"] == "nasa-ntrs-public"
            && manifest["project_count"] == 3
            && catalog["node_definitions"]
                .as_array()
                .is_some_and(|v| !v.is_empty()),
        "Project templates and node catalog do not match"
    );
    let cargo = fs::read_to_string(dir.join("Cargo.toml"))?;
    let mut doc = cargo.parse::<DocumentMut>()?;
    let field = doc
        .get_mut("workspace")
        .and_then(|v| v.get_mut("package"))
        .and_then(|v| v.get_mut("version"))
        .filter(|v| v.is_str())
        .context("Cannot find workspace.package.version")?;
    let cargo_changed = field.as_str() != Some(version);
    if cargo_changed {
        *field = toml_edit::value(version);
    }
    catalog["product_version"] = version.into();
    let updates = [
        (
            "Cargo.toml",
            if cargo_changed {
                doc.to_string()
            } else {
                cargo
            },
        ),
        (
            "resources/native-catalog.json",
            serde_json::to_string_pretty(&catalog)? + "\n",
        ),
    ];
    for (file, data) in updates {
        let path = dir.join(file);
        if fs::read_to_string(&path)?.replace("\r\n", "\n") == data.replace("\r\n", "\n") {
            continue;
        }
        ensure!(sync, "{file} is out of sync. Run cargo xtask config-sync");
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        tmp.as_file()
            .set_permissions(fs::metadata(&path)?.permissions())?;
        tmp.write_all(data.as_bytes())?;
        tmp.persist(&path)?;
        println!("Updated {file}");
    }
    println!("{name} {version} · 3 NTRS reference projects");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_is_read_only_and_sync_preserves_other_sections() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir_all(root.join("resources/bundled_sample_workspace"))?;
        let cargo = root.join("Cargo.toml");
        let config = root.join("textflow.config.json");
        let catalog = root.join("resources/native-catalog.json");
        let manifest = root.join("resources/bundled_sample_workspace/bundled_workspace.json");
        let product = |version: &str| {
            serde_json::json!({"product":{"version":version,"name":"Studio","identifier":"studio"}})
                .to_string()
        };
        fs::write(&config, product("2.3.4"))?;
        fs::write(
            &cargo,
            "[workspace.package]\nversion = \"1.0.0\"\n[other]\nversion = \"1.0.0\"\n",
        )?;
        fs::write(
            &catalog,
            r#"{"builtin_samples_revision":4,"node_definitions":[{}]}"#,
        )?;
        fs::write(
            &manifest,
            r#"{"builtin_samples_revision":4,"seed_format":"sqlite-delta-v1","source_set":"nasa-ntrs-public","project_count":3}"#,
        )?;
        assert!(configure(root, false).is_err());
        assert!(!fs::read_to_string(&cargo)?.contains("2.3.4"));
        configure(root, true)?;
        configure(root, false)?;
        assert!(fs::read_to_string(&cargo)?.contains("2.3.4\"\n[other]\nversion = \"1.0.0\""));
        assert_eq!(load(catalog)?["product_version"], "2.3.4");
        for invalid in ["0.4", "3.4.65536", "3.4.1-alpha", "0.01.0"] {
            fs::write(&config, product(invalid))?;
            assert!(configure(root, true).is_err());
        }
        fs::write(&config, product("2.3.5"))?;
        fs::write(manifest, "{}")?;
        assert!(configure(root, true).is_err());
        assert!(!fs::read_to_string(cargo)?.contains("2.3.5"));
        Ok(())
    }
}
