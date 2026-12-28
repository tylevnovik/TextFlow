use super::*;
use std::{thread, time::Duration};

const MARKER: &str = ".textflow-install.ini";
const UNINSTALLER: &str = "Uninstall.exe";
const SENTINEL: &str = "preserve this unrelated file";

// The NSIS test flag suppresses all real shortcuts and uninstall registry writes.
// /D is parsed as the full remaining command line, including any literal spaces.
fn setup(env: &Sandbox<'_>, exe: &Path, destination: &Path) -> Result<Command> {
    ensure!(
        destination.parent() == Some(env.scratch) && destination.is_absolute(),
        "Test installer destination must stay in scratch"
    );
    let mut cmd = env.command(exe, &["/S", "/TEST"])?;
    let path = to_utf8(destination)?;
    ensure!(
        !path.starts_with(r"\\?\") && !path.contains(['"', '\r', '\n']),
        "Expected a plain installation path"
    );
    let arg = format!("/D={path}");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(arg);
    }
    #[cfg(not(windows))]
    cmd.arg(arg);
    Ok(cmd)
}

fn check_marker(data: &[u8]) -> Result<()> {
    let text = if let Some(raw) = data.strip_prefix(&[0xff, 0xfe]) {
        let (pairs, remainder) = raw.as_chunks::<2>();
        ensure!(remainder.is_empty(), "Truncated install marker");
        let words = pairs
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        String::from_utf16(&words)?
    } else {
        std::str::from_utf8(data)?
            .trim_start_matches('\u{feff}')
            .to_owned()
    };
    let mut install = false;
    let mut fields = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            install = line == "[Install]";
            continue;
        }
        if install && let Some((key, value)) = line.split_once('=') {
            ensure!(
                fields.insert(key.trim(), value.trim()).is_none(),
                "Duplicate installation setting"
            );
        }
    }
    ensure!(
        fields.get("Product") == Some(&"com.textflow.studio.rust")
            && fields.get("Regression") == Some(&"1"),
        "Test installer produced an unexpected ownership marker"
    );
    Ok(())
}

fn compare(portable: &Path, dest: &Path, user: &BTreeSet<PathBuf>) -> Result<()> {
    check_marker(&fs::read(dest.join(MARKER))?)?;
    let files = file_list(portable)?;
    let mut expected = files.clone();
    expected.extend([PathBuf::from(MARKER), PathBuf::from(UNINSTALLER)]);
    expected.extend(user.iter().cloned());
    let actual = file_list(dest)?;
    ensure!(
        actual == expected,
        "Installer inventory mismatch: {:?}",
        actual
            .symmetric_difference(&expected)
            .take(10)
            .collect::<Vec<_>>()
    );
    for file in files {
        ensure!(
            digest(&dest.join(&file))? == digest(&portable.join(&file))?,
            "Installer content mismatch: {}",
            file.display()
        );
    }
    for file in user {
        ensure!(
            fs::read_to_string(dest.join(file))? == SENTINEL,
            "Reinstall changed user files"
        );
    }
    Ok(())
}

