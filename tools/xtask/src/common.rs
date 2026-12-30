//! Shared I/O for command-line checks. In particular, never inherit a user's
//! model paths, workspace or desktop settings in a release acceptance run.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::Duration,
};
use wait_timeout::ChildExt;

#[path = "../../workspace.rs"]
mod workspace;

pub fn root() -> PathBuf {
    workspace::current_root().expect("Run from the TextFlow checkout")
}

pub fn cargo() -> Command {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(root());
    cmd
}

pub fn checked(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Starting {command:?}"))?;
    ensure!(status.success(), "{command:?} exited with {status}");
    Ok(())
}

fn hex(hash: Sha256) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(&mut text, "{byte:02x}").unwrap();
    }
    text
}

pub fn digest(bytes: impl AsRef<[u8]>) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hex(hash)
}

pub fn file_digest(path: impl AsRef<Path>) -> Result<String> {
    let mut file =
        fs::File::open(path.as_ref()).with_context(|| path.as_ref().display().to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(hash));
        }
        hash.update(&buf[..n]);
    }
}

pub fn same_file(a: impl AsRef<Path>, b: impl AsRef<Path>) -> Result<bool> {
    let a = a.as_ref().canonicalize()?;
    let b = b.as_ref().canonicalize()?;
    #[cfg(windows)]
    {
        Ok(a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
    }
    #[cfg(not(windows))]
    {
        Ok(a == b)
    }
}

pub fn scratch(parent: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    fs::create_dir_all(parent)?;
    Ok(tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(std::path::absolute(parent)?)?)
}

pub fn save_report(path: impl AsRef<Path>, report: &impl Serialize) -> Result<()> {
    let path = path.as_ref();
    let parent = path.parent().context("Missing report directory")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut tmp, report)?;
    tmp.write_all(b"\n")?;
    tmp.persist_noclobber(path)
        .with_context(|| format!("Cannot create new report {}", path.display()))?;
    Ok(())
}

pub fn load(path: impl AsRef<Path>) -> Result<Value> {
    let path = path.as_ref();
    fs::read(path)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| parse_json(&bytes))
        .with_context(|| format!("Reading {}", path.display()))
}

pub fn parse_json(bytes: &[u8]) -> Result<Value> {
    // Preserve the numeric domain of the archived audit records.
    fn validate(v: &Value) -> Result<()> {
        match v {
            Value::Number(n) if !n.is_f64() => ensure!(
                n.as_i64().is_some_and(|n| n.unsigned_abs() < 1u64 << 53),
                "integer outside lossless range"
            ),
            Value::Object(m) => m.values().try_for_each(validate)?,
            Value::Array(a) => a.iter().try_for_each(validate)?,
            _ => {}
        }
        Ok(())
    }
    let v = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))?;
    validate(&v)?;
    Ok(v)
}

// Hashes in existing acceptance reports distinguish decimals (1.0) from
// integers (1), use UTF-16 key order, and zero-pad short negative exponents.
pub fn canonical(v: &Value) -> String {
    fn encode(v: &Value, out: &mut String) {
        match v {
            Value::Array(a) => {
                out.push('[');
                for (i, item) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    encode(item, out);
                }
                out.push(']');
            }
            Value::Object(m) => {
                let mut items: Vec<_> = m.iter().collect();
                items.sort_unstable_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
                out.push('{');
                for (i, (key, val)) in items.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(key).unwrap());
                    out.push(':');
                    encode(val, out);
                }
                out.push('}');
            }
            Value::Number(n) if n.is_f64() => {
                let f = n.as_f64().unwrap();
                if f.abs() >= 1e16 || (f != 0.0 && f.abs() < 1e-4) {
                    let sci = format!("{f:e}");
                    let (base, exp) = sci.split_once('e').unwrap();
                    out.push_str(&format!("{base}e{:+03}", exp.parse::<i32>().unwrap()));
                } else {
                    out.push_str(&f.to_string());
                    if f.fract() == 0.0 {
                        out.push_str(".0");
                    }
                }
            }
            _ => out.push_str(&v.to_string()),
        }
    }
    let mut text = String::new();
    encode(v, &mut text);
    text
}

