//! Native workflow tests and GPUI capture. Keep the replay tree (including
//! diagnostics on failure) so the developer can inspect the resulting frames.
use crate::{
    build,
    common::{cargo, checked},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use walkdir::WalkDir;

#[derive(clap::Args)]
pub struct Workflows {
    /// Use resources, plugin and worker from a staged Studio installation.
    #[arg(long)]
    application_root: Option<PathBuf>,
    #[arg(long)]
    release_tests: bool,
}

#[derive(clap::Args)]
pub struct Smoke {
    /// Replay against a staged Studio installation.
    #[arg(long)]
    application_root: Option<PathBuf>,
    #[arg(long)]
    release_capture: bool,
    #[command(flatten)]
    modes: Modes,
}

// Declare the CLI switch together with the corresponding Studio capture
// argument. A single run always has a single scenario and fresh workspace.
macro_rules! replay_modes {
    ($($switch:ident => $flag:literal),+ $(,)?) => {
        #[derive(clap::Args)]
        #[group(multiple = false)]
        struct Modes {
            $(#[arg(long)] $switch: bool,)+
        }

        impl Modes {
            fn selected(&self) -> &'static str {
                $(if self.$switch { return $flag; })+
                "--exercise"
            }
        }
    };
}

replay_modes! {
    routes_only => "--branches",
    nodes_only => "--nodes",
    ports_only => "--ports",
    figures_only => "--figures",
    graph_scale_only => "--graph-scale",
    feedback_only => "--feedback",
    topics_only => "--topics",
    node_library_only => "--node-library",
    tutorial_only => "--tutorial",
    coach_only => "--coach",
    orb_only => "--orb",
    opening_only => "--opening",
    introduction_only => "--introduction",
    first_course_only => "--first-course",
    page_tours_only => "--page-tours",
    assistant_layers_only => "--assistant-layers",
    coach_tools_only => "--coach-tools",
    coach_paths_only => "--coach-paths",
    coach_labs_only => "--coach-labs",
    coach_search_only => "--coach-search",
    coach_manual_only => "--coach-manual",
    coach_manual_extra_only => "--coach-manual-extra",
    coach_index_only => "--coach-index",
    extensions_only => "--extensions",
    models_only => "--models",
    pickers_only => "--pickers",
    files_only => "--files",
    modals_only => "--modals",
    semantic_only => "--semantic",
}

impl Modes {
    fn needs_models(&self) -> bool {
        self.node_library_only || (self.needs_plugin() && !self.extensions_only)
    }

    fn needs_plugin(&self) -> bool {
        matches!(
            self.selected(),
            "--exercise" | "--extensions" | "--models" | "--semantic" | "--coach-labs"
        )
    }
}

fn binary(dir: &Path, name: &str) -> Result<PathBuf> {
    let file = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    ensure!(file.is_file(), "Missing executable {}", file.display());
    Ok(file)
}

fn profile(release: bool) -> PathBuf {
    build::target_dir().join(if release { "release" } else { "debug" })
}

fn resources(app: Option<&Path>) -> Result<PathBuf> {
    let Some(app) = app else {
        return build::resources();
    };
    let dir = app.join("resources");
    ensure!(
        dir.join("native-catalog.json").is_file(),
        "Missing packaged catalog in {}",
        dir.display()
    );
    Ok(dir)
}

fn plugin(app: Option<&Path>) -> Result<PathBuf> {
    let Some(app) = app else {
        return build::plugin();
    };
    let file = app.join("term-share.wasm");
    ensure!(file.is_file(), "Missing packaged plugin {}", file.display());
    Ok(file)
}

fn clear_settings(cmd: &mut Command) {
    for key in [
        "TEXTFLOW_WORKSPACE_ROOT",
        "TEXTFLOW_NATIVE_RESOURCES",
        "TEXTFLOW_TEST_WASM",
        "TEXTFLOW_MODEL_DIR",
        "TEXTFLOW_INFER_BIN",
    ] {
        cmd.env_remove(key);
    }
}

fn workflow_command(release: bool) -> Command {
    let mut cmd = cargo();
    clear_settings(&mut cmd);
    cmd.args(["test", "--locked", "-p", "textflow-core"]);
    for test in [
        "standalone",
        "native_samples",
        "migration",
        "wasm_plugins",
        "composition",
        "semantic_workflow",
        "keyword_workflow",
    ] {
        cmd.args(["--test", test]);
    }
    if release {
        cmd.arg("--release");
    }
    // Real external field data are opt-in and never bundled. Exercise the
    // sealed samples and SDK plugin on every workflow validation.
    cmd.args(["--", "--ignored", "--nocapture", "--skip", "field_cases::"]);
    cmd
}

pub fn workflows(args: Workflows) -> Result<()> {
    let app = args.application_root.map(std::path::absolute).transpose()?;
    let app = app.as_deref();
    let mut tests = workflow_command(args.release_tests);
    tests
        .env("TEXTFLOW_NATIVE_RESOURCES", resources(app)?)
        .env("TEXTFLOW_TEST_WASM", plugin(app)?);
    if env::var_os("TEXTFLOW_TEST_MODEL_SOURCE").is_some_and(|v| !v.is_empty()) {
        let worker = if let Some(package) = app {
            binary(package, "textflow-infer")?
        } else {
            let mut cmd = cargo();
            clear_settings(&mut cmd);
            cmd.args(["build", "--locked", "-p", "textflow-infer"]);
            if args.release_tests {
                cmd.arg("--release");
            }
            checked(&mut cmd)?;
            binary(&profile(args.release_tests), "textflow-infer")?
        };
        tests.env("TEXTFLOW_INFER_BIN", worker);
    }
    checked(&mut tests)
}

fn copy_tree(source: &Path, dest: &Path) -> Result<()> {
    ensure!(source.is_dir(), "Missing directory {}", source.display());
    for item in WalkDir::new(source).follow_root_links(false) {
        let item = item?;
        let target = dest.join(item.path().strip_prefix(source)?);
        if item.file_type().is_dir() {
            fs::create_dir(target)?;
        } else {
            ensure!(
                item.file_type().is_file(),
                "Unexpected link or special file {}",
                item.path().display()
            );
            fs::copy(item.path(), target)?;
        }
    }
    Ok(())
}

fn route_request(replay: &Path) -> Result<PathBuf> {
    // The last operation in --branches runs the second preprocessing path.
    let mut latest = None;
    for item in WalkDir::new(replay.join("workspace/projects")).follow_root_links(false) {
        let item = item?;
        if item.file_type().is_file() && item.file_name() == "request.json.gz" {
            let candidate = (item.metadata()?.modified()?, item.into_path());
            if latest.as_ref().is_none_or(|prev| prev < &candidate) {
                latest = Some(candidate);
            }
        }
    }
    let (_, file) = latest.context("No archived route request was created")?;
    let fixture = replay.join("routes.json.gz");
    fs::copy(file, &fixture)?;
    Ok(fixture)
}

fn capture(cmd: &mut Command, replay: &Path, scenario: &str) -> Result<()> {
    let frames = replay.join("frames");
    let errors = replay.join("replay.err");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.show_window(0); // SW_HIDE, equivalent to Start-Process -WindowStyle Hidden
    }
    let status = cmd
        .current_dir(replay)
        .arg("--verify")
        .arg(&frames)
        .arg(scenario)
        .stdin(Stdio::null())
        .stdout(File::create_new(replay.join("replay.log"))?)
        .stderr(File::create_new(&errors)?)
        .status()?;
    if !status.success() || !frames.join("verified.txt").is_file() {
        let bytes = fs::read(errors)?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<_> = text.lines().rev().take(35).collect();
        for line in lines.into_iter().rev() {
            eprintln!("{line}");
        }
        bail!(
            "The GPUI interaction replay failed ({status}). Inspect {}",
            replay.display()
        );
    }
    Ok(())
}

