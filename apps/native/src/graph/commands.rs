use super::*;
use anyhow::{Context as _, ensure};
use shell::Confirm;
use workflow::{CatalogEntry, Param};

mod check;
mod fields;

fn schema_field(param: &Param, value: &Value, definition: &CatalogEntry) -> Item {
    let key = &param.param_id;
    let label = &param.label;
    let original = if value.is_null() {
        &param.default_value
    } else {
        value
    };
    let descriptor = rows(&definition.ui["layout"])
        .iter()
        .find(|item| item["config_key"] == *key);
    let mut hint = if definition.kind.starts_with("wasm_") {
        String::new()
    } else {
        fields::hint(key, &param.description).to_owned()
    };
    let item = match param.kind.as_str() {
        "boolean" => Item::flag(key, label, original == true),
        "enum" => Item::pick(
            key,
            label,
            string(original),
            param
                .options
                .iter()
                .map(|r| (string(&r["value"]), string(&r["label"])))
                .collect(),
        ),
        _ => {
            let s = Item::line(key, label, string(original));
            if let Some(ui) = descriptor {
                if let Some(lo) = ui["min"].as_f64() {
                    hint.push_str(&format!("   最小 {lo}"))
                }
                if let Some(hi) = ui["max"].as_f64() {
                    hint.push_str(&format!("   最大 {hi}"))
                }
            }
            if descriptor.is_some_and(|d| d["widget"] == "textarea")
                || key.ends_with("_text")
                || original.is_array()
            {
                s.multi(88.)
            } else {
                s
            }
        }
    };
    item.hint(hint.trim().to_owned())
}

fn update_config(def: &CatalogEntry, original: &Value, data: &Value) -> anyhow::Result<Value> {
    let mut next = original.clone();
    if fields::compound_filter(def, original) {
        fields::update_conditions(&mut next, data)?;
        return Ok(next);
    }
    for param in &def.params {
        let key = &param.param_id;
        if fields::save_structured(&def.kind, key, original, data, &mut next)? {
            continue;
        }
        let typed = def.value(key, &string(&data[key]), &original[key])?;
        if def.kind == "manual_review_gate"
            && key == "review_id"
            && next["task_id"].is_string()
            && typed != original["task_id"]
        {
            next.as_object_mut().unwrap().remove("task_id");
        }
        if original.get(key).is_some() || typed != param.default_value {
            next[key] = typed
        }
    }
    if def.kind == "corpus_input" {
        for (key, _) in SCOPE {
            let words = field(data, key)
                .lines()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>();
            next[key] = json!(words);
        }
        if next["mode"] == "selected_documents" {
            ensure!(
                !rows(&next["selected_doc_ids"]).is_empty(),
                "指定文档模式需要填写文档编号"
            );
        }
        if let (Some(a), Some(b)) = (next["year_from"].as_i64(), next["year_to"].as_i64()) {
            ensure!(a <= b, "起始年份不能晚于结束年份");
        }
    }
    if !def.kind.starts_with("wasm_")
        && next["enable_ngrams"] == true
        && let (Some(lo), Some(hi)) = (next["ngram_min"].as_i64(), next["ngram_max"].as_i64())
    {
        ensure!(lo > 0 && lo <= hi, "请检查 N-gram 的起止范围");
    }
    Ok(next)
}
const SCOPE: [(&str, &str); 4] = [
    ("source_values", "来源"),
    ("institution_values", "机构"),
    ("category_values", "类别"),
    ("selected_doc_ids", "指定文档编号"),
];

