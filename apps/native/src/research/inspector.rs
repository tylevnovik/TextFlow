//! Same read-only inspector from the canvas and the run archive.
use super::*;
use textflow_core::NodeBinding;

fn describe(fields: &mut Vec<Item>, b: &NodeBinding, run: Option<&Value>) {
    if !b.notices.is_empty() {
        fields.push(Item::note("请留意", b.notices.join("\n")));
    }
    let inputs = b
        .inputs
        .iter()
        .map(|i| {
            let count = i
                .source
                .as_ref()
                .and_then(|id| {
                    rows(&run?["node_runs"])
                        .iter()
                        .find(|r| r["node_id"] == *id)
                })
                .and_then(|p| p["output_previews"][&i.outlet]["row_count"].as_u64())
                .map_or_else(String::new, |n| format!(" · {n} 条"));
            let via = if i.via.is_empty() {
                String::new()
            } else {
                format!(" · {}", i.via)
            };
            [
                i.label.clone(),
                format!(
                    "{} · {}{count}{via}\n{}",
                    i.upstream,
                    i.key,
                    i.source.as_deref().unwrap_or("无已确认的来源编号")
                ),
            ]
        })
        .collect::<Vec<_>>();
    if !inputs.is_empty() {
        fields.push(Item::paired_note("输入从哪里来", inputs));
    }
    if !b.settings.is_empty() {
        fields.push(Item::paired_note(
            "生效设置 · 关键项",
            b.settings
                .iter()
                .map(|(k, v)| [k.clone(), v.clone()])
                .collect(),
        ));
    }
    let outputs = b
        .outputs
        .iter()
        .map(|o| {
            let next = if o.consumers.is_empty() {
                "没有下游".into()
            } else {
                o.consumers.join("\n")
            };
            [
                format!("{} · {}", o.label, o.kind),
                format!("{}\n{next}", o.key),
            ]
        })
        .collect::<Vec<_>>();
    if !outputs.is_empty() {
        fields.push(Item::paired_note("输出交给谁", outputs));
    }
    if let Some(r) = run {
        for o in &b.outputs {
            let Some(a) = rows(&r["artifacts"])
                .iter()
                .find(|a| a["result_key"] == o.key && a["kind"] == "table")
            else {
                continue;
            };
            let metrics = textflow_core::views::metrics::archived(a);
            if !metrics.is_empty() {
                let descriptions = rows(&a["columns"])
                    .iter()
                    .filter_map(|c| {
                        let name = c.as_str()?;
                        let m = metrics.get(name)?.meaning();
                        Some([
                            format!("{} · {name}", m.label),
                            format!("{} · {}", m.unit, m.definition),
                        ])
                    })
                    .collect();
                fields.push(Item::paired_note(
                    &format!("{} · 指标与分母", o.label),
                    descriptions,
                ));
            }
        }
    }
    if !b.delivery.is_empty() {
        fields.push(Item::note(
            "写出范围 · 仅限已产生的表",
            b.delivery.join("、"),
        ));
    }
    if !b.parameters.is_empty() {
        let title = format!(
            "参数依据 · 引擎 {} · 处理路径 {} · 分析轮次 {}",
            b.engine, b.route, b.pass
        );
        fields.push(Item::paired_note(
            &title,
            b.parameters
                .iter()
                .map(|p| {
                    let mut detail = if p.requested == p.value {
                        p.value.clone()
                    } else {
                        format!("{} → {}", p.requested, p.value)
                    };
                    detail.push_str(&format!(" · {}", p.source));
                    if !p.condition.is_empty() {
                        detail.push_str(&format!("\n{}", p.condition));
                    }
                    [format!("{} · {}", p.label, p.level), detail]
                })
                .collect(),
        ));
    }
}

fn binding(n: &Value) -> Option<NodeBinding> {
    serde_json::from_value(n.get("binding")?.clone()).ok()
}

