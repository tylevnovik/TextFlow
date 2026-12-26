//! Workflow scheduling and kernels share one bounded worker pool per engine.
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::OnceLock;

static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
static PREFERENCE: OnceLock<usize> = OnceLock::new();
static EXPLICIT: OnceLock<usize> = OnceLock::new();

/// Set a command-line limit before starting the process-wide pool.
/// Unlike a saved application preference this overrides TEXTFLOW_THREADS.
pub fn set_cli_threads(limit: usize) -> Result<(), &'static str> {
    if !(1..=32).contains(&limit) {
        return Err("线程数须为 1 至 32 的整数");
    }
    if POOL.get().is_some() || EXPLICIT.set(limit).is_err() {
        return Err("只能在启动时指定一次线程数");
    }
    Ok(())
}

/// Select the pool limit at application startup, before the first analysis.
/// The process environment has priority over the desktop preference.
pub fn prefer_threads(limit: usize) {
    if (1..=32).contains(&limit) {
        let _ = PREFERENCE.set(limit);
    }
}
pub fn limit() -> usize {
    let hardware = std::thread::available_parallelism().map_or(1, usize::from);
    if let Some(value) = EXPLICIT.get() {
        return hardware.min(*value);
    }
    let wanted = std::env::var("TEXTFLOW_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (1..=32).contains(n))
        .or_else(|| PREFERENCE.get().copied())
        .unwrap_or(6);
    hardware.min(wanted)
}
fn pool() -> Option<&'static ThreadPool> {
    POOL.get_or_init(|| {
        let n = limit();
        if n <= 1 {
            return None;
        }
        ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("textflow-cpu-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

pub fn threads() -> usize {
    pool().map_or(1, ThreadPool::current_num_threads)
}

/// True only on a worker of this engine's pool. Querying membership must
/// neither initialize the pool nor count workers of another Rayon pool.
pub fn on_worker_thread() -> bool {
    POOL.get()
        .and_then(Option::as_ref)
        .is_some_and(|pool| pool.current_thread_index().is_some())
}

/// Enter the shared pool for parallel branches. Callers keep the sequential
/// path when threads() returns one.
pub fn install<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if let Some(pool) = pool() {
        pool.install(work)
    } else {
        work()
    }
}
