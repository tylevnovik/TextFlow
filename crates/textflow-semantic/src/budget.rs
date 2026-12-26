//! Admission checks for the large, variable-size parts of one run.
//! Charge *retained* rows only. High thresholds on a big corpus can leave
//! a tiny result. Never silently trim rows or change a user's k.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const MIB: usize = 1024 * 1024;
const VARIABLE: &str = "TEXTFLOW_SEMANTIC_LIMIT_MIB";
const DEFAULT_MIB: usize = 1024;

pub struct Budget {
    limit: usize,
    used: AtomicUsize,
}

impl Budget {
    pub fn new() -> Result<Self> {
        let configured = std::env::var_os(VARIABLE);
        Self::parse(configured.as_ref().map(|s| s.to_string_lossy()).as_deref())
    }

    fn parse(raw: Option<&str>) -> Result<Self> {
        let limit = raw
            .map(str::trim)
            .map_or(Some(DEFAULT_MIB), |s| s.parse::<usize>().ok())
            .and_then(|v| v.checked_mul(MIB))
            .filter(|&v| v > 0)
            .with_context(|| format!("{VARIABLE} 须为正整数，单位为 MiB"))?;
        Ok(Self {
            limit,
            used: AtomicUsize::new(0),
        })
    }

    pub fn audit(&self) -> Value {
        json!({"estimate_bytes":self.used.load(Relaxed),"limit_mib":self.limit/MIB,
               "scope":"retained_rows_and_candidate_vectors","setting":VARIABLE})
    }

    pub fn charge(&self, what: &str, bytes: usize) -> Result<()> {
        let result = self.used.try_update(Relaxed, Relaxed, |n| {
            n.checked_add(bytes).filter(|&v| v <= self.limit)
        });
        ensure!(
            result.is_ok(),
            "{what}的预计内存超过本次分析预算 {} MiB。可降低近邻数或关键词数、提高相似度阈值、分开运行各项分析，或按本机内存上调 {VARIABLE}。未截断结果。",
            self.limit / MIB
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