pub fn isolated(home: &Path, exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(home).env_clear();
    for k in [
        "SystemRoot",
        "WINDIR",
        "COMSPEC",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(v) = env::var_os(k) {
            cmd.env(k, v);
        }
    }
    #[cfg(windows)]
    {
        let root = PathBuf::from(env::var_os("SystemRoot").expect("Windows system directory"));
        cmd.env(
            "PATH",
            env::join_paths([root.join("System32"), root]).unwrap(),
        );
    }
    #[cfg(not(windows))]
    cmd.env("PATH", "/usr/bin:/bin");
    for k in [
        "TEMP",
        "TMP",
        "TMPDIR",
        "LOCALAPPDATA",
        "APPDATA",
        "HOME",
        "USERPROFILE",
        "TEXTFLOW_WORKSPACE_ROOT",
    ] {
        cmd.env(k, home);
    }
    cmd
}

#[cfg(windows)]
fn peak_kib(child: &Child) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    let mut info = PROCESS_MEMORY_COUNTERS::default();
    let len = std::mem::size_of_val(&info) as u32;
    // SAFETY: the live Child owns this process handle, and info has exactly len bytes.
    let ok = unsafe { GetProcessMemoryInfo(child.as_raw_handle(), &mut info, len) };
    (ok != 0).then_some((info.PeakWorkingSetSize / 1024) as u64)
}
#[cfg(not(windows))]
fn peak_kib(_: &Child) -> Option<u64> {
    None
}

pub fn capture_with_peak(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<(Output, Option<u64>)> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Cannot start {:?}", command.get_program()))?;
    fn drain(mut stream: impl Read) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
    // Read both streams concurrently with stdin. A long request or large
    // response must not fill a pipe before the timeout starts.
    thread::scope(|scope| {
        let stdin = child.stdin.take();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let writer = scope.spawn(move || match (stdin, input) {
            (Some(mut pipe), Some(data)) => pipe.write_all(data),
            _ => Ok(()),
        });
        let stdout = scope.spawn(move || drain(out));
        let stderr = scope.spawn(move || drain(err));
        let status = match child.wait_timeout(timeout) {
            Ok(Some(status)) => status,
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                bail!("{:?} timed out after {timeout:?}", command.get_program());
            }
        };
        let peak = peak_kib(&child);
        let written = writer.join().unwrap();
        if status.success() {
            written?;
        }
        Ok((
            Output {
                status,
                stdout: stdout.join().unwrap()?,
                stderr: stderr.join().unwrap()?,
            },
            peak,
        ))
    })
}

pub fn capture(command: &mut Command, input: Option<&[u8]>, timeout: Duration) -> Result<Output> {
    Ok(capture_with_peak(command, input, timeout)?.0)
}

pub fn output(
    command: &mut Command,
    input: Option<&[u8]>,
    fail: bool,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let result = capture(command, input, timeout)?;
    let label = command.get_program();
    if fail {
        ensure!(
            matches!(result.status.code(), Some(1..=255)) && !result.stderr.is_empty(),
            "{label:?} should return a diagnostic"
        );
        Ok(result.stderr)
    } else {
        ensure!(
            result.status.success(),
            "{label:?} exited with {}: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr[result.stderr.len().saturating_sub(1400)..])
        );
        Ok(result.stdout)
    }
}

