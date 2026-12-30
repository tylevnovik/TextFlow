//! Separate setup for multi-variable experiments. The one-variable coach
//! continues to use its existing controls, confirmation and result history.
use super::*;
use std::sync::atomic::Ordering;
use textflow_core::{
    resources::{Budget, bytes},
    workflow::{Axis, ExperimentForecast, MAX_AXES, MAX_COMBINATIONS, expand_grid},
};

fn workflow<'a>(ws: &'a Workspace, spec: &Value) -> anyhow::Result<&'a Workflow> {
    ws.current_project
        .as_ref()
        .and_then(|p| {
            p.workflow_definitions
                .iter()
                .find(|g| g.workflow_id == spec["workflow_id"])
        })
        .context("实验引用的流程已移除")
}
fn options(g: &Workflow, ws: &Workspace) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for (i, n) in g.nodes.iter().enumerate().filter(|(_, n)| !n.bypassed()) {
        let Some(def) = ws.definition(&n.node_type) else {
            continue;
        };
        for p in &def.params {
            if matches!(p.kind.as_str(), "boolean" | "number")
                || p.kind == "enum" && p.options.len() >= 2
            {
                items.push((
                    format!("{}\n{}", n.node_id, p.param_id),
                    format!("{} · {} / {}", i + 1, n.label, p.label),
                ));
            }
        }
    }
    items
}
fn blank_spec(g: &Workflow) -> Value {
    json!({"name":"","workflow_id":g.workflow_id,"axes":[]})
}
fn axis_name(v: &Value) -> String {
    format!("{}\n{}", field(v, "node_id"), field(v, "key"))
}
fn count_hint(values: &Value) -> String {
    let mut parts = vec![];
    for i in 0..MAX_AXES {
        let Some(raw) = values[format!("v{i}")].as_str() else {
            break;
        };
        parts.push(raw.lines().filter(|s| !s.trim().is_empty()).count());
    }
    let total = parts.iter().fold(1usize, |n, &m| n.saturating_mul(m));
    format!(
        "{} = {total} 组。预检会逐组检查重复取值和参数依赖。",
        parts
            .into_iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" × ")
    )
}
impl Studio {
    pub(crate) fn grid_experiment(
        &mut self,
        spec: Option<Value>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.graph.dirty {
            self.notice.attention("请先保存流程，再设计实验");
            cx.notify();
            return;
        }
        let Some(mut spec) = spec.or_else(|| self.ws.workflow().map(blank_spec)) else {
            return;
        };
        let Ok(g) = workflow(&self.ws, &spec) else {
            self.notice.attention("实验引用的流程已移除");
            cx.notify();
            return;
        };
        let choices = options(g, &self.ws);
        let count = MAX_AXES.min(choices.len());
        if count < 2 {
            self.notice.attention(
                "组合实验需要至少两个可调整的数值、开关或选项。单个变量请用「新建实验」。",
            );
            cx.notify();
            return;
        }
        let original = rows(&spec["axes"]);
        let mut fields = vec![
            Item::line("name", "实验名称", field(&spec, "name")).required(),
            Item::pick(
                "width",
                "变量个数",
                original.len().clamp(2, count).to_string(),
                (2..=count)
                    .map(|n| (n.to_string(), format!("{n} 个")))
                    .collect(),
            ),
        ];
        let mut used = std::collections::HashSet::new();
        for i in 0..count {
            let chosen = original
                .get(i)
                .map(axis_name)
                .or_else(|| {
                    choices
                        .iter()
                        .find(|(id, _)| !used.contains(id))
                        .map(|c| c.0.clone())
                })
                .unwrap_or_default();
            used.insert(chosen.clone());
            fields.push(Item::pick(
                &format!("axis{i}"),
                &format!("变量 {}", i + 1),
                chosen,
                choices.clone(),
            ));
        }
        spec.as_object_mut().unwrap().remove("variant_matrix");
        let detail = format!(
            "基于已保存的「{}」。每个变量至少两个值，所有组合依次运行，最多 {MAX_COMBINATIONS} 组。",
            g.name
        );
        let form = Form::new("组合实验 · 选择变量", fields)
            .detail(detail)
            .show_fields_when(|items, key| {
                let Some(i) = key
                    .strip_prefix("axis")
                    .and_then(|s| s.parse::<usize>().ok())
                else {
                    return true;
                };
                items
                    .iter()
                    .find(|item| item.key == "width")
                    .and_then(|it| it.value.parse::<usize>().ok())
                    .unwrap_or(2)
                    > i
            })
            .commit("设置取值", move |s, v, w, cx| {
                let mut draft = spec.clone();
                draft["name"] = v["name"].clone();
                let n = field(&v, "width").parse::<usize>()?;
                ensure!((2..=count).contains(&n), "请核对变量个数");
                let mut selected = std::collections::HashSet::new();
                let mut axes = vec![];
                for i in 0..n {
                    let key = field(&v, &format!("axis{i}"));
                    ensure!(selected.insert(key), "第 {} 个变量与之前的变量重复", i + 1);
                    let (id, param) = key.split_once('\n').context("请重新选择参数")?;
                    let axis = rows(&spec["axes"])
                        .iter()
                        .find(|a| axis_name(a) == key)
                        .cloned()
                        .unwrap_or_else(|| json!({"node_id":id,"key":param}));
                    axes.push(axis);
                }
                draft["axes"] = axes.into();
                s.grid_values(draft, w, cx)
            });
        self.show(form, w, cx);
    }

