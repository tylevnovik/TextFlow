//! A selection chooses outlets; the core resolves dependencies. Eligibility
//! and the full canvas digest are checked once more inside the worker.
use super::*;
use textflow_core::TargetPreview;

struct Preview {
    scope: TargetPreview,
    labels: Vec<(String, String)>,
    steps: String,
}

fn preview(ws: &Workspace, g: &Workflow, marked: &[String]) -> anyhow::Result<Preview> {
    let scope = ws
        .preview_targets(g, marked)
        .map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let mut labels = Vec::with_capacity(scope.candidates().len());
    for target in scope.candidates() {
        let n = g.node(&target.node_id).context("目标节点不存在")?;
        let p = n
            .outputs
            .iter()
            .find(|p| p.port_id == target.port_id)
            .context("目标端口不存在")?;
        labels.push((
            labels.len().to_string(),
            if n.label == p.label {
                n.label.clone()
            } else {
                format!("{} · {}", n.label, p.label)
            },
        ));
    }
    let steps = scope
        .levels
        .iter()
        .enumerate()
        .map(|(i, level)| format!("{}. {}", i + 1, level.join("、")))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Preview {
        scope,
        labels,
        steps,
    })
}

impl Studio {
    pub(crate) fn run_to_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("请等待当前任务完成");
            return;
        }
        if !self.run_memory_available(w, cx) {
            return;
        }
        let marked = self.graph.marked();
        self.inspect_draft(
            move |ws, draft, _| {
                let result = preview(ws, draft, &marked);
                (marked, result)
            },
            |s, (marked, result), w, cx| {
                if marked != s.graph.marked() {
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
            },
            w,
            cx,
        );
    }
    fn show_targets(&mut self, plan: Preview, w: &mut Window, cx: &mut Context<Self>) {
        let Preview {
            scope,
            labels,
            steps,
        } = plan;
        let choose = scope.choose_one();
        let included = scope.included_nodes;
        let total = scope.total_nodes;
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
        if scope.requires_text && self.ws.corpus.is_empty() {
            fields.push(Item::note("需要语料", "请先在语料库添加文档。"));
            self.show(Form::new("运行到这里", fields), w, cx);
            return;
        }
        let missing = scope
            .models
            .iter()
            .filter(|id| self.model_state(id) != textflow_models::State::Ready)
            .cloned()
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
                        s.busy.is_none() && s.graph.draft.snapshot_hash()? == scope.canvas_hash,
                        "画布已更改，请重新选择运行目标"
                    );
                    ensure!(
                        s.live_budget()?.usable_bytes != Some(0),
                        "可用内存不足，请先查看资源监控。"
                    );
                    let choice = if choose {
                        Some(field(&v, "output").parse::<usize>()?)
                    } else {
                        None
                    };
                    s.start_targets(scope.request(choice)?, &scope.canvas_hash, w, cx);
                    Ok(())
                }),
            w,
            cx,
        );
    }
}