impl Studio {
    pub fn edit_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.node_form(false, w, cx)
    }
    pub fn branch_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.graph.draft.can_branch(&self.graph.selected) {
            self.notice.attention("请先选中需要对照的预处理或分析节点");
            cx.notify();
            return;
        }
        self.node_form(true, w, cx)
    }
    fn node_form(&mut self, copy: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("运行期间请在节点产物中查看记录");
            return;
        }
        let g = &self.graph.draft;
        let Some(n) = g.node(&self.graph.selected) else {
            return;
        };
        let id = n.node_id.clone();
        let text_path = copy && g.is_text_step(&id);
        let mut fields = if copy {
            let ordinal = (2..)
                .find(|i| {
                    !g.nodes
                        .iter()
                        .any(|other| other.label == format!("{} · {i}", n.label))
                })
                .unwrap();
            vec![
                Item::line("_label", "新节点名称", format!("{} · {ordinal}", n.label)).required(),
                Item::flag("_exports", "接入相同的文件输出", !text_path).hint(if text_path {
                    "启用后，支持多表的文件输出会包含两组结果。条件和复核节点保留原输入。"
                } else {
                    "仅复制可接收多张表的导出连线。模型、条件和复核节点保留原输入。"
                }),
            ]
        } else {
            vec![
                Item::line("_label", "节点名称", n.label.clone()).required(),
                Item::flag("_enabled", "执行此节点", !n.bypassed())
                    .hint("关闭后此节点及依赖它的路径可能不会执行。"),
            ]
        };
        let Some(def) = self.ws.definition(&n.node_type) else {
            self.details("此节点的插件未加载", &n.config.clone(), w, cx);
            return;
        };
        fields.extend(fields::items(def, &n.config, self.project()));
        if n.node_type == "corpus_input" {
            for (key, label) in SCOPE {
                let tokens = rows(&n.config[key])
                    .iter()
                    .map(string)
                    .collect::<Vec<_>>()
                    .join("\n");
                fields.push(Item::line(key, label, tokens).multi(68.).hint(
                    if key == "selected_doc_ids" {
                        "范围选“指定文档”后生效，每行一个编号。"
                    } else {
                        "范围选“筛选子集”后生效，每行填写一个完整值。"
                    },
                ))
            }
        }
        let upstream = g
            .edges
            .iter()
            .filter(|e| e.to_node == id)
            .filter_map(|e| g.node(&e.from_node))
            .map(|n| n.label.clone())
            .collect::<Vec<_>>();
        let downstream = g
            .edges
            .iter()
            .filter(|e| e.from_node == id)
            .filter_map(|e| g.node(&e.to_node))
            .map(|n| n.label.clone())
            .collect::<Vec<_>>();
        if !upstream.is_empty() {
            fields.push(Item::note("输入来自", upstream.join("  ·  ")))
        }
        if !downstream.is_empty() && !copy {
            fields.push(Item::note("输出到", downstream.join("  ·  ")))
        }
        self.show(
            Form::new(
                if text_path {
                    format!("对照处理 · {}",n.label)
                } else if copy {
                    format!("复制分析 · {}", n.label)
                } else {
                    format!("{} · 参数", n.label)
                },
                fields,
            )
            .detail(if text_path{
                format!("将复制此步骤及后续处理和分析，共 {} 个节点。Rust 运行会为两条路径分别保存词项、规则命中与分析结果。",g.branch_size(&id))
            }else if copy {
                "使用相同输入试一组新参数。Rust 运行会分别保存各节点的结果，原节点保持不变。"
                    .to_string()
            } else {
                def.description.clone()
            })
            .commit(
                if copy {
                    "添加对照节点"
                } else {
                    "应用修改"
                },
                move |s, v, _, _| {
                    let node = s.graph.draft.node(&id).context("未找到节点")?;
                    let label = field(&v, "_label").trim().to_owned();
                    let disabled = v["_enabled"] == false;
                    let def = s.ws.definition(&node.node_type).context("节点定义不可用")?;
                    let config = update_config(def, &node.config, &v)?;
                    if copy {
                        let (mut candidate, new_id) = s.graph.draft.branch_analysis(
                            &id,
                            s.graph.new_location(),
                            v["_exports"] == true,
                            &s.ws.port_compatibility,
                        )?;
                        let new = candidate.node_mut(&new_id).unwrap();
                        new.label = label;
                        new.config = config;
                        s.graph.start_edit();
                        s.graph.draft = candidate;
                        s.graph.center(&new_id);
                        s.graph.tree.scroll_to_bottom();
                        s.notice.done("已添加对照节点 · Ctrl+Z 撤销");
                    } else if config != node.config
                        || label != node.label
                        || disabled != node.bypassed()
                    {
                        s.graph.start_edit();
                        let n = s.graph.draft.node_mut(&id).unwrap();
                        n.config = config;
                        n.label = label;
                        n.ui_state["bypassed"] = json!(disabled);
                        s.notice.done("参数已应用，保存后写入项目");
                    }
                    Ok(())
                },
            ),
            w,
            cx,
        )
    }
    pub fn add_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let p = Palette::get(cx);
        let mut defs = self.ws.node_definitions.iter().collect::<Vec<_>>();
        defs.sort_by_key(|d| d.graph["toolbox_order"].as_i64().unwrap_or(i64::MAX));
        let options = defs
            .iter()
            .map(|d| {
                (
                    d.kind.clone(),
                    format!("{} · {}", category(p, &d.category).2, d.title),
                )
            })
            .collect();
        self.show(
            Form::new(
                "添加节点",
                vec![
                    Item::pick(
                        "kind",
                        "节点库",
                        defs.first().map_or("", |d| &d.kind),
                        options,
                    ),
                    Item::line("label", "自定义名称（可选）", ""),
                ],
            )
            .detail(
                "新节点放在视野内的空白处。添加后请连接上下游，已连接到输出的有效路径将参与执行。",
            )
            .commit("添加", |s, v, _, _| {
                let def =
                    s.ws.definition(field(&v, "kind"))
                        .context("节点定义不可用")?;
                let pos = s.graph.new_location();
                s.graph.start_edit();
                let id = s.graph.draft.add(def, pos);
                if !field(&v, "label").trim().is_empty() {
                    s.graph.draft.node_mut(&id).unwrap().label = string(&v["label"])
                }
                s.graph.center(&id);
                s.graph.tree.scroll_to_bottom();
                Ok(())
            }),
            w,
            cx,
        )
    }
    pub fn remove_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        if let Some(n) = self.graph.draft.node(&self.graph.selected) {
            self.ask(
                Question::new(
                    "删除节点？",
                    format!(
                        "将同时移除「{}」的所有输入和输出连线。保存前可撤销。",
                        n.label
                    ),
                    "删除",
                )
                .destructive(),
                Confirm::RemoveNode(n.node_id.clone()),
                w,
                cx,
            );
        }
    }
    pub fn link_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let g = &self.graph.draft;
        let Some(n) = g.node(&self.graph.selected) else {
            return;
        };
        let mut values = vec![];
        let mut options = vec![];
        let mut links = vec![];
        for edge in &g.edges {
            if edge.to_node == n.node_id || edge.from_node == n.node_id {
                links.push(connection_label(g, edge));
            }
        }
        for target in &g.nodes {
            if g.cyclic(&n.node_id, &target.node_id) {
                continue;
            }
            for out in &n.outputs {
                for input in &target.inputs {
                    if !self.ws.port_compatibility.can_link(out, input) {
                        continue;
                    }
                    let occupied = g.edges.iter().any(|e| {
                        e.to_node == target.node_id
                            && e.to_port == input.port_id
                            && (input.extra.get("allow_multiple") != Some(&Value::Bool(true))
                                || (e.from_node == n.node_id && e.from_port == out.port_id))
                    });
                    if occupied {
                        continue;
                    }
                    let label = format!("{} → {} · {}", out.label, target.label, input.label);
                    options.push((values.len().to_string(), label));
                    values.push((
                        n.node_id.clone(),
                        out.port_id.clone(),
                        target.node_id.clone(),
                        input.port_id.clone(),
                    ));
                }
            }
        }
        if options.is_empty() {
            self.notice
                .attention("没有空闲的兼容端口，可先添加下游节点或断开已有连接");
            cx.notify();
            return;
        }
        let mut fields = vec![Item::pick("pair", "输出 → 下游输入", "0", options)];
        if !links.is_empty() {
            fields.push(Item::note("当前连接", links.join("\n")))
        }
        self.show(
            Form::new(format!("从「{}」连接", n.label), fields)
                .detail("仅显示类型兼容、未占用且不会形成循环的输入端口。")
                .commit("连接", move |s, v, _, _| {
                    let index = field(&v, "pair").parse::<usize>()?;
                    let (a, b, c, d) = &values[index];
                    let mut candidate = s.graph.draft.clone();
                    candidate.connect(a, b, c, d, &s.ws.port_compatibility)?;
                    s.graph.start_edit();
                    s.graph.draft.edges = candidate.edges;
                    s.graph.center(c);
                    Ok(())
                }),
            w,
            cx,
        )
    }
    pub fn unlink_node(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let g = &self.graph.draft;
        let edges = g
            .edges
            .iter()
            .filter(|e| e.from_node == self.graph.selected || e.to_node == self.graph.selected)
            .map(|e| (e.edge_id.clone(), connection_label(g, e)))
            .collect::<Vec<_>>();
        let Some((id, _)) = edges.first() else {
            self.notice.attention("此节点没有连接");
            cx.notify();
            return;
        };
        let summary = edges
            .iter()
            .map(|(_, label)| label.clone())
            .collect::<Vec<_>>()
            .join("\n");
        self.show(
            Form::new(
                "节点连接",
                vec![
                    Item::pick("edge", "选择连接", id.clone(), edges),
                    Item::note("输入与输出", summary),
                ],
            )
            .detail("可查看所选节点的全部连接，取消以保留原状。")
            .commit("断开所选连接", |s, v, _, _| {
                s.graph.start_edit();
                s.graph.draft.edges.retain(|e| e.edge_id != v["edge"]);
                Ok(())
            }),
            w,
            cx,
        );
    }
    pub fn workflow_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(pr) = self.project() else { return };
        let g = &self.graph.draft;
        let choices = pr
            .workflow_definitions
            .iter()
            .map(|wf| (wf.workflow_id.clone(), wf.name.clone()))
            .collect();
        self.show(
            Form::new(
                "工作流设置",
                vec![
                    Item::pick("active", "当前工作流", g.workflow_id.clone(), choices),
                    Item::line("title", "名称", g.name.clone()).required(),
                    Item::flag(
                        "clone",
                        if g.native_profile() { "另存为新流程" } else { "另存为原生副本" },
                        false,
                    )
                    .hint(if g.native_profile() {
                        "在此项目中复制当前流程，保留原流程与历史结果。"
                    } else {
                        "旧版流程建议另存副本。新副本使用本机算法，分词、关键词和聚类结果可能有差异。"
                    }),
                    Item::flag(
                        "incremental",
                        "本次会话使用增量运行",
                        self.graph.incremental,
                    )
                    .hint("开启后复用未变文档的处理结果和向量。关闭后完整复算，重新处理语料并计算统计结果。"),
                    Item::note(
                        "节点与连接",
                        format!(
                            "{} 个节点，{} 条连接。旁路节点不参与执行。",
                            g.nodes.len(),
                            g.edges.len()
                        ),
                    ),
                ],
            )
            .commit("应用", |s, v, w, cx| {
                let id = field(&v, "active");
                let mut patch = json!({"id":s.pid(),"active_workflow_id":id});
                if id != s.graph.draft.workflow_id {
                    ensure!(!s.graph.dirty, "切换前请先保存当前工作流。");
                    ensure!(v["clone"] != true, "请先切换到要复制的流程。");
                    s.graph.saving = true;
                    s.send(Op::SaveProject, patch, w, cx)
                } else if v["clone"] == true {
                    let project = s.project().unwrap();
                    let mut next = project.workflow_definitions.clone();
                    let mut copy = s.graph.draft.clone();
                    copy.mark_native()?;
                    copy.workflow_id = (1..)
                        .map(|i| format!("wf-copy-{i}"))
                        .find(|k| next.iter().all(|wf| &wf.workflow_id != k))
                        .unwrap();
                    copy.name = if v["title"] == copy.name {
                        format!("{} 副本", copy.name)
                    } else {
                        string(&v["title"])
                    };
                    patch["active_workflow_id"] = json!(copy.workflow_id);
                    next.push(copy);
                    patch["workflow_definitions"] = json!(next);
                    s.graph.saving = true;
                    s.send(Op::SaveProject, patch, w, cx)
                } else if v["title"] != s.graph.draft.name {
                    s.graph.start_edit();
                    s.graph.draft.name = string(&v["title"]);
                }
                s.graph.incremental = v["incremental"] == true;
                Ok(())
            }),
            w,
            cx,
        );
    }
    pub fn graph_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.project() else { return };
        let found = pr.run_history.iter().enumerate().rev().find_map(|(i, r)| {
            rows(&r["node_runs"])
                .iter()
                .position(|n| n["node_id"] == self.graph.selected)
                .map(|j| (i, j))
        });
        if let Some((i, j)) = found {
            self.history.index = i;
            self.node_detail(j, w, cx)
        } else {
            self.notice.attention("此节点还没有运行产物");
            cx.notify()
        }
    }
}
fn connection_label(g: &Workflow, e: &workflow::Edge) -> String {
    let port = |id: &str, key: &str, output: bool| {
        if let Some(n) = g.node(id) {
            let ports = if output { &n.outputs } else { &n.inputs };
            let label = ports
                .iter()
                .find(|p| p.port_id == key)
                .map_or(key, |p| p.label.as_str());
            format!("{} · {label}", n.label)
        } else {
            id.to_owned()
        }
    };
    format!(
        "{} → {}",
        port(&e.from_node, &e.from_port, true),
        port(&e.to_node, &e.to_port, false)
    )
}

#[cfg(test)]
mod tests {
    use super::{CatalogEntry, update_config};
    use serde_json::json;
    #[test]
    fn bound_numbers_and_preserve_unknown_keys() {
        let definition = CatalogEntry {
            params: vec![
                serde_json::from_value(
                    json!({"param_id":"k","label":"数量","kind":"number","default_value":1}),
                )
                .unwrap(),
            ],
            ui: json!({"layout":[{"config_key":"k","min":1,"max":10}]}),
            ..Default::default()
        };
        let initial = json!({"k":3,"extra":"flag"});
        assert!(update_config(&definition, &initial, &json!({"k":"12"})).is_err());
        assert_eq!(
            update_config(&definition, &initial, &json!({"k":"8"})).unwrap(),
            json!({"k":8,"extra":"flag"})
        );
    }
}