    fn grid_values(
        &mut self,
        spec: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let mut fields = Vec::new();
        let g = workflow(&self.ws, &spec)?;
        for (i, axis) in rows(&spec["axes"]).iter().enumerate() {
            let node = g
                .node(field(axis, "node_id"))
                .context("找不到原变量对应的节点")?;
            let par = self
                .ws
                .definition(&node.node_type)
                .and_then(|d| d.parameter(field(axis, "key")))
                .context("找不到原参数")?;
            let current = node.config.get(&par.param_id).unwrap_or(&par.default_value);
            let defaults = || match par.kind.as_str() {
                "boolean" => "true\nfalse".into(),
                "enum" => par
                    .options
                    .iter()
                    .filter(|opt| opt["value"] == *current)
                    .chain(par.options.iter().filter(|opt| opt["value"] != *current))
                    .take(2)
                    .map(|opt| string(&opt["value"]))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => string(current),
            };
            let saved = rows(&axis["values"]);
            let initial = if let Some(raw) = axis["draft"].as_str() {
                raw.to_owned()
            } else if saved.is_empty() {
                defaults()
            } else {
                saved.iter().map(string).collect::<Vec<_>>().join("\n")
            };
            let hint = match par.kind.as_str() {
                "boolean" => "开和关各一行。".into(),
                "enum" => format!(
                    "每行填一个选项名或括号内的值。{}",
                    par.options
                        .iter()
                        .map(|o| format!("{}（{}）", field(o, "label"), string(&o["value"])))
                        .collect::<Vec<_>>()
                        .join("、")
                ),
                _ => format!(
                    "每行一个数字。当前值 {}。{}",
                    display(current),
                    par.description
                ),
            };
            fields.push(
                Item::line(
                    &format!("v{i}"),
                    &format!("{} · {} / {}", i + 1, node.label, par.label),
                    initial,
                )
                .multi(76.)
                .hint(hint),
            );
        }
        let previous = spec.clone();
        self.show(
            Form::new("组合实验 · 设置取值", fields)
                .detail("每项至少两个不同的值。当前值也要写进列表才会参与比较。最后一项先变化。")
                .live_hint("v0", count_hint)
                .previous(move |s, v, w, cx| {
                    let mut stored = previous.clone();
                    for (i, a) in stored["axes"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .enumerate()
                    {
                        a["draft"] = v[format!("v{i}")].clone();
                    }
                    s.grid_experiment(Some(stored), w, cx);
                })
                .commit("预估全部组合", move |s, v, w, cx| {
                    let g = workflow(&s.ws, &spec)?;
                    let mut axes = vec![];
                    for (i, axis) in rows(&spec["axes"]).iter().enumerate() {
                        let node = g.node(field(axis, "node_id")).context("实验节点已移除")?;
                        let def =
                            s.ws.definition(&node.node_type)
                                .context("找不到实验节点定义")?;
                        axes.push(Axis::parse(
                            node,
                            def,
                            field(axis, "key"),
                            field(&v, &format!("v{i}")),
                        )?);
                    }
                    let mut next = spec.clone();
                    next["variant_matrix"] = expand_grid(&axes)?;
                    next["axes"] = json!(axes);
                    s.estimate_experiment(next, false, w, cx);
                    Ok(())
                }),
            w,
            cx,
        );
        Ok(())
    }

    pub(super) fn estimate_experiment(
        &mut self,
        spec: Value,
        execute: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.graph.dirty {
            self.notice.attention("请先保存工作流，再估算本次实验");
            cx.notify();
            return;
        }
        let reserve = self.prefs.reserve_mib;
        self.inspect_draft(
            move |ws, _, cancelled| {
                let result = (|| -> anyhow::Result<_> {
                    let g = workflow(ws, &spec)?;
                    let budget = Budget::current(reserve)?;
                    let forecast = ws.experiment_forecast(g, &spec, budget, || {
                        cancelled.load(Ordering::Acquire)
                    })?;
                    ensure!(forecast.tables || !ws.corpus.is_empty(), "请先导入语料");
                    Ok((forecast, budget))
                })();
                (spec, result)
            },
            move |s, (spec, result), w, cx| {
                s.present_estimate(spec, result, execute, w, cx);
            },
            w,
            cx,
        );
    }
    fn present_estimate(
        &mut self,
        spec: Value,
        result: anyhow::Result<(ExperimentForecast, Budget)>,
        execute: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (estimate, budget) = match result {
            Ok(pair) => pair,
            Err(error) => {
                if !execute && let Err(e) = self.grid_values(spec, w, cx) {
                    self.notice.attention(e.to_string());
                }
                self.notice.attention(format!("{error:#}"));
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!("{error:#}"));
                }
                cx.notify();
                return;
            }
        };
        let Ok(g) = workflow(&self.ws, &spec) else {
            return;
        };
        let mut summary = description(&estimate, budget);
        if let Some(warning) = self.prefs.run_warning(g) {
            summary.push('\n');
            summary.push_str(warning);
        }
        if execute {
            let mut payload = shell::run_payload(g, json!({"experiment_id":spec["experiment_id"]}));
            payload["experiment_stamp"] = estimate.stamp.into();
            let title = format!(
                "按顺序运行「{}」的 {} 组参数。每组单独保存，取消后保留已完成的组。最后一组成为当前结果。",
                field(&spec, "name"),
                estimate.count
            );
            self.ask(
                Question::new("开始对照实验？", format!("{title}\n{summary}"), "开始运行"),
                Confirm::Submit(Op::RunExperimentMatrix, payload),
                w,
                cx,
            );
        } else {
            let table = rows(&spec["variant_matrix"])
                .iter()
                .zip(&estimate.estimated)
                .map(|(row, &cost)| {
                    [
                        format!("{} · {}", field(row, "label"), bytes(cost)),
                        changes(row, g, &self.ws),
                    ]
                })
                .collect();
            let fields = vec![
                Item::note("内存和范围", summary),
                Item::paired_note("每组预计占用与生效设置", table),
            ];
            let prev = spec.clone();
            let detail = format!(
                "「{}」共 {} 组。保存后可再次编辑，点击「运行实验」才开始。",
                field(&spec, "name"),
                estimate.count
            );
            let form = Form::new("组合实验 · 核对参数表", fields)
                .detail(detail)
                .previous(move |s, _, w, cx| {
                    if let Err(e) = s.grid_values(prev.clone(), w, cx) {
                        s.notice.attention(e.to_string());
                    }
                })
                .commit("保存实验", move |s, _, w, cx| {
                    s.send(Op::SaveExperimentSpec, json!({"experiment":spec}), w, cx);
                    Ok(())
                });
            self.show(form, w, cx);
        }
    }
}

fn description(stats: &ExperimentForecast, budget: Budget) -> String {
    let mut s = format!(
        "单组预估峰值 {}，出现在「{}」。按默认并行度最高 {}。",
        bytes(stats.peak),
        stats.largest,
        bytes(stats.normal)
    );
    if let Some(usable) = budget.usable_bytes {
        s.push_str(&format!("扣除系统预留后当前可用 {}。", bytes(usable)));
    } else {
        s.push_str("系统没有提供可靠的可用内存读数。");
    }
    if !stats.blocked.is_empty() {
        s.push_str(&format!(
            "其中 {} 组可能超出预算，请先缩小范围。",
            stats.blocked.len()
        ));
    }
    if stats.tables {
        s.push('\n');
        if stats.max_input > 0 {
            s.push_str(&format!("含已知的原表大小 {}。", bytes(stats.max_input)));
        }
        s.push_str("估算不含解压、表格展开和导出。");
        if stats.source_sizes_unknown {
            s.push_str("部分历史表大小未知。");
        }
    }
    s.push_str("\n按冷启动估算，执行前会重新检查可用内存。");
    s
}
