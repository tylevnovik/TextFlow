//! Admission checks for the large, variable-size parts of one run.
//! Charge *retained* rows only. High thresholds on a big corpus can leave
//! a tiny result. Never silently trim rows or change a user's k.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

const MIB: usize = 1024 * 1024;
const VARIABLE: &str = "TEXTFLOW_SEMANTIC_LIMIT_MIB";
const DEFAULT_MIB: usize = 1024;

thread_local! {
    static HOST_BUDGET: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Set the per-stage allowance for budgets created on this thread during
/// `work`. Enter after dispatching to the analysis thread, then share each
/// constructed budget with its parallel tasks. Nested scopes replace the
/// parent value (including `None`) and restore it on return or unwind.
pub fn with_host_budget<T>(bytes: Option<u64>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<u64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HOST_BUDGET.set(self.0);
        }
    }
    let _restore = Restore(HOST_BUDGET.replace(bytes));
    work()
}

pub struct Budget {
    limit: u64,
    host: Option<u64>,
    configured: Option<u64>,
    used: AtomicUsize,
}

impl Budget {
    pub fn new() -> Result<Self> {
        let configured = std::env::var_os(VARIABLE);
        Self::parse(configured.as_ref().map(|s| s.to_string_lossy()).as_deref())
    }

    fn parse(raw: Option<&str>) -> Result<Self> {
        let configured = raw
            .map(|s| {
                s.trim()
                    .parse::<u64>()
                    .ok()
                    .and_then(|v| v.checked_mul(MIB as u64))
                    .filter(|&v| v > 0)
                    .with_context(|| format!("{VARIABLE} 须为正整数，单位为 MiB"))
            })
            .transpose()?;
        let host = HOST_BUDGET.get();
        let limit = match (host, configured) {
            (Some(bytes), Some(cap)) => bytes.min(cap),
            (Some(bytes), None) | (None, Some(bytes)) => bytes,
            (None, None) => (DEFAULT_MIB * MIB) as u64,
        };
        Ok(Self {
            limit,
            host,
            configured,
            used: AtomicUsize::new(0),
        })
    }

    pub fn audit(&self) -> Value {
        let source = if self.host == Some(self.limit) {
            "host"
        } else if self.configured.is_some() {
            "environment"
        } else {
            "default"
        };
        let limit_mib = if self.limit.is_multiple_of(MIB as u64) {
            json!(self.limit / MIB as u64)
        } else {
            json!(self.limit as f64 / MIB as f64)
        };
        json!({
            "estimate_bytes": self.used.load(Relaxed),
            "limit_mib": limit_mib,
            "limit_bytes": self.limit,
            "limit_source": source,
            "host_budget_bytes": self.host,
            "configured_limit_bytes": self.configured,
            "scope": "retained_rows_and_candidate_vectors",
            "setting": VARIABLE,
        })
    }

    pub fn charge(&self, what: &str, bytes: usize) -> Result<()> {
        let result = self.used.try_update(Relaxed, Relaxed, |n| {
            n.checked_add(bytes).filter(|&v| v as u64 <= self.limit)
        });
        ensure!(
            result.is_ok(),
            "{what}的预计内存超过本阶段预算 {}。可降低近邻数或关键词数、提高相似度阈值，或分开运行各项分析。{}未截断结果。",
            if self.limit < MIB as u64 {
                format!("{} 字节", self.limit)
            } else if self.limit.is_multiple_of(MIB as u64) {
                format!("{} MiB", self.limit / MIB as u64)
            } else {
                format!(
                    "{:.2} MiB（{} 字节）",
                    self.limit as f64 / MIB as f64,
                    self.limit
                )
            },
            if self.host == Some(self.limit) {
                "请释放系统内存或检查主机的内存上限。".to_owned()
            } else {
                format!("可按本机内存调整 {VARIABLE}。")
            }
        );
        Ok(())
    }

    /// A graph or a temporary collection is released at the end of the stage.
    pub fn reserve(&self, what: &str, bytes: usize) -> Result<Reservation<'_>> {
        self.charge(what, bytes)?;
        Ok(Reservation {
            budget: self,
            bytes,
        })
    }

    /// All result tables contain flat objects of numbers, strings and flags.
    /// Estimate map nodes, inline Values and owned strings including keys.
    /// This is an admission estimate, not the process's resident set size.
    pub fn row(&self, what: &str, row: &Value) -> Result<()> {
        let mut bytes = 64usize;
        if let Some(fields) = row.as_object() {
            let pages = match fields.len() {
                0 => 0,
                1..=11 => 1,
                count => count.div_ceil(7) + 1,
            };
            bytes = bytes.saturating_add(pages.saturating_mul(704));
            for (key, value) in fields {
                bytes = bytes.saturating_add(key.len() + 16);
                if let Some(s) = value.as_str() {
                    bytes = bytes.saturating_add(s.len() + 16);
                }
            }
        }
        self.charge(what, bytes)
    }

    pub fn push(&self, what: &str, rows: &mut Vec<Value>, row: Value) -> Result<()> {
        self.row(what, &row)?;
        rows.push(row);
        Ok(())
    }
}

