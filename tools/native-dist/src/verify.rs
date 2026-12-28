//! Test the exact shipping archives and installer, without user-installed models,
//! outside dependencies on PATH or any access to an existing TextFlow workspace.
use super::*;
use std::time::Instant;
mod compute;
mod installer;
mod manuals;
mod models;
#[cfg(test)]
pub(crate) use manuals::check_manuals;
mod process;
use process::Sandbox;

const ANALYSIS_TABLES: [&str; 8] = [
    "similarity_table",
    "selected_feature_terms",
    "keyword_result",
    "institution_keyword_cooccurrence",
    "keyword_cluster_result",
    "topic_summary_table",
    "clustering_result",
    "institution_topic_cooccurrence",
];

fn positive(value: &Value) -> bool {
    value.as_u64().is_some_and(|n| n > 0)
}

fn validate_sums(dir: &Path) -> Result<BTreeMap<String, String>> {
    refuse_extras(dir)?;
    let path = dir.join("SHA256SUMS");
    ensure!(path.symlink_metadata()?.is_file(), "Invalid checksum file");
    // Only the current manifest selects optional packages. A previous build's
    // same-version installer or standalone ZIP may still exist alongside it.
    let text = fs::read_to_string(path)?.replace("\r\n", "\n");
    let mut names = Vec::new();
    for line in text.lines() {
        let (_, name) = line.split_once("  ").context("Invalid checksum record")?;
        ensure!(
            ARTIFACTS.contains(&name) && !names.contains(&name),
            "Unexpected or duplicate release artifact: {name}"
        );
        names.push(name);
    }
    ensure!(
        names.contains(&PORTABLE),
        "Missing portable Studio checksum"
    );
    let sums = hashes(dir, &names)?;
    ensure!(
        text == manifest(&sums),
        "SHA256SUMS must match the selected native release artifacts"
    );
    Ok(sums)
}

fn validate_diagnostic(report: &Value) -> Result<()> {
    ensure!(
        report.get("error").is_none()
            && report["version"] == VERSION
            && report["engine"] == "textflow-compute",
        "Desktop startup failed: {report}"
    );
    ensure!(
        report["projects"] == 3
            && report["nodes"] == 63
            && report["profiles"] == 7
            && report["documents"] == 240
            && report["stat_documents"] == 18
            && positive(&report["token_count"]),
        "Unexpected sample analysis: {report}"
    );
    for table in [
        "frequency_table",
        "term_document_table",
        "term_year_table",
        "filtered_documents",
    ]
    .into_iter()
    .chain(ANALYSIS_TABLES)
    {
        ensure!(
            positive(&report["stat_tables"][table]),
            "Missing desktop result {table}: {report}"
        );
    }
    Ok(())
}

fn studio(source: &Path, env: &Sandbox<'_>, installed: bool) -> Result<(Value, Value)> {
    manuals::check(env, Some(source), installed)?;
    let inference = models::check(env)?;
    ensure!(
        env.dir
            .join("resources/bundled_sample_workspace/blank/project.db.gz")
            .is_file(),
        "Missing blank teaching database"
    );
    let label = if installed { "installed" } else { "portable" };
    let workspace = env.scratch.join(format!("workspace-{label}"));
    let start = Instant::now();
    let mut cmd = env.command(&env.dir.join("textflow-studio.exe"), &["--self-check"])?;
    cmd.env("TEXTFLOW_WORKSPACE_ROOT", &workspace);
    env.success(cmd, &[])?;
    let mut report = read_json(&workspace.join("self-check.json"))?;
    validate_diagnostic(&report)?;
    models::empty(&env.models())?;
    models::empty(&workspace.join("models"))?;
    ensure!(
        !workspace.join("cache/engine.log").exists()
            && !file_list(&workspace)?.iter().any(|file| file
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("seed.db"))),
        "Unexpected files after restoring examples"
    );
    let tables = resources::check_restored(&source.join("resources"), &workspace.join("projects"))?;
    ensure!(
        tables.as_object().is_some_and(|m| m.len() == 3),
        "Expected three restored projects"
    );
    report["wall_seconds"] = (start.elapsed().as_millis() as f64 / 1000.).into();
    report["edition"] = "rust".into();
    report["offline_inference"] = inference;
    Ok((report, tables))
}

