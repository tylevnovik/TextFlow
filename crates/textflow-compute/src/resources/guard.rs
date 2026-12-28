//! Keep the configured system reserve during long work. Only compare the
//! live available bytes with the reserve here. The estimate already covered
//! the job's allocations and must not be charged a second time.
use super::{Budget, bytes};
use anyhow::{Result, bail};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

#[derive(Debug)]
pub(crate) struct Watch {
    start: Instant,
    next_ms: AtomicU64,
    reserve_mib: Option<u64>,
    stopped: OnceLock<String>,
}
impl Watch {
    pub(crate) fn new(reserve_mib: Option<u64>) -> Self {
        Self {
            start: Instant::now(),
            next_ms: AtomicU64::new(0),
            reserve_mib,
            stopped: OnceLock::new(),
        }
    }
    /// Workers whose callback only accepts a bool must still observe the
    /// memory guard. Keep the original error until the coordinator checks it.
    pub(crate) fn poll(&self) -> Option<&str> {
        if let Some(reason) = self.stopped.get() {
            return Some(reason);
        }
        let now = self.start.elapsed().as_millis() as u64;
        let due = self.next_ms.load(Ordering::Relaxed);
        if now >= due
            && self
                .next_ms
                .compare_exchange(
                    due,
                    now.saturating_add(250),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            return self.force();
        }
        self.stopped.get().map(String::as_str)
    }
    pub(crate) fn force(&self) -> Option<&str> {
        if self.stopped.get().is_none()
            && let Err(e) = check_system(self.reserve_mib)
        {
            let _ = self.stopped.set(format!("{e:#}"));
        }
        self.stopped.get().map(String::as_str)
    }
}

fn check_reserve(budget: Budget) -> Result<()> {
    if let Some(m) = budget.memory
        && m.available_bytes < budget.reserve_bytes
    {
        bail!(
            "系统可用内存只剩 {}，低于预留的 {}。已停止本次任务，请释放内存或检查预留设置。",
            bytes(m.available_bytes),
            bytes(budget.reserve_bytes)
        );
    }
    Ok(())
}

pub(crate) fn check_system(reserve_mib: Option<u64>) -> Result<()> {
    check_reserve(Budget::current(reserve_mib)?)
}

/// Coarse guard for input materialization. File sizes are NOT a bound on
/// decoded data. The worker checks the complete plan separately.
pub fn check_read(budget: Budget, needed: u64, what: &str) -> Result<()> {
    if let Some(b) = budget.usable_bytes
        && needed > b
    {
        bail!(
            "{what}的内存预算不足。读入数据预计需要 {}，系统预留 {} 后只可用 {}。请释放内存或分批读取较小的文件。",
            bytes(needed),
            bytes(budget.reserve_bytes),
            bytes(b)
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{MIB, Memory, reserve};
    #[test]
    fn stop_only_below_the_current_reserve() {
        let mut m = Memory {
            total_bytes: 8 << 30,
            available_bytes: 0,
        };
        for n in [None, Some(1024u64), Some(4096)] {
            let line = n.map_or_else(|| reserve(m.total_bytes), |v| v * MIB);
            for available in [0, line - 1, line, line + 1] {
                m.available_bytes = available;
                assert_eq!(
                    check_reserve(Budget::new(Some(m), n)).is_err(),
                    available < line
                );
            }
        }
        assert!(check_reserve(Budget::system(None)).is_ok());
    }
}
