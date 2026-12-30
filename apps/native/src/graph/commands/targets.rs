//! A selection chooses outlets; the core resolves dependencies. Eligibility
//! and the full canvas digest are checked once more inside the worker.
use super::*;
use std::sync::Arc;
use workflow::Target;

struct Preview {
    targets: Vec<Target>,
    labels: Vec<(String, String)>,
    hash: String,
    included: usize,
    total: usize,
    requires_text: bool,
    models: Vec<String>,
    steps: String,
}
fn preview(
    ws: &textflow_core::model::Workspace,
    g: &workflow::Workflow,
    marked: &[String],
) -> anyhow::Result<Preview> {
    let chosen: std::collections::HashSet<_> = marked.iter().map(String::as_str).collect();
    let nodes = g
        .nodes
        .iter()
        .filter(|n| chosen.contains(n.node_id.as_str()) && n.can_target())
        .collect::<Vec<_>>();
    ensure!(
        !nodes.is_empty(),
        "请选择有数据输出的节点。局部运行不写文件，可选择导出前的节点。"
    );
    let inner = g
        .edges
        .iter()
        .filter(|e| {
            chosen.contains(e.to_node.as_str()) && g.node(&e.to_node).is_some_and(Node::can_target)
        })
        .map(|e| e.from_node.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut targets = vec![];
    let mut labels = vec![];
    for n in nodes {
        if inner.contains(n.node_id.as_str()) {
            continue;
        }
        for port in n.outputs.iter().filter(|p| n.port_enabled(&p.port_id)) {
            labels.push((
                targets.len().to_string(),
                if n.label == port.label {
                    n.label.clone()
                } else {
                    format!("{} · {}", n.label, port.label)
                },
            ));
            targets.push(Target::new(n, &port.port_id));
        }
    }
    let scope = g.for_targets(&targets)?;
    let info = ws
        .inspect_workflow(&scope)
        .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let steps = info
        .levels
        .iter()
        .enumerate()
        .map(|(i, level)| format!("{}. {}", i + 1, level.join("、")))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Preview {
        targets,
        labels,
        hash: g.snapshot_hash()?,
        included: scope.nodes.len(),
        total: g.nodes.len(),
        requires_text: scope.nodes.iter().any(|n| n.node_type == "corpus_input"),
        models: info.models,
        steps,
    })
}

impl Studio {
    pub(crate) fn run_to_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("请等待当前任务完成");
            return;
        }
        let marked = self.graph.marked();
        let g = self.graph.draft.clone();
        let ws = self.ws.clone();
        self.graph.checking = Some(cx.spawn_in(w, async move |this, cx| {
            let (result, ws, g, marked) = cx
                .background_spawn(async move {
                    let result = preview(&ws, &g, &marked);
                    (result, ws, g, marked)
                })
                .await;
            let _ = this.update_in(cx, move |s, w, cx| {
                s.graph.checking = None;
                if s.page != Page::Workflow
                    || s.editor.is_some()
                    || s.busy.is_some()
                    || !Arc::ptr_eq(&s.ws, &ws)
                    || g != s.graph.draft
                    || marked != s.graph.marked()
                {
                    return;
                }
                match result {
                    Ok(plan) => s.show_targets(plan, w, cx),
                    Err(e) => s.show(
                        Form::new(
                            "请先检查所选分支",
                            vec![Item::note("目标或上游", format!("{e:#}"))],
                        )
                        .detail("修改仍保留。按 Ctrl+K 可以核对完整工作流。"),
                        w,
                        cx,
                    ),
                }
            });
        }));
    }
    fn show_targets(&mut self, plan: Preview, w: &mut Window, cx: &mut Context<Self>) {
        let Preview {
            targets,
            labels,
            hash,
            included,
            total,
            requires_text,
            models,
            steps,
        } = plan;
        let choose = targets.len() > 1 && targets.iter().all(|t| t.node_id == targets[0].node_id);
        let mut fields = vec![];
        if let Some(reason) = self.prefs.run_warning(&self.graph.draft) {
            fields.push(Item::note("本次使用原生算法", reason));
        }
        if choose {
            fields.push(
                Item::pick("output", "优先打开的输出", "0", labels)
                    .hint("同一节点的伴随输出会一起保存。只执行这个节点和它的上游。"),
            );
        } else {
            fields.push(Item::note(
                "选中的输出",
                labels
                    .iter()
                    .map(|v| v.1.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        fields.push(Item::note(
            "运行顺序",
            format!("{included} / {total} 个节点\n{steps}"),
        ));
        fields.push(Item::note("哪些结果会更新","把本次结果单独存为一条局部运行，保留原画布和历史。结果页将显示这次的表。不会执行其他分支或写出图表、表格文件和整份报告。"));
        if requires_text && self.ws.corpus.is_empty() {
            fields.push(Item::note("需要语料", "请先在语料库添加文档。"));
            self.show(Form::new("运行到这里", fields), w, cx);
            return;
        }
        let missing = models
            .into_iter()
            .filter(|id| self.model_state(id) != textflow_models::State::Ready)
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            fields.push(Item::note("还需要准备", self.semantic_model_list(&missing)));
            self.show(
                Form::new("所选分支缺少模型", fields).commit(
                    "打开模型中心",
                    |s, _, w, cx| {
                        s.open_models(w, cx);
                        Ok(())
                    },
                ),
                w,
                cx,
            );
            return;
        }
        let title = if self.graph.dirty {
            "保存画布并局部运行"
        } else {
            "局部运行"
        };
        self.show(
            Form::new("运行到这里", fields)
                .detail("Shift+F5 · 只执行所选输出需要的步骤")
                .commit(title, move |s, v, w, cx| {
                    ensure!(
                        s.busy.is_none() && s.graph.draft.snapshot_hash()? == hash,
                        "画布已更改，请重新选择运行目标"
                    );
                    ensure!(
                        s.live_budget()?.usable_bytes != Some(0),
                        "可用内存不足，请先查看资源监控。"
                    );
                    if choose {
                        let i = field(&v, "output").parse::<usize>()?;
                        let t = targets.get(i).context("请重新选择输出")?;
                        s.start_targets(std::slice::from_ref(t), &hash, w, cx);
                    } else {
                        s.start_targets(&targets, &hash, w, cx);
                    }
                    Ok(())
                }),
            w,
            cx,
        );
    }
}
