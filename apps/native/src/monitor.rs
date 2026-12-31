//! All OS calls run on the background executor. The sidebar is its own view
//! so that a sample does not rebuild an idle document table or graph.
mod view;
use super::*;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use textflow_core::resources::{self as res, Budget, Decision, Forecast, Sample, Sampler, bytes};

const CAPACITY: usize = 60;

fn under_pressure(sample: Sample, reserve_mib: Option<u64>) -> bool {
    Budget::from_sample(sample.memory, reserve_mib).is_ok_and(|b| b.usable_bytes == Some(0))
}

#[derive(Default)]
struct Readout {
    memory: Option<u64>,
    low: bool,
}
impl Render for Readout {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::get(cx);
        let label = if self.low {
            "偏低".to_owned()
        } else {
            self.memory.map(short).unwrap_or_else(|| "…".into())
        };
        text(label, 11.5, if self.low { p.amber } else { muted(p) }).whitespace_nowrap()
    }
}

fn short(v: u64) -> String {
    if v >= 1024 * res::MIB {
        format!("{:.1} G", v as f64 / (1024 * res::MIB) as f64)
    } else {
        format!("{} M", v.div_ceil(res::MIB))
    }
}

pub(super) struct Panel {
    pub(super) previous: Option<FocusHandle>,
    pub(super) scroll: ScrollHandle,
    pub(super) input: Entity<InputState>,
    pub(super) error: Option<String>,
    projection: Option<Result<Forecast, String>>,
    _task: Task<()>,
}
#[derive(Default)]
struct Reading {
    samples: VecDeque<Sample>,
    peak: Option<u64>,
}
impl Reading {
    fn push(&mut self, sample: Sample) {
        if self.samples.len() == CAPACITY {
            self.samples.pop_front();
        }
        self.peak = self.peak.max(sample.process_bytes);
        self.samples.push_back(sample);
    }
    fn latest(&self) -> Sample {
        self.samples.back().copied().unwrap_or_default()
    }
}

struct Run {
    name: &'static str,
    gate: Option<Decision>,
    peak: Option<u64>,
    active: bool,
}

pub struct Monitor {
    reading: Reading,
    readout: Entity<Readout>,
    run: Option<Run>,
    pub(super) panel: Option<Panel>,
}