pub(super) fn run(root: &Path, dir: &Path) -> Result<Value> {
    ensure!(
        cfg!(windows),
        "Windows release verification requires Windows"
    );
    // Do not canonicalize these paths. NSIS /D requires an ordinary drive path.
    let dir = std::path::absolute(dir)?;
    let sums = validate_sums(&dir)?;
    let temporary = tempfile::Builder::new().prefix("tf-release-").tempdir()?;
    let scratch = std::path::absolute(temporary.path())?;
    let portable = scratch.join("portable");
    package::unpack(&dir.join(PORTABLE), &portable)?;
    let app = Sandbox {
        scratch: &scratch,
        dir: &portable,
    };
    let (report, tables) = studio(root, &app, false).context("Portable Studio distribution")?;
    // Compare pristine Studio files before CLI checks write example exports.
    let installed = if sums.contains_key(SETUP) {
        installer::check(root, &dir.join(SETUP), &scratch, &portable, &tables)
            .context("Installed Studio distribution")?
    } else {
        Value::Null
    };
    let mut cli = if sums.contains_key(COMPUTE) {
        let compute = scratch.join("compute");
        package::unpack(&dir.join(COMPUTE), &compute)?;
        let env = Sandbox {
            scratch: &scratch,
            dir: &compute,
        };
        manuals::check(&env, None, false)?;
        compute::check(&env, models::check(&env)?).context("Standalone Compute distribution")?
    } else {
        compute::check(&app, report["offline_inference"].clone())
            .context("Studio's bundled Compute")?
    };
    cli["archive"] = if sums.contains_key(COMPUTE) {
        COMPUTE
    } else {
        PORTABLE
    }
    .into();
    ensure!(
        digest(&portable.join("term-share.wasm"))? == cli["plugin"]["sha256"],
        "Desktop and CLI plugins differ"
    );
    Ok(
        json!({"sha256":sums,"cli":cli,"portable":report,"installed":installed,"verified_seed_tables":tables}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_modified_and_duplicate_checksum_records() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let dir = folder.path();
        for item in ARTIFACTS {
            fs::write(dir.join(item), b"example")?;
        }
        let text = manifest(&hashes(dir, &ARTIFACTS)?);
        let file = dir.join("SHA256SUMS");
        fs::write(&file, &text)?;
        validate_sums(dir)?;
        fs::write(&file, format!("{text}{text}"))?;
        assert!(validate_sums(dir).is_err());
        fs::write(&file, text)?;
        fs::write(dir.join(PORTABLE), b"modified")?;
        assert!(validate_sums(dir).is_err());
        Ok(())
    }
    #[test]
    fn manifest_selects_only_requested_packages_even_with_old_outputs() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let dir = folder.path();
        let file = dir.join("SHA256SUMS");
        for name in ARTIFACTS {
            fs::write(dir.join(name), name)?;
        }
        for names in [
            &[PORTABLE][..],
            &[PORTABLE, COMPUTE],
            &[PORTABLE, SETUP],
            &ARTIFACTS,
        ] {
            let selected = hashes(dir, names)?;
            fs::write(&file, manifest(&selected))?;
            assert_eq!(validate_sums(dir)?, selected);
        }
        fs::write(&file, manifest(&hashes(dir, &[COMPUTE, SETUP])?))?;
        assert!(validate_sums(dir).is_err());
        fs::write(&file, manifest(&hashes(dir, &ARTIFACTS)?))?;
        fs::remove_file(dir.join(COMPUTE))?;
        assert!(validate_sums(dir).is_err());
        Ok(())
    }
    #[test]
    fn diagnostics_require_native_engine_and_complete_analysis() -> Result<()> {
        let mut report = json!({"version":VERSION,"engine":"textflow-compute","projects":3,
            "nodes":63,"profiles":7,"documents":240,"stat_documents":18,"token_count":12,
            "stat_tables":{"frequency_table":4,"term_document_table":4,"term_year_table":1,"filtered_documents":18}});
        for table in ANALYSIS_TABLES {
            report["stat_tables"][table] = 1.into();
        }
        validate_diagnostic(&report)?;
        report["engine"] = "wrong".into();
        assert!(validate_diagnostic(&report).is_err());
        report["engine"] = "textflow-compute".into();
        report["stat_tables"]["keyword_result"] = 0.into();
        assert!(validate_diagnostic(&report).is_err());
        Ok(())
    }
}
