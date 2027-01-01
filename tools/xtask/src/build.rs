//! Development and Windows distribution builds. All overrides are child-local.
use crate::common::{cargo, checked, root};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
mod corners;

pub(crate) fn studio_shaders(_command: &mut Command) -> Result<()> {
    #[cfg(windows)]
    corners::configure(_command)?;
    Ok(())
}

const WINDOWS: &str = "x86_64-pc-windows-msvc";
const WASM: &str = "wasm32-unknown-unknown";

#[derive(clap::Args, Debug)]
pub struct Output {
    /// Release directory containing the archives and SHA256SUMS (default: dist/native).
    #[arg(long, value_name = "DIRECTORY")]
    output_dir: Option<PathBuf>,
}

impl Output {
    fn path(&self) -> Result<Option<PathBuf>> {
        Ok(self
            .output_dir
            .as_ref()
            .map(std::path::absolute)
            .transpose()?)
    }
}

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(flatten)]
    output: Output,
    /// Also produce the Windows setup executable.
    #[arg(long)]
    installer: bool,
    /// Also produce the standalone Compute ZIP.
    #[arg(long)]
    standalone_compute: bool,
    /// Path to NSIS 3's makensis.exe.
    #[arg(long, requires = "installer")]
    make_nsis: Option<PathBuf>,
}

pub fn target_dir() -> PathBuf {
    root().join(
        env::var_os("CARGO_TARGET_DIR")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "target".into()),
    )
}

pub fn resources() -> Result<PathBuf> {
    let data = root().join("resources");
    for file in [
        "native-catalog.json",
        "bundled_sample_workspace/bundled_workspace.json",
        "bundled_sample_workspace/blank/project.db.gz",
        "bundled_sample_workspace/blank/project.json",
        "coach/transport.csv",
        "coach/batteries.csv",
        "coach/institutions.csv",
        "coach/consumer.csv",
    ] {
        ensure!(
            data.join(file).is_file(),
            "Missing native resource resources/{file}. Check the source checkout."
        );
    }
    Ok(data)
}

pub fn dev() -> Result<()> {
    let data = resources()?;
    for args in [
        ["build", "--locked", "-p", "textflow-infer"],
        ["run", "--locked", "-p", "textflow-studio"],
    ] {
        let mut cmd = cargo();
        if args[1..].contains(&"textflow-studio") {
            studio_shaders(&mut cmd)?;
        }
        checked(cmd.args(args).env("TEXTFLOW_NATIVE_RESOURCES", &data))?;
    }
    Ok(())
}

pub fn plugin() -> Result<PathBuf> {
    let sdk = target_dir().join("plugin-sdk");
    checked(
        cargo()
            .args([
                "build",
                "--locked",
                "--manifest-path",
                "plugins/rust/Cargo.toml",
                "--target-dir",
            ])
            .arg(&sdk)
            .args(["--release", "--target", WASM, "-p", "term-share"]),
    )?;
    let wasm = sdk.join(WASM).join("release/term_share.wasm");
    ensure!(wasm.is_file(), "Missing compiled plugin {}", wasm.display());
    Ok(wasm)
}

fn native_build(studio: bool, wasm: &Path) -> Command {
    let mut cmd = cargo();
    cmd.args([
        "build",
        "--locked",
        "--release",
        "--target",
        WINDOWS,
        "--target-dir",
    ])
    .arg(target_dir())
    .args(["-p", "textflow-compute", "-p", "textflow-infer"])
    .env("TEXTFLOW_TEST_WASM", wasm);
    if studio {
        cmd.args(["-p", "textflow-studio"]);
    }

    // Cargo picks the first available source of flags. Preserve its contents
    // and link the same static CRT into the binaries, SQLite and zstd.
    let encoded = "CARGO_ENCODED_RUSTFLAGS";
    let key = [encoded, "RUSTFLAGS"]
        .into_iter()
        .find(|key| env::var_os(key).is_some())
        .unwrap_or("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS");
    let mut flags = env::var_os(key).unwrap_or_default();
    if !flags.is_empty() {
        flags.push(if key == encoded { "\x1f" } else { " " });
    }
    flags.push("-Ctarget-feature=+crt-static");
    cmd.env(key, flags);
    cmd
}

fn binaries(studio: bool, wasm: &Path) -> Result<PathBuf> {
    let mut cmd = native_build(studio, wasm);
    if studio {
        studio_shaders(&mut cmd)?;
    }
    checked(&mut cmd)?;
    let bin = target_dir().join(WINDOWS).join("release");
    println!("Native release binaries are in {}", bin.display());
    Ok(bin)
}

pub fn compute() -> Result<()> {
    binaries(false, &plugin()?)?;
    Ok(())
}

