//! Top-level intervals are sequential. Never stack the overlapping TF-IDF,
//! aggregate, and per-file timers inside their parent intervals.
use super::*;

const NAMES: [&str; 5] = ["读取输入", "写入快照", "分析计算", "打包导出", "保存记录"];
const TIPS: [&str; 5] = [
    "输入阶段最长。检查语料范围和已启用的词表。增量运行可以复用同一项目未变的规则。",
    "快照阶段最长。快照保存本次正文、规则与参数，供之后独立复算。试选参数时可先用小范围语料。",
    "计算阶段最长。下方有预处理、统计与向量分析的用时。逐篇内容未变时，可以在工作流设置中启用增量运行。",
    "打包和导出阶段最长。做参数对照时可关闭暂时不用的导出格式。之后仍可从运行记录生成文件。",
    "保存阶段最长。每次运行会保留独立的历史产物。可先用快速统计探索，再运行正式流程。",
];
#[derive(Clone, Copy)]
pub(super) struct Profile {
    values: [f64; 5],
    sum: f64,
    longest: usize,
    elapsed: Option<f64>,
}
fn duration(ms: f64) -> String {
    if ms >= 1000. {
        format!("{:.2} 秒", ms / 1000.)
    } else if ms >= 100. {
        format!("{ms:.0} ms")
    } else if ms >= 1. {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.2} ms")
    }
}
impl Profile {
    pub(super) fn read(trace: &Value) -> Option<Self> {
        let io = trace.get("io")?;
        let read = |v: &Value| v.as_f64().filter(|x| x.is_finite() && *x >= 0.);
        let values = [
            read(&io["input_ms"])?,
            read(&io["snapshot_ms"])?,
            read(&trace["total_compute_ms"])?,
            read(&io["package_ms"])?,
            read(&io["persist_ms"])?,
        ];
        let sum = values.iter().sum::<f64>();
        if !sum.is_finite() || sum <= 0. {
            return None;
        }
        let longest = (0..values.len()).max_by(|a, b| values[*a].total_cmp(&values[*b]))?;
        let elapsed = read(&trace["elapsed_ms"]).filter(|v| *v > 0.);
        Some(Self {
            values,
            sum,
            longest,
            elapsed,
        })
    }

    pub(super) fn total(&self) -> String {
        self.elapsed.map_or_else(
            || format!("阶段合计 {}", duration(self.sum)),
            |t| format!("用时 {}", duration(t)),
        )
    }
    pub(super) fn chart(self, p: Palette, cx: &Context<Studio>) -> Div {
        let colors = [
            brand(p),
            if p.dark { 0xa39bef } else { 0x7668cb },
            teal(p),
            if p.dark { 0xf4b76a } else { 0xcd791d },
            if p.dark { 0xe68eaf } else { 0xc25581 },
        ];
        let bars = row().w_full().h(px(9.)).flex_shrink_0().children(
            self.values
                .into_iter()
                .zip(colors)
                .filter(|(v, _)| *v > 0.)
                .map(|(v, color)| {
                    div()
                        .h_full()
                        .w(relative((v / self.sum) as f32))
                        .bg(rgb(color))
                }),
        );
        let mut legend = row().w_full().gap(px(6.));
        let mut description = String::new();
        for (i, name) in NAMES.into_iter().enumerate() {
            let ms = duration(self.values[i]);
            let description_row = format!("{name} {ms}");
            description.push_str(&description_row);
            description.push('。');
            legend = legend.child(
                col()
                    .flex_1()
                    .gap(px(1.))
                    .child(row().gap(px(5.)).child(dot(colors[i])).child(tiny(name, p)))
                    .child(bold(ms, 13., ink(p)).line_height(px(19.)).truncate()),
            );
        }
        let summary = format!(
            "{}耗时最长，约占上述五个阶段的 {:.0}%。",
            NAMES[self.longest],
            100. * self.values[self.longest] / self.sum
        );
        col().w_full().gap(px(6.)).child(bars).child(legend).child(
            row().w_full().child(tiny(summary, p)).child(gap()).child(
                row()
                    .flex_shrink_0()
                    .on_children_prepainted(|_bounds, _, _cx| {
                        #[cfg(feature = "capture")]
                        gpui_liquid_glass::capture::record("plan-time", &_bounds, _cx)
                    })
                    .child(
                        link("plan-time", "耗时详情", p)
                            .aria_label(format!("阶段耗时。{description}查看详情"))
                            .child(icon(Icon::ChevronRight, 13., brand(p)))
                            .on_click(cx.listener(|s, _, w, cx| s.timing_detail(w, cx))),
                    ),
            ),
        )
    }
}

impl Studio {
    fn timing_detail(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self
            .project()
            .and_then(|pr| pr.run_history.get(self.history.index))
        else {
            return;
        };
        let t = &run["execution_plan"];
        let Some(profile) = Profile::read(t) else {
            return;
        };
        let mut fields = vec![
            Item::note(
                "本次运行",
                format!(
                    "{}   ·   {} 篇   ·   {} 线程上限",
                    field(run, "workflow_name"),
                    display(&t["document_count"]),
                    display(&t["workers"])
                ),
            ),
            Item::note("时间分布", TIPS[profile.longest]),
            Item::note("阶段与复用", super::timings(t).unwrap_or_default()),
        ];
        if let (Some(p), Some(s), Some(v)) = (
            t["preparation_ms"].as_f64(),
            t["statistics_ms"].as_f64(),
            t["vectors_ms"].as_f64(),
        ) {
            fields.push(Item::note(
                "分析阶段内",
                format!(
                    "预处理 {}   ·   统计 {}   ·   向量分析 {}。{}",
                    duration(p),
                    duration(s),
                    duration(v),
                    if t["parallel_branches"] == true {
                        "统计与向量分析并行执行，两者有时间重叠。"
                    } else {
                        "其他节点、调度和准备工作另计。"
                    }
                ),
            ));
        }
        self.show(
            Form::new(format!("耗时详情   ·   {}", profile.total()), fields).detail(
                "用时从编译流程到写入历史表。条带只比较五个阶段的耗时，不含最终提交与界面刷新。",
            ),
            w,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Profile;
    use serde_json::{Value, json};
    #[test]
    fn elapsed_band_uses_only_non_overlapping_phases() {
        let mut t = json!({"elapsed_ms":106.,"statistics_ms":47.,"vectors_ms":37.,"total_compute_ms":50.,
        "io":{"input_ms":10.,"snapshot_ms":5.,"package_ms":30.,"persist_ms":5.,"export_ms":{"xlsx":27.,"png":30.}}});
        let p = Profile::read(&t).unwrap();
        assert_eq!((p.sum, p.longest, p.elapsed), (100., 2, Some(106.)));
        t["io"]["snapshot_ms"] = Value::Null;
        assert!(Profile::read(&t).is_none());
        assert!(Profile::read(&json!({})).is_none());
    }
}
