//! Workflow scheduling and kernels share a bounded pool. A memory-limited
//! task may temporarily use a smaller pool without changing other tasks.
use rayon::{ThreadPool, ThreadPoolBuildError, ThreadPoolBuilder};
use std::{
    cell::{OnceCell, RefCell},
    sync::{Arc, OnceLock, Weak},
};

static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
static PREFERENCE: OnceLock<usize> = OnceLock::new();
static EXPLICIT: OnceLock<usize> = OnceLock::new();

thread_local! {
    // A worker may itself coordinate a narrower nested scope. Keep its
    // underlying identity separate so unrelated jobs see the right pool.
    static CALLER: RefCell<Option<Arc<ThreadPool>>> = const { RefCell::new(None) };
    static WORKER: OnceCell<Weak<ThreadPool>> = const { OnceCell::new() };
}

struct Restore(Option<Arc<ThreadPool>>);

impl Drop for Restore {
    fn drop(&mut self) {
        CALLER.set(self.0.take());
    }
}

fn scoped_size() -> Option<usize> {
    CALLER
        .with_borrow(|pool| pool.as_ref().map(|p| p.current_num_threads()))
        .or_else(|| WORKER.with(|slot| slot.get().map(|_| rayon::current_num_threads())))
}

fn task_scope<R>(
    requested: usize,
    work: impl FnOnce() -> R,
    build: impl FnOnce(usize) -> Result<ThreadPool, ThreadPoolBuildError>,
) -> Result<R, String> {
    if !(1..=32).contains(&requested) {
        return Err("线程数须为 1 至 32 的整数".into());
    }
    let mut size = requested.min(limit());
    if let Some(initialized) = POOL.get() {
        size = size.min(
            initialized
                .as_ref()
                .map_or(1, ThreadPool::current_num_threads),
        );
    }
    if scoped_size().is_some_and(|current| current <= size) {
        return Ok(work());
    }
    let pool = Arc::new(build(size).map_err(|e| format!("无法创建 {size} 个计算线程：{e}"))?);
    let _restore = Restore(CALLER.take());
    // Initialize every worker before the first install. Weak references let
    // the pool shut down when the last coordinator releases its handle.
    pool.broadcast(|_| {
        WORKER.with(|slot| {
            let _ = slot.set(Arc::downgrade(&pool));
        })
    });
    CALLER.set(Some(pool));
    Ok(work())
}

/// Run one task with at most the requested, configured and enclosing limits.
/// The coordinator stays on the calling thread so it can borrow non-Send state.
/// Use install for Rayon operations and bind_pool for new OS threads.
/// If worker creation fails, return an error before any task side effects.
pub fn with_threads<R>(threads: usize, work: impl FnOnce() -> R) -> Result<R, String> {
    task_scope(threads, work, |size| {
        ThreadPoolBuilder::new()
            .num_threads(size)
            .thread_name(move |i| format!("textflow-task-{size}-{i}"))
            .build()
    })
}

/// Carry this task's pool across a progress relay without copying workers.
/// A narrower ambient scope always retains its own limit.
pub fn bind_pool<R>(work: impl FnOnce() -> R + Send) -> impl FnOnce() -> R + Send {
    let pool = CALLER
        .with_borrow(Clone::clone)
        .or_else(|| WORKER.with(|slot| slot.get().and_then(Weak::upgrade)));
    move || {
        let _restore = pool.and_then(|pool| {
            if scoped_size().is_some_and(|n| n <= pool.current_num_threads()) {
                None
            } else {
                Some(Restore(CALLER.replace(Some(pool))))
            }
        });
        work()
    }
}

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
        .unwrap_or(16);
    hardware.min(wanted)
}
/// Include a narrower enclosing task and any pool startup fallback. Asking
/// for a dry-run forecast must not itself start the worker pool.
pub fn effective_limit() -> usize {
    scoped_size().unwrap_or_else(|| {
        POOL.get().map_or_else(limit, |p| {
            p.as_ref().map_or(1, ThreadPool::current_num_threads)
        })
    })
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
    scoped_size().unwrap_or_else(|| pool().map_or(1, ThreadPool::current_num_threads))
}