pub fn smoke(args: Smoke) -> Result<()> {
    let replay = tempfile::Builder::new()
        .prefix("tf-replay-")
        .tempdir()?
        .keep();
    println!("Replay working directory: {}", replay.display());
    let app = args.application_root.map(std::path::absolute).transpose()?;
    let data = resources(app.as_deref())?;
    let workspace = replay.join("workspace");
    let wasm = args
        .modes
        .needs_plugin()
        .then(|| plugin(app.as_deref()))
        .transpose()?;
    let prepare = |cmd: &mut Command| {
        // Preserve capture options such as motion, scaling and backend probes.
        clear_settings(cmd);
        cmd.env("TEXTFLOW_WORKSPACE_ROOT", &workspace);
        if let Some(wasm) = &wasm {
            cmd.env("TEXTFLOW_TEST_WASM", wasm);
        }
        if app.is_none() {
            cmd.env("TEXTFLOW_NATIVE_RESOURCES", &data);
        }
    };
    let mut build = cargo();
    prepare(&mut build);
    build::studio_shaders(&mut build)?;
    build.args([
        "build",
        "--locked",
        "-p",
        "textflow-studio",
        "--features",
        "capture",
    ]);
    if args.release_capture {
        build.arg("--release");
    }
    if app.is_none() {
        build.args(["-p", "textflow-infer"]);
    }
    checked(&mut build)?;
    let mut program = binary(&profile(args.release_capture), "textflow-studio")?;
    let worker = if let Some(package) = &app {
        let worker = binary(package, "textflow-infer")?;
        // Exercise the same adjacent-file discovery as the shipped Studio.
        copy_tree(&data, &replay.join("resources"))?;
        if args.modes.needs_models() {
            copy_tree(
                &package.join("bundled-models"),
                &replay.join("bundled-models"),
            )?;
        }
        let staged = replay.join(format!("replay{}", env::consts::EXE_SUFFIX));
        fs::copy(program, &staged)?;
        program = staged;
        Some(worker)
    } else {
        None
    };

    let mut cmd = Command::new(program);
    prepare(&mut cmd);
    if let Some(worker) = &worker {
        cmd.env("TEXTFLOW_INFER_BIN", worker);
        #[cfg(windows)]
        {
            let windows = PathBuf::from(env::var_os("SystemRoot").context("Missing SystemRoot")?);
            cmd.env(
                "PATH",
                env::join_paths([windows.join("System32"), windows])?,
            );
        }
    }
    let scenario = args.modes.selected();
    capture(&mut cmd, &replay, scenario)?;
    if args.modes.routes_only {
        println!("Route request: {}", route_request(&replay)?.display());
    } else if scenario == "--exercise" {
        workflows(Workflows {
            application_root: app.clone(),
            release_tests: args.release_capture,
        })?;
        let mut verify = cargo();
        prepare(&mut verify);
        verify.env("TEXTFLOW_NATIVE_RESOURCES", &data);
        if let Some(worker) = worker {
            verify.env("TEXTFLOW_INFER_BIN", worker);
        }
        checked(verify.args([
            "run",
            "--locked",
            "-p",
            "textflow-core",
            "--example",
            "verify_projection",
            "--",
            "--with-replay",
        ]))?;
    }
    println!(
        "GPUI {scenario} passed. Screenshots: {}",
        replay.join("frames").display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        smoke: Smoke,
    }

    #[test]
    fn scenarios_use_the_expected_plugin_and_model_inputs() -> Result<()> {
        let defaults = Cli::try_parse_from(["smoke"])?.smoke;
        assert_eq!(defaults.modes.selected(), "--exercise");
        assert!(defaults.modes.needs_models() && defaults.modes.needs_plugin());
        for (flag, capture, wasm, models) in [
            ("--routes-only", "--branches", false, false),
            ("--opening-only", "--opening", false, false),
            ("--graph-scale-only", "--graph-scale", false, false),
            (
                "--coach-manual-extra-only",
                "--coach-manual-extra",
                false,
                false,
            ),
            ("--node-library-only", "--node-library", false, true),
            ("--extensions-only", "--extensions", true, false),
            ("--models-only", "--models", true, true),
            ("--semantic-only", "--semantic", true, true),
            ("--coach-labs-only", "--coach-labs", true, true),
        ] {
            let args = Cli::try_parse_from([
                "smoke",
                flag,
                "--application-root",
                "a b",
                "--release-capture",
            ])?
            .smoke;
            assert!(args.release_capture);
            assert_eq!(args.application_root, Some(PathBuf::from("a b")));
            assert_eq!(args.modes.selected(), capture);
            assert_eq!(args.modes.needs_models(), models);
            assert_eq!(args.modes.needs_plugin(), wasm);
        }
        assert!(Cli::try_parse_from(["smoke", "--opening-only", "--ports-only"]).is_err());
        Ok(())
    }

    #[test]
    fn workflow_suite_clears_user_settings_and_runs_ignored_tests() {
        let cmd = workflow_command(true);
        let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.ends_with(&[
            "--release",
            "--",
            "--ignored",
            "--nocapture",
            "--skip",
            "field_cases::"
        ]));
        assert_eq!(
            args.windows(2)
                .filter_map(|w| (w[0] == "--test").then_some(w[1]))
                .collect::<Vec<_>>(),
            [
                "standalone",
                "native_samples",
                "migration",
                "wasm_plugins",
                "composition",
                "semantic_workflow",
                "keyword_workflow"
            ]
        );
        for name in [
            "TEXTFLOW_WORKSPACE_ROOT",
            "TEXTFLOW_MODEL_DIR",
            "TEXTFLOW_INFER_BIN",
        ] {
            assert!(
                cmd.get_envs()
                    .any(|(key, value)| key == name && value.is_none())
            );
        }
    }

    #[test]
    fn packaged_resources_and_latest_route_are_copied_to_private_tree() -> Result<()> {
        let package = tempfile::tempdir()?;
        let replay = tempfile::tempdir()?;
        assert!(resources(Some(package.path())).is_err());
        let assets = package.path().join("resources");
        fs::create_dir(&assets)?;
        fs::write(assets.join("native-catalog.json"), "{}")?;
        let data = resources(Some(package.path()))?;
        let staged = replay.path().join("resources");
        copy_tree(&data, &staged)?;
        assert!(staged.join("native-catalog.json").is_file());
        let projects = replay.path().join("workspace/projects");
        fs::create_dir_all(&projects)?;
        assert!(route_request(replay.path()).is_err());
        for (i, name) in ["z", "a"].iter().enumerate() {
            let dir = projects.join(name);
            fs::create_dir(&dir)?;
            let path = dir.join("request.json.gz");
            fs::write(&path, name)?;
            File::options().write(true).open(&path)?.set_modified(
                std::time::UNIX_EPOCH
                    + std::time::Duration::from_secs(1_700_000_000 + 10 * i as u64),
            )?;
        }
        assert_eq!(fs::read_to_string(route_request(replay.path())?)?, "a");
        Ok(())
    }
}
