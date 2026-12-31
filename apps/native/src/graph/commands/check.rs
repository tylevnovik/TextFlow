use super::*;
use crate::forms::FieldRole;

impl Studio {
    /// Explicit inspection is also available before migrating a legacy workflow.
    pub fn check_graph(&mut self, always_show: bool, w: &mut Window, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering;
        if self.busy.is_some() {
            self.notice.attention("请等待当前任务完成");
            cx.notify();
            return;
        }
        let editable = edit::editable(self).is_ok();
        let position = self.graph.insertion_position();
        self.inspect_draft(
            move |ws, draft, cancelled| {
                let stop = || cancelled.load(Ordering::Acquire);
                let mut result = ws.inspect_workflow(draft);
                let mut choices = None;
                let mut connected = None;
                if result.is_err() && editable && !stop() {
                    let wiring = draft.wiring_while(ws, || !stop());
                    if !wiring.choices.is_empty() || (always_show && !wiring.automatic.is_empty()) {
                        choices = Some(wiring);
                    } else if let Some(first) = wiring.automatic.first()
                        && !stop()
                        && let Ok(next) = draft.with_wires(ws, &wiring.automatic)
                    {
                        result = ws.inspect_workflow(&next);
                        connected = Some((next, first.to_node.clone(), wiring.automatic.len()));
                    }
                }
                let graph = connected.as_ref().map_or(draft, |(g, _, _)| g);
                let repair = (choices.is_none() && result.is_err() && !stop())
                    .then(|| graph.tokenizer_repair(ws, position))
                    .flatten();
                let input = result
                    .as_ref()
                    .ok()
                    .filter(|_| always_show && !stop())
                    .map(|plan| (plan.preview_input(&ws.corpus), plan.forecast(ws)));
                (choices, connected, repair, result, input)
            },
            move |s, (choices, connected, repair, result, input), w, cx| {
                if let Some(wiring) = choices {
                    if edit::editable(s).is_ok() {
                        s.resolve_wires(wiring, w, cx);
                    }
                    return;
                }
                if let Some((draft, id, count)) = connected {
                    if edit::editable(s).is_err() {
                        return;
                    }
                    s.graph.install_connection(draft, &id);
                    s.notice.done(format!(
                        "已补齐 {count} 条连接。Ctrl+K 查看依据，Ctrl+Z 可撤销"
                    ));
                }
                s.finish_check(result, repair, input, w, cx);
            },
            w,
            cx,
        );
    }