/// True only on a worker of the selected engine pool. Querying membership
/// neither initializes the pool nor counts workers of another Rayon pool.
pub fn on_worker_thread() -> bool {
    CALLER.with_borrow(Option::is_none)
        && (WORKER.with(|slot| slot.get().is_some())
            || POOL
                .get()
                .and_then(Option::as_ref)
                .is_some_and(|pool| pool.current_thread_index().is_some()))
}

/// Enter the current task's pool. Running work directly on the coordinator
/// could send a parallel iterator to Rayon's unrestricted global pool.
pub fn install<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    // A caller inside another Rayon pool can run unrelated jobs while
    // waiting on install. Suspend its override for that interval.
    let saved = Restore(CALLER.take());
    if let Some(scoped) = &saved.0 {
        scoped.install(work)
    } else if WORKER.with(|slot| slot.get().is_some()) {
        work()
    } else if let Some(pool) = pool() {
        pool.install(work)
    } else {
        work()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;
    use std::{cell::Cell, panic::catch_unwind, rc::Rc, sync::mpsc, thread, time::Duration};

    fn serial() -> bool {
        scoped_size() == Some(1)
    }

    fn with_serial<R>(work: impl FnOnce() -> R) -> Result<R, String> {
        with_threads(1, work)
    }

    fn workers(expected: usize) -> std::collections::HashSet<thread::ThreadId> {
        install(|| {
            let ids = rayon::broadcast(|_| {
                assert!(on_worker_thread());
                assert_eq!(threads(), expected);
                assert_eq!(rayon::current_num_threads(), expected);
                thread::current().id()
            });
            assert_eq!(ids.len(), expected);
            ids.into_iter().collect()
        })
    }

    #[test]
    fn dynamic_limits_and_nested_worker_scopes_restore_the_selected_pool() {
        let normal = threads();
        for request in [2, 4] {
            let n = normal.min(request);
            with_threads(request, || {
                assert!(!on_worker_thread());
                assert_eq!(threads(), n);
                let outer = workers(n);
                assert_eq!(outer, with_threads(32, || workers(n)).unwrap());
                let expected = n.min(2);
                let nested = with_threads(2, || workers(expected)).unwrap();
                assert_eq!(outer == nested, n == expected);
                install(|| {
                    with_threads(1, || {
                        assert_eq!(threads(), 1);
                        assert_eq!(on_worker_thread(), n == 1);
                        assert_eq!(install(threads), 1);
                    })
                    .unwrap();
                    assert!(
                        catch_unwind(|| with_threads(1, || install(|| panic!("nested kernel"))))
                            .is_err()
                    );
                    assert!(on_worker_thread());
                    assert_eq!(threads(), n);
                });
                assert_eq!(outer, workers(n));
            })
            .unwrap();
            assert_eq!(threads(), normal);
            assert_eq!(scoped_size(), None);
        }
    }

    #[test]
    fn progress_relays_reuse_the_pool_from_callers_and_workers() {
        let n = threads().min(4);
        with_threads(4, || {
            let outer = workers(n);
            let relay = move || {
                assert!(!on_worker_thread());
                assert_eq!(threads(), n);
                workers(n)
            };
            let from_caller = bind_pool(relay);
            let from_worker = install(|| bind_pool(relay));
            thread::scope(|scope| {
                let a = scope.spawn(from_caller);
                let b = scope.spawn(from_worker);
                assert_eq!(a.join().unwrap(), outer);
                assert_eq!(b.join().unwrap(), outer);
            });
            let already_narrower = bind_pool(threads);
            assert_eq!(with_threads(1, already_narrower).unwrap(), 1);
        })
        .unwrap();
    }

    #[test]
    fn dynamic_tasks_are_isolated_even_with_one_configured_worker() {
        let normal = threads();
        let (ready, started) = mpsc::channel();
        let (release, done) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        thread::scope(|scope| {
            scope.spawn(move || {
                with_threads(2, || {
                    ready.send(workers(normal.min(2))).unwrap();
                    done.recv_timeout(timeout).unwrap();
                    assert_eq!(threads(), normal.min(2));
                })
                .unwrap();
            });
            let first = started.recv_timeout(timeout).unwrap();
            let second = with_threads(4, || workers(normal.min(4))).unwrap();
            assert!(first.is_disjoint(&second));
            assert_eq!(threads(), normal);
            release.send(()).unwrap();
        });
    }

    #[test]
    fn invalid_task_limits_do_not_start_work() {
        for n in [0, 33, usize::MAX] {
            assert!(with_threads(n, || panic!("invalid limit")).is_err());
        }
        assert_eq!(scoped_size(), None);
    }

    #[test]
    fn failed_worker_creation_does_not_start_or_change_the_task() {
        let mut started = false;
        let error = task_scope(
            1,
            || started = true,
            |_| {
                ThreadPoolBuilder::new()
                    .num_threads(1)
                    .spawn_handler(|_| Err(std::io::Error::other("worker unavailable")))
                    .build()
            },
        )
        .unwrap_err();
        assert!(error.contains("worker unavailable"));
        assert!(!started && !serial());
    }

    #[test]
    fn non_send_coordinator_and_result_stay_on_the_caller() {
        let configured = limit();
        let caller = thread::current().id();
        let state = Rc::new(Cell::new(0));
        let callback: &mut dyn FnMut() = &mut || state.set(state.get() + 1);
        let result = with_serial(|| {
            assert_eq!(thread::current().id(), caller);
            assert_eq!(threads(), 1);
            assert!(!on_worker_thread());
            callback();
            with_serial(|| {
                assert_eq!(threads(), 1);
                callback();
            })
            .unwrap();
            assert_eq!(threads(), 1);
            Rc::clone(&state)
        })
        .unwrap();
        assert_eq!(result.get(), 2);
        assert_eq!(limit(), configured);
        assert!(!serial());
    }

    #[test]
    fn rayon_and_nested_installs_use_one_private_worker() {
        with_serial(|| {
            let worker = install(|| {
                let id = thread::current().id();
                let verify = || {
                    assert!(on_worker_thread());
                    assert_eq!(threads(), 1);
                    assert_eq!(rayon::current_num_threads(), 1);
                    assert_eq!(thread::current().id(), id);
                };
                rayon::join(verify, || with_serial(|| install(verify)).unwrap());
                (0..256).into_par_iter().for_each(|_| verify());
                id
            });
            assert_eq!(
                worker,
                with_serial(|| install(|| thread::current().id())).unwrap()
            );
            assert!(!on_worker_thread());
        })
        .unwrap();
    }

    #[test]
    fn unwind_restores_both_the_inner_and_outer_execution_modes() {
        let normal = threads();
        with_serial(|| {
            let worker = install(|| thread::current().id());
            assert!(catch_unwind(|| with_serial(|| install(|| panic!("kernel")))).is_err());
            assert_eq!(threads(), 1);
            assert_eq!(worker, install(|| thread::current().id()));
        })
        .unwrap();
        assert!(catch_unwind(|| with_serial(|| panic!("coordinator"))).is_err());
        assert!(!serial());
        assert_eq!(threads(), normal);
    }

    #[test]
    fn concurrent_tasks_do_not_share_the_override_or_block_each_other() {
        let normal = threads();
        let (ready, started) = mpsc::channel();
        let (release, done) = mpsc::channel();
        let timeout = Duration::from_secs(10);
        thread::scope(|scope| {
            scope.spawn(move || {
                with_serial(|| {
                    install(move || {
                        ready.send(thread::current().id()).unwrap();
                        done.recv_timeout(timeout).unwrap();
                    })
                })
                .unwrap()
            });
            let first = started.recv_timeout(timeout).unwrap();
            assert_eq!(threads(), normal);
            let other = with_serial(|| install(|| thread::current().id())).unwrap();
            assert_ne!(first, other);
            release.send(()).unwrap();
        });
    }

    #[test]
    fn waiting_caller_does_not_lend_its_override_to_unrelated_rayon_jobs() {
        let outer = ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        outer.install(|| {
            rayon::scope(|s| {
                let (send, recv) = mpsc::channel();
                s.spawn(move |_| send.send(!serial()).unwrap());
                with_serial(|| {
                    assert!(!on_worker_thread());
                    let unforced =
                        install(move || recv.recv_timeout(Duration::from_secs(10)).unwrap());
                    assert!(unforced);
                })
                .unwrap();
            });
        });
    }
}