fn status(draft: &Workflow, r: &Value) -> (&'static str, bool) {
    if r["workflow_id"] != draft.workflow_id {
        return ("其他工作流的历史快照。", false);
    }
    let current = draft.snapshot_hash().ok();
    if let Some(source) = r["target_scope"]["canvas_hash"].as_str() {
        if r["target_scope"]["resume"]["run_id"].is_string() {
            return if current.as_deref() == Some(source) {
                (
                    "从历史表接续。画布与当时一致。已接入的表沿用原运行数据，未重新运行其来源步骤。",
                    true,
                )
            } else {
                ("从历史表接续。以下输入取自原记录，当前画布也已改动。", true)
            };
        }
        return if current.as_deref() == Some(source) {
            (
                "局部运行。画布与当时一致，只有目标及所需上游经过验证。",
                false,
            )
        } else {
            ("这是局部运行的历史结果，当前画布已改动。", true)
        };
    }
    let Some(hash) = r["workflow_hash"].as_str().filter(|h| !h.is_empty()) else {
        return ("旧记录未保存工作流摘要，无法确认是否与当前草稿一致。", true);
    };
    if current.as_deref() == Some(hash) {
        ("工作流与当前草稿一致。语料和词表以运行当时为准。", false)
    } else {
        (
            "当前草稿与当时的工作流不同。以下为旧结果，重新运行后才能看到新结果。",
            true,
        )
    }
}

struct Current {
    binding: Option<NodeBinding>,
    differences: Vec<[String; 2]>,
    incomplete: Option<String>,
}

fn inspect(ws: &Workspace, draft: &Workflow, id: &str, past: Option<&Value>) -> Current {
    let mut incomplete = None;
    let check = match ws.inspect_workflow(draft) {
        Ok(plan) => Some(plan),
        Err(issue) => {
            incomplete = Some(issue.message);
            // An unfinished neighbor must not hide a valid binding.
            draft.node(id).filter(|n| n.can_target()).and_then(|n| {
                let port = n.outputs.iter().find(|p| n.port_enabled(&p.port_id))?;
                let sub = draft
                    .for_targets(&[workflow::Target::new(n, &port.port_id)])
                    .ok()?;
                ws.inspect_workflow(&sub).ok()
            })
        }
    };
    let mut bindings = check.map(|plan| plan.bindings).unwrap_or_default();
    let differences = past
        .map(|run| bindings.changes(draft, run, id))
        .unwrap_or_default();
    Current {
        binding: bindings.nodes.remove(id),
        differences,
        incomplete,
    }
}

pub(super) struct Review {
    status: &'static str,
    current: Option<Current>,
}

impl Studio {
    pub fn node_detail(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let archive = self.history.index;
        if self.page != Page::Workflow {
            if let Some(run) = self.project().and_then(|p| p.run_history.get(archive)) {
                self.show_node_detail(
                    index,
                    Review {
                        status: status(&self.graph.draft, run).0,
                        current: None,
                    },
                    w,
                    cx,
                );
            }
            return;
        }
        let id = self.graph.selected.clone();
        self.inspect_draft(
            move |ws, draft, _| {
                let run = ws.current_project.as_ref()?.run_history.get(archive)?;
                let n = rows(&run["node_runs"]).get(index)?;
                let (status, changed) = status(draft, run);
                let current = (changed
                    && n["node_id"] == id
                    && draft
                        .node(&id)
                        .is_some_and(|node| n["node_type"] == node.node_type))
                .then(|| inspect(ws, draft, &id, Some(run)));
                Some((id, Review { status, current }))
            },
            move |s, result, w, cx| {
                if let Some((id, review)) = result
                    && s.history.index == archive
                    && s.graph.selected == id
                {
                    s.show_node_detail(index, review, w, cx);
                }
            },
            w,
            cx,
        );
    }
}

