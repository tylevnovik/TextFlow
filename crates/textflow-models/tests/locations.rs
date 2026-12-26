//! Exercise environment-dependent path resolution without ever modifying the
//! parent process or opening a user's actual model directory.
use anyhow::Result;
use std::{env, fs, path::PathBuf, process::Command};
use textflow_models::{
    ModelStore, default_root, default_workspace, set_workspace_root, workspace_root,
};

#[test]
fn shared_model_location() -> Result<()> {
    let case = "TEXTFLOW_PRIVATE_LOCATION_TEST";
    if let Ok(name) = env::var(case) {
        let parent = env::current_dir()?;
        let shared = parent.join("workspace");
        let selected = parent.join("选择的模型库");
        let setting = shared.join("native-model-root.json");
        match name.as_str() {
            "missing" | "relative" => {
                assert!(default_workspace().is_err());
                assert!(default_root().is_err());
            }
            "default" => {
                #[cfg(target_os = "macos")]
                let parent = parent.join("Library/Application Support");
                let expected = parent.join("com.textflow.studio");
                assert_eq!(default_workspace()?, expected);
                assert_eq!(default_root()?, expected.join("models"));
                assert_eq!(default_root()?, workspace_root(&expected)?);
                assert!(!expected.exists());
            }
            "override" => {
                assert_eq!(default_root()?, selected);
                assert_eq!(workspace_root(&shared)?, selected);
                assert!(set_workspace_root(&shared, None).is_err());
                assert!(!setting.exists() && !selected.exists());
            }
            "workspace" => {
                assert_eq!(default_workspace()?, shared);
                assert_eq!(default_root()?, shared.join("models"));
                fs::create_dir(&selected)?;
                set_workspace_root(&shared, Some(&selected))?;
                assert_eq!(workspace_root(&shared)?, selected);
                assert_eq!(default_root()?, selected);
                set_workspace_root(&shared, None)?;
                assert_eq!(default_root()?, shared.join("models"));
            }
            "invalid" => {
                fs::create_dir(&shared)?;
                fs::write(&setting, b"malformed")?;
                assert!(default_root().is_err());
                assert!(workspace_root(&shared).is_err());
                assert!(!shared.join("models").exists());
            }
            _ => panic!("unexpected scenario"),
        }
        if let Ok(root) = default_root() {
            let store = ModelStore::new(root);
            assert!(store.inventory()?.iter().all(|s| s.bytes == 0));
            assert!(!store.root().exists());
        }
        return Ok(());
    }
    for name in [
        "missing",
        "relative",
        "default",
        "workspace",
        "override",
        "invalid",
    ] {
        let dir = tempfile::tempdir()?;
        // macOS temporary paths may start with /var, while the child sees
        // /private/var as cwd. Keep ordinary drive-letter paths on Windows.
        #[cfg(unix)]
        let resolved = dir.path().canonicalize()?;
        #[cfg(unix)]
        let target = resolved.as_path();
        #[cfg(not(unix))]
        let target = dir.path();
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args(["--exact", "shared_model_location"])
            .current_dir(target)
            .env(case, name);
        for key in [
            "LOCALAPPDATA",
            "USERPROFILE",
            "HOME",
            "XDG_DATA_HOME",
            "TEXTFLOW_WORKSPACE_ROOT",
            "TEXTFLOW_MODEL_DIR",
        ] {
            cmd.env_remove(key);
        }
        let platform = if cfg!(windows) {
            "LOCALAPPDATA"
        } else if cfg!(target_os = "macos") {
            "HOME"
        } else {
            "XDG_DATA_HOME"
        };
        match name {
            "relative" => {
                cmd.env(platform, PathBuf::from("relative-address"));
            }
            "default" => {
                cmd.env(platform, target);
            }
            "workspace" | "invalid" => {
                cmd.env("TEXTFLOW_WORKSPACE_ROOT", target.join("workspace"));
            }
            "override" => {
                cmd.env("TEXTFLOW_MODEL_DIR", target.join("选择的模型库"));
            }
            _ => {}
        }
        let out = cmd.output()?;
        assert!(
            out.status.success(),
            "{name}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}
