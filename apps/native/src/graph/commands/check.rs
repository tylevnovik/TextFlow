use super::*;

impl Studio {
    /// Explicit inspection is also available before migrating a legacy workflow.
    pub fn check_graph(
        &mut self,
        always_show: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.graph.checking = None;
        let plan = match textflow_core::inspect_workflow(&self.graph.draft) {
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
                let repair = self
                    .graph
                    .draft
                    .tokenizer_repair(&self.ws, self.graph.insertion_position());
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
                        coach::editable(s)?;
                        ensure!(s.graph.draft == original, "流程已更改，请重新检查");
                        s.graph.install_connection(next.clone(), &target);
                        s.notice
                            .done("已修复切词路径。请按 Ctrl+K 重新检查，Ctrl+Z 撤销");
                        Ok(())
                    });
                }
                self.show(form, w, cx);
                return false;
            }
            Ok(plan) => plan,
        };
        if !always_show {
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
                return false;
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
            return false;
        }
        if !always_show {
            return true;
        }
        if self.ws.corpus.len() >= 4096 {
            let current = self.ws.clone();
            let draft = self.graph.draft.clone();
            self.graph.checking = Some(cx.spawn_in(w, async move |this, cx| {
                let (plan, input, current) = cx
                    .background_spawn(async move {
                        let input = plan.preview_input(&current.corpus);
                        let forecast = plan.forecast(&current);
                        (plan, (input, forecast), current)
                    })
                    .await;
                let _ = this.update_in(cx, move |s, w, cx| {
                    s.graph.checking = None;
                    if s.page == Page::Workflow
                        && s.editor.is_none()
                        && s.busy.is_none()
                        && std::sync::Arc::ptr_eq(&s.ws, &current)
                        && s.graph.draft == draft
                    {
                        s.show_check(plan, input, w, cx);
                    }
                });
            }));
        } else {
            let input = plan.preview_input(&self.ws.corpus);
            let forecast = plan.forecast(&self.ws);
            self.show_check(plan, (input, forecast), w, cx);
        }
        true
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
        let mut items = vec![Item::note(
            &format!("输入语料  ·  {}", input.label),
            coverage,
        )];
        if !input.research_coverage.is_empty() {
            items.push(Item::note(
                "研究类型 · 按输入范围估计",
                format!(
                    "{}\n后续元数据处理和筛选可能改变实际分组。",
                    input.research_coverage.join("\n")
                ),
            ));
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
                    items.push(Item::note(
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
            items.push(Item::note(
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
            items.push(Item::note(
                "文件输出",
                plan.outputs
                    .iter()
                    .map(|(s, n)| format!("{s}   ·   {n} 个输入"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        } else {
            items.push(Item::note(
                "文件输出",
                "未启用文件输出节点，结果保存在项目中。",
            ));
        }
        if !plan.skipped.is_empty() {
            items.push(Item::note("已关闭", plan.skipped.join("、")));
        }
        items.push(Item::note(
            "依赖顺序",
            plan.levels
                .iter()
                .enumerate()
                .map(|(i, v)| format!("{:02}    {}", i + 1, v.join("、")))
                .collect::<Vec<_>>()
                .join("\n"),
        ));
        let title = if input.matched == 0 && !plan.table_only {
            "流程结构有效，缺少输入语料"
        } else if blocked {
            "流程结构有效，需检查内存预留"
        } else {
            "原生工作流检查通过"
        };
        self.show(Form::new(title, items).detail(detail), w, cx);
    }
}