    fn finish_check(
        &mut self,
        result: Result<textflow_core::Inspection, textflow_core::Issue>,
        repair: Option<(Workflow, ConnectionRoute, String)>,
        input: Option<(
            textflow_core::InputPreview,
            textflow_core::resources::Forecast,
        )>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plan = match result {
            Err(issue) => {
                if self.page != Page::Workflow {
                    self.go(Page::Workflow, w, cx);
                }
                let mut detail = vec![Item::note("需要调整", issue.message)];
                if let Some(id) = issue.node_id {
                    self.graph.center(&id);
                    self.graph.tree_hidden = false;
                    if let Some(n) = self.graph.draft.node(&id) {
                        detail.push(Item::note("已定位节点", n.label.clone()));
                    }
                }
                if let Some((_, route, target)) = &repair {
                    let label = self
                        .graph
                        .draft
                        .node(target)
                        .map_or("分析", |n| n.label.as_str());
                    detail.push(Item::note("可修复的连接",format!("「{label}」需要词项，还没有接到切词结果。{}并补齐连线，保留其余连接和参数。按 Ctrl+Z 可撤销。",bridge_label(&self.graph.draft,route))));
                }
                let mut form = Form::new("工作流需要调整", detail)
                    .detail("原生引擎检查未通过。修改仍保留在工作区，可继续编辑或保存草稿。");
                if let Some((next, _, target)) = repair {
                    let original = self.graph.draft.clone();
                    form = form.commit("修复切词路径", move |s, _, _, _| {
                        edit::editable(s)?;
                        ensure!(s.graph.draft == original, "流程已更改，请重新检查");
                        s.graph.install_connection(next.clone(), &target);
                        s.notice
                            .done("已修复切词路径。请按 Ctrl+K 重新检查，Ctrl+Z 撤销");
                        Ok(())
                    });
                }
                self.show(form, w, cx);
                return;
            }
            Ok(plan) => plan,
        };
        if !plan.independent.is_empty() {
            if let Some(details) = input {
                self.show_check(plan, details, w, cx);
            } else {
                self.notice
                    .attention("部分模型或插件暂不可用，将运行独立分支。详情见运行记录。");
                self.run_checked(w, cx);
            }
            return;
        }
        if input.is_none() {
            let missing = plan
                .models
                .iter()
                .filter(|id| self.model_state(id) != textflow_models::State::Ready)
                .cloned()
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                self.show(
                    Form::new(
                        "工作流缺少模型",
                        vec![Item::note(
                            "请准备以下模型或加速包",
                            self.semantic_model_list(&missing),
                        )],
                    )
                    .detail("草稿已保留。请在模型中心查看状态，按提示恢复或安装。")
                    .commit("打开模型中心", |s, _, w, cx| {
                        s.open_models(w, cx);
                        Ok(())
                    }),
                    w,
                    cx,
                );
                return;
            }
        }
        if let Some(node) = self.graph.draft.nodes.iter().find(|node| {
            !node.bypassed()
                && node.node_type.starts_with("wasm_")
                && self.ws.definition(&node.node_type).is_none()
        }) {
            let id = node.node_id.clone();
            let hash = node.node_type.trim_start_matches("wasm_").to_owned();
            let disabled = self
                .ws
                .wasm_plugins
                .iter()
                .any(|e| e["sha256"] == hash && e["enabled"] == false);
            let form = Form::new(
                if disabled {
                    "插件已停用"
                } else {
                    "工作流缺少插件"
                },
                vec![
                    Item::note("节点", node.label.clone()),
                    Item::note("所需文件校验值 · SHA-256", hash),
                ],
            )
            .detail(if disabled {
                "请在设置中重新启用此版本的插件，再运行工作流。"
            } else {
                "请在设置中安装与此校验值相同的 .wasm 文件，再运行工作流。"
            })
            .commit("打开设置", |s, _, w, cx| {
                s.go(Page::Settings, w, cx);
                Ok(())
            });
            self.graph.center(&id);
            self.show(form, w, cx);
            return;
        }
        if let Some(details) = input {
            self.show_check(plan, details, w, cx)
        } else {
            self.run_checked(w, cx)
        }
    }

    fn show_check(
        &mut self,
        plan: textflow_core::Inspection,
        (input, forecast): (
            textflow_core::InputPreview,
            textflow_core::resources::Forecast,
        ),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total: usize = plan.levels.iter().map(Vec::len).sum();
        let detail = format!(
            "{total} 个执行节点  ·  {} 个依赖层级  ·  {} 组统计可合并。运行时会再检查实际语料与词表。",
            plan.levels.len(),
            plan.fused.len()
        );
        let mut coverage = format!("{} / {} 篇文档", count(input.matched), count(input.total));
        if let Some((a, b)) = input.years {
            coverage.push_str(&if a == b {
                format!("   ·   {a} 年")
            } else {
                format!("   ·   {a} 至 {b} 年")
            });
        }
        if input.unknown_years > 0 {
            coverage.push_str(&format!("   ·   {} 篇缺少年份", count(input.unknown_years)));
        }
        for (id, title) in &input.examples {
            coverage.push_str(&format!("\n{}    {}", clip(id, 20), clip(title, 35)));
        }
        if input.matched == 0 && !plan.table_only {
            coverage.push_str(if input.total == 0 {
                "\n先在语料库导入文档，再运行流程。"
            } else {
                "\n当前没有文档符合条件，请检查输入节点的范围或文档编号。"
            });
            if let Some(id) = self
                .graph
                .draft
                .nodes
                .iter()
                .find(|n| n.node_type == "corpus_input" && !n.bypassed())
                .map(|n| n.node_id.clone())
            {
                self.graph.center(&id);
            }
        } else if input.has_later_steps {
            coverage.push_str("\n此处只统计输入节点，后续筛选、合并或抽样可能改变入选数量。");
        }
        let mut items = vec![Item::fact(
            FieldRole::ProjectInputs,
            &format!("输入语料  ·  {}", input.label),
            coverage,
        )];
        if !plan.independent.is_empty() {
            items.push(Item::note(
                "可先运行独立分支",
                format!(
                    "{}\n下游会暂停。其他分支可以运行，整份报告须经确认。",
                    plan.independent.join("\n")
                ),
            ));
        }
        if !input.research_coverage.is_empty() {
            items.push(Item::note(
                "研究类型 · 按输入范围估计",
                format!(
                    "{}\n后续元数据处理和筛选可能改变实际分组。",
                    input.research_coverage.join("\n")
                ),
            ));
        }
        let inferred = self
            .graph
            .draft
            .edges
            .iter()
            .filter_map(|e| {
                e.reason()
                    .map(|why| [connection_label(&self.graph.draft, e), why.to_owned()])
            })
            .collect::<Vec<_>>();
        if !inferred.is_empty() {
            items.push(Item::paired_note("连接依据", inferred));
        }
        let mut warnings = vec![];
        for n in &self.graph.draft.nodes {
            if let Some(b) = plan.bindings.nodes.get(&n.node_id) {
                warnings.extend(b.notices.iter().map(|msg| format!("{} · {msg}", n.label)));
            }
        }
        if !warnings.is_empty() {
            items.push(Item::note("运行前请核对", warnings.join("\n")));
        }
        items.push(Item::note(
            "怎样查看每一步",
            "回到画布选中节点，点眼睛「节点产物与审计」。运行前可核对接线，运行后可查看当次数据。",
        ));
        if plan.table_only {
            items[0] = Item::note(
                "输入数据表",
                "从保存的表格内容或本项目的历史产物读取，不需要语料和分词。运行时核对字段与权重。",
            );
        }
        let differences = quick_draft::parameter_changes(&self.graph.draft, &self.ws);
        if !differences.is_empty() {
            items.push(Item::note("与新节点默认参数的差异", differences));
        }
        let mut blocked = false;
        if input.matched > 0 {
            match self.live_budget() {
                Ok(budget) => {
                    let plan = forecast.decide(budget);
                    blocked = plan.mode == textflow_core::resources::Mode::Blocked;
                    items.push(Item::fact(FieldRole::MemoryEstimate,
                        &format!("内存预估 · {}", plan.label()),
                        format!(
                            "{}\n{}\n按输入范围和启用词表估算冷启动。关闭此窗口后按 Ctrl + Shift + M 查看实时资源。",
                            plan.summary(),
                            plan.advice()
                        ),
                    ));
                }
                Err(e) => {
                    blocked = true;
                    items.push(Item::note("预留设置需要调整", format!("{e:#}")));
                }
            }
        }
        if !plan.models.is_empty() {
            items.push(Item::fact(
                FieldRole::ModelRequirements,
                "本地模型与加速包",
                self.semantic_model_list(&plan.models),
            ));
        }
        if !plan.analysis_passes.is_empty() {
            items.push(Item::note(
                if plan.route_names.is_empty() {
                    "共用分词，各自保存结果"
                } else {
                    "分别保存各路径的词项与分析结果"
                },
                plan.analysis_passes
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let name = if let Some(&route) = plan.pass_routes.get(i) {
                            let group = plan.pass_routes[..=i]
                                .iter()
                                .filter(|&&r| r == route)
                                .count();
                            format!(
                                "路径 {route} · {} · 第 {group} 组",
                                plan.route_names[route - 1]
                            )
                        } else {
                            format!("第 {} 组", i + 1)
                        };
                        let contents = if v.is_empty() {
                            "逐篇词项和规则命中".into()
                        } else {
                            v.join("、")
                        };
                        format!("{name}    {contents}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        if !plan.fused.is_empty() {
            let groups = plan
                .fused
                .iter()
                .map(|v| v.join("  ·  "))
                .collect::<Vec<_>>();
            items.push(Item::note("共享一次词项扫描", groups.join("\n")));
        }
        if !plan.outputs.is_empty() {
            items.push(Item::fact(
                FieldRole::FileOutputs,
                "文件输出",
                plan.outputs
                    .iter()
                    .map(|(s, n)| format!("{s}   ·   {n} 个输入"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        } else {
            items.push(Item::fact(
                FieldRole::FileOutputs,
                "文件输出",
                "未启用文件输出节点，结果保存在项目中。",
            ));
        }
        if !plan.skipped.is_empty() {
            items.push(Item::fact(
                FieldRole::DisabledNodes,
                "已关闭",
                plan.skipped.join("、"),
            ));
        }
        items.push(Item::fact(
            FieldRole::ExecutionOrder,
            "依赖顺序",
            plan.levels
                .iter()
                .enumerate()
                .map(|(i, v)| format!("{:02}    {}", i + 1, v.join("、")))
                .collect::<Vec<_>>()
                .join("\n"),
        ));
        let (title, ready) = if input.matched == 0 && !plan.table_only {
            ("流程结构有效，缺少输入语料", false)
        } else if blocked {
            ("流程结构有效，需检查内存预留", false)
        } else {
            ("原生工作流检查通过", true)
        };
        self.show(
            Form::new(title, items)
                .with_role(forms::FormRole::WorkflowCheck { ready })
                .detail(detail),
            w,
            cx,
        );
    }
}

impl Studio {
    fn resolve_wires(&mut self, wiring: workflow::Wiring, w: &mut Window, cx: &mut Context<Self>) {
        let draft = self.graph.draft.clone();
        let mut items = Vec::new();
        if !wiring.automatic.is_empty() {
            items.push(Item::paired_note(
                "可以确定的连接",
                wiring
                    .automatic
                    .iter()
                    .map(|e| {
                        [
                            connection_label(&draft, e),
                            e.reason().unwrap_or_default().to_owned(),
                        ]
                    })
                    .collect(),
            ));
        }
        // Resolve one input at a time. Assigning the left and right sides of
        // a join in two independent pickers could infer an accidental self-join.
        let alternatives = wiring.choices.into_iter().next().unwrap_or_default();
        let choice = !alternatives.is_empty();
        if let Some(edge) = alternatives.first() {
            let Some(target) = draft.node(&edge.to_node) else {
                return;
            };
            items.push(Item::note("请确认研究含义",if target.node_type=="institution_topic_analysis"{
                "文档聚类直接统计每个机构的文档分组。选关键词聚类后还需要指定怎样处理词组。"
            } else {
                "请选择要接入的输出。其他输入可以稍后再接。若要使用多张表或同一张表的两份副本，也可取消后直接在画布上连线。"
            }));
            let options = alternatives
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    (
                        i.to_string(),
                        format!(
                            "第 {} 个节点 · {}",
                            draft
                                .nodes
                                .iter()
                                .position(|n| n.node_id == e.from_node)
                                .unwrap_or_default()
                                + 1,
                            connection_label(&draft, e)
                        ),
                    )
                })
                .collect();
            items.push(
                Item::pick("wire", &format!("接入「{}」", target.label), "", options)
                    .required()
                    .expandable(),
            );
        }
        self.show(
            Form::new(
                if choice {
                    "选择输入来源"
                } else {
                    "检查缺少的连线"
                },
                items,
            )
            .detail("应用后会在画布上画出实际连线，按 Ctrl+Z 可撤销。按 Ctrl+K 继续检查，F5 运行。")
            .commit("应用连线", move |s, v, _, cx| {
                edit::editable(s)?;
                ensure!(s.graph.draft == draft, "工作流已更改，请重新检查");
                let mut edges = wiring.automatic.clone();
                if choice {
                    let i = field(&v, "wire")
                        .parse::<usize>()
                        .context("请选择上游来源")?;
                    let mut edge = alternatives
                        .get(i)
                        .context("来源已更改，请重新检查")?
                        .clone();
                    edge.extra
                        .insert("binding_reason".into(), json!("手动选择输入来源"));
                    edges.push(edge);
                }
                let next = draft.with_wires(&s.ws, &edges)?;
                let end = edges.last().context("没有需要添加的连线")?;
                s.graph.install_connection(next, &end.to_node);
                s.notice.done(format!(
                    "已添加 {} 条连线。Ctrl+K 查看依据，Ctrl+Z 可撤销",
                    edges.len()
                ));
                cx.notify();
                Ok(())
            }),
            w,
            cx,
        );
    }
}
