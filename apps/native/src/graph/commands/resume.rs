//! Preview the exact same continuation compiled inside RunWorkflow. Never
//! submit a sliced draft to SaveProject or embed table rows in the request.
use super::*;
use workflow::{Continuation, Resume};

const TODAY: &str = "current";

struct Preview {
    path: Continuation,
    stamp: String,
    canvas: String,
    steps: String,
    models: Vec<String>,
    has_text: bool,
}

fn preview(ws: &Workspace, draft: &Workflow, choice: &Resume) -> anyhow::Result<Preview> {
    let project = ws.current_project.as_ref().context("请先打开项目")?;
    let path = draft.continuation(choice, &project.run_history)?;
    let info = ws
        .inspect_workflow(&path.graph)
        .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let steps = info
        .levels
        .iter()
        .enumerate()
        .map(|(i, level)| format!("{}. {}", i + 1, level.join("、")))
        .collect::<Vec<_>>()
        .join("\n");
    let has_text = path
        .graph
        .nodes
        .iter()
        .any(|n| n.node_type == "corpus_input" && !n.bypassed());
    Ok(Preview {
        stamp: path.stamp()?,
        path,
        canvas: draft.snapshot_hash()?,
        steps,
        models: info.models,
        has_text,
    })
}

impl Studio {
    pub(crate) fn resume_selected(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("请等待当前任务完成");
            return;
        }
        if !self.run_memory_available(w, cx) {
            return;
        }
        let marked = self.graph.marked();
        if marked.len() != 1
            || !self
                .graph
                .draft
                .node(&marked[0])
                .is_some_and(Node::can_target)
        {
            self.notice
                .attention("请展开组合，单选一个有数据输出的起始节点");
            return;
        }
        self.resume_input(
            Resume {
                node_id: marked[0].clone(),
                run_id: None,
            },
            w,
            cx,
        );
    }
    fn resume_input(&mut self, choice: Resume, w: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.graph.draft.node(&choice.node_id) else {
            return;
        };
        let Some(project) = self.project() else {
            return;
        };
        let mut entries = vec![(TODAY.to_owned(), "当前输入 · 重新核对所需上游".to_owned())];
        let history = project.run_history.iter().rev().filter(|r| {
            matches!(field(r, "status"), "completed" | "partial")
                && r["workflow_id"] == self.graph.draft.workflow_id
                && !field(r, "run_id").is_empty()
        });
        let mut scopes = std::collections::HashMap::new();
        for r in history {
            let id = field(r, "run_id");
            let state = if r["status"] == "partial" {
                "部分完成"
            } else if r["target_scope"].is_object() {
                "局部"
            } else {
                "整图"
            };
            let tables = rows(&r["artifacts"])
                .iter()
                .filter(|a| a["kind"] == "table")
                .count();
            let scope = field(r, "run_scope_summary")
                .chars()
                .take(180)
                .collect::<String>();
            scopes.insert(id.to_owned(), format!("{id} · {tables} 张归档表\n{scope}"));
            entries.push((
                id.to_owned(),
                format!("{} · {state} · {id}", timestamp(field(r, "started_at"))),
            ));
        }
        let selected = choice.run_id.as_deref().unwrap_or(TODAY);
        let origin = if entries.len() == 1 {
            "还没有可选的历史记录。运行后，可以在这里指定同一流程某一次保存的表格。"
        } else {
            "选历史记录时，程序会从那一次运行查找所需的表。上游后来的数据和参数变化不会改变已保存的表。"
        };
        let fields = vec![
            Item::note("起始节点", node.label.clone()),
            Item::pick("basis", "使用哪一次的输入", selected, entries).hint(origin),
        ];
        let form=Form::new("从这里继续",fields)
            .guide_on_request("做新分析时选当前输入。若想用上次的数据试另一种分析或画法，可以选当次记录。下一步会列出接入的表和行数。")
            .choice_preview("所选范围",move |items| {
                let key=items.iter().find(|f|f.key=="basis").map(|f|f.value.as_str()).unwrap_or(TODAY);
                let description=scopes.get(key).cloned().unwrap_or_else(||"按当前数据和设置核对全部必要的上游步骤。".to_owned());
                ("Ctrl+F5 · 确认后更新下游输出，保留画布和历史，不导出文件".to_owned(),description)
            })
            .commit("核对范围",move|s,v,w,cx|{
                let id=field(&v,"basis");
                ensure!(!id.is_empty(),"请选择数据来源");
                let request=Resume{node_id:choice.node_id.clone(),run_id:(id!=TODAY).then(||id.to_owned())};
                s.check_continuation(request,w,cx);
                Ok(())
            });
        self.show(form, w, cx);
    }
    fn check_continuation(&mut self, choice: Resume, w: &mut Window, cx: &mut Context<Self>) {
        self.inspect_draft(
            move |ws, draft, _| {
                let result = preview(ws, draft, &choice);
                (choice, result)
            },
            |s, (choice, preview), w, cx| s.show_continuation(choice, preview, w, cx),
            w,
            cx,
        );
    }

    fn show_continuation(
        &mut self,
        choice: Resume,
        preview: anyhow::Result<Preview>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.graph.selected != choice.node_id || self.graph.marked().len() != 1 {
            return;
        }
        let back = choice.clone();
        let previous = move |s: &mut Studio, _: Value, w: &mut Window, cx: &mut Context<Studio>| {
            s.resume_input(back.clone(), w, cx)
        };
        let plan = match preview {
            Ok(p) => p,
            Err(e) => {
                self.show(
                    Form::new(
                        "请重新核对起点",
                        vec![Item::note("未运行", format!("{e:#}"))],
                    )
                    .previous(previous)
                    .guide_on_request("可以返回更换运行记录，或关闭窗口，展开节点后更换起点。"),
                    w,
                    cx,
                );
                return;
            }
        };
        let path = &plan.path;
        let mut fields = vec![Item::note("从这里开始", path.label.clone())];
        if let Some(id) = &choice.run_id {
            fields.push(Item::note(
                "固定使用的历史表",
                format!(
                    "{id}\n{}",
                    path.anchors
                        .iter()
                        .map(|a| format!(
                            "{} · {} 行\n{}{}",
                            a.label,
                            a.row_count,
                            a.result_key,
                            if a.source_parameters_match {
                                ""
                            } else {
                                " · 来源参数与当前不同"
                            }
                        ))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            ));
        }
        if !path.dependencies.is_empty() {
            fields.push(Item::note(
                "按当前设置核对的上游",
                path.dependencies.join("、"),
            ));
        }
        let targets = path
            .targets
            .iter()
            .filter_map(|t| {
                let n = path.graph.node(&t.node_id)?;
                let port = n.outputs.iter().find(|p| p.port_id == t.port_id)?;
                Some(if n.label == port.label {
                    n.label.clone()
                } else {
                    format!("{} · {}", n.label, port.label)
                })
            })
            .collect::<Vec<_>>()
            .join("、");
        fields.push(Item::note("下游输出", targets));
        fields.push(Item::note("执行顺序", plan.steps));
        fields.push(Item::note(
            "保存范围",
            if self.graph.incremental {
                "复用核对一致的中间结果。单独保存本次局部运行，不执行其他分支或写出报告和文件。"
            } else {
                "按完整复算设置运行以上步骤。单独保存本次局部运行，不执行其他分支或写出报告和文件。"
            },
        ));
        if let Some(reason) = self.prefs.run_warning(&self.graph.draft) {
            fields.push(Item::note("本次使用原生算法", reason));
        }
        let missing = plan
            .models
            .into_iter()
            .filter(|id| self.model_state(id) != textflow_models::State::Ready)
            .collect::<Vec<_>>();
        if !missing.is_empty() || plan.has_text && self.ws.corpus.is_empty() {
            let reason = if !missing.is_empty() {
                self.semantic_model_list(&missing)
            } else {
                "请先在语料库添加文档。".to_owned()
            };
            fields.insert(0, Item::note("还需要准备", reason));
            self.show(Form::new("请先准备输入", fields).previous(previous), w, cx);
            return;
        }
        let title = if self.graph.dirty {
            "保存并运行"
        } else {
            "接续运行"
        };
        let form=Form::new("核对接续范围",fields).previous(previous)
                .guide_on_request("先看历史表和行数，再核对要使用当前设置的步骤。返回可以更换记录，取消会保留已编辑的画布。")
                .commit(title, move|s,_,w,cx|{
                    ensure!(s.busy.is_none() && s.graph.draft.snapshot_hash()?==plan.canvas,
                        "画布已变化，请重新核对范围");
                    ensure!(s.live_budget()?.usable_bytes!=Some(0),"内存不足，请先查看资源监控。");
                    s.start_continuation(&choice,&plan.stamp,&plan.canvas,w,cx);
                    Ok(())
                });
        self.show(form, w, cx);
    }
}
