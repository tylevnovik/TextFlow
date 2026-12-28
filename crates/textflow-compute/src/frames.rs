//! The stdio worker owns one line at a time. A rejected line is drained
//! through its newline without growing the request buffer or touching rules.
use super::{Frame, Identifier, Response, RunControl};
use anyhow::{Context, Result};
use serde_json::Value;
use std::io::{self, BufRead};
use textflow_compute::exchange::JsonBudget;

// Leave room for small protocol messages even when analysis is blocked.
// In particular, clear_rules must always be able to release a dictionary.
const CONTROL: usize = 16 << 10;

pub(super) fn read(
    input: &mut impl BufRead,
    control: &RunControl,
) -> io::Result<Option<Result<Frame, Response>>> {
    let mut line = Vec::new();
    let mut guard = None;
    let mut rejected = None;
    loop {
        let buf = match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if buf.is_empty() {
            if line.is_empty() && rejected.is_none() {
                return Ok(None);
            }
            break;
        }
        let buf = &buf[..buf.len().min(128 << 10)];
        let end = buf.iter().position(|&b| b == b'\n');
        let chunk = &buf[..end.map_or(buf.len(), |i| i + 1)];
        if rejected.is_none()
            && let Err(error) = append(&mut line, chunk, control, &mut guard)
        {
            let mut probe = Probe::default();
            probe.scan(&line);
            line = Vec::new();
            rejected = Some((error, probe));
        }
        if let Some((_, probe)) = &mut rejected {
            probe.scan(chunk);
        }
        let consumed = chunk.len();
        input.consume(consumed);
        if end.is_some() {
            break;
        }
    }
    if let Some((error, probe)) = rejected {
        return Ok(Some(Err(Response::Error {
            id: probe.id.unwrap_or_default(),
            error: format!("{error:#}"),
        })));
    }
    let decoded = match guard {
        Some(policy) => policy.decode(&line),
        None => serde_json::from_slice(&line),
    };
    Ok(Some(decoded.map_err(|error| {
        let id = if error.is_io() {
            let mut probe = Probe::default();
            probe.scan(&line);
            probe.id.unwrap_or_default()
        } else {
            serde_json::from_slice::<Identifier>(&line)
                .map(|r| r.id)
                .unwrap_or_default()
        };
        Response::Error {
            id,
            error: error.to_string(),
        }
    })))
}

fn append(
    line: &mut Vec<u8>,
    chunk: &[u8],
    control: &RunControl,
    guard: &mut Option<JsonBudget>,
) -> Result<()> {
    let total = line.len().saturating_add(chunk.len());
    if total > CONTROL {
        let policy = match guard {
            Some(guard) => guard,
            None => guard.insert(JsonBudget::new(control.memory_budget()?)),
        };
        policy.check(total as u64)?;
    }
    line.try_reserve(chunk.len())
        .context("无法分配请求缓冲区，请释放内存或缩小请求")?;
    line.extend_from_slice(chunk);
    Ok(())
}

// Only used on a rejected line. Keep at most one small top-level member
// while skipping arbitrarily long values. Let serde decode the actual id,
// including escapes and numbers, never a nested document or rule id.
#[derive(Default)]
struct Probe {
    member: Vec<u8>,
    depth: usize,
    quoted: bool,
    escaped: bool,
    id: Option<Value>,
}

impl Probe {
    fn scan(&mut self, bytes: &[u8]) {
        if self.id.is_some() {
            return;
        }
        for &b in bytes {
            if self.quoted {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.quoted = false;
                }
            } else {
                match b {
                    b'"' => self.quoted = true,
                    b'{' | b'[' => self.depth += 1,
                    b',' | b'}' if self.depth == 1 => {
                        if self.member.len() < CONTROL {
                            self.member.push(b'}');
                            if let Ok(frame) = serde_json::from_slice::<Identifier>(&self.member) {
                                self.id = Some(frame.id);
                                return;
                            }
                        }
                        self.member.clear();
                        if b == b'}' {
                            self.depth = 0;
                        } else {
                            self.member.push(b'{');
                        }
                        continue;
                    }
                    b'}' | b']' => self.depth = self.depth.saturating_sub(1),
                    _ => {}
                }
            }
            if self.member.len() < CONTROL {
                self.member.push(b);
            }
        }
    }
}

#[test]
fn recovery_only_decodes_a_complete_top_level_id_across_chunks() {
    let payload = serde_json::json!({"id":8,"text":" }, \"id\":42, \\\\ \n 城市".repeat(CONTROL)});
    let line = format!(r#"{{"query":{payload},"i\u0064":{{"job":"城市","n":123}}}}"#);
    for width in [1, 17, 4096, line.len()] {
        let mut probe = Probe::default();
        for chunk in line.as_bytes().chunks(width) {
            probe.scan(chunk);
            assert!(probe.member.len() <= CONTROL);
        }
        assert_eq!(probe.id, Some(serde_json::json!({"job":"城市","n":123})));
    }
    let mut missing = Probe::default();
    missing.scan(format!(r#"{{"query":{payload}}}"#).as_bytes());
    assert_eq!(missing.id, None);
}
