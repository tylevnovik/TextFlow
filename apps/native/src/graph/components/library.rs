//! One normal form at a time. Mutations apply to a draft only after the
//! version or parameter comparison is accepted, with one undo record.
use super::*;
use workflow::{ComponentField, PublishedComponent, VersionChange};

fn unchanged(s: &Studio, original: &Workflow) -> Result<()> {
    edit::editable(s)?;
    ensure!(&s.graph.draft == original, "画布已有变化，请重新选择组合");
    Ok(())
}
fn caption(group: &Component, field: &ComponentField, n: &Node, label: &str) -> String {
    let index = group
        .nodes
        .iter()
        .position(|id| id == &field.node)
        .unwrap_or_default();
    format!("{}. {} · {label}", index + 1, n.label)
}

impl Studio {
    pub(super) fn choose_component_fields(
        &mut self,
        group: Component,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let original = self.graph.draft.clone();
        let candidates = original.component_fields(&self.ws, &group);
        ensure!(
            !candidates.is_empty(),
            "此组合里没有可单独调整的数字、开关或选项"
        );
        let mut choices = Vec::new();
        let mut selected = Vec::new();
        for (i, key) in candidates.iter().enumerate() {
            let (node, def, param) = key.resolve(&original, &self.ws)?;
            let mut label = caption(&group, key, node, &param.label);
            if !key.active(&original, node, def) {
                label.push_str(" · 有前置条件");
            }
            choices.push((i.to_string(), label));
            if group.controls.contains(key) {
                selected.push(i.to_string());
            }
        }
        let form = Form::new(
            "选择常调参数",
            vec![
                Item::checklist("params", "折叠时可直接调整", selected, choices)
                    .hint("可以搜索参数名。编号对应组合内的真实步骤，最多勾选 24 项。"),
            ],
        )
        .guide_on_request("勾选的是入口。例如勾选词云的展示数量，回到组合后就能改这个数。展开节点仍可修改所有参数。")
.detail(format!(
            "{} · 只改变组合上的入口。取消勾选仍能展开节点，已有数值不变。",
            group.title
        ))
        .commit("保留选择", move |s, v, _, cx| {
            unchanged(s, &original)?;
            let selected = rows(&v["params"])
                .iter()
                .map(|sel| {
                    let index = sel.as_str().context("请选择已有的参数")?.parse::<usize>()?;
                    candidates.get(index).cloned().context("常调参数已变更")
                })
                .collect::<Result<Vec<_>>>()?;
            let count = selected.len();
            let (next, part) = original.change_controls(&s.ws, &group, selected)?;
            if next != original {
                s.graph.adopt(next, Some(part));
            }
            s.notice.done(if count > 0 {
                format!("已选择 {count} 项。按 Ctrl+G，选择「调整组合参数」")
            } else {
                "已清空常调参数，展开仍可逐项修改".into()
            });
            cx.notify();
            Ok(())
        });
        self.show(form, w, cx);
        Ok(())
    }

