//! A forecast is local to a run. It is deliberately not part of Options,
//! project data, request snapshots or their reproducibility fingerprints.
mod estimate;
mod guard;
mod monitor;
use crate::{Options, Query, Stage};
use anyhow::{Context, Result, bail};
pub use estimate::{estimate, has_cjk, measure};
pub(crate) use guard::Watch;
pub use guard::check_read;
pub(crate) use guard::check_system;
pub use monitor::{Memory, Sample, Sampler, memory};
use serde::{Deserialize, Serialize};
use textflow_kernels::runtime;

pub const MIB: u64 = 1 << 20;
pub(crate) const BRANCH_MIN: usize = 16_384;
pub const RESERVE_ENV: &str = "TEXTFLOW_MEMORY_RESERVE_MIB";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct InputSize {
    pub documents: u64,
    pub text_bytes: u64,
    pub max_text_bytes: u64,
    /// Heap owned by per-document metadata: map nodes, keys and nested values.
    #[serde(default)]
    pub metadata_bytes: u64,
    pub tokens: Option<u64>,
    /// Estimated counts for supplied token streams, never the sampled words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_vocabulary: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_bigrams: Option<u64>,
    pub rules: u64,
    pub cjk: bool,
    pub stage: Stage,
}

impl InputSize {
    /// Add a raw document without retaining a second copy on the worker.
    pub fn push(&mut self, text: &str) {
        self.documents = self.documents.saturating_add(1);
        self.text_bytes = self.text_bytes.saturating_add(text.len() as u64);
        self.max_text_bytes = self.max_text_bytes.max(text.len() as u64);
        self.cjk = self.cjk || has_cjk(text);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cost {
    pub label: String,
    pub bytes: u64,
    pub advice: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Estimate {
    pub input: InputSize,
    pub threads: usize,
    /// Preserve kernel parallelism but do not overlap independent branches.
    #[serde(default)]
    pub sequential_branches: bool,
    /// An identical, verified result can skip the entire analysis step.
    #[serde(default)]
    pub reissue: bool,
    pub request_bytes: u64,
    pub parts: Vec<Cost>,
}
impl Estimate {
    pub fn bytes(&self) -> u64 {
        self.parts
            .iter()
            .fold(0u64, |n, c| n.saturating_add(c.bytes))
    }
    pub fn largest(&self) -> Option<&Cost> {
        self.parts.iter().max_by_key(|v| v.bytes)
    }
}

#[derive(Debug, Clone)]
pub struct Forecast {
    /// The OS has already excluded the loaded query from available memory.
    /// A draft preview has no such credit. Extra copies made by routes
    /// remain part of the peak in both cases.
    loaded_bytes: u64,
    pub normal: Estimate,
    pub serial: Estimate,
    /// Descending widths. Simultaneous branch work can change abruptly,
    /// so interpolation and binary search would miss valid configurations.
    intermediate: Vec<Estimate>,
}

impl Forecast {
    /// A host that has verified an exact request identity can try to
    /// restore existing results. Only charge the compressed tables to be
    /// reloaded and the scratch needed while validating and copying them.
    pub fn reissue(request: &Decision, retained: u64, scratch: u64, streams: usize) -> Self {
        let plan = |threads: usize| {
            let workers = threads.min(streams) as u64;
            let buffers = workers.saturating_mul(256 * 1024);
            let restoring = retained.saturating_add(scratch.max(buffers));
            Estimate {
                input: request.estimate.input,
                threads,
                request_bytes: request.loaded_bytes,
                reissue: true,
                parts: vec![
                    Cost {
                        label: "输入语料与词典".into(),
                        bytes: request.loaded_bytes,
                        advice: "已载入本次请求。".into(),
                    },
                    Cost {
                        label: "核验并复用历史结果".into(),
                        bytes: restoring,
                        advice: "请释放内存后重试，或关闭不需要的导出。".into(),
                    },
                ],
                ..Default::default()
            }
        };
        let n = request.requested_threads.clamp(1, 32);
        Self {
            loaded_bytes: request.loaded_bytes,
            normal: plan(n),
            serial: plan(1),
            intermediate: (2..n).rev().map(plan).collect(),
        }
    }

    pub fn new(input: InputSize, options: &Options, threads: usize) -> Self {
        Self::bounds(input, options, threads).alternatives(options)
    }
    fn bounds(input: InputSize, options: &Options, threads: usize) -> Self {
        let normal = estimate(input, options, threads.clamp(1, 32));
        let serial = if normal.threads == 1 {
            normal.clone()
        } else {
            estimate(input, options, 1)
        };
        Self {
            normal,
            serial,
            intermediate: Vec::new(),
            loaded_bytes: 0,
        }
    }
    fn alternatives(mut self, options: &Options) -> Self {
        let input = self.normal.input;
        for n in (2..=self.normal.threads).rev() {
            let full = if n == self.normal.threads {
                self.normal.bytes()
            } else {
                let plan = estimate(input, options, n);
                let cost = plan.bytes();
                self.intermediate.push(plan);
                cost
            };
            // Keep all workers for one operation at a time before reducing
            // the pool. Skip an identical fallback to avoid misleading UI.
            let staggered = estimate::scheduled(input, options, n, true);
            if staggered.bytes() < full {
                self.intermediate.push(staggered);
            }
        }
        self
    }
    pub fn query(query: &Query) -> Self {
        let mut f = Self::new(measure(query), &query.options, runtime::effective_limit());
        f.loaded_bytes = f.normal.request_bytes;
        f
    }

    /// The worker has a fresh budget, so the common path need only compute
    /// the two endpoints. An open UI preview keeps alternatives for resampling.
    pub(crate) fn admit(query: &Query, budget: Budget) -> Decision {
        Self::loaded(measure(query), &query.options, budget)
    }
    /// A just-captured request can be evaluated against the new amount of
    /// free RAM without another pass over the same immutable documents.
    pub fn loaded(input: InputSize, options: &Options, budget: Budget) -> Decision {
        let mut f = Self::bounds(input, options, runtime::effective_limit());
        f.loaded_bytes = f.normal.request_bytes;
        if budget
            .usable_bytes
            .is_some_and(|b| f.normal.bytes().saturating_sub(f.loaded_bytes) > b)
        {
            f = f.alternatives(options);
        }
        f.decide(budget)
    }

    /// Reapply the latest host sample without rescanning the corpus.
    pub fn decide(&self, budget: Budget) -> Decision {
        let normal_bytes = self.normal.bytes();
        let serial_bytes = self.serial.bytes();
        let fits = |n: u64| {
            budget
                .usable_bytes
                .is_none_or(|b| b > 0 && n.saturating_sub(self.loaded_bytes) <= b)
        };
        let (mode, selected) = if fits(normal_bytes) {
            (Mode::Normal, &self.normal)
        } else if let Some(best) = self.intermediate.iter().find(|v| fits(v.bytes())) {
            (
                if best.threads == self.normal.threads {
                    Mode::Staggered
                } else {
                    Mode::Reduced
                },
                best,
            )
        } else if self.normal.threads > 1 && fits(serial_bytes) {
            (Mode::Serial, &self.serial)
        } else {
            let smallest = self
                .intermediate
                .iter()
                .chain([&self.serial, &self.normal])
                .min_by_key(|v| v.bytes())
                .unwrap_or(&self.serial);
            (Mode::Blocked, smallest)
        };
        Decision {
            budget,
            mode,
            requested_threads: self.normal.threads,
            normal_bytes,
            serial_bytes,
            loaded_bytes: self.loaded_bytes,
            additional_bytes: selected.bytes().saturating_sub(self.loaded_bytes),
            estimated_bytes: selected.bytes(),
            estimate: selected.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Budget {
    /// None means the OS did not expose a reliable reading. Zero is real.
    pub memory: Option<Memory>,
    pub reserve_bytes: u64,
    pub configured_reserve_mib: Option<u64>,
    pub usable_bytes: Option<u64>,
}

/// Keep one eighth of physical memory available for other programs, rounded
/// up to whole GiB. Small machines keep at most one quarter. No process cap.
pub fn reserve(total: u64) -> u64 {
    const GIB: u64 = 1024 * MIB;
    (total.div_ceil(8 * GIB).max(2) * GIB).min(total / 4)
}

pub fn parse_mib(raw: &str) -> Result<u64> {
    let n = raw
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.checked_mul(MIB).is_some())
        .context("预留内存须为正整数，单位为 MiB，数值不能溢出")?;
    Ok(n)
}

impl Budget {
    pub fn system(sample: Option<Memory>) -> Self {
        Self::new(sample, None)
    }
    pub fn current(host_reserve_mib: Option<u64>) -> Result<Self> {
        Self::from_sample(memory(), host_reserve_mib)
    }
    pub fn from_sample(sample: Option<Memory>, host_reserve_mib: Option<u64>) -> Result<Self> {
        let configured = match host_reserve_mib {
            Some(n) => Some(n),
            None => std::env::var_os(RESERVE_ENV)
                .map(|s| {
                    parse_mib(&s.to_string_lossy()).with_context(|| format!("请检查 {RESERVE_ENV}"))
                })
                .transpose()?,
        };
        if let Some(n) = configured
            && (n == 0 || n.checked_mul(MIB).is_none())
        {
            bail!("系统预留量须为正整数，单位为 MiB，数值不能溢出");
        }
        Ok(Self::new(sample, configured))
    }
    fn new(sample: Option<Memory>, configured_reserve_mib: Option<u64>) -> Self {
        let memory = sample.filter(|m| m.total_bytes > 0 && m.available_bytes <= m.total_bytes);
        let reserve_bytes = configured_reserve_mib.map_or_else(
            || memory.map_or(0, |m| reserve(m.total_bytes)),
            |n| n.saturating_mul(MIB),
        );
        let usable_bytes = memory.map(|m| m.available_bytes.saturating_sub(reserve_bytes));
        Self {
            memory,
            reserve_bytes,
            configured_reserve_mib,
            usable_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Normal,
    Staggered,
    Reduced,
    Serial,
    Blocked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub loaded_bytes: u64,
    pub additional_bytes: u64,
    pub budget: Budget,
    pub mode: Mode,
    pub requested_threads: usize,
    pub normal_bytes: u64,
    pub serial_bytes: u64,
    pub estimated_bytes: u64,
    pub estimate: Estimate,
}

pub fn bytes(n: u64) -> String {
    match n {
        0 => "0 MiB".into(),
        n if n >= MIB * 1024 => format!("{:.2} GiB", n as f64 / (1024 * MIB) as f64),
        n if n < MIB => format!("{} KiB", n.div_ceil(1024)),
        _ => format!("{:.1} MiB", n as f64 / MIB as f64),
    }
}

impl Decision {
    pub fn label(&self) -> &'static str {
        match self.mode {
            Mode::Normal if self.budget.memory.is_none() => "系统读数不可用",
            Mode::Normal if self.tight() => "预算偏紧",
            Mode::Normal => "可以运行",
            Mode::Staggered => "分支依次运行",
            Mode::Reduced if self.estimate.sequential_branches => "分支依次运行并减少线程",
            Mode::Reduced => "将降低并行度",
            Mode::Serial => "将串行运行",
            Mode::Blocked => "内存预算不足",
        }
    }
    pub fn tight(&self) -> bool {
        self.budget
            .usable_bytes
            .is_some_and(|b| self.additional_bytes >= b - b / 5)
    }
    pub fn summary(&self) -> String {
        let predicted = bytes(self.estimated_bytes);
        let mut msg = match self.mode {
            Mode::Normal if self.estimate.reissue => format!("复用已有结果预计需要 {predicted}"),
            Mode::Normal => format!("预计需要 {predicted}"),
            Mode::Staggered => format!(
                "分支并行预计 {}，保留 {} 个线程并依次执行分支后预计 {predicted}",
                bytes(self.normal_bytes),
                self.estimate.threads
            ),
            Mode::Reduced => format!(
                "{} 线程预计 {}，{}调整为 {} 线程后预计 {predicted}",
                self.requested_threads,
                bytes(self.normal_bytes),
                if self.estimate.sequential_branches {
                    "分支依次执行并"
                } else {
                    ""
                },
                self.estimate.threads
            ),
            Mode::Serial => format!(
                "并行预计 {}，调整为单线程后预计 {predicted}",
                bytes(self.normal_bytes)
            ),
            Mode::Blocked => format!("内存预算不足。预计最低峰值 {predicted}"),
        };
        if self.loaded_bytes > 0 {
            msg.push_str(&format!(
                "，扣除已读入的数据还需 {}",
                bytes(self.additional_bytes)
            ));
        }
        if let Some(usable) = self.budget.usable_bytes {
            msg.push_str(&format!("，本次可用 {}。", bytes(usable)));
        } else {
            msg.push('。');
        }
        if let Some(m) = self.budget.memory {
            msg.push_str(&format!(
                "系统可用 {}，预留 {}。",
                bytes(m.available_bytes),
                bytes(self.budget.reserve_bytes)
            ));
        } else {
            msg.push_str("暂时无法读取系统可用内存。");
        }
        msg
    }
    pub fn advice(&self) -> String {
        if self
            .budget
            .memory
            .is_some_and(|m| m.available_bytes <= self.budget.reserve_bytes)
        {
            return "系统可用内存已进入预留区，请先释放内存或检查系统预留设置。".into();
        }
        if let Some(part) = self.estimate.largest() {
            return format!("{}约占 {}。{}", part.label, bytes(part.bytes), part.advice);
        }
        "请缩小输入范围或释放内存后重试。".into()
    }
    pub fn ensure_allowed(&self) -> Result<()> {
        if self.mode == Mode::Blocked {
            bail!("{}{}", self.summary(), self.advice());
        }
        Ok(())
    }
    pub fn run<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.ensure_allowed()?;
        if matches!(self.mode, Mode::Serial | Mode::Reduced) {
            runtime::with_threads(self.estimate.threads, f).map_err(anyhow::Error::msg)?
        } else {
            f()
        }
    }
}

#[cfg(test)]
mod tests;
