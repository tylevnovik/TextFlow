use super::*;
use anyhow::{Context as _, ensure};
use shell::Confirm;
use workflow::{CatalogEntry, Param};

mod check;
mod fields;
pub(super) mod project_fields;
mod tables;

fn keyword_hint(method: &str) -> &'static str {
    match method {
        "yake" => "按单篇统计位置和上下文。下方可单独关闭标题或导入关键词，评测时请排除参考答案。",
        "rake" => "用功能词切分短语并统计词语搭配。适合快速浏览，建议保留原词序和连接词。",
        "textrank" => "优先选择与多个重要词相邻的词语和短语，适合没有标签的单篇文本。",
        "positionrank" => "结合共现与出现位置。重点集中在开头的论文摘要、新闻可优先尝试。",
        "topicrank" => "把用词相近的短语聚成主题，每个主题取一个代表，减少近似表述。",
        "multipartiterank" => "按跨主题联系给候选短语打分，同时考虑首次出现的位置。",
        "c_value" => "优先保留有独立用法的多词术语，降低只在长术语中出现的片段的权重。",
        "nc_value" => "在 C-Value 基础上加入相邻词的证据，适合反复出现专业术语的语料。",
        "auto" => "默认用 YAKE。达到 2,000 篇或 15 万词且有可用词项时用 TF-IDF。",
        "keybert" => "比较短语与整段文本的向量。可直接复用文本向量，适合快速筛选。",
        "embedrank" => "筛选内容词短语，另算内容词序列向量。适合聚焦概念和术语。",
        _ => "按词频和跨文档稀有程度计分，适合在一批文档中找出各篇的特征词。",
    }
}

pub(super) fn schema_field(param: &Param, value: &Value, definition: &CatalogEntry) -> Item {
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
        "number" => {
            Item::line(key, label, string(original)).number(descriptor, &param.default_value)
        }
        "string"
            if key == "feature_term_count"
                && matches!(
                    definition.kind.as_str(),
                    "feature_term_selection" | "similarity_analysis"
                ) =>
        {
            let mut choices: Vec<_> = [50, 100, 200, 500, 1000, 2000, 5000, 10000]
                .into_iter()
                .map(|n| (n.to_string(), format!("前 {n} 个词")))
                .collect();
            choices.push(("all".into(), "不限制词数".into()));
            Item::combo(key, label, string(original), choices)
        }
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
    match (definition.kind.as_str(), key.as_str()) {
        ("keyword_extraction" | "semantic_keywords", "keyword_method") => {
            item.choice_hint(keyword_hint)
        }
        ("similarity_analysis", "similarity_method") => item.choice_hint(|value| match value {
            "jaccard" => "交集词数除以并集词数。相同词只计一次，适合比较词汇重合度。",
            "dice" => "交集词数的两倍除以两篇词数之和。与 Jaccard 排序相同，阈值需另设。",
            _ => "比较 TF-IDF 向量方向。重复出现和语料中稀有的词会影响得分。",
        }),
        _ => item.hint(hint.trim().to_owned()),
    }
}

// Reset only the declared controls and their effective legacy aliases.
// Keep plugin metadata and unrecognized keys that may belong to a newer graph.
fn defaults(def: &CatalogEntry, config: &Value) -> Value {
    let mut base = config.clone();
    if let Some(map) = base.as_object_mut() {
        let aliases: &[&str] = match def.kind.as_str() {
            "filter_by_metadata" => &["conditions", "values"],
            "conditional_router" => &["values", "value"],
            "deduplicate_documents" => &["dedupe_keys"],
            "overlay_dictionary_rules" => &["overlay_rows"],
            "split_corpus" => &["splits"],
            "select_dictionary_tables" => &["selected_table_ids"],
            "join_results" => &["join_keys"],
            "group_compare" => &["comparison_groups"],
            "manual_review_gate" => &["task_id"],
            "corpus_input" => &[
                "selected_doc_ids",
                "category_values",
                "source_values",
                "institution_values",
            ],
            _ => &[],
        };
        for &key in aliases {
            map.remove(key);
        }
    }
    for param in &def.params {
        base[&param.param_id] = param.default_value.clone();
    }
    base
}

