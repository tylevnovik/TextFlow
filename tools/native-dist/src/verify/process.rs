//! Launch only the packaged binaries. File-backed standard streams prevent a
//! full output pipe (or NSIS's detached uninstaller) from blocking our timeout.
use super::*;
use std::{
    io::{Seek, Write},
    process::{Output, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Sandbox<'a> {
    pub scratch: &'a Path,
    pub dir: &'a Path,
}

impl Sandbox<'_> {
    pub fn command(&self, exe: &Path, args: &[&str]) -> Result<Command> {
        ensure!(
            exe.is_absolute() && exe.is_file(),
            "Missing executable {}",
            exe.display()
        );
        let mut cmd = Command::new(exe);
        let system =
            PathBuf::from(env::var_os("SystemRoot").context("SystemRoot is required on Windows")?);
        let path = env::join_paths([system.join("System32"), system])?;
        for (key, _) in env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if ["TEXTFLOW_", "PYTHON", "VIRTUAL_ENV"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                cmd.env_remove(key);
            }
        }
        // Studio self-check only accepts brand-new workspaces under TEMP.
        for key in [
            "TEMP",
            "TMP",
            "LOCALAPPDATA",
            "APPDATA",
            "HOME",
            "USERPROFILE",
        ] {
            cmd.env(key, self.scratch);
        }
        cmd.args(args)
            .current_dir(self.dir)
            .env("PATH", path)
            .env("TEXTFLOW_MODEL_DIR", self.models());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.show_window(0).creation_flags(0x0800_0000); // SW_HIDE, CREATE_NO_WINDOW
        }
        Ok(cmd)
    }

    pub fn models(&self) -> PathBuf {
        self.scratch.join("empty-models")
    }

    pub fn execute(&self, mut cmd: Command, input: &[u8]) -> Result<Output> {
        let file = || tempfile::tempfile_in(self.scratch);
        let (mut stdin, mut stdout, mut stderr) = (file()?, file()?, file()?);
        stdin.write_all(input)?;
        stdin.rewind()?;
        cmd.stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout.try_clone()?))
            .stderr(Stdio::from(stderr.try_clone()?));
        let mut process = cmd.spawn().with_context(|| format!("Starting {cmd:?}"))?;
        let start = Instant::now();
        let status = loop {
            match process.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < Duration::from_secs(180) => {
                    thread::sleep(Duration::from_millis(20))
                }
                failure => {
                    let _ = process.kill();
                    let _ = process.wait();
                    failure?;
                    bail!("Timed out after 180 s running {cmd:?}");
                }
            }
        };
        fn capture(file: &mut fs::File) -> Result<Vec<u8>> {
            ensure!(
                file.metadata()?.len() <= 64 * 1024 * 1024,
                "Unexpected test output above 64 MiB"
            );
            file.rewind()?;
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            Ok(data)
        }
        Ok(Output {
            status,
            stdout: capture(&mut stdout)?,
            stderr: capture(&mut stderr)?,
        })
    }

    pub fn success(&self, cmd: Command, input: &[u8]) -> Result<Vec<u8>> {
        let name = format!("{cmd:?}");
        let out = self.execute(cmd, input)?;
        ensure!(
            out.status.success(),
            "{name} failed ({})\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr[out.stderr.len().saturating_sub(2000)..])
        );
        Ok(out.stdout)
    }

    pub fn compute(&self, args: &[&str]) -> Result<Command> {
        self.command(&self.dir.join("textflow-compute.exe"), args)
    }
    pub fn query(&self, args: &[&str], input: &[u8]) -> Result<Value> {
        let bytes = self.success(self.compute(args)?, input)?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("Expected one JSON response for {args:?}"))
    }
    pub fn frames<const N: usize>(&self, input: &str) -> Result<[Value; N]> {
        let bytes = self.success(self.compute(&["--stdio"])?, input.as_bytes())?;
        let values = std::str::from_utf8(&bytes)?
            .lines()
            .map(serde_json::from_str::<Value>)
            .collect::<serde_json::Result<Vec<_>>>()?;
        values.try_into().map_err(|v: Vec<Value>| {
            anyhow::anyhow!("Expected {N} worker replies, got {}", v.len())
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn launches_with_isolated_paths_and_streams() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let sandbox = Sandbox {
            scratch: dir.path(),
            dir: dir.path(),
        };
        let child = sandbox.command(&env::current_exe()?, &["--list"])?;
        let model_dir = sandbox.models();
        assert!(
            child
                .get_envs()
                .any(|(k, v)| k == "TEXTFLOW_MODEL_DIR" && v == Some(model_dir.as_os_str()))
        );
        let text = String::from_utf8(sandbox.success(child, &[])?)?;
        assert!(text.contains("launches_with_isolated_paths_and_streams"));
        assert!(!model_dir.exists());
        Ok(())
    }
}