    pub(super) fn tune_component(
        &mut self,
        group: Component,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let original = self.graph.draft.clone();
        let mut fields = vec![];
        let mut before = Vec::new();
        for (i, key) in group.controls.iter().enumerate() {
            let (node, def, param) = key.resolve(&original, &self.ws)?;
            let current = node.config.get(&key.key).unwrap_or(&param.default_value);
            before.push(string(current));
            if !key.active(&original, node, def) {
                fields.push(Item::note(
                    &caption(&group, key, node, &param.label),
                    "当前未启用。请先调整前置选项，再打开组合参数。",
                ));
                continue;
            }
            let mut control = commands::schema_field(param, current, def).keyed(&format!("p{i}"));
            control.label = caption(&group, key, node, &param.label);
            fields.push(control);
        }
        let form = Form::new("调整组合参数", fields)
            .guide_on_request("编号指向组合内的真实节点。改完可双击展开检查，其他组合和已保存的版本不会跟着改变。")
.detail(format!(
                "{} · 修改仅作用于当前画布，展开后可在原节点核对。",
                group.title
            ))
            .commit("应用到这些节点", move |s, v, _, cx| {
                unchanged(s, &original)?;
                let inputs = before
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        v.get(format!("p{i}"))
                            .map(string)
                            .unwrap_or_else(|| x.clone())
                    })
                    .collect::<Vec<_>>();
                let next = original.adjust_component(&s.ws, &group, &inputs)?;
                if next != original {
                    s.graph.adopt(next, Some(group.clone()));
                }
                s.notice
                    .done("组合参数已核对。按 Ctrl+K 查看各节点实际使用的设置");
                cx.notify();
                Ok(())
            });
        self.show(form, w, cx);
        Ok(())
    }

    pub(super) fn publish_component(
        &mut self,
        group: Component,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let original = self.graph.draft.clone();
        let mut fields = vec![Item::line("name", "组合库名称", &group.title).required()];
        if let Some(link) = &group.library {
            fields.push(Item::pick(
                "mode",
                "保存方式",
                "advance",
                vec![
                    (
                        "advance".into(),
                        format!("从第 {} 版保存下一版，旧版保留", link.release.version),
                    ),
                    ("new".into(), "另存为独立组合，从第 1 版开始".into()),
                ],
            ));
        }
        fields.push(Item::note("保存在这台电脑上", "其他项目也能插入这套步骤。请核对节点名称、搜索词、图注和插件设置中是否有不宜复用的内容。取消不会保存。"));
        let form = Form::new("保存到本机组合库", fields)
            .guide_on_request(
                "组合库按版本保存设置和内部连线。请先查看自定义文本是否适合在其他项目使用。",
            )
            .detail(format!(
                "{} 个真实节点 · {} 个常调参数 · 保留内部连线和输入输出端口",
                group.nodes.len(),
                group.controls.len()
            ))
            .commit("保存版本", move |s, v, w, cx| {
                unchanged(s, &original)?;
                let advance = field(&v, "mode") == "advance";
                let (package, _) =
                    original.component_package(&s.ws, &group, field(&v, "name"), advance)?;
                let parent = group
                    .library
                    .as_ref()
                    .filter(|_| advance)
                    .map(|link| &link.release);
                let context = json!({"group":group.id,"flow":original.workflow_id});
                s.send(
                    Op::SaveComponentVersion,
                    json!({"package":package,"parent":parent,"context":context}),
                    w,
                    cx,
                );
                Ok(())
            });
        self.show(form, w, cx);
        Ok(())
    }
    pub(super) fn browse_components(
        &mut self,
        group: Option<&Component>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let link = group.and_then(|g| g.library.as_ref());
        let context = json!({"group":group.map(|g|&g.id),"flow":self.graph.draft.workflow_id,"from":link.map(|l|&l.release)});
        self.send(
            Op::ListComponentVersions,
            json!({"family":link.map(|l|&l.release.family),"context":context}),
            w,
            cx,
        );
        Ok(())
    }

    pub(crate) fn component_reply(
        &mut self,
        op: Op,
        v: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let context = v["context"].clone();
        let id = field(&context, "group");
        let flow = &self.graph.draft;
        ensure!(
            field(&v, "project_id") == self.pid() && field(&context, "flow") == flow.workflow_id,
            "项目或工作流已切换。请在当前项目重新打开组合库。"
        );
        let group = flow.components().into_iter().find(|g| g.id == id);
        if op == Op::ListComponentVersions {
            let versions = rows(&v["versions"]).to_owned();
            if versions.is_empty() {
                self.notice.attention(if id.is_empty() {
                    "组合库还是空的。选中已有组合，按 Ctrl+G 选择「保存到本机组合库」"
                } else {
                    "这台电脑上没有对应的组合版本。画布保留原步骤，也可另存为独立组合。"
                });
                return Ok(());
            }
            let choices = versions
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let tag = if item["release"] == context["from"] {
                        " · 当前来源"
                    } else {
                        ""
                    };
                    (
                        i.to_string(),
                        format!(
                            "{} · 第 {} 版 · {} 个节点{tag}",
                            field(item, "title"),
                            item["release"]["version"],
                            item["nodes"]
                        ),
                    )
                })
                .collect();
            let form = Form::new(
                "本机组合库",
                vec![
                    Item::pick("choice", "选择已保存的版本", "0", choices)
                        .expandable()
                        .required(),
                ],
            )
            .guide_on_request("可以先选择较早的版本查看，确认前画布不会变化。")
            .detail(if id.is_empty() {
                "先查看内容。插入后可单独调整，其他项目不受影响。"
            } else {
                "先比较设置，确认后才更改画布。也可选旧版查看。"
            })
            .commit("查看版本", move |s, v, w, cx| {
                let i = field(&v, "choice")
                    .parse::<usize>()
                    .context("请选择组合版本")?;
                let item = versions.get(i).context("请重新选择组合")?;
                s.send(
                    Op::LoadComponentVersion,
                    json!({"context":context,"release":item["release"]}),
                    w,
                    cx,
                );
                Ok(())
            });
            self.show(form, w, cx);
            return Ok(());
        }
        let published: PublishedComponent = serde_json::from_value(v["record"].clone())?;
        let version = published.release.version;
        if op == Op::SaveComponentVersion {
            let group = group.context("已保存组合版本。画布已变化，请重新打开组合库核对。")?;
            let (next, part) = flow.mark_published(&self.ws, &group, &published)?;
            self.graph.adopt(next, Some(part));
            self.notice
                .done(format!("已保存第 {version} 版。其他画布仍保留原来的步骤"));
            cx.notify();
            return Ok(());
        }
        if id.is_empty() {
            self.preview_component(published, None, w, cx)
        } else {
            let group = group.context("画布中的组合已更改，请重新选择")?;
            ensure!(
                json!(group.library.as_ref().map(|l| &l.release)) == context["from"],
                "画布版本已变更，请重新核对"
            );
            self.preview_component(published, Some(group), w, cx)
        }
    }

    fn preview_component(
        &mut self,
        published: PublishedComponent,
        group: Option<Component>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let original = self.graph.draft.clone();
        let packet = &published.package;
        let f = &packet.fragment;
        let version = published.release.version;
        let mut description = vec![Item::note(
            "组合内的步骤",
            f.nodes
                .iter()
                .map(|n| n.label.as_str())
                .collect::<Vec<_>>()
                .join(" · "),
        )];
        if !f.sockets.is_empty() {
            description.push(Item::paired_note(
                "输入和输出",
                f.sockets
                    .iter()
                    .map(|socket| {
                        [
                            if socket.input {
                                "输入".into()
                            } else {
                                "输出".into()
                            },
                            socket.label.clone(),
                        ]
                    })
                    .collect(),
            ));
        }
        let mut fields = Vec::new();
        let (action, change) = if let Some(part) = &group {
            let all = original.switch_component(&self.ws, part, &published, false)?;
            if all.differences.is_empty() {
                fields.push(Item::note(
                    "核对结果",
                    "节点设置完全相同，只更新组合的版本记录。",
                ));
            } else {
                if !part.controls.is_empty() {
                    let maintained = original.switch_component(&self.ws, part, &published, true)?;
                    if maintained.differences != all.differences {
                        fields.push(
                            Item::flag("keep", "沿用当前常调参数的值", false)
                                .hint("勾选后仅更新其他设置。下方列出实际变化。"),
                        );
                        let delta = if maintained.differences.is_empty() {
                            Item::note("核对结果", "保留常调参数后，节点设置相同。只更新版本记录。")
                        } else {
                            Item::paired_note("切换后的变化", maintained.differences)
                        };
                        fields.push(delta.keyed("retained"));
                    }
                }
                fields.push(
                    Item::paired_note("切换后的变化", all.differences.clone()).keyed("replace"),
                );
            }
            ("切换版本", all)
        } else {
            let (graph, group) =
                original.insert_published(&self.ws, &published, self.graph.insertion_position())?;
            let reused = f.nodes.len() - group.nodes.len();
            if reused > 0 {
                fields.push(Item::note(
                    "沿用现有输入",
                    format!("有 {reused} 个相同的语料或词典输入，使用画布上的原节点。"),
                ));
            }
            (
                "插入组合",
                VersionChange {
                    graph,
                    group,
                    differences: vec![],
                },
            )
        };
        fields.extend(description);
        if !change.group.controls.is_empty() {
            let mut labels = Vec::new();
            for key in &change.group.controls {
                let (n, _, p) = key.resolve(&change.graph, &self.ws)?;
                labels.push(caption(&change.group, key, n, &p.label));
            }
            fields.push(Item::note("可直接调整", labels.join("\n")));
        }
        let form = Form::new("核对组合版本", fields)
            .with_role(forms::FormRole::ComponentVersion)
            .guide_on_request(if group.is_some() {
                "左边是原值，右边是新值。Esc 可返回。"
            } else {
                "先核对输入和输出。插入会得到可单独编辑的节点，Ctrl+K 会列出还需连接的输入。"
            })
            .detail(format!(
                "{} · 第 {} 版 · {} 个节点。只修改草稿，Ctrl+Z 可撤销。",
                f.title,
                version,
                f.nodes.len()
            ))
            .show_fields_when(|fields, k| {
                let keep = fields.iter().any(|p| p.key == "keep" && p.value == "true");
                match k {
                    "retained" => keep,
                    "replace" => !keep,
                    _ => true,
                }
            })
            .commit(action, move |s, v, _, cx| {
                unchanged(s, &original)?;
                let (graph, part) = if v["keep"] == true {
                    let group = group.as_ref().context("请选择画布上的组合")?;
                    let selected = original.switch_component(&s.ws, group, &published, true)?;
                    (selected.graph, selected.group)
                } else {
                    (change.graph.clone(), change.group.clone())
                };
                s.graph.adopt(graph, Some(part));
                s.notice.done(format!(
                    "已使用第 {version} 版。双击展开，按 Ctrl+K 检查输入"
                ));
                cx.notify();
                Ok(())
            });
        self.show(form, w, cx);
        Ok(())
    }
}
