use anyhow::Result;
use clap::{CommandFactory, Parser, Subcommand};
use std::{env, ffi::OsString};
use textflow_xtask::{
    architecture, board, build,
    common::{cargo, checked},
    config, cpu, keywords, nodes, replay, semantic, sources, validation, wiki,
};

#[derive(Parser)]
#[command(
    name = "cargo xtask",
    bin_name = "cargo xtask",
    about = "Build, test and maintain TextFlow from the checkout root"
)]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Check the product version, catalog and samples without writing.
    #[command(alias = "config:check")]
    ConfigCheck,
    /// Update the workspace and catalog to match textflow.config.json.
    #[command(alias = "config:sync")]
    ConfigSync,
    /// Check local dependencies and pins, or inspect a task's impact before editing.
    Architecture(architecture::Args),
    /// Track tasks, write scopes and handoffs across this repository's worktrees.
    Board(board::Args),
    /// Launch Studio with the local inference worker.
    Dev,
    /// Package portable Studio for Windows x64. Optional editions are opt-in.
    Build(build::Args),
    /// Compile Compute and its inference worker without packaging.
    #[command(alias = "build:compute")]
    BuildCompute,
    /// Check formatting and Clippy for the workspace and maintenance tools.
    Lint,
    /// Run the complete application workspace test suite.
    #[command(alias = "test:desktop")]
    TestDesktop,
    /// Test release tools, acceptance checks, benchmarks and Wiki conversion.
    #[command(alias = "test:tools")]
    TestTools,
    /// Exercise project, migration, plugin and workflow integration tests.
    #[command(alias = "test:workflows")]
    TestWorkflows(validation::Workflows),
    /// Capture a GPUI interaction replay in a fresh workspace.
    #[command(alias = "smoke:desktop:real")]
    Smoke(validation::Smoke),
    /// Verify all published files in the current release manifest.
    #[command(alias = "test:package")]
    TestPackage(build::Output),
    /// Render documentation into a local Wiki checkout.
    Wiki(wiki::Args),
    /// Verify the 63 articles and optionally compare saved source HTML.
    VerifyConsumerSource(sources::ConsumerArgs),
    /// Verify workshop CSVs offline, from HTML files or online.
    VerifyWorkshopSources(sources::WorkshopArgs),
    /// Compare an archived GPUI plugin run with released Compute binaries.
    VerifyExtensionReplay(replay::Args),
    VerifySemanticRelease(semantic::Args),
    VerifyNodeSemantic(nodes::Args),
    /// Benchmark keyword and similarity algorithms on pinned corpora.
    BenchmarkKeywords(keywords::benchmark::Args),
    /// Convert aggregate benchmark reports into a new CSV.
    SummarizeKeywords(keywords::summarize::Args),
    /// Compare quality across inference backends and batch sizes.
    CompareCpu(cpu::main::Args),
    /// Prepare a local evaluation set outside the repository.
    CpuSamples(cpu::samples::Args),
    /// Measure worker throughput on the same inputs as compare-cpu.
    CpuThroughput(cpu::throughput::Args),
    /// Tune per-backend thread and batch settings.
    CpuTune(cpu::tune::Args),
}

const TOOLS: &str = "tools/xtask/Cargo.toml";

fn lint() -> Result<()> {
    architecture::run(Default::default())?;
    for manifest in ["Cargo.toml", TOOLS] {
        checked(cargo().args(["fmt", "--manifest-path", manifest, "--all", "--", "--check"]))?;
        checked(cargo().args([
            "clippy",
            "--locked",
            "--manifest-path",
            manifest,
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ]))?;
    }
    Ok(())
}

fn test_tools() -> Result<()> {
    for manifest in [
        "tools/native-notices/Cargo.toml",
        "tools/inference-bench/worker/Cargo.toml",
        TOOLS,
    ] {
        checked(cargo().args(["test", "--locked", "--manifest-path", manifest]))?;
    }
    Ok(())
}

