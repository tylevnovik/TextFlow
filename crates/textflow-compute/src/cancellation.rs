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
    state: Option<Arc<AtomicU8>>,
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
    pub fn check(&self) -> Result<()> {
        if self.is_stopping() {
            return Err(Stopped.into());
        }
        Ok(())
    }
    pub fn publish(&self) -> Result<()> {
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