fn update_config(def: &CatalogEntry, original: &Value, data: &Value) -> anyhow::Result<Value> {
    let reset;
    let original = if data["_reset_to_defaults"] == true {
        reset = defaults(def, original);
        &reset
    } else {
        original
    };
    let mut next = original.clone();
    if fields::compound_filter(def, original) {
        if !tables::save(&def.kind, "conditions", original, data, &mut next)? {
            fields::update_conditions(&mut next, data)?;
        }
        return Ok(next);
    }
    for param in &def.params {
        let key = &param.param_id;
        if tables::save(&def.kind, key, original, data, &mut next)?
            || project_fields::save(def, param, original, data, &mut next)?
            || fields::save_structured(&def.kind, key, original, data, &mut next)?
            || data.get(key).is_none()
        {
            continue;
        }
        let text = string(&data[key]);
        let typed = def.value(key, &text, &original[key])?;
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
    tables::save_additional(def, original, data, &mut next)?;
    project_fields::save_scope(def, original, data, &mut next)?;
    if def.kind == "sample_corpus" {
        if data["_sample_by"] == "ratio" {
            ensure!(
                next["sample_ratio"].is_number(),
                "请填写 0 到 1 之间的抽样比例"
            );
        } else if data["_sample_by"] == "size" && !next["sample_ratio"].is_null() {
            next["sample_ratio"] = Value::Null;
        }
    }
    if def.kind == "filter_terms"
        && let (Some(lo), Some(hi)) = (
            next["min_token_length"].as_u64(),
            next["max_token_length"].as_u64(),
        )
    {
        ensure!(
            hi == 0 || lo <= hi,
            "最大词长不能小于最小词长。填 0 表示不设上限。"
        );
    }
    if !def.kind.starts_with("wasm_")
        && next["enable_ngrams"] == true
        && let (Some(lo), Some(hi)) = (next["ngram_min"].as_i64(), next["ngram_max"].as_i64())
    {
        ensure!(lo > 0 && lo <= hi, "请检查 N-gram 的起止范围");
    }
    Ok(next)
}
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
        fields.extend(fields::items(def, &n.config, Some(&self.ws)));
        let end = fields.len();
        let baseline = fields::items(def, &def.initial_config(&self.ws.corpus), Some(&self.ws));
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
                    n.label.clone()
                },
                fields,
            )
            .node(&def.kind,copy,end,baseline)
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
        let form = Form::node_library(&self.ws.node_definitions, w, cx);
        self.show(
            form.commit("添加到画布", |s, v, _, _| {
                let kind = field(&v, "kind");
                ensure!(!kind.is_empty(), "请先选择一个节点");
                let id = coach::add(s, kind)?;
                let cfg = &s.graph.draft.node(&id).unwrap().config;
                if matches!(
                    kind,
                    "conditional_router"
                        | "filter_by_metadata"
                        | "keyness_analysis"
                        | "group_compare"
                ) {
                    let picked = cfg["values"][0]
                        .as_str()
                        .or_else(|| cfg["baseline_group"].as_str())
                        .unwrap_or_default();
                    if picked.is_empty()
                        || kind == "keyness_analysis" && field(cfg, "comparison_group").is_empty()
                    {
                        s.notice.attention("请双击节点，按项目数据补齐条件或分组");
                    } else {
                        s.notice.done(format!(
                            "已按当前语料预填「{}」，双击节点可修改",
                            clip(picked, 24)
                        ));
                    }
                }
                if !field(&v, "label").trim().is_empty() {
                    s.graph.draft.node_mut(&id).unwrap().label = string(&v["label"])
                }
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
        let choices = link_choices(g, &self.ws, n);
        if choices.is_empty() {
            self.notice
                .attention("没有空闲的兼容端口，可先添加下游节点或断开已有连接");
            cx.notify();
            return;
        }
        let mut fields = vec![link_picker(&choices)];
        let links = g
            .edges
            .iter()
            .filter(|e| e.to_node == n.node_id || e.from_node == n.node_id)
            .map(|e| connection_label(g, e))
            .collect::<Vec<_>>();
        if !links.is_empty() {
            fields.push(Item::note("当前连接", links.join("\n")))
        }
        self.show(
            Form::new(format!("从「{}」连接", n.label), fields)
                .detail("仅显示类型兼容、未占用且不会形成循环的输入端口。")
                .commit("连接", move |s, v, _, _| {
                    let index = field(&v, "pair")
                        .parse::<usize>()
                        .context("请选择下游输入")?;
                    let choice = choices.get(index).context("请选择有效端口")?;
                    let (from, out, to, input) = choice.endpoints();
                    ensure!(s.graph.selected == from, "起点已更改，请重新选择连线");
                    coach::connect(s, out, to, input)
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

/// The picker and callers locating a particular candidate use the same order.
/// Identifiers, never display labels, determine which ports are connected.
pub(super) struct LinkChoice {
    from: String,
    output: String,
    to: String,
    input: String,
    pub(super) label: String,
}

impl LinkChoice {
    pub(super) fn endpoints(&self) -> (&str, &str, &str, &str) {
        (&self.from, &self.output, &self.to, &self.input)
    }
}

pub(super) fn link_picker(choices: &[LinkChoice]) -> Item {
    let options = choices
        .iter()
        .enumerate()
        .map(|(i, entry)| (i.to_string(), entry.label.clone()))
        .collect();
    let initial = if choices.len() == 1 { "0" } else { "" };
    Item::pick("pair", "输出 → 下游输入", initial, options)
        .expandable()
        .required()
}

pub(super) fn link_choices(g: &Workflow, ws: &Workspace, n: &Node) -> Vec<LinkChoice> {
    let mut names = std::collections::HashSet::new();
    let duplicates: std::collections::HashSet<_> = g
        .nodes
        .iter()
        .map(|node| node.label.as_str())
        .filter(|name| !names.insert(*name))
        .collect();
    let mut choices = Vec::new();
    for (i, target) in g.nodes.iter().enumerate() {
        if g.cyclic(&n.node_id, &target.node_id) {
            continue;
        }
        for out in &n.outputs {
            for input in &target.inputs {
                if !ws.port_compatibility.can_link(out, input) {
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
                let label = if duplicates.contains(target.label.as_str()) {
                    format!(
                        "{} → {:02} {} · {}",
                        out.label,
                        i + 1,
                        target.label,
                        input.label
                    )
                } else {
                    format!("{} → {} · {}", out.label, target.label, input.label)
                };
                choices.push(LinkChoice {
                    from: n.node_id.clone(),
                    output: out.port_id.clone(),
                    to: target.node_id.clone(),
                    input: input.port_id.clone(),
                    label,
                });
            }
        }
    }
    choices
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