pub(super) fn resume_notes(fields: &mut Vec<Item>, r: &Value) {
    let resume = &r["target_scope"]["resume"];
    if let Some(id) = resume["run_id"].as_str() {
        let list = rows(&resume["anchors"])
            .iter()
            .map(|a| {
                format!(
                    "{} · {} 行 · {}\n{} / {}{}",
                    field(a, "label"),
                    a["row_count"],
                    field(a, "result_key"),
                    field(a, "source"),
                    field(a, "port"),
                    if a["source_parameters_match"] == false {
                        " · 参数与接续时不同"
                    } else {
                        ""
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        fields.push(Item::note(
            "接续时指定的历史输入",
            format!("{id}\n{list}\n来源步骤没有用当前数据重跑。"),
        ));
    }
}

fn step_decision(n: &Value, op: &Value) -> Vec<Item> {
    let mut notes = vec![];
    let compare = &n["step_reuse"];
    let decision = match field(compare, "decision") {
        "reused" => "检查点中的数据和设置都适用，直接读取此前完成的表。",
        "restyled" if n["node_type"] == "word_cloud" => {
            "保留已排入词的字号、位置和点击范围。已按本次设置更新图名或外观，无需重新排词。"
        }
        "restyled" => {
            "已读取上次保存的制图数据，按本次显示设置重绘。没有重新筛选、汇总或计算网络布局。"
        }
        "computed" => "未找到内容和输入都通过核对的检查点，已计算并保存新的检查点。",
        "transient" => "本次计算成功。检查点超过预算或未能写入，不影响正式归档。",
        "full" => "按完整运行要求重新计算，并更新检查点。",
        "complete_result" => "复用整次计算结果，未单独读取本步检查点。",
        _ => "",
    };
    if !decision.is_empty() {
        notes.push(Item::note("这一步怎样执行", decision));
        let prior = field(compare, "previous_run");
        if !prior.is_empty() {
            let columns = [
                ("input", "输入内容和顺序"),
                ("calculation", "计算设置"),
                ("style", "显示设置"),
            ]
            .into_iter()
            .filter_map(|(key, label)| {
                compare[key].as_bool().map(|same| {
                    [
                        label.to_owned(),
                        if same { "相同" } else { "已变化" }.to_owned(),
                    ]
                })
            })
            .collect::<Vec<_>>();
            if !columns.is_empty() {
                notes.push(Item::paired_note(
                    &format!("与本步上次运行对照 · {prior}"),
                    columns,
                ));
            }
        }
    }
    if let Some(count) = op["layout_count"].as_u64() {
        notes.push(Item::note("原图排版",format!("已排入 {count} 项。空间不足 {} 项，未取得字形尺寸 {} 项。超过展示上限而未参与排版 {} 项。",op["layout_no_room"].as_u64().unwrap_or_default(),op["layout_unmeasured"].as_u64().unwrap_or_default(),op["excluded_count"].as_u64().unwrap_or_default())));
    }
    notes
}

pub(super) fn record(r: &Value, n: &Value, review: Review) -> Vec<Item> {
    let mut fields = vec![Item::note(
        "正在查看历史记录",
        format!("{}\n{}", field(r, "run_id"), review.status),
    )];
    resume_notes(&mut fields, r);
    let id = field(n, "node_id");
    if let Some(current) = review.current {
        fields.push(Item::note(
            "当前草稿 · 尚未验证新结果",
            "这里列出当前接线，供对照。下方产物仍来自所选历史运行。",
        ));
        if let Some(issue) = current.incomplete {
            fields.push(Item::note("整张画布尚未就绪", issue));
        }
        if let Some(b) = current.binding {
            if current.differences.is_empty() {
                fields.push(Item::note("本步及上游","未发现接线和节点配置变化。语料、词表、模型或引用文件是否变化，仍需运行时核对。"));
            } else {
                fields.push(Item::paired_note(
                    "与当时相比 · 原值 → 当前",
                    current.differences,
                ));
            }
            describe(&mut fields, &b, None);
        } else {
            fields.push(Item::note("当前节点", "已停用，或尚未形成有效的运行分支。"));
        }
        fields.push(Item::note("以下为原运行记录", field(r, "run_id")));
    }
    let plan = &r["execution_plan"];
    fields.extend(step_decision(
        n,
        &plan["operations"][format!("@{id}")]["details"],
    ));
    if let Some(source) = n["reuse_source"].as_str() {
        let why = if plan["result_reuse_source"] == source {
            "输入、有效流程和输出设置都一致。当前运行另存一份结果。"
        } else if n["step_reuse"].is_object() {
            "按输入数据、行序和计算设置核对本步。来源是完成这一步的运行，可能与上次运行不同。"
        } else if plan["analysis_reuse_source"] == source {
            "语料、规则、模型版本和分析参数一致。图表与导出按这次的设置处理。"
        } else if plan["analysis_checkpoints"][id] == source {
            "当次语料、全局筛选和这条分支的分析设置一致。并列分支可以单独重算。"
        } else {
            "逐个核对了输入数据、行序和计算设置。检查点来自已完成的步骤，来源尝试的其他步骤可能未完成。"
        };
        fields.push(Item::note("复用依据", format!("{why}\n来源编号 {source}")));
    } else if n["cache_hit"] == true {
        fields.push(Item::note(
            "复用依据",
            "逐篇核对了原文、词表和处理设置。语料级筛选单独判断。",
        ));
    }
    if let Some(note) = plan["operations"][format!("@{id}")]["details"]["study_note"].as_str() {
        fields.push(Item::note("矩阵研究 · 样本和来源", note));
    }
    if let Some(count) = n["document_changes"]["row_count"].as_u64() {
        fields.push(Item::note("文档去留记录",format!("{count} 条。打开下方的「文档去留记录」，可查看原文编号、首次未通过的条件或去重后保留的文档。分流时转入另一出口的文档仍可参与后续分析。")));
    }
    let study = &n["research_coverage"];
    if study.is_object() {
        let types = &study["types"];
        let grouping = if study["grouping"]["method"] == "supplied" {
            format!("沿用「{}」", field(&study["fields"], "group"))
        } else {
            "独立拟合".into()
        };
        fields.push(Item::note("研究材料 · 实际输入",format!("按「{}」识别论文 {} 篇、专利 {} 件。空值 {} 篇、未匹配 {} 篇、指定为其他 {} 篇。\n有效年份 {} 篇。{}，未分组 {} 篇。",field(&study["fields"],"kind"),study["papers"],study["patents"],types["missing"],types["unrecognized"],types["explicit_other"],study["valid_years"],grouping,study["ungrouped"])));
        if let Some(items) = study["empty_reasons"].as_object() {
            for (key, message) in items {
                fields.push(Item::note(
                    &format!("{} · 0 行", crate::results::result_name(key)),
                    message.as_str().unwrap_or_default(),
                ));
            }
        }
    }
    let coverage = &r["comparison_snapshot"]["coverage"][id];
    if coverage.is_object() {
        fields.push(Item::note(
            "有效样本 · 按文档编号核对",
            format!(
                "过滤后 {} 篇，分配到组或主题 {} 篇。未分配 {} 篇，其中 {} 篇没有保留词。",
                coverage["input"], coverage["assigned"], coverage["missing"], coverage["empty"]
            ),
        ));
        let examples = rows(&coverage["examples"])
            .iter()
            .map(|v| {
                [
                    string(&v["doc_id"]),
                    format!("保留 {} 个词项", v["token_count"]),
                ]
            })
            .collect::<Vec<_>>();
        if !examples.is_empty() {
            fields.push(Item::paired_note("未分配的文档 · 最多 12 篇", examples));
            fields.push(Item::note("如何核对",format!("用文档编号在产物 {} 中查看保留词。空词能解释没有可用输入，具体删除原因需检查当次规则审计。",field(coverage,"source"))));
        }
    }
    if let Some(b) = binding(n) {
        describe(&mut fields, &b, Some(r));
        fields.push(Item::note(
            "执行位置",
            format!("文字路径 {} · 分析轮次 {}", b.route, b.pass),
        ));
    } else {
        fields.push(Item::note(
            "旧版记录",
            "未保存端口来源和生效设置。可查看当时的产物和执行记录。",
        ));
    }
    fields
}

pub(super) fn artifacts(s: &Studio, r: &Value, n: &Value) -> Vec<(String, String)> {
    let Some(project) = s.project() else {
        return vec![];
    };
    // SQLite has identity, node and row counts. The immutable run manifest owns
    // result keys, including aliases and branch suffixes. Never join by label.
    let keys: std::collections::HashMap<_, _> = rows(&r["artifacts"])
        .iter()
        .map(|a| (field(a, "artifact_id"), field(a, "result_key")))
        .collect();
    let key_for = |a: &Value| keys.get(field(a, "artifact_id")).copied().unwrap_or("");
    let info = binding(n);
    let mut choices = vec![];
    let mut inputs = vec![];
    for a in project
        .artifact_records
        .iter()
        .filter(|a| a["run_id"] == r["run_id"])
    {
        let key = key_for(a);
        let name = if key.is_empty() {
            field(a, "kind")
        } else {
            results::result_name(key)
        };
        let entry = |role: &str| {
            (
                string(&a["artifact_id"]),
                format!("{role} · {name} · {} 条", a["row_count"]),
            )
        };
        if a["node_id"] == n["node_id"] {
            choices.push(entry("输出"));
        } else if let Some(b) = &info
            && let Some(i) = b
                .inputs
                .iter()
                .find(|i| i.key == key && i.source.as_ref().is_some_and(|id| a["node_id"] == *id))
        {
            inputs.push(entry(&format!("输入 · {}", i.label)));
        }
    }
    if let Some(key) = r["comparison_snapshot"]["coverage"][field(n, "node_id")]["source"].as_str()
        && let Some(a) = project
            .artifact_records
            .iter()
            .find(|a| a["run_id"] == r["run_id"] && key_for(a) == key)
        && !inputs.iter().any(|(id, _)| a["artifact_id"] == *id)
    {
        inputs.push((
            string(&a["artifact_id"]),
            format!("核对样本 · {key} · {} 条", a["row_count"]),
        ));
    }
    choices.extend(inputs);
    choices
}

impl Studio {
    pub(crate) fn draft_inspector(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.graph.selected.clone();
        self.inspect_draft(
            move |ws, g, _| {
                let current = inspect(ws, g, &id, None);
                (id, current)
            },
            |s, (id, current), w, cx| {
                if s.graph.selected == id {
                    s.show_draft_inspector(current, w, cx);
                }
            },
            w,
            cx,
        )
    }
    fn show_draft_inspector(&mut self, current: Current, w: &mut Window, cx: &mut Context<Self>) {
        let g = &self.graph.draft;
        let Some(n) = g.node(&self.graph.selected) else {
            self.notice.attention("先在画布上选择一个节点");
            cx.notify();
            return;
        };
        let mut fields = vec![Item::note(
            "这是草稿",
            "这个节点还没有本流程的执行记录。这里可核对接线与设置，按 Shift+F5 运行到这里，或按 F5 运行整张画布。",
        )];
        if let Some(issue) = current.incomplete.as_ref() {
            fields.push(Item::note(
                if current.binding.is_some() {
                    "整张画布尚未就绪"
                } else {
                    "流程尚未就绪"
                },
                issue.clone(),
            ));
        }
        match current.binding {
            Some(b) => describe(&mut fields, &b, None),
            None => {
                if current.incomplete.is_none() {
                    fields.push(Item::note("不执行", "该节点已停用或只用于组织画布。"));
                }
                let incoming = n
                    .inputs
                    .iter()
                    .map(|p| {
                        let sources = g
                            .edges
                            .iter()
                            .filter(|e| e.to_node == n.node_id && e.to_port == p.port_id)
                            .map(|e| format!("{} · {}", e.from_node, e.from_port))
                            .collect::<Vec<_>>();
                        [
                            p.label.clone(),
                            if sources.is_empty() {
                                "未接线".into()
                            } else {
                                sources.join("\n")
                            },
                        ]
                    })
                    .collect::<Vec<_>>();
                if !incoming.is_empty() {
                    fields.push(Item::paired_note("画布上的输入", incoming));
                }
            }
        }
        fields.push(Item::note("节点编号", n.node_id.clone()));
        self.show(
            Form::new(format!("{} · 节点检查", n.label), fields)
                .detail("只读预检 · 关闭后继续编辑"),
            w,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::status;
    use serde_json::json;
    use textflow_core::workflow;
    #[test]
    fn archive_never_assumes_matching_names_mean_matching_inputs() {
        let mut draft = workflow::Workflow {
            workflow_id: "flow".into(),
            ..Default::default()
        };
        let run = json!({"workflow_id":"flow","workflow_hash":draft.snapshot_hash().unwrap()});
        assert!(status(&draft, &run).0.contains("一致"));
        draft.name = "changed".into();
        assert!(status(&draft, &run).0.contains("旧结果"));
        assert!(
            status(&draft, &json!({"workflow_id":"flow"}))
                .0
                .contains("无法确认")
        );
        assert!(
            status(&draft, &json!({"workflow_id":"other"}))
                .0
                .contains("其他工作流")
        );
    }
}
