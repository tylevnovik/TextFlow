//! The production database is never used. Even the competing writers below
//! invoke the real CLI in two disposable worktrees under a fresh Git directory.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Barrier,
    thread,
};

struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    other: PathBuf,
}

fn command(dir: &Path, bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir);
    for key in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "TEXTFLOW_AGENT",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join(".unused-test-config"));
    cmd
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = command(dir, "git")
        .args([
            "-c",
            "user.name=Board Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=disabled-hooks",
        ])
        .args(args)
        .output()?;
    ensure!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

impl Repo {
    fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("本地 board");
        let other = tmp.path().join("linked");
        fs::create_dir_all(root.join("tools/native-dist"))?;
        for f in [
            "Cargo.toml",
            "tools/native-dist/Cargo.toml",
            "textflow.config.json",
        ] {
            fs::write(root.join(f), "")?;
        }
        git(&root, &["init", "-b", "primary"])?;
        git(&root, &["add", "."])?;
        git(&root, &["commit", "-m", "fixture"])?;
        git(&root, &["worktree", "add", "-b", "secondary", "../linked"])?;
        Ok(Self {
            _tmp: tmp,
            root,
            other,
        })
    }
}

fn execute(dir: &Path, actor: &str, args: &[&str]) -> Output {
    let mut cmd = command(dir, env!("CARGO_BIN_EXE_textflow-xtask"));
    if !actor.is_empty() {
        cmd.env("TEXTFLOW_AGENT", actor);
    }
    cmd.args(["board", "--json"]).args(args).output().unwrap()
}

