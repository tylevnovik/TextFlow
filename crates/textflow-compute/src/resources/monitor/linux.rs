//! sysinfo 0.31.4 computes Linux process CPU only in clear_procs(), skipped
//! for ProcessesToUpdate::Some. Reading the requested procfs entries directly
//! also avoids walking every process's task directory.
use super::{Process, Totals, aggregate};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

#[derive(Default)]
pub(super) struct Processes {
    total: Option<u64>,
    previous: HashMap<u32, Stat>,
}

impl Processes {
    #[cfg(target_os = "linux")]
    pub(super) fn read(&mut self, workers: &[u32], _logical: usize) -> Option<Totals> {
        self.read_at(Path::new("/proc"), workers)
    }

    fn read_at(&mut self, root: &Path, workers: &[u32]) -> Option<Totals> {
        let total = fs::File::open(root.join("stat"))
            .ok()
            .and_then(|file| BufReader::new(file).lines().next()?.ok())
            .and_then(|line| total_ticks(&line));
        let elapsed = total.and_then(|now| now.checked_sub(self.total?));
        self.total = total;
        aggregate(workers, |pid| {
            let dir = root.join(pid.to_string());
            let now = stat(&fs::read(dir.join("stat")).ok()?)?;
            if pid != std::process::id() && now.parent != std::process::id() {
                return None;
            }
            let previous = self.previous.insert(pid, now);
            let cpu = previous.and_then(|old| now.usage(old, elapsed?));
            let bytes = fs::read(dir.join("status"))
                .ok()
                .and_then(|status| resident_bytes(&status));
            Some(Process {
                parent: Some(now.parent),
                bytes,
                cpu,
            })
        })
    }
}

#[derive(Clone, Copy)]
struct Stat {
    parent: u32,
    start: u64,
    ticks: u64,
}

impl Stat {
    fn usage(self, previous: Self, elapsed: u64) -> Option<f32> {
        if previous.start != self.start || elapsed == 0 {
            return None;
        }
        let delta = self.ticks.checked_sub(previous.ticks)?;
        Some(100.0 * delta as f32 / elapsed as f32)
    }
}

fn stat(data: &[u8]) -> Option<Stat> {
    // comm can contain arbitrary bytes, spaces and closing parentheses.
    let end = data.iter().rposition(|&b| b == b')')?;
    let mut fields = std::str::from_utf8(&data[end + 1..])
        .ok()?
        .split_ascii_whitespace();
    let parent = fields.nth(1)?.parse().ok()?; // 4, after state
    let user: u64 = fields.nth(9)?.parse().ok()?; // 14
    let kernel: u64 = fields.next()?.parse().ok()?; // 15
    let start = fields.nth(6)?.parse().ok()?; // 22
    Some(Stat {
        parent,
        start,
        ticks: user.checked_add(kernel)?,
    })
}

fn resident_bytes(status: &[u8]) -> Option<u64> {
    let rss = status
        .split(|&b| b == b'\n')
        .find_map(|line| line.strip_prefix(b"VmRSS:"))?;
    let mut fields = std::str::from_utf8(rss).ok()?.split_ascii_whitespace();
    let kib: u64 = fields.next()?.parse().ok()?;
    if kib == 0 || fields.next()? != "kB" {
        return None;
    }
    kib.checked_mul(1024)
}

fn total_ticks(line: &str) -> Option<u64> {
    // The aggregate cpu row already spans all logical CPUs. Guest ticks
    // are included in user/nice and must not be added again.
    let mut fields = line.split_ascii_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    (0..8).try_fold(0u64, |sum, _| sum.checked_add(fields.next()?.parse().ok()?))
}

#[test]
fn procfs_preserves_units_identity_and_machine_cpu_scale() {
    let sample =
        stat(b"12 (bad) \xff name) S 8 5 6 7 8 9 10 11 12 13 17 3 16 17 18 19 20 21 42 23")
            .unwrap();
    assert_eq!((sample.parent, sample.ticks, sample.start), (8, 20, 42));
    let next = Stat {
        ticks: 30,
        ..sample
    };
    assert_eq!(next.usage(sample, 400), Some(2.5));
    assert_eq!(next.usage(sample, 0), None);
    let reused = Stat {
        start: 43,
        ..sample
    };
    assert_eq!(next.usage(reused, 400), None);
    assert_eq!(sample.usage(next, 400), None);
    assert!(stat(b"12 (test) S 8 5").is_none());
    assert_eq!(
        resident_bytes(b"Name:\ttool\xff\nVmRSS:\t12 kB\n"),
        Some(12 * 1024)
    );
    assert_eq!(resident_bytes(b"VmSize: 10 kB\n"), None);
    assert_eq!(resident_bytes(b"VmRSS: 12 bytes\n"), None);
    assert_eq!(total_ticks("cpu  1 2 3 4 5 6 7 8 9 10"), Some(36));
    assert_eq!(total_ticks("cpu0 1 2 3 4 5 6 7 8"), None);
    assert_eq!(total_ticks("cpu 1 2 3"), None);
}

#[test]
fn procfs_samples_only_the_requested_host_and_workers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let host = std::process::id();
    let worker = u32::MAX;
    let write = |pid: u32, parent: u32, ticks: u64| {
        let dir = path.join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        let fields =
            format!("{pid} (test) S {parent} 5 6 7 8 9 10 11 12 13 {ticks} 0 16 17 18 19 20 21 42");
        fs::write(dir.join("stat"), fields).unwrap();
        fs::write(dir.join("status"), "VmRSS: 7 kB\n").unwrap();
    };
    fs::write(path.join("stat"), "cpu 100 0 0 0 0 0 0 0\n").unwrap();
    write(host, 1, 5);
    write(worker, host, 10);
    write(worker - 1, host, 30);
    let mut processes = Processes::default();
    let first = processes.read_at(path, &[worker]).unwrap();
    assert_eq!(first.cpu, None);
    assert_eq!(first.bytes, Some(14 * 1024));
    assert_eq!(first.worker_bytes, Some(7 * 1024));
    fs::write(path.join("stat"), "cpu 500 0 0 0 0 0 0 0\n").unwrap();
    write(host, 1, 10);
    write(worker, host, 30);
    assert_eq!(processes.read_at(path, &[worker]).unwrap().cpu, Some(6.25));
    write(worker, 0, 30);
    assert!(processes.read_at(path, &[worker]).is_none());
}
