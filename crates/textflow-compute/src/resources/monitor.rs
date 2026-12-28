//! Resource snapshots for the background sampler. No process discovery by
//! name, command lines, environment, file paths or child traversal.
use serde::{Deserialize, Serialize};
use std::{
    sync::{LazyLock, Mutex},
    time::Instant,
};
use sysinfo::{MINIMUM_CPU_UPDATE_INTERVAL, MemoryRefreshKind, System};

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "linux")]
use linux::Processes;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Memory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

impl Memory {
    fn checked(total_bytes: u64, available_bytes: u64) -> Option<Self> {
        (total_bytes > 0 && available_bytes <= total_bytes).then_some(Self {
            total_bytes,
            available_bytes,
        })
    }
}

/// Physical RAM only. The preflight path never initializes CPU counters or
/// refreshes processes. sysinfo 0.31 reports both values in bytes.
pub fn memory() -> Option<Memory> {
    static RAM: LazyLock<Mutex<System>> = LazyLock::new(|| Mutex::new(System::new()));
    let mut ram = RAM.lock().unwrap_or_else(|e| e.into_inner());
    ram.refresh_memory_specifics(MemoryRefreshKind::new().with_ram());
    Memory::checked(ram.total_memory(), ram.available_memory())
}

/// Both CPU percentages use the whole machine as 100%. Process totals include
/// the host and its registered inference workers. Resident sets can count
/// shared pages more than once. Missing measurements stay absent.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Sample {
    pub memory: Option<Memory>,
    pub system_cpu: Option<f32>,
    pub process_cpu: Option<f32>,
    pub process_bytes: Option<u64>,
    pub worker_bytes: Option<u64>,
    /// Number of local workers registered when the snapshot was taken.
    pub workers: usize,
}

#[derive(Default)]
pub struct Sampler {
    system: System,
    processes: Processes,
    workers: Vec<u32>,
    last: Option<Instant>,
}

impl Sampler {
    /// Reuse this sampler between calls. CPU deltas require a complete
    /// interval and a stable set of children. Memory is available immediately.
    pub fn sample(&mut self) -> Sample {
        let ready = self
            .last
            .is_some_and(|t| t.elapsed() >= MINIMUM_CPU_UPDATE_INTERVAL);
        self.system.refresh_cpu_usage();
        let logical = self.system.cpus().len();
        // The first Windows PDH setup can take much longer than a refresh.
        // Take the worker snapshot afterwards, just before collecting PIDs.
        let workers = crate::semantic::active_worker_pids();
        let mut result = Sample {
            memory: memory(),
            system_cpu: (ready && logical > 0)
                .then(|| self.system.global_cpu_usage())
                .and_then(percentage),
            worker_bytes: workers.is_empty().then_some(0),
            workers: workers.len(),
            ..Sample::default()
        };
        if self.workers != workers {
            // PID-filtered sysinfo refreshes retain dead entries and handles.
            // Drop just that cache when workers change, keeping the system PDH
            // query and the machine-wide CPU baseline intact.
            self.processes = Processes::default();
            self.workers = workers;
        }
        if let Some(totals) = self.processes.read(&self.workers, logical) {
            result.process_bytes = totals.bytes;
            result.worker_bytes = totals.worker_bytes;
            if ready {
                result.process_cpu = totals.cpu.and_then(percentage);
            }
        } else {
            // A child may have exited between the registry snapshot and I/O.
            // Do not reuse stale counters or publish partial totals.
            self.processes = Processes::default();
        }
        self.last = Some(Instant::now());
        result
    }
}

fn percentage(value: f32) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then_some(value.min(100.0))
}

struct Process {
    parent: Option<u32>,
    bytes: Option<u64>,
    cpu: Option<f32>,
}

struct Totals {
    bytes: Option<u64>,
    worker_bytes: Option<u64>,
    cpu: Option<f32>,
}

fn aggregate(workers: &[u32], mut read: impl FnMut(u32) -> Option<Process>) -> Option<Totals> {
    let host = std::process::id();
    let main = read(host)?;
    let mut worker_bytes = Some(0u64);
    let mut cpu = main.cpu;
    for &pid in workers {
        let child = read(pid)?;
        if pid == host || child.parent != Some(host) {
            return None;
        }
        worker_bytes = worker_bytes.and_then(|sum| sum.checked_add(child.bytes?));
        cpu = cpu.zip(child.cpu).map(|(sum, value)| sum + value);
    }
    Some(Totals {
        bytes: main
            .bytes
            .and_then(|bytes| bytes.checked_add(worker_bytes?)),
        worker_bytes,
        cpu,
    })
}

