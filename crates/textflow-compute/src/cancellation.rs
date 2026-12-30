//! Cooperative cancellation belongs to one request, never to a shared
//! thread pool. The last checkpoint races the stop request atomically.
use anyhow::Result;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const WAITING: u8 = 0;
const RUNNING: u8 = 1;
const STOP: u8 = 2;
const PUBLISH: u8 = 3;

/// A default (unobserved) request has no atomic allocation or cancellation.
#[derive(Default, Clone)]
pub struct RunControl {
    pub(crate) branches: Option<crate::branches::Session>,
    state: Option<Arc<AtomicU8>>,
    memory_reserve_mib: Option<u64>,
    watch: Option<Arc<crate::resources::Watch>>,
    overlap: Option<bool>,
    vector_cache: Option<std::path::PathBuf>,
    refresh: Option<crate::semantic::FreshVectors>,
    model_root: Option<std::path::PathBuf>,
}

#[derive(Debug)]
pub struct Stopped;
impl std::error::Error for Stopped {}
impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("已停止当前计算，未写入本次结果。")
    }
}

impl RunControl {
    /// Set by the host, never by an imported graph or request.
    pub fn with_memory_reserve_mib(mut self, reserve: Option<u64>) -> Self {
        self.memory_reserve_mib = reserve;
        self.watch = None;
        self
    }
    pub fn memory_budget(&self) -> Result<crate::resources::Budget> {
        crate::resources::Budget::current(self.memory_reserve_mib)
    }
    pub fn admission(&self, query: &crate::Query) -> Result<crate::resources::Decision> {
        Ok(crate::resources::Forecast::admit(
            query,
            self.memory_budget()?,
        ))
    }
    pub(crate) fn scheduled(&self, decision: &crate::resources::Decision) -> Self {
        let mut active = self.clone().guard_memory();
        // Unknown host memory keeps the original conservative large-input
        // thresholds. Never opt a caller in just because the sample is missing.
        active.overlap = decision
            .budget
            .memory
            .map(|_| !decision.estimate.sequential_branches);
        active
    }
    pub(crate) fn parallel_branches(&self, items: usize, unknown_limit: usize) -> bool {
        items >= crate::resources::BRANCH_MIN && self.overlap.unwrap_or(items <= unknown_limit)
    }
    pub(crate) fn overlap_branches(&self) -> bool {
        self.overlap.unwrap_or(true)
    }
    pub fn guard_memory(mut self) -> Self {
        self.watch
            .get_or_insert_with(|| Arc::new(crate::resources::Watch::new(self.memory_reserve_mib)));
        self
    }
    pub fn watched() -> Self {
        Self {
            state: Some(Arc::new(AtomicU8::new(WAITING))),
            ..Default::default()
        }
    }
    /// Only a local host, never an imported query, can select a cache file.
    pub fn with_vector_cache(mut self, path: std::path::PathBuf) -> Self {
        self.vector_cache = Some(path);
        self
    }
    /// A forced run may fill the cache, but must never reuse old vectors.
    pub fn with_model_store(mut self, root: std::path::PathBuf, refresh: bool) -> Self {
        self.model_root = Some(root);
        self.refresh = refresh.then(crate::semantic::FreshVectors::default);
        self
    }
    pub(crate) fn refresh_vectors(&self) -> Option<crate::semantic::FreshVectors> {
        self.refresh.clone()
    }
    pub(crate) fn model_root(&self) -> Option<&std::path::Path> {
        self.model_root.as_deref()
    }
    pub(crate) fn vector_cache(&self) -> Option<&std::path::Path> {
        self.vector_cache.as_deref()
    }
    /// Only the selected native backend arms cancellation.
    pub fn start(&self) {
        if let Some(state) = &self.state {
            let _ = state.compare_exchange(WAITING, RUNNING, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    pub fn is_running(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|v| v.load(Ordering::Acquire) == RUNNING)
    }
    pub fn is_stopping(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|v| v.load(Ordering::Acquire) == STOP)
    }
    pub fn request_stop(&self) -> bool {
        self.state.as_ref().is_some_and(|v| {
            v.compare_exchange(RUNNING, STOP, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        })
    }
    fn memory_stop(&self) -> Option<&str> {
        if let Some(watch) = &self.watch
            && !self
                .state
                .as_ref()
                .is_some_and(|v| v.load(Ordering::Acquire) == PUBLISH)
        {
            return watch.poll();
        }
        None
    }
    /// A kernel can stop early without allocating an error per row.
    /// Its coordinator calls check() to recover the original reason.
    pub(crate) fn should_abort_work(&self) -> bool {
        self.is_stopping() || self.memory_stop().is_some()
    }
    pub fn check(&self) -> Result<()> {
        if self.is_stopping() {
            return Err(Stopped.into());
        }
        if let Some(reason) = self.memory_stop() {
            anyhow::bail!("{reason}");
        }
        Ok(())
    }
    /// Check again at the last rollback point even after the user-facing
    /// cancellation window has closed. Never turn an earlier stop into success.
    pub fn check_memory_now(&self) -> Result<()> {
        // Isolation boundaries force a fresh memory reading before treating
        // an error as local. A manual stop applies to all branches as well.
        if self.is_stopping() {
            return Err(Stopped.into());
        }
        let Some(watch) = &self.watch else {
            return crate::resources::check_system(self.memory_reserve_mib);
        };
        if let Some(reason) = watch.force() {
            anyhow::bail!("{reason}");
        }
        Ok(())
    }
    pub fn publish(&self) -> Result<()> {
        if self.watch.is_some() && !self.is_stopping() {
            self.check_memory_now()?;
        }
        if let Some(state) = &self.state
            && state.compare_exchange(RUNNING, PUBLISH, Ordering::AcqRel, Ordering::Acquire)
                == Err(STOP)
        {
            return Err(Stopped.into());
        }
        Ok(())
    }
    /// Re-arm only after a matrix variant has committed.
    pub fn next_variant(&self) {
        if let Some(state) = &self.state {
            let _ = state.compare_exchange(PUBLISH, RUNNING, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forced_check_preserves_an_accepted_matrix_stop() {
        let control = RunControl::watched();
        control.start();
        control.publish().unwrap();
        control.next_variant();
        assert!(control.request_stop());
        assert!(control.check_memory_now().unwrap_err().is::<Stopped>());
        control.next_variant();
        assert!(control.check().unwrap_err().is::<Stopped>());
    }
    #[test]
    fn kernels_and_publication_retain_the_original_resource_error() {
        let c = RunControl::watched()
            .with_memory_reserve_mib(Some(0))
            .guard_memory();
        c.start();
        assert!(c.should_abort_work());
        assert!(!c.is_stopping());
        let reason = c.check().unwrap_err().to_string();
        assert!(reason.contains("预留"));
        assert_eq!(c.clone().publish().unwrap_err().to_string(), reason);
        assert_eq!(c.check_memory_now().unwrap_err().to_string(), reason);
        assert!(c.is_running());
    }
    #[test]
    fn stop_and_publish_are_mutually_exclusive() {
        for _ in 0..32 {
            let a = RunControl::watched();
            assert!(!a.request_stop());
            a.start();
            let b = a.clone();
            let (stopped, published) = std::thread::scope(|s| {
                let other = s.spawn(|| b.request_stop());
                let written = a.publish().is_ok();
                (other.join().unwrap(), written)
            });
            assert_ne!(stopped, published);
            assert!(!a.request_stop());
            if published {
                a.next_variant();
                assert!(a.request_stop())
            }
            assert!(a.check().unwrap_err().is::<Stopped>());
        }
    }
    #[test]
    fn stopping_one_request_never_stops_the_process() {
        let control = RunControl::watched();
        control.start();
        let input = serde_json::json!({"documents":[{"doc_id":"A","raw_text":"alpha beta"}],"options":{"topic_model":{"topic_algorithm":"nmf"}}});
        let result = crate::analyze_cancellable(
            serde_json::from_value(input.clone()).unwrap(),
            &control,
            |step, _| {
                if step >= 0.74 {
                    control.request_stop();
                }
            },
        );
        assert!(result.is_err_and(|e| e.is::<Stopped>()));
        assert_eq!(
            crate::analyze(serde_json::from_value(input).unwrap())
                .unwrap()
                .token_count,
            2
        );
    }
}