// The csv reader handles quoting, CRLF and width checks but is deliberately
// permissive about malformed quotes. Reject those before comparing exports.
pub fn csv_rows(bytes: &[u8]) -> Result<Vec<Value>> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    #[derive(Clone, Copy)]
    enum State {
        Start,
        Field,
        Quoted,
        Closed,
    }
    use State::*;
    let mut state = Start;
    for byte in bytes {
        state = match (state, byte) {
            (Quoted, b'"') => Closed,
            (Quoted, _) => Quoted,
            (_, b',' | b'\r' | b'\n') => Start,
            (Start | Closed, b'"') => Quoted,
            (Field, b'"') | (Closed, _) => bail!("malformed CSV field"),
            _ => Field,
        };
    }
    ensure!(!matches!(state, Quoted), "unterminated CSV quote");
    let mut reader = csv::Reader::from_reader(bytes);
    let headers = reader.headers()?.clone();
    ensure!(
        !headers.is_empty()
            && headers
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
                == headers.len(),
        "missing or duplicate CSV header"
    );
    reader
        .records()
        .map(|row| {
            Ok(Value::Object(
                headers
                    .iter()
                    .zip(&row?)
                    .map(|(k, v)| (k.to_string(), Value::String(v.into())))
                    .collect(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn audit_fingerprints_preserve_numeric_notation_and_nested_key_order() -> Result<()> {
        let source = r#"{"z":[0.0,-0.0,1.000e-5,1e3,1e16],"a":{"分":1,"a":2}}"#;
        assert_eq!(
            canonical(&parse_json(source.as_bytes())?),
            r#"{"a":{"a":2,"分":1},"z":[0.0,-0.0,1e-05,1000.0,1e+16]}"#
        );
        assert!(parse_json(b"[1e1000]").is_err());
        assert!(parse_json(b"[9007199254740993]").is_err());
        Ok(())
    }

    #[test]
    fn csv_accepts_multiline_quotes_but_rejects_ambiguous_records() -> Result<()> {
        let rows = csv_rows(
            "\u{feff}term,vector,other\r\n\"一\r\n\"\"二\"\"\",\"[1,2]\",\r\n".as_bytes(),
        )?;
        assert_eq!(
            rows,
            [json!({"term":"一\r\n\"二\"","vector":"[1,2]","other":""})]
        );
        for bad in [
            "a,a\n1,2",
            "a,b\n\"oops,2",
            "a,b\n1",
            "a\n\"x\"y",
            "a\n1,2",
            "",
        ] {
            assert!(csv_rows(bad.as_bytes()).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn reports_are_exclusive_and_scratch_is_removed_on_failure() -> Result<()> {
        let home = tempfile::tempdir()?;
        let file = home.path().join("report.json");
        save_report(&file, &json!({"rows":42}))?;
        assert!(save_report(&file, &json!({})).is_err());
        let attempt = || -> Result<()> {
            let dir = scratch(home.path(), "verify-")?;
            fs::write(dir.path().join("tmp"), "private")?;
            bail!("expected failure")
        };
        assert!(attempt().is_err());
        assert_eq!(fs::read_dir(home.path())?.count(), 1);
        assert_eq!(load(&file)?, json!({"rows":42}));
        assert_eq!(file_digest(&file)?, digest(fs::read(&file)?));
        Ok(())
    }

    #[test]
    fn child_fixture() {
        if env::var_os("TF_CHECK_PIPES").is_some() {
            assert!(env::var_os("TEXTFLOW_MODEL_DIR").is_none());
            assert_eq!(env::var_os("HOME"), env::var_os("TEXTFLOW_WORKSPACE_ROOT"));
            std::io::stdout().write_all(&vec![b'x'; 131072]).unwrap();
            std::io::stderr().write_all(&vec![b'y'; 131072]).unwrap();
            let mut data = Vec::new();
            std::io::stdin().read_to_end(&mut data).unwrap();
            assert_eq!(data, vec![b'z'; 131072]);
        }
    }

    #[test]
    fn isolated_command_drains_both_outputs_while_writing() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut cmd = isolated(home.path(), &env::current_exe()?);
        cmd.env("TF_CHECK_PIPES", "1").args([
            "--exact",
            "common::tests::child_fixture",
            "--nocapture",
        ]);
        let data = capture(&mut cmd, Some(&vec![b'z'; 131072]), Duration::from_secs(15))?;
        assert!(data.status.success());
        assert!(data.stdout.len() >= 131072 && data.stderr.len() >= 131072);
        Ok(())
    }
}