fn find_nsis() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .filter(|p| !p.as_os_str().is_empty())
        .chain(env::var_os("ProgramFiles(x86)").map(|dir| PathBuf::from(dir).join("NSIS")))
        .chain(env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs/NSIS")))
        .map(|dir| dir.join("makensis.exe"))
        .find(|path| path.is_file())
}

impl Args {
    fn nsis(&self) -> Result<Option<PathBuf>> {
        if !self.installer {
            return Ok(None);
        }
        let file = self
            .make_nsis
            .clone()
            .or_else(find_nsis)
            .context("Install NSIS 3 or specify --make-nsis <path to makensis.exe>")?;
        ensure!(file.is_file(), "Missing NSIS executable {}", file.display());
        Ok(Some(std::path::absolute(file)?))
    }

    fn editions(&self) -> &'static [&'static str] {
        if self.standalone_compute {
            &["studio", "compute"]
        } else {
            &["studio"]
        }
    }
}

fn distribution(command: &str) -> Command {
    let mut cmd = cargo();
    cmd.args([
        "run",
        "--locked",
        "--release",
        "-p",
        "textflow-dist",
        "--",
        command,
    ]);
    cmd
}

pub fn verify(output: Output) -> Result<()> {
    let mut cmd = distribution("verify");
    if let Some(dir) = output.path()? {
        cmd.arg(dir);
    }
    checked(&mut cmd)
}

pub fn release(args: Args) -> Result<()> {
    let output = args.output.path()?;
    let nsis = args.nsis()?;
    let wasm = plugin()?;
    let bin = binaries(true, &wasm)?;
    let work = tempfile::Builder::new()
        .prefix("native-stage-")
        .tempdir_in(target_dir())?;
    for kind in args.editions() {
        checked(
            cargo()
                .args([
                    "run",
                    "--locked",
                    "--manifest-path",
                    "tools/native-notices/Cargo.toml",
                    "--",
                    "--root",
                ])
                .arg(root())
                .args(["--edition", kind, "--output"])
                .arg(work.path().join(format!("{kind}.txt")))
                .env("TEXTFLOW_TEST_WASM", &wasm),
        )?;
    }
    let mut package = distribution("package");
    package
        .arg(work.path())
        .arg(bin)
        .arg(&wasm)
        .env("TEXTFLOW_TEST_WASM", &wasm);
    if let Some(dir) = output {
        package.arg("--output-dir").arg(dir);
    }
    if let Some(file) = nsis {
        package.arg("--installer").arg(file);
    }
    if args.standalone_compute {
        package.arg("--standalone-compute");
    }
    checked(&mut package)?;
    // The release workflow exercises this exact staged tree after packaging.
    println!(
        "Staged application: {}",
        work.keep().join("studio").display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Build {
        #[command(flatten)]
        args: Args,
    }

    #[test]
    fn optional_packages_are_independent_and_nsis_is_opt_in() -> Result<()> {
        let defaults = Build::try_parse_from(["build"])?.args;
        assert_eq!(defaults.editions(), ["studio"]);
        assert!(defaults.nsis()?.is_none());
        let standalone = Build::try_parse_from(["build", "--standalone-compute"])?.args;
        assert_eq!(standalone.editions(), ["studio", "compute"]);
        assert!(standalone.nsis()?.is_none());
        assert!(Build::try_parse_from(["build", "--make-nsis", "tool"]).is_err());
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("with space.exe");
        let installer = Build::try_parse_from([
            "build",
            "--installer",
            "--make-nsis",
            path.to_str().unwrap(),
        ])?
        .args;
        assert_eq!(installer.editions(), ["studio"]);
        assert!(installer.nsis().is_err());
        std::fs::write(&path, [])?;
        assert_eq!(installer.nsis()?, Some(path));
        Ok(())
    }

    #[test]
    fn both_builds_include_inference_and_static_runtime() {
        for studio in [false, true] {
            let cmd = native_build(studio, Path::new("term-share.wasm"));
            let args: Vec<_> = cmd.get_args().collect();
            for value in [
                "--locked",
                "--release",
                WINDOWS,
                "textflow-compute",
                "textflow-infer",
            ] {
                assert!(args.contains(&std::ffi::OsStr::new(value)));
            }
            assert_eq!(
                args.contains(&std::ffi::OsStr::new("textflow-studio")),
                studio
            );
            assert!(cmd.get_envs().any(|(key, value)| {
                key.to_string_lossy().ends_with("RUSTFLAGS")
                    && value.is_some_and(|v| {
                        v.to_string_lossy()
                            .ends_with("-Ctarget-feature=+crt-static")
                    })
            }));
        }
    }
}