pub struct Reservation<'a> {
    budget: &'a Budget,
    bytes: usize,
}

impl Reservation<'_> {
    pub fn grow(&mut self, what: &str, bytes: usize) -> Result<()> {
        self.budget.charge(what, bytes)?;
        self.bytes += bytes;
        Ok(())
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_replaces_the_fallback_but_respects_an_explicit_cap() -> Result<()> {
        let fallback = Budget::parse(None)?.audit();
        assert_eq!(fallback["limit_source"], "default");
        assert_eq!(fallback["limit_mib"], 1024);
        let host = 3 * MIB as u64 * 1024 + 17;
        with_host_budget(Some(host), || -> Result<()> {
            let b = Budget::parse(None)?;
            b.charge("图", DEFAULT_MIB * MIB + 1)?;
            assert_eq!(b.audit()["limit_bytes"], host);
            assert_eq!(b.audit()["limit_source"], "host");
            assert_eq!(Budget::parse(Some("4096"))?.limit, host);
            let cap = Budget::parse(Some("2048"))?.audit();
            assert_eq!(cap["limit_source"], "environment");
            assert_eq!(cap["host_budget_bytes"], host);
            assert_eq!(cap["configured_limit_bytes"], 2048 * MIB);
            assert_eq!(cap["limit_bytes"], 2048 * MIB);
            assert!(Budget::parse(Some("0")).is_err());
            Ok(())
        })?;
        assert_eq!(Budget::parse(Some("2048"))?.limit, 2048 * MIB as u64);
        Ok(())
    }

    #[test]
    fn sub_mib_and_zero_are_real_limits_without_partial_writes() -> Result<()> {
        let b = with_host_budget(Some(17), Budget::new)?;
        b.charge("图", 17)?;
        let msg = b.charge("图", 1).unwrap_err().to_string();
        assert!(msg.contains("17 字节") && !msg.contains(VARIABLE));
        assert_eq!(b.audit()["estimate_bytes"], 17);
        assert_eq!(b.audit()["limit_mib"], 17.0 / MIB as f64);
        let zero = with_host_budget(Some(0), Budget::new)?;
        zero.charge("图", 0)?;
        let mut rows = vec![json!({"id":1})];
        assert!(zero.push("行", &mut rows, json!({"id":2})).is_err());
        assert_eq!(rows, vec![json!({"id":1})]);
        assert_eq!(zero.audit()["limit_bytes"], 0);
        assert_eq!(zero.audit()["estimate_bytes"], 0);
        Ok(())
    }

    #[test]
    fn nested_scopes_restore_the_caller_after_unwind() {
        let current = || Budget::parse(None).unwrap().host;
        with_host_budget(Some(7), || {
            assert_eq!(with_host_budget(None, current), None);
            assert_eq!(current(), Some(7));
            assert_eq!(with_host_budget(Some(9), current), Some(9));
            let failure =
                std::panic::catch_unwind(|| with_host_budget(Some(9), || panic!("test unwinding")));
            assert!(failure.is_err());
            assert_eq!(current(), Some(7));
        });
        assert_eq!(current(), None);
    }

    #[test]
    fn concurrent_analyses_keep_independent_allowances() {
        let barrier = &std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let jobs = [13, 27].map(|limit| {
                scope.spawn(move || {
                    with_host_budget(Some(limit), || {
                        barrier.wait();
                        let budget = Budget::new();
                        barrier.wait();
                        budget.unwrap().limit
                    })
                })
            });
            assert_eq!(jobs.map(|job| job.join().unwrap()), [13, 27]);
        });
    }

    #[test]
    fn checked_settings_and_temporary_workspace_do_not_change_output_counts() -> Result<()> {
        for invalid in ["0", "1.5", "-1", "", "18446744073709551615"] {
            assert!(Budget::parse(Some(invalid)).is_err());
        }
        let b = Budget::parse(Some(" 1 "))?;
        {
            let mut graph = b.reserve("图", MIB / 2)?;
            graph.grow("图", MIB / 2)?;
            assert!(b.charge("行", 1).is_err());
        }
        let mut rows = Vec::new();
        b.push("行", &mut rows, json!({"title":"ok"}))?;
        let msg = b
            .push("行", &mut rows, json!({"title":"x".repeat(MIB)}))
            .unwrap_err()
            .to_string();
        assert!(msg.contains(VARIABLE) && msg.contains("1 MiB"));
        assert_eq!(rows.len(), 1);
        assert!(b.charge("行", usize::MAX).is_err());
        Ok(())
    }
}