fn ok(dir: &Path, actor: &str, args: &[&str]) -> Value {
    let out = execute(dir, actor, args);
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn fails(dir: &Path, actor: &str, args: &[&str], message: &str) {
    let out = execute(dir, actor, args);
    assert!(
        !out.status.success()
            && out.stdout.is_empty()
            && String::from_utf8_lossy(&out.stderr).contains(message),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn race(a: &Path, b: &Path, first: &str, second: &str) -> [Output; 2] {
    let gate = Barrier::new(2);
    thread::scope(|s| {
        let one = s.spawn(|| {
            gate.wait();
            execute(a, "A", &["claim", first])
        });
        gate.wait();
        let two = execute(b, "B", &["claim", second]);
        [one.join().unwrap(), two]
    })
}

#[test]
fn linked_worktrees_serialize_claims_edits_and_handoffs() -> Result<()> {
    let repo = Repo::new()?;
    let a = &repo.root;
    let b = &repo.other;
    let paths = ok(a, "", &["paths"]);
    assert_eq!(paths, ok(b, "", &["paths"]));
    assert_eq!(ok(a, "", &[])["tasks"], json!([]));
    ok(
        a,
        "A",
        &[
            "add",
            "同步表格",
            "--module",
            "files",
            "--accept",
            "rows",
            "--scope",
            "src/表格.rs",
            "--planned",
        ],
    );
    let results = race(a, b, "TF-001", "TF-001");
    assert_eq!(results.iter().filter(|o| o.status.success()).count(), 1);
    let record = ok(b, "", &["show", "tf-1"]);
    assert_eq!(record["revision"], 2);
    let task = &record["tasks"][0];
    let (winner, loser, owner, peer) = if results[0].status.success() {
        (a, b, "A", "B")
    } else {
        (b, a, "B", "A")
    };
    assert_eq!(task["branch"], git(winner, &["branch", "--show-current"])?);
    assert_eq!(task["owner"], owner);
    assert_eq!(task["base"], git(winner, &["rev-parse", "HEAD"])?);
    fails(loser, peer, &["update", "TF-001", "stale"], "held by");
    fails(
        winner,
        owner,
        &["update", "TF-001", "stale", "--if-version", "1"],
        "expected 1",
    );
    ok(
        winner,
        owner,
        &["blocked", "TF-001", "need a sample", "--if-version", "2"],
    );
    fails(
        winner,
        owner,
        &["done", "TF-001", "--evidence", "bad"],
        "Cannot apply",
    );
    ok(winner, owner, &["resume", "TF-001", "sample ready"]);
    ok(winner, owner, &["release", "TF-001", "hand off"]);
    ok(loser, peer, &["claim", "TF-001"]);
    ok(
        loser,
        peer,
        &[
            "review",
            "TF-001",
            "--commit",
            "HEAD",
            "--evidence",
            "rows match",
        ],
    );
    let accepted = ok(winner, owner, &["done", "TF-001", "--evidence", "verified"]);
    assert_eq!(accepted["revision"], 8);
    let done = &accepted["tasks"][0];
    assert_eq!(done["history"].as_array().unwrap().len(), 8);
    assert_eq!(done["history"][4]["note"], "hand off");
    assert_eq!(done["status"], "done");
    assert_eq!(done["owner"], peer);
    assert_eq!(done["commit"], git(loser, &["rev-parse", "HEAD"])?);
    assert_eq!(ok(b, "", &[]), accepted);
    for tree in [a, b] {
        assert_eq!(git(tree, &["status", "--porcelain"])?, "");
    }
    Ok(())
}

#[test]
fn scope_coverage_and_dependencies_are_checked_before_reserving() -> Result<()> {
    let repo = Repo::new()?;
    let a = &repo.root;
    let b = &repo.other;
    let add = |scope: &str| {
        ok(
            a,
            "A",
            &[
                "add", scope, "--module", "core", "--scope", scope, "--accept", "ok",
            ],
        );
    };
    add("src/graph");
    add("Src\\graph\\plan.rs#compile");
    let results = race(a, b, "TF-001", "TF-002");
    assert_eq!(results.iter().filter(|r| r.status.success()).count(), 1);
    let (winner, loser, actor) = if results[0].status.success() {
        ("TF-001", "TF-002", "A")
    } else {
        ("TF-002", "TF-001", "B")
    };
    let task = |id: &str| ok(a, "", &["show", id])["tasks"][0].clone();
    assert_eq!(task(loser)["conflicts"], json!([winner]));
    ok(a, actor, &["blocked", winner, "waiting"]);
    fails(b, "peer", &["claim", loser], "overlaps");
    ok(a, actor, &["resume", winner, "go"]);
    ok(a, actor, &["review", winner, "--evidence", "submitted"]);
    fails(b, "peer", &["claim", loser], "overlaps");
    ok(a, actor, &["done", winner, "--evidence", "passed"]);
    ok(
        b,
        "B",
        &[
            "plan",
            loser,
            "--depends-on",
            winner,
            "--scope",
            "src/graph/plan.rs#compile",
            "--priority",
            "P1",
            "--plan",
            "prepare",
        ],
    );
    ok(b, "B", &["claim", loser]);
    fails(
        a,
        actor,
        &["reopen", winner, "regression"],
        "already relies",
    );
    add("src/graph/plan.rs#emit");
    add("src/graph/plan.rs");
    add("src/graph_extra");
    assert_eq!(task("TF-004")["conflicts"], json!([loser]));
    assert_eq!(
        ok(a, "", &["list", "--ready", "--module", "core"])["tasks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    ok(a, "C", &["claim", "TF-003"]);
    fails(
        a,
        "C",
        &["edit", "TF-003", "--scope", "src/graph"],
        "overlaps",
    );
    assert_eq!(task("TF-003")["scope"], json!(["src/graph/plan.rs#emit"]));
    ok(b, "B", &["edit", "TF-005", "--depends-on", "TF-003,TF-004"]);
    assert_eq!(task("TF-005")["waiting_on"], json!(["TF-003", "TF-004"]));
    fails(b, "B", &["claim", "TF-005"], "waiting for");
    fails(
        b,
        "B",
        &["edit", "TF-004", "--depends-on", "TF-005"],
        "cycle",
    );
    fails(
        b,
        "B",
        &["edit", "TF-005", "--depends-on", "TF-005"],
        "cycle",
    );
    fails(
        b,
        "B",
        &["edit", "TF-005", "--depends-on", "TF-999"],
        "Unknown task",
    );
    ok(b, "B", &["edit", "TF-005", "--clear-deps"]);
    assert_eq!(task("TF-005")["ready"], true);
    Ok(())
}

#[test]
fn snapshots_are_disposable_and_never_execute_user_text() -> Result<()> {
    let repo = Repo::new()?;
    let a = &repo.root;
    let b = &repo.other;
    let paths = ok(a, "", &["export"]);
    let html = PathBuf::from(paths["html"].as_str().unwrap());
    let script = PathBuf::from(paths["updates"].as_str().unwrap());
    let md = PathBuf::from(paths["markdown"].as_str().unwrap());
    let payload = "反馈 </script><img src=x onerror=alert(1)> [x](file:///private)";
    // A directory simulates an unavailable destination even for a privileged CI user.
    assert!(
        html.canonicalize()?
            .starts_with(a.join(".git").canonicalize()?)
    );
    fs::remove_file(&html)?;
    fs::create_dir(&html)?;
    let partial = execute(
        b,
        "agent",
        &[
            "add",
            payload,
            "--module",
            "xtask",
            "--scope",
            "tools/xtask",
            "--accept",
            "checked",
            "--claim",
        ],
    );
    assert!(partial.status.success());
    assert!(String::from_utf8_lossy(&partial.stderr).contains("board export"));
    assert_eq!(ok(a, "", &[])["revision"], 1);
    fs::remove_dir(&html)?;
    ok(a, "", &["export"]);
    let page = fs::read_to_string(&html)?;
    assert!(page.contains("\\u003c/script\\u003e") && !page.contains(payload));
    assert!(!fs::read_to_string(&md)?.contains("<img"));
    let update = fs::read_to_string(&script)?;
    let data = update
        .strip_prefix("window.receiveTextFlowBoard(")
        .unwrap()
        .trim()
        .strip_suffix(");")
        .unwrap();
    let snapshot: Value = serde_json::from_str(data)?;
    assert_eq!(snapshot, ok(b, "", &[]));
    assert_eq!(snapshot["tasks"][0]["title"], payload);
    fs::write(&md, "edited outside the board")?;
    ok(a, "", &["export"]);
    assert!(!fs::read_to_string(&md)?.contains("edited outside"));
    assert_eq!(fs::read_to_string(&script)?, update);
    Ok(())
}

#[test]
fn preconditions_invalid_revisions_and_non_source_paths_fail_closed() -> Result<()> {
    let repo = Repo::new()?;
    let a = &repo.root;
    fails(
        a,
        "",
        &["add", "unowned", "--module", "sdk"],
        "TEXTFLOW_AGENT",
    );
    fails(a, "writer", &["add", "no module"], "--module");
    fails(
        a,
        "writer",
        &[
            "add",
            "prior",
            "--module",
            "sdk",
            "--completed",
            "nonexistent-ref",
            "--evidence",
            "ok",
        ],
        "Unknown local commit",
    );
    for scope in [
        "../outside",
        "/absolute",
        "src/../../external",
        "C:\\outside",
        "target/generated",
        "src/*",
        ".GIT/config",
        "deprecated/a",
    ] {
        fails(
            a,
            "writer",
            &["add", "invalid", "--module", "sdk", "--scope", scope],
            "repository-relative",
        );
    }
    assert_eq!(ok(a, "", &[])["revision"], 0);
    ok(a, "writer", &["add", "future", "--module", "sdk"]);
    fails(a, "writer", &["claim", "TF-001"], "--accept");
    let prior = ok(
        a,
        "writer",
        &[
            "add",
            "prior",
            "--module",
            "sdk",
            "--completed",
            "HEAD",
            "--evidence",
            "stored evidence",
        ],
    );
    assert_eq!(prior["tasks"][0]["status"], "done");
    assert_eq!(prior["tasks"][0]["history"].as_array().unwrap().len(), 1);
    let reopened = ok(a, "writer", &["reopen", "TF-002", "new evidence"]);
    assert!(reopened["tasks"][0]["commit"].is_null());
    assert_eq!(reopened["tasks"][0]["status"], "planned");
    assert_eq!(ok(a, "", &["list", "--ready"])["tasks"], json!([]));
    assert_eq!(ok(a, "", &[])["revision"], 3);
    Ok(())
}