pub(super) fn check(
    source: &Path,
    exe: &Path,
    scratch: &Path,
    portable: &Path,
    expected_tables: &Value,
) -> Result<Value> {
    let env = Sandbox {
        scratch,
        dir: scratch,
    };
    let unrelated = scratch.join("unrelated");
    fs::create_dir(&unrelated)?;
    let sentinel = unrelated.join("user.txt");
    fs::write(&sentinel, SENTINEL)?;
    let denied = env.execute(setup(&env, exe, &unrelated)?, &[])?;
    ensure!(
        !denied.status.success()
            && fs::read_dir(&unrelated)?.count() == 1
            && fs::read_to_string(&sentinel)? == SENTINEL,
        "Installer failed to reject an unrelated directory"
    );

    let dest = scratch.join("安装 验证");
    fs::create_dir(&dest)?;
    env.success(setup(&env, exe, &dest)?, &[])?;
    compare(portable, &dest, &BTreeSet::new())?;
    let app = Sandbox {
        scratch,
        dir: &dest,
    };
    let (mut installed, tables) = studio(source, &app, true)?;
    ensure!(
        &tables == expected_tables,
        "Installed and portable teaching projects differ"
    );

    let user = BTreeSet::from([
        PathBuf::from("用户文件.txt"),
        PathBuf::from("keywords-windows-x64-local.csv"),
        PathBuf::from("resources/keep.txt"),
        Path::new(textflow_models::BUNDLED_DIR).join("bge-small-zh-v1.5/keep.txt"),
    ]);
    for file in &user {
        let path = dest.join(file);
        ensure!(!path.exists(), "Unexpected test filename collision");
        fs::write(path, SENTINEL)?;
    }
    // Reinstall must actually refresh application files, not just report success.
    fs::write(dest.join("COMPUTE.md"), "old manual")?;
    fs::write(dest.join(package::KEYWORD_CSV), "old benchmark")?;
    // Keep the file length intact to distinguish SHA-256 checks from inventory.
    let model = "bge-small-zh-v1.5";
    let config = dest
        .join(textflow_models::BUNDLED_DIR)
        .join(model)
        .join("config.json");
    let mut damaged = fs::read(&config)?;
    *damaged.first_mut().context("Empty model config")? ^= 1;
    fs::write(&config, damaged)?;
    let failed = app.execute(app.compute(&["--model-verify", model])?, &[])?;
    ensure!(
        !failed.status.success() && String::from_utf8_lossy(&failed.stderr).contains("SHA-256"),
        "Damaged bundled config did not fail hash verification"
    );
    env.success(setup(&env, exe, &dest)?, &[])?;
    compare(portable, &dest, &user)?;
    let restored = app.query(&["--model-verify", model], &[])?;
    ensure!(
        restored["status"]["state"] == "ready" && restored["status"]["bundled"] == true,
        "Reinstall failed to repair the bundled model"
    );
    models::empty(&app.models())?;

    env.success(env.command(&dest.join(UNINSTALLER), &["/S"])?, &[])?;
    let deadline = Instant::now() + Duration::from_secs(60);
    // The NSIS launcher returns before its temporary copy finishes. Files may
    // disappear between read_dir and metadata calls in the same inventory.
    loop {
        let remaining = file_list(&dest);
        if remaining.as_ref().is_ok_and(|left| left == &user) {
            break;
        }
        if Instant::now() >= deadline {
            let left = remaining?;
            bail!(
                "Unexpected files after uninstall: {:?}",
                left.symmetric_difference(&user)
                    .take(10)
                    .collect::<Vec<_>>()
            );
        }
        thread::sleep(Duration::from_millis(200));
    }
    for file in &user {
        ensure!(
            fs::read_to_string(dest.join(file))? == SENTINEL,
            "Uninstall changed user data"
        );
    }
    let projects = scratch.join("workspace-installed/projects");
    ensure!(
        projects.join("workspace.json").is_file(),
        "Uninstall removed workspace"
    );
    ensure!(
        resources::check_restored(&source.join("resources"), &projects)? == tables,
        "Uninstall changed teaching projects"
    );
    for key in [
        "empty_directory",
        "rejected_unrelated_directory",
        "upgrade",
        "damaged_bundle_repaired",
        "uninstall",
        "retained_projects",
        "retained_user_files",
    ] {
        installed[key] = true.into();
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accepts_test_installation_marker() {
        let text = "[Install]\r\nRegression=1\r\nProduct=com.textflow.studio.rust\r\n";
        assert!(check_marker(text.as_bytes()).is_ok());
        let bytes = std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        assert!(check_marker(&bytes).is_ok());
        assert!(check_marker(&bytes[..bytes.len() - 1]).is_err());
        assert!(check_marker(text.replace("Regression=1", "Regression=0").as_bytes()).is_err());
        assert!(check_marker(text.replace("Install", "Other").as_bytes()).is_err());
        assert!(check_marker(text.replace(".rust", ".other").as_bytes()).is_err());
    }
}
