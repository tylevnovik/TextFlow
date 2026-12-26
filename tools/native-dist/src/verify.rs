//! Test the exact shipping archives and installer, without an installed model,
//! outside dependencies on PATH or any access to an existing TextFlow workspace.
use super::*;
use std::time::Instant;
mod compute;
mod installer;
mod manuals;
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
    let sums = hashes(dir)?;
    let path = dir.join("SHA256SUMS");
    ensure!(path.symlink_metadata()?.is_file(), "Invalid checksum file");
    ensure!(
        fs::read_to_string(path)?.replace("\r\n", "\n") == manifest(&sums),
        "SHA256SUMS must match exactly the three native release artifacts"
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
    manuals::check(env, true, installed)?;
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
    let [setup, studio_zip, cli_zip] = names();
    let temporary = tempfile::Builder::new().prefix("tf-release-").tempdir()?;
    let scratch = std::path::absolute(temporary.path())?;
    let portable = scratch.join("portable");
    let compute = scratch.join("compute");
    package::unpack(&dir.join(cli_zip), &compute)?;
    package::unpack(&dir.join(studio_zip), &portable)?;
    let cli = compute::check(&Sandbox {
        scratch: &scratch,
        dir: &compute,
    })
    .context("Compute distribution")?;
    ensure!(
        digest(&portable.join("term-share.wasm"))? == cli["plugin"]["sha256"],
        "Desktop and CLI plugins differ"
    );
    let (report, tables) = studio(
        root,
        &Sandbox {
            scratch: &scratch,
            dir: &portable,
        },
        false,
    )
    .context("Portable Studio distribution")?;
    let installed = installer::check(root, &dir.join(setup), &scratch, &portable, &tables)
        .context("Installed Studio distribution")?;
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
        for item in names() {
            fs::write(dir.join(item), b"example")?;
        }
        let text = manifest(&hashes(dir)?);
        let file = dir.join("SHA256SUMS");
        fs::write(&file, &text)?;
        validate_sums(dir)?;
        fs::write(&file, format!("{text}{text}"))?;
        assert!(validate_sums(dir).is_err());
        fs::write(&file, text)?;
        fs::write(dir.join(&names()[0]), b"modified")?;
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