#[cfg(not(target_os = "linux"))]
#[derive(Default)]
struct Processes {
    cache: System,
    samples: u8,
}

#[cfg(not(target_os = "linux"))]
impl Processes {
    fn read(&mut self, workers: &[u32], logical: usize) -> Option<Totals> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};
        let pids: Vec<_> = std::iter::once(std::process::id())
            .chain(workers.iter().copied())
            .map(Pid::from_u32)
            .collect();
        let count = self.cache.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            ProcessRefreshKind::new().with_cpu().with_memory(),
        );
        if count != pids.len() {
            return None;
        }
        // On macOS sysinfo 0.31 creates the process on the first pass,
        // then initializes its task-time counters on the second.
        let warm = self.samples >= if cfg!(target_os = "macos") { 2 } else { 1 };
        self.samples = self.samples.saturating_add(1);
        aggregate(workers, |pid| {
            let p = self.cache.process(Pid::from_u32(pid))?;
            let bytes = (p.memory() > 0).then_some(p.memory());
            // Windows reports WorkingSetSize in bytes. Its process CPU is
            // already multiplied by the logical CPU count (one core = 100%).
            let cpu = (warm && logical > 0 && p.start_time() > 0 && bytes.is_some())
                .then(|| p.cpu_usage() / logical as f32)
                .and_then(percentage);
            Some(Process {
                parent: p.parent().map(Pid::as_u32),
                bytes,
                cpu,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_and_zero_are_distinct() {
        assert!(Memory::checked(0, 0).is_none());
        assert!(Memory::checked(4, 5).is_none());
        assert_eq!(Memory::checked(4, 0).unwrap().available_bytes, 0);
        assert_eq!(percentage(0.0), Some(0.0));
        assert_eq!(percentage(101.0), Some(100.0));
        assert_eq!(percentage(-1.0), None);
        assert_eq!(percentage(f32::NAN), None);
        assert_eq!(percentage(f32::INFINITY), None);
    }

    #[test]
    fn only_registered_direct_children_contribute_to_the_totals() {
        let host = std::process::id();
        let read = |pid| Process {
            parent: (pid != host).then_some(host),
            bytes: Some(if pid == host { 1024 } else { 256 }),
            cpu: Some(2.5),
        };
        let totals = aggregate(&[u32::MAX, u32::MAX - 1], |pid| Some(read(pid))).unwrap();
        assert_eq!(totals.bytes, Some(1536));
        assert_eq!(totals.worker_bytes, Some(512));
        assert_eq!(totals.cpu, Some(7.5));
        assert!(aggregate(&[host], |pid| Some(read(pid))).is_none());
        assert!(aggregate(&[u32::MAX], |pid| (pid == host).then(|| read(pid))).is_none());
        assert!(
            aggregate(&[u32::MAX], |pid| Some(Process {
                parent: None,
                ..read(pid)
            }))
            .is_none()
        );
        let missing = aggregate(&[u32::MAX], |pid| {
            Some(Process {
                bytes: (pid == host).then_some(1024),
                cpu: None,
                ..read(pid)
            })
        })
        .unwrap();
        assert_eq!(missing.bytes, None);
        assert_eq!(missing.worker_bytes, None);
        assert_eq!(missing.cpu, None);
    }

    #[test]
    fn first_snapshot_has_no_cpu_delta_and_is_serializable() {
        let sample = Sampler::default().sample();
        let json = serde_json::to_string(&sample).unwrap();
        let sample: Sample = serde_json::from_str(&json).unwrap();
        assert_eq!(sample.system_cpu, None);
        assert_eq!(sample.process_cpu, None);
        if sample.workers == 0 {
            assert_eq!(sample.worker_bytes, Some(0));
        }
        if let Some(ram) = sample.memory {
            assert!(ram.total_bytes > 0 && ram.total_bytes >= ram.available_bytes);
        }
        if let Some(bytes) = sample.process_bytes {
            assert!(bytes > 0);
        }
    }
}