impl Monitor {
    #[cfg(feature = "capture")]
    pub(super) fn sampled_run(&self) -> bool {
        self.panel.is_some() && self.run.as_ref().is_some_and(|r| r.gate.is_some())
    }
    #[cfg(feature = "capture")]
    pub(super) fn sampled(&self) -> bool {
        self.panel
            .as_ref()
            .is_some_and(|p| p.error.is_none() && matches!(p.projection, Some(Ok(_))))
            && self.reading.latest().memory.is_some()
            && self.reading.latest().process_bytes.is_some()
            && self.reading.samples.len() >= 2
    }
    pub(super) fn new(cx: &mut Context<Studio>) -> Self {
        let readout = cx.new(|_| Readout::default());
        cx.spawn(async move |weak, cx| {
            let mut sampler = None;
            loop {
                let start = Instant::now();
                let (next, sample) = cx
                    .background_spawn(async move {
                        let mut current = sampler.unwrap_or_else(Sampler::default);
                        let sample = current.sample();
                        (Some(current), sample)
                    })
                    .await;
                sampler = next;
                if weak
                    .update(cx, |s, cx| {
                        s.monitor.reading.push(sample);
                        if let Some(run) = s.monitor.run.as_mut().filter(|r| r.active) {
                            run.peak = run.peak.max(sample.process_bytes);
                        }
                        let low = under_pressure(sample, s.prefs.reserve_mib);
                        if low && sample.workers != 0 {
                            // Only the parked worker is eligible. Waiting for
                            // the child to exit must not stall the GPUI thread.
                            cx.background_spawn(async {
                                textflow_core::semantic::release_warm_worker()
                            })
                            .detach();
                        }
                        s.monitor.readout.update(cx, |ui, cx| {
                            if ui.low != low
                                || ui.memory.map(short) != sample.process_bytes.map(short)
                            {
                                ui.memory = sample.process_bytes;
                                ui.low = low;
                                cx.notify();
                            }
                        });
                        if s.monitor.panel.is_some()
                            || s.editor.as_ref().is_some_and(|e| e.form.forecast.is_some())
                        {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(
                        Duration::from_secs(1)
                            .saturating_sub(start.elapsed())
                            .max(Duration::from_millis(200)),
                    )
                    .await;
            }
        })
        .detach();
        Self {
            reading: Reading::default(),
            readout,
            run: None,
            panel: None,
        }
    }
    pub(super) fn begin(&mut self, op: Op) {
        let name = match op {
            Op::RunWorkflow => "工作流",
            Op::RunExperimentMatrix => "对照实验",
            Op::QuickAnalyze => "快速统计",
            Op::ImportProjectFiles => "导入语料",
            Op::InspectSources => "预览文件",
            Op::ExportProject => "导出分析结果",
            Op::ExportQuick => "导出快速统计",
            Op::ExportProjectBackup => "备份项目",
            _ => return,
        };
        self.run = Some(Run {
            name,
            gate: None,
            peak: None,
            active: true,
        });
    }
    pub(super) fn admission(&mut self, data: &Value) {
        if let Some(run) = &mut self.run
            && run.active
            && let Ok(gate) = serde_json::from_value(data.clone())
        {
            run.gate = Some(gate);
        }
    }
    pub(super) fn finish(&mut self) {
        if let Some(run) = &mut self.run {
            run.active = false;
        }
    }
}

/// Four fractional digits keep every whole-MiB setting round-trippable.
fn reserve_text(mib: u64) -> String {
    format!("{:.4}", mib as f64 / 1024.)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(super) fn reserve_input(value: &str, total: Option<u64>) -> Result<u64, String> {
    let bad = "请填写大于零的 GiB 数值，例如 4 或 1.5。";
    let n = value.trim().parse::<f64>().map_err(|_| bad)?;
    if !n.is_finite() || !(1. / 1024. ..(u64::MAX / res::MIB / 1024) as f64).contains(&n) {
        return Err(bad.into());
    }
    let mib = (n * 1024.).round() as u64;
    if total.is_some_and(|t| mib.saturating_mul(res::MIB) >= t) {
        return Err("预留量须小于物理内存总量。".into());
    }
    Ok(mib)
}

impl Studio {
    pub(super) fn live_budget(&self) -> anyhow::Result<Budget> {
        Budget::from_sample(self.monitor.reading.latest().memory, self.prefs.reserve_mib)
    }
    pub(super) fn open_monitor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.monitor.panel.is_some()
            || self.editor.is_some()
            || self.guide.is_some()
            || self.confirm.active()
            || self.find.is_some()
        {
            return;
        }
        let previous = w.focused(cx);
        w.focus(&self.focus, cx);
        let initial = self
            .prefs
            .reserve_mib
            .map_or_else(String::new, reserve_text);
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("自定")
                .default_value(initial)
        });
        let task = self.monitor_forecast(cx);
        self.monitor.panel = Some(Panel {
            input,
            previous,
            scroll: Default::default(),
            error: None,
            projection: None,
            _task: task,
        });
        cx.notify();
    }
    /// Refresh after an import or project switch without losing an unsaved
    /// reserve value, focus or scroll position. Dropping the old task cancels
    /// delivery of the old projection.
    pub(super) fn update_monitor(&mut self, project_changed: bool, cx: &mut Context<Self>) {
        if project_changed {
            self.monitor.run = None;
        }
        if self.monitor.panel.is_some() {
            let next = self.monitor_forecast(cx);
            if let Some(panel) = self.monitor.panel.as_mut() {
                panel.projection = None;
                panel._task = next;
            }
        }
    }
    fn monitor_forecast(&self, cx: &mut Context<Self>) -> Task<()> {
        let snapshot = self.ws.clone();
        let draft = self.graph.draft.clone();
        cx.spawn(async move |this, cx| {
            let projection = cx
                .background_spawn(async move {
                    if snapshot.current_project.is_none() {
                        return Err("打开项目后，这里会预估当前工作流的内存用量。".into());
                    }
                    if snapshot.corpus.is_empty() {
                        return Err("请先向项目中导入语料。".into());
                    }
                    let plan = textflow_core::inspect_workflow(&draft).map_err(|e| e.message)?;
                    let forecast = plan.forecast(&snapshot);
                    if forecast.normal.input.documents == 0 {
                        return Err("当前流程没有选中文档，请检查输入节点。".into());
                    }
                    Ok(forecast)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(panel) = &mut s.monitor.panel {
                    panel.projection = Some(projection);
                    cx.notify();
                }
            });
        })
    }
    pub(super) fn close_monitor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let previous = self.monitor.panel.take().and_then(|p| p.previous);
        w.focus(previous.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }
    pub(super) fn reserve_change(&mut self, auto: bool, w: &mut Window, cx: &mut Context<Self>) {
        let total = self.monitor.reading.latest().memory.map(|m| m.total_bytes);
        let Some(panel) = &mut self.monitor.panel else {
            return;
        };
        let new = if auto {
            None
        } else {
            match reserve_input(panel.input.read(cx).value().as_str(), total) {
                Ok(mib) => Some(mib),
                Err(e) => {
                    panel.error = Some(e);
                    cx.notify();
                    return;
                }
            }
        };
        panel.error = None;
        panel.input.update(cx, |i, cx| {
            i.set_value(new.map_or_else(String::new, reserve_text), w, cx)
        });
        self.prefs.reserve_mib = new;
        w.focus(&self.focus, cx);
        self.save_preferences(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPACITY, Reading, Sample, reserve_input, reserve_text};
    #[test]
    fn pressure_respects_the_user_reserve_and_requires_a_real_sample() {
        let sample = Sample {
            memory: Some(super::res::Memory {
                total_bytes: 8 << 30,
                available_bytes: 2 << 30,
            }),
            ..Default::default()
        };
        assert!(super::under_pressure(sample, Some(2048)));
        assert!(!super::under_pressure(sample, Some(2047)));
        assert!(!super::under_pressure(Sample::default(), Some(2048)));
    }

    #[test]
    fn reserve_uses_gib_and_does_not_round_up_to_the_whole_machine() {
        for bad in ["", "0", "NaN", "-3", "1e999", "0.000001", "8", "7.99999"] {
            assert!(reserve_input(bad, Some(8 << 30)).is_err());
        }
        assert_eq!(reserve_input(" 2.5 ", Some(16 << 30)).unwrap(), 2560);
        assert_eq!(reserve_input("12", None).unwrap(), 12288);
        assert_eq!(reserve_text(12 * 1024), "12");
        assert_eq!(reserve_text(1536), "1.5");
        for n in (1..=1024).chain(97_000..=99_000) {
            assert_eq!(reserve_input(&reserve_text(n), None).unwrap(), n);
        }
    }
    #[test]
    fn sampling_is_bounded_and_an_unavailable_reading_is_not_a_zero() {
        let mut data = Reading::default();
        assert!(data.peak.is_none());
        for i in 1..=180 {
            data.push(Sample {
                process_bytes: Some(200 - i),
                ..Default::default()
            });
        }
        data.push(Sample::default());
        assert_eq!(data.samples.len(), CAPACITY);
        assert_eq!(data.peak, Some(199));
        assert_eq!(data.latest().process_bytes, None);
    }
}
