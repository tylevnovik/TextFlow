use super::*;
use anyhow::{Context as _, ensure};
use shell::Confirm;

fn changes(variant: &Value, g: &Workflow, ws: &Workspace) -> String {
    let mut descriptions = vec![];
    if let Some(params) = variant["node_overrides"].as_object() {
        for (id, data) in params {
            let n = g.node(id);
            let node = n.map_or(id.as_str(), |n| n.label.as_str());
            let definition = n.and_then(|n| ws.definition(&n.node_type));
            for (key, v) in data.as_object().into_iter().flatten() {
                let label = definition
                    .and_then(|def| def.parameter(key))
                    .map_or(key.as_str(), |par| &par.label);
                descriptions.push(format!("{node} / {label} = {}", display(v)));
            }
        }
    }
    if descriptions.is_empty() {
        "沿用流程当前配置".into()
    } else {
        descriptions.join("，")
    }
}

fn validate(g: &Workflow, ws: &Workspace, matrix: &Value) -> anyhow::Result<()> {
    let mut labels = std::collections::HashSet::new();
    ensure!(!rows(matrix).is_empty(), "请填写至少一组实验参数");
    for v in rows(matrix) {
        let label = field(v, "label").trim();
        ensure!(
            !label.is_empty() && labels.insert(label),
            "请为每组方案取不同的名称"
        );
        for (id, params) in v["node_overrides"]
            .as_object()
            .context("每组方案需要 node_overrides 对象")?
        {
            let node = g.node(id).with_context(|| format!("找不到节点 {id}"))?;
            ensure!(!node.bypassed(), "{} 处于旁路状态", node.label);
            let def = ws.definition(&node.node_type).context("找不到节点定义")?;
            for (k, v) in params.as_object().context("参数需要按节点分组")? {
                let expected = def.value(k, &string(v), &node.config[k])?;
                ensure!(v == &expected, "参数 {k} 类型不匹配");
            }
        }
    }
    Ok(())
}

fn values_for(
    def: &workflow::CatalogEntry,
    node: &workflow::Node,
    key: &str,
    text: &str,
    base: bool,
) -> anyhow::Result<Vec<Value>> {
    let mut matrix = Vec::new();
    let param = def.parameter(key).context("找不到参数")?;
    let original = node.config.get(key).unwrap_or(&param.default_value);
    if base {
        matrix.push(json!({"label":"基准","node_overrides":{}}))
    }
    let mut seen = Vec::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let val = def.value(key, line, original)?;
        ensure!(!base || original != &val, "{} 已是基准值，请移除该行", line);
        ensure!(!seen.contains(&val), "出现重复的参数值");
        matrix.push(json!({"label":format!("{} = {line}",param.label),"node_overrides":{(&node.node_id):{(key):val}}}));
        seen.push(val)
    }
    ensure!(matrix.len() >= 2, "对照实验至少需要两组不同的参数");
    Ok(matrix)
}