// Accept the existing PowerShell switch spellings in release/replay recipes.
// Derive the mapping from clap so both interfaces keep exactly the same flags.
fn arguments(mut args: Vec<OsString>) -> Vec<OsString> {
    let Some(task) = args.get(1).and_then(|s| s.to_str()) else {
        return args;
    };
    if !matches!(
        task,
        "build" | "smoke" | "smoke:desktop:real" | "test-workflows" | "test:workflows"
    ) {
        return args;
    }
    let cli = Cli::command();
    if let Some(sub) = cli.find_subcommand(task) {
        for arg in &mut args[2..] {
            let Some(name) = arg.to_str().and_then(|s| s.strip_prefix('-')) else {
                continue;
            };
            if let Some(long) = sub
                .get_arguments()
                .filter_map(|arg| arg.get_long())
                .find(|long| long.replace('-', "").eq_ignore_ascii_case(name))
            {
                *arg = format!("--{long}").into();
            }
        }
    }
    args
}

fn main() -> Result<()> {
    match Cli::parse_from(arguments(env::args_os().collect())).task {
        Task::Architecture(args) => architecture::run(args),
        Task::Board(args) => board::run(args),
        Task::ConfigCheck => config::run(false),
        Task::ConfigSync => config::run(true),
        Task::Dev => build::dev(),
        Task::Build(args) => {
            config::run(false)?;
            build::release(args)
        }
        Task::BuildCompute => build::compute(),
        Task::Lint => lint(),
        Task::TestDesktop => {
            checked(cargo().args(["test", "--locked", "--workspace", "--all-features"]))
        }
        Task::TestTools => test_tools(),
        Task::TestWorkflows(args) => validation::workflows(args),
        Task::Smoke(args) => validation::smoke(args),
        Task::TestPackage(output) => build::verify(output),
        Task::Wiki(args) => wiki::run(args),
        Task::VerifyConsumerSource(args) => sources::consumer(args),
        Task::VerifyWorkshopSources(args) => sources::workshop(args),
        Task::VerifyExtensionReplay(args) => replay::run(args),
        Task::VerifySemanticRelease(args) => semantic::run(args),
        Task::VerifyNodeSemantic(args) => nodes::run(args),
        Task::BenchmarkKeywords(args) => keywords::benchmark::run(args),
        Task::SummarizeKeywords(args) => keywords::summarize::run(args),
        Task::CompareCpu(args) => cpu::main::run(args),
        Task::CpuSamples(args) => cpu::samples::run(args),
        Task::CpuThroughput(args) => cpu::throughput::run(args),
        Task::CpuTune(args) => cpu::tune::run(args),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_tree_and_optional_release_switches() {
        Cli::command().debug_assert();
        let parse = |text: &str| {
            Cli::try_parse_from(arguments(
                text.split_whitespace().map(OsString::from).collect(),
            ))
        };
        assert!(parse("xtask board").is_ok());
        assert!(parse("xtask board claim TF-001 --agent worker --if-version 2 --json").is_ok());
        assert!(parse("xtask board blocked TF-002").is_err());
        assert!(parse("xtask architecture").is_ok());
        assert!(parse("xtask architecture --write").is_ok());
        assert!(parse("xtask architecture --for core apps/native --for neural --json").is_ok());
        assert!(parse("xtask architecture --for").is_err());
        assert!(parse("xtask architecture --json").is_err());
        assert!(parse("xtask architecture --for core --write").is_err());
        assert!(parse("xtask build").is_ok());
        assert!(parse("xtask build -Installer -MakeNSIS file.exe -StandaloneCompute").is_ok());
        assert!(parse("xtask build -MakeNSIS file.exe").is_err());
        assert!(parse("xtask build --unknown").is_err());
        for command in ["build", "test-package"] {
            assert!(parse(&format!("xtask {command} --output-dir dist/checked")).is_ok());
            assert!(parse(&format!("xtask {command} --output-dir")).is_err());
        }
        assert!(parse("xtask smoke -ApplicationRoot app -ReleaseCapture -CoachLabsOnly").is_ok());
        assert!(parse("xtask test-workflows -ApplicationRoot app -ReleaseTests").is_ok());
    }
}