impl Studio {
    pub fn new_experiment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit_experiment(None, w, cx)
    }
    pub fn edit_experiment(
        &mut self,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.graph.dirty {
            self.notice.attention("请先保存流程，再设计实验");
            cx.notify();
            return;
        }
        if let Some(spec) = index.and_then(|i| self.project()?.experiment_specs.get(i)) {
            let mut fields = vec![Item::line("name", "实验名称", field(spec, "name")).required()];
            let variants = rows(&spec["variant_matrix"]);
            let id = string(&spec["experiment_id"]);
            let wf = string(&spec["workflow_id"]);
            for (i, v) in variants.iter().enumerate() {
                fields.push(
                    Item::line(
                        &format!("label{i}"),
                        &format!("方案 {} 名称", i + 1),
                        field(v, "label"),
                    )
                    .required(),
                );
                for (node, params) in v["node_overrides"].as_object().into_iter().flatten() {
                    for (key, value) in params.as_object().into_iter().flatten() {
                        let n = self
                            .project()
                            .and_then(|p| {
                                p.workflow_definitions.iter().find(|g| g.workflow_id == wf)
                            })
                            .and_then(|g| g.node(node));
                        let param = n
                            .and_then(|n| self.ws.definition(&n.node_type))
                            .and_then(|def| def.parameter(key));
                        let desc = format!(
                            "{} · {}",
                            n.map_or(node.as_str(), |n| &n.label),
                            param.map_or(key.as_str(), |p| &p.label)
                        );
                        fields.push(
                            Item::line(&format!("{i}-{node}-{key}"), &desc, string(value))
                                .required(),
                        );
                    }
                }
            }
            let original = variants.to_vec();
            self.show(Form::new("编辑实验方案",fields).detail("这里的改动只影响下次实验，已完成的运行会保留原参数。")
                .commit("保存",move|s,v,w,cx|{
                    let g=s.project().and_then(|p|p.workflow_definitions.iter().find(|g|g.workflow_id==wf)).context("原工作流已移除")?;
                    let mut next=original.clone();
                    for (i,variant) in next.iter_mut().enumerate(){
                        variant["label"]=v[format!("label{i}")].clone();
                        if let Some(overrides)=variant["node_overrides"].as_object_mut(){
                            for (id,params) in overrides{
                                let n=g.node(id).context("找不到原节点")?;
                                let def=s.ws.definition(&n.node_type).context("找不到节点定义")?;
                                if let Some(params)=params.as_object_mut(){
                                    for (key,value) in params{
                                        *value=def.value(key,field(&v,&format!("{i}-{id}-{key}")),&n.config[key])?;
                                    }
                                }
                            }
                        }
                    }
                    let matrix=Value::Array(next);
                    validate(g,&s.ws,&matrix)?;
                    s.send(Op::SaveExperimentSpec,json!({"experiment":{"name":v["name"],"experiment_id":id,"workflow_id":wf,"variant_matrix":matrix}}),w,cx);
                    Ok(())
                }),w,cx);
            return;
        }
        let Some(g) = self.ws.workflow() else { return };
        let mut choices = vec![];
        for n in g.nodes.iter().filter(|n| !n.bypassed()) {
            if let Some(def) = self.ws.definition(&n.node_type) {
                for param in &def.params {
                    if matches!(param.kind.as_str(), "number" | "boolean" | "enum") {
                        choices.push((
                            format!("{}\n{}", n.node_id, param.param_id),
                            format!("{} · {}", n.label, param.label),
                        ))
                    }
                }
            }
        }
        let Some(value) = choices
            .iter()
            .find(|(key, _)| key.ends_with("\nmin_token_length"))
            .or_else(|| choices.first())
            .map(|x| x.0.clone())
        else {
            self.notice.attention("当前流程没有可用的对照参数");
            cx.notify();
            return;
        };
        self.show(
            Form::new(
                "新建对照实验",
                vec![
                    Item::line("name", "实验名称", "").required(),
                    Item::pick("param", "变量", value, choices),
                ],
            )
            .detail(format!(
                "使用「{}」的已保存配置。选择一个变量，其余参数保持一致。",
                g.name
            ))
            .commit("设置取值", |s, v, w, cx| {
                let (id, key) = field(&v, "param")
                    .split_once('\n')
                    .context("请选择要改变的参数")?;
                s.choose_values(field(&v, "name"), id, key, w, cx)
            }),
            w,
            cx,
        )
    }
    fn choose_values(
        &mut self,
        name: &str,
        id: &str,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let node = self
            .ws
            .workflow()
            .and_then(|g| g.node(id))
            .context("没有找到节点")?;
        let def = self
            .ws
            .definition(&node.node_type)
            .context("没有找到执行节点")?;
        let par = def.parameter(key).context("没有找到参数")?;
        let base = node.config.get(key).unwrap_or(&par.default_value);
        let mut items = vec![Item::note(
            &format!("{} · {}", node.label, par.label),
            format!("当前值    {}\n{}", display(base), par.description),
        )];
        let mut toggle_values = vec![];
        if par.kind == "enum" {
            for (i, opt) in par.options.iter().enumerate() {
                if opt["value"] != *base {
                    items.push(Item::flag(
                        &format!("opt{i}"),
                        field(opt, "label"),
                        toggle_values.is_empty(),
                    ));
                    toggle_values.push((format!("opt{i}"), string(&opt["value"])));
                }
            }
        } else if par.kind == "boolean" {
            items.push(Item::note(
                "对照组",
                if *base == true { "关闭" } else { "开启" },
            ));
            toggle_values.push((String::new(), (*base != true).to_string()));
        } else {
            items.push(Item::flag("base", "包含当前配置作为基准", true));
            items.push(
                Item::line("values", "要测试的取值", "")
                    .multi(110.)
                    .required()
                    .hint("每行一个数字。勾选基准后，无需重复输入当前值。"),
            );
        }
        let (name, id, key) = (name.to_string(), id.to_string(), key.to_string());
        self.show(Form::new("设置取值",items).commit("保存实验",move|s,v,w,cx|{
            let wf=s.ws.workflow().context("流程已移除")?;
            let n=wf.node(&id).context("节点已移除")?;
            let def=s.ws.definition(&n.node_type).context("没有找到执行节点")?;
            let vals=if toggle_values.is_empty(){string(&v["values"])}else{
                toggle_values.iter().filter(|(flag,_)|flag.is_empty()||v[flag]==true).map(|(_,value)|value.clone()).collect::<Vec<_>>().join("\n")
            };
            let matrix=values_for(def,n,&key,&vals,v["base"]!=false)?;
            s.send(Op::SaveExperimentSpec,json!({"experiment":{"name":name,"workflow_id":wf.workflow_id,"variant_matrix":matrix}}),w,cx);
            Ok(())
        }),w,cx);
        Ok(())
    }
    pub fn execute_experiment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let active = self.selected();
        let Some(spec) = active.as_deref() else {
            return;
        };
        if self.ws.corpus.is_empty() {
            self.notice.attention("请先导入语料");
            cx.notify();
            return;
        }
        let Some(g) = self.project().and_then(|p| {
            p.workflow_definitions
                .iter()
                .find(|g| g.workflow_id == spec["workflow_id"])
        }) else {
            self.notice.attention("此实验引用的工作流已移除");
            cx.notify();
            return;
        };
        if let Err(e) = validate(g, &self.ws, &spec["variant_matrix"]) {
            self.notice.attention(e.to_string());
            cx.notify();
            return;
        }
        let mut detail = format!(
            "按顺序运行「{}」的 {} 组参数。每组结果保存在运行记录里，最后一组成为当前结果。",
            field(spec, "name"),
            rows(&spec["variant_matrix"]).len()
        );
        if let Some(warning) = self.prefs.run_warning(g) {
            detail.push('\n');
            detail.push_str(warning);
        }
        let payload = shell::run_payload(g, json!({"experiment_id":spec["experiment_id"]}));
        self.ask(
            Question::new("开始对照实验？", detail, "开始运行"),
            Confirm::Submit(Op::RunExperimentMatrix, payload),
            w,
            cx,
        )
    }
    pub(crate) fn experiment_columns() -> grid::Columns {
        grid::columns(&[
            ("name", "实验名称", 42.),
            ("variant_matrix", "实验方案", 16.),
            ("updated_at", "更新时间", 26.),
        ])
    }

    pub fn experiments(&self, p: Palette, cx: &Context<Self>) -> Div {
        let Some(pr) = self.project() else {
            return div();
        };
        if pr.experiment_specs.is_empty() {
            return col().flex_1().items_center().justify_center().child(blank(
                Icon::FlaskConical,
                "暂无对照实验",
                "各组参数的运行记录独立保存，原工作流保持不变。",
                p,
            ));
        }
        let wide = self.panel_width > 765.;
        let bar = row()
            .gap(px(8.))
            .flex_shrink_0()
            .child(self.search_row(p))
            .child(
                mini("edit-experiment", Icon::Pencil, "编辑实验", p)
                    .guided(self, p)
                    .on_click(
                        cx.listener(|s, _, w, cx| s.edit_experiment(s.grid.items.selected, w, cx)),
                    ),
            )
            .child(
                button("experiment-runs", Icon::FileClock, "运行记录", false, cx)
                    .guided(self, p)
                    .on_click(cx.listener(|s, _, w, cx| {
                        let i = s.selected().as_deref().and_then(|e| {
                            s.project()?
                                .run_history
                                .iter()
                                .rposition(|r| r["experiment_id"] == e["experiment_id"])
                        });
                        if let Some(i) = i {
                            s.history.index = i
                        }
                        s.history.tab = 0;
                        s.go(Page::History, w, cx)
                    })),
            )
            .when(self.selected().as_deref().is_some(), |d| {
                d.child(
                    button("run-experiment", Icon::Play, "运行实验", true, cx)
                        .guided(self, p)
                        .on_click(cx.listener(|s, _, w, cx| s.execute_experiment(w, cx))),
                )
            });
        let cols = Self::experiment_columns();
        let mut body = col()
            .flex_1()
            .min_h_0()
            .p(px(if wide { 19. } else { 13. }))
            .gap(px(13.))
            .child(self.orb_region(bar.relative(), "experiments-tools"))
            .child(self.grid_view(cols, p, cx));
        if let Some(spec) = self.selected().as_deref() {
            let g = pr
                .workflow_definitions
                .iter()
                .find(|g| g.workflow_id == spec["workflow_id"]);
            let mut lines = col().gap(px(8.)).p(px(13.));
            for v in rows(&spec["variant_matrix"]) {
                let desc = g.map_or_else(|| "所选工作流已移除".into(), |g| changes(v, g, &self.ws));
                lines = lines.child(
                    row()
                        .gap(px(12.))
                        .items_start()
                        .child(
                            bold(field(v, "label").to_owned(), 13., brand(p))
                                .w(px(145.))
                                .truncate(),
                        )
                        .child(text(desc, 13., ink(p)).flex_1().line_height(px(21.))),
                );
            }
            body = body.child(
                paper(p)
                    .flex_shrink_0()
                    .h(px((self.height * 0.26).min(234.)))
                    .bg(rgb(wash(p)))
                    .child(
                        row()
                            .px(px(13.))
                            .py(px(7.))
                            .child(heading("方案参数", p))
                            .child(gap())
                            .child(tiny(g.map_or("", |g| &g.name).to_owned(), p)),
                    )
                    .child(scroll("variants", &self.inspector, lines))
                    .map(|d| self.orb_region(d.relative(), "experiments-variants")),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::values_for;
    use serde_json::json;
    use textflow_core::workflow::{CatalogEntry, Node};
    #[test]
    fn experiment_uses_typed_overrides_and_distinct_values() {
        let def = CatalogEntry {
            params: vec![
                serde_json::from_value(
                    json!({"param_id":"k","label":"组数","kind":"number","default_value":2}),
                )
                .unwrap(),
            ],
            ..Default::default()
        };
        let node = Node {
            node_id: "a".into(),
            config: json!({"k":3}),
            ..Default::default()
        };
        let items = values_for(&def, &node, "k", "2\n5", true).unwrap();
        assert_eq!(items[0]["node_overrides"], json!({}));
        assert_eq!(items[2]["node_overrides"]["a"]["k"], 5);
        assert!(values_for(&def, &node, "k", "2\n2", true).is_err());
        assert!(values_for(&def, &node, "k", "3", true).is_err());
    }
}
