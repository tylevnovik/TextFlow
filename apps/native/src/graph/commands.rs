use super::*;
use anyhow::{Context as _, ensure};
use shell::Confirm;
use workflow::{CatalogEntry, ConnectionRoute, Edge, Param, Port};

mod check;
mod fields;
mod panels;
pub(super) mod project_fields;
mod promote;
mod resume;
mod sources;
mod tables;
mod targets;

fn keyword_hint(method: &str) -> &'static str {
    match method {
        "yake" => {
            "分字段提取，文件名补出的标题自动排除。评测时请关闭导入关键词，并检查正文是否已含参考答案。"
        }
        "rake" => "用功能词切分短语并统计词语搭配。适合快速浏览，建议保留原词序和连接词。",
        "textrank" => "优先选择与多个重要词相邻的词语和短语，适合没有标签的单篇文本。",
        "positionrank" => "结合共现与出现位置。重点集中在开头的论文摘要、新闻可优先尝试。",
        "topicrank" => "把用词相近的短语聚成主题，每个主题取一个代表，减少近似表述。",
        "multipartiterank" => "按跨主题联系给候选短语打分，同时考虑首次出现的位置。",
        "c_value" => "优先保留有独立用法的多词术语，降低只在长术语中出现的片段的权重。",
        "nc_value" => "在 C-Value 基础上加入相邻词的证据，适合反复出现专业术语的语料。",
        "auto" => {
            "达到 2,000 篇或 15 万词且有可用词项时用 TF-IDF，其余情况用 YAKE。标题和导入关键词开关只影响 YAKE。"
        }
        "keybert" => "比较短语与整段文本的向量。可直接复用文本向量，适合快速筛选。",
        "embedrank" => "筛选内容词短语，另算内容词序列向量。适合聚焦概念和术语。",
        _ => "按词频和跨文档稀有程度计分，适合在一批文档中找出各篇的特征词。",
    }
}

pub(super) fn schema_field(param: &Param, value: &Value, definition: &CatalogEntry) -> Item {
    let key = &param.param_id;
    let label = &param.label;
    let compatibility;
    let original = if definition.kind == "tokenize" && key == "phrase_matching" && value.is_null() {
        compatibility = Value::from("legacy");
        &compatibility
    } else if value.is_null() {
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
        ("cooccurrence_analysis", "cooccurrence_unit") => item.choice_hint(|value| match value {
            "sentence" => "每个包含两词的句子计一次。句末标点和换行分隔句子，须保留原文和词序。",
            "document" => "每篇包含两词的文档只计一次。单篇试算时把最低共现次数设为 1。",
            _ => "从每个词开始，尾部保留短窗。一篇可多次共现，同一窗口内重复词对只计一次。",
        }),
        ("cooccurrence_analysis", "cooccurrence_score") => item.choice_hint(|value| match value {
            "pmi" => "以 2 为底，比较实际共现与独立预期。正值表示比预期更常同现，稀有词易高分。",
            "npmi" => "范围 −1 至 1，按共现的自信息归一化。词对出现在所有单位时记为 1。",
            "llr" => "G² 衡量偏离独立预期的程度。正负关联均可能高分，需对照两个词的出现单位数。",
            "share" => "词对次数除以保留词对总次数，改变筛选门槛后分母会改变。",
            "count" => "直接使用共现次数，出现越多分值越高。",
            _ => "ln(1 + 次数) 压缩高频差距。构建网络时可将正分值设为边权。",
        }),
        ("graph_metrics", "path_distance") => item.choice_hint(|value| match value {
            "inverse" => {
                "1 ÷ 边权。权重 10 的边长度是 0.1，强联系更近。介数和接近中心性均按倒数计算。"
            }
            _ => {
                "把原始边权当成本，例如一条权为 10 的边，比两条各为 1 的边更远。接近中心性按边数。"
            }
        }),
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
                "preserve_selection_order",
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
        if def.kind == "tokenize" && key == "phrase_matching" && original.get(key).is_none() {
            if typed != "legacy" {
                next[key] = typed;
            }
        } else if original.get(key).is_some() || typed != param.default_value {
            next[key] = typed
        }
    }
    tables::save_additional(def, original, data, &mut next)?;
    project_fields::save_scope(def, original, data, &mut next)?;
    textflow_core::views::reconcile_chart_edit(&def.kind, original, data, &mut next);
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
        let active = self.graph.selected.clone();
        self.graph.expand_member(&active);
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
        let grouped = n.node_type == "institution_topic_analysis"
            && g.edges
                .iter()
                .any(|e| e.to_node == id && e.to_port == "document_cluster_table_in");
        let candidates = g
            .edges
            .iter()
            .find(|e| e.to_node == id && e.to_port == "term_table_in")
            .map(|e| e.from_port.as_str());
        let image_inputs = if matches!(n.node_type.as_str(), "save_svg" | "save_png") {
            textflow_core::export::ImageInputs::read(
                g.edges
                    .iter()
                    .filter(|e| {
                        e.to_node == id && g.node(&e.from_node).is_some_and(|p| !p.bypassed())
                    })
                    .map(|e| e.from_port.as_str()),
            )
        } else {
            Default::default()
        };
        let picker = |key: &str| textflow_core::views::column_picker(&n.node_type, key);
        let columns = [0, 1].map(|slot| {
            if def
                .params
                .iter()
                .any(|p| picker(&p.param_id).is_some_and(|p| p.slot == slot))
            {
                project_fields::input_fields(g, &id, slot, &self.ws)
            } else {
                vec![]
            }
        });
        let controls = |config: &Value| {
            let mut items = fields::items(def, config, Some(&self.ws));
            items.retain(|i| image_inputs.inactive_reason(&i.key).is_none());
            if n.node_type == "compose_report" {
                panels::edit(&mut items, g, n, config);
            }
            for item in &mut items {
                let Some(role) = picker(&item.key) else {
                    continue;
                };
                let source = &columns[role.slot];
                if role.multiple && (!source.is_empty() || role.show_empty_list) {
                    let values = field(config, &item.key)
                        .split([',', '，', '\n'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    let options = source
                        .iter()
                        .filter(|(name, _)| !name.contains([',', '，', '\n']))
                        .cloned()
                        .collect();
                    *item =
                        Item::checklist(&item.key, &item.label, values, options).hint(&item.hint);
                    continue;
                }
                if !source.is_empty() {
                    let mut choices = source.clone();
                    if let Some(blank) = role.blank {
                        choices.insert(0, (String::new(), blank.into()));
                    }
                    let combo =
                        Item::combo(&item.key, &item.label, &item.value, choices).hint(&item.hint);
                    *item = if role.required {
                        combo.required()
                    } else {
                        combo
                    };
                }
            }
            if let Some(port) = candidates {
                items.retain(|item| match item.key.as_str() {
                    "selected_only" => port == "feature_term_table",
                    "project_keywords_only" => port == "keyword_table",
                    _ => true,
                });
            }
            if grouped {
                items.retain(|item| {
                    item.key != "institution_topic_basis"
                        && !textflow_core::workflow::institution_fit_control(&item.key)
                });
            }
            items
        };
        fields.extend(controls(&n.config));
        let end = fields.len();
        let baseline = controls(&def.initial_config(&self.ws.corpus));
        if grouped {
            fields.push(Item::note("当前按文档聚类汇总","请在上游文档聚类中调整组数和方法。如需统计各词簇的覆盖篇数或重新拟合主题，先断开文档聚类，再改接关键词聚类。"));
        }
        if let Some(port) = candidates {
            fields.push(Item::note(
                "候选词范围",
                match port {
                    "term_set_rows" => "匹配完整词项。沿用「提取词集合」的大小写设置，不拆分短语。",
                    "document_keyword_rows" => {
                        "只从各文档的关键词取词。沿用原表次序，达到上限时可能尚未读到后面的文档。"
                    }
                    "project_keyword_rows" => "只从项目级关键词取词，逐篇关键词不参与。",
                    "feature_term_table" => "从特征词取词，可限制为已入选的词。",
                    _ => "从混合关键词表取词。按项目范围取词时，只计项目关键词。",
                },
            ));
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
            } else if let Some(hint)=image_inputs.note(){
                hint.into()
            } else {
                def.description.clone()
            })
            .commit(
                if copy {
                    "添加对照节点"
                } else {
                    "应用修改"
                },
                move |s, v, w, cx| {
                    let node = s.graph.draft.node(&id).context("未找到节点")?;
                    if node.node_type=="table_input"&&v["artifact_id"]=="@choose_file"{
                        s.choose_table_file(id.clone(),v,w,cx);
                        return Ok(());
                    }
                    let label = field(&v, "_label").trim().to_owned();
                    let disabled = v["_enabled"] == false;
                    let def = s.ws.definition(&node.node_type).context("节点定义不可用")?;
                    let mut config = update_config(def, &node.config, &v)?;
                    if node.node_type=="compose_report"{
                        panels::save(&s.graph.draft,node,&v,&mut config)?;
                    }
                    if node.node_type=="table_input"&&!field(&config,"artifact_id").is_empty(){
                        config["table_text"]="".into();
                    }
                    if copy {
                        let (mut candidate, new_id) = s.graph.draft.branch_analysis(
                            &id,
                            s.graph.new_location(super::node_height(node)),
                            v["_exports"] == true,
                            &s.ws.port_compatibility,
                        )?;
                        let new = candidate.node_mut(&new_id).unwrap();
                        new.label = label;
                        new.config = config;
                        s.graph.start_edit();
                        s.graph.draft = candidate;
                        s.graph.space_rows();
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
                let id = edit::add(s, kind)?;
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
        let selected = self.graph.marked();
        if selected.len() > 1 {
            let names = selected
                .iter()
                .filter_map(|id| self.graph.draft.node(id))
                .map(|n| n.label.as_str())
                .collect::<Vec<_>>()
                .join("、");
            self.ask(
                Question::new(
                    "删除选中的多个节点？",
                    format!("将移除{names}及相应连线。可用 Ctrl+Z 整组撤销。"),
                    "删除",
                )
                .destructive(),
                Confirm::RemoveSet(selected),
                w,
                cx,
            );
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
        if choices.iter().any(LinkChoice::via_tokenizer) {
            fields.push(Item::note("词项输入需要切词","语料不能直接用来统计词项。选中标有“切词”的路径，将复用指定节点或添加一个切词节点，并一次连好。Ctrl+Z 可撤销。"));
        }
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
                .with_role(forms::FormRole::Connect {
                    source: n.node_id.clone(),
                })
                .detail("直连端口排在前面。连接后按 Ctrl+K 检查整个流程和其余输入。")
                .commit("连接", move |s, v, w, cx| {
                    let index = field(&v, "pair")
                        .parse::<usize>()
                        .context("请选择下游输入")?;
                    let choice = choices.get(index).context("请选择有效端口")?;
                    let (from, out, to, input) = choice.endpoints();
                    ensure!(s.graph.selected == from, "起点已更改，请重新选择连线");
                    if choice.via_tokenizer() {
                        s.commit_connection(&choice.edge, &choice.route)
                    } else {
                        s.connect_ports(from, out, to, input, w, cx);
                        Ok(())
                    }
                }),
            w,
            cx,
        )
    }
    /// The port gesture and menu commit share both route planning and the
    /// atomic graph edit. A gesture needs consent before inserting a step.
    pub(super) fn connect_ports(
        &mut self,
        from: &str,
        output: &str,
        to: &str,
        input: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let g = &self.graph.draft;
        let proposed = (|| -> anyhow::Result<_> {
            edit::editable(self)?;
            let a = g.node(from).context("未找到上游节点")?;
            let b = g.node(to).context("未找到下游节点")?;
            let out = a
                .outputs
                .iter()
                .find(|p| p.port_id == output)
                .context("未找到输出端口")?;
            let port = b
                .inputs
                .iter()
                .find(|p| p.port_id == input)
                .context("未找到输入端口")?;
            g.connection_route(&self.ws, a, out, b, port)
        })();
        let edge = Edge {
            from_node: from.into(),
            from_port: output.into(),
            to_node: to.into(),
            to_port: input.into(),
            ..Default::default()
        };
        match proposed {
            Ok(ConnectionRoute::Direct) => {
                if let Err(error) = self.commit_connection(&edge, &ConnectionRoute::Direct) {
                    self.notice.attention(format!("{error:#}"));
                }
            }
            Ok(plan) => {
                let label = connection_label(g, &edge);
                let action = bridge_label(g, &plan);
                self.show(
                    Form::new(
                        "需要先切词",
                        vec![
                            Item::note("连接端口", label),
                            Item::note("中间步骤", action),
                        ],
                    )
                    .detail("上游输出的是文本，下游需要词项。两段连线可用 Ctrl+Z 一次撤销。")
                    .commit("经切词连接", move |s, _, _, _| {
                        s.commit_connection(&edge, &plan)
                    }),
                    w,
                    cx,
                );
            }
            Err(error) => self.notice.attention(format!("{error:#}")),
        }
        cx.notify();
    }
    fn commit_connection(&mut self, edge: &Edge, plan: &ConnectionRoute) -> anyhow::Result<()> {
        edit::editable(self)?;
        let pos = if *plan == ConnectionRoute::InsertTokenizer {
            self.graph.insertion_position()
        } else {
            Position::default()
        };
        let candidate = self.graph.draft.connected(&self.ws, edge, plan, pos)?;
        self.graph.install_connection(candidate, &edge.to_node);
        if *plan != ConnectionRoute::Direct {
            self.notice
                .done("已补齐切词路径。按 Ctrl+K 检查，Ctrl+Z 撤销");
        } else {
            self.notice.clear();
        }
        Ok(())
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
        let mut choices = pr
            .workflow_definitions
            .iter()
            .map(|wf| (wf.workflow_id.clone(), wf.name.clone()))
            .collect::<Vec<_>>();
        if !choices.iter().any(|(id, _)| *id == g.workflow_id) {
            choices.push((g.workflow_id.clone(), format!("{} · 未保存", g.name)));
        }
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
                    .hint("开启后按内容校验文档、向量和中间表。仅改配色时可复用已有分析。关闭后完整复算。"),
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
            .with_role(forms::FormRole::WorkflowSettings)
            .commit("应用", |s, v, w, cx| {
                let id = field(&v, "active");
                if id != s.graph.draft.workflow_id {
                    ensure!(!s.graph.dirty, "切换前请先保存当前工作流。");
                    ensure!(v["clone"] != true, "请先切换到要复制的流程。");
                    let patch = json!({"id":s.pid(),"active_workflow_id":id});
                    s.graph.saving = true;
                    s.send(Op::SaveProject, patch, w, cx)
                } else if v["clone"] == true {
                    let mut copy = s.graph.draft.clone();
                    copy.mark_native()?;
                    copy.name = if v["title"] == copy.name {
                        format!("{} 副本", copy.name)
                    } else {
                        string(&v["title"])
                    };
                    let patch = s.graph.save_patch(s.pid(), Some(&copy));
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
            if r["workflow_id"] != self.graph.draft.workflow_id {
                return None;
            }
            let selected = self.graph.draft.node(&self.graph.selected)?;
            rows(&r["node_runs"])
                .iter()
                .position(|n| {
                    n["node_id"] == self.graph.selected && n["node_type"] == selected.node_type
                })
                .map(|j| (i, j))
        });
        if let Some((i, j)) = found {
            self.history.index = i;
            self.node_detail(j, w, cx)
        } else {
            self.draft_inspector(w, cx);
        }
    }
}

/// The picker and callers locating a particular candidate use the same order.
/// Identifiers, never display labels, determine which ports are connected.
pub(super) struct LinkChoice {
    edge: Edge,
    route: ConnectionRoute,
    pub(super) label: String,
}

impl LinkChoice {
    pub(super) fn endpoints(&self) -> (&str, &str, &str, &str) {
        (
            &self.edge.from_node,
            &self.edge.from_port,
            &self.edge.to_node,
            &self.edge.to_port,
        )
    }
    pub(super) fn via_tokenizer(&self) -> bool {
        self.route != ConnectionRoute::Direct
    }
}

pub(super) fn route(
    g: &Workflow,
    ws: &Workspace,
    source: &Node,
    out: &Port,
    target: &Node,
    input: &Port,
) -> Option<bool> {
    g.connection_route(ws, source, out, target, input)
        .ok()
        .map(|r| r != ConnectionRoute::Direct)
}

fn bridge_label(g: &Workflow, route: &ConnectionRoute) -> String {
    match route {
        ConnectionRoute::Direct => String::new(),
        ConnectionRoute::InsertTokenizer => "插入切词".into(),
        ConnectionRoute::ViaTokenizer(id) => {
            let title = g
                .nodes
                .iter()
                .enumerate()
                .find(|(_, n)| &n.node_id == id)
                .map_or_else(|| id.clone(), |(i, n)| format!("{:02} {}", i + 1, n.label));
            format!("复用切词「{title}」")
        }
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
        for out in &n.outputs {
            for input in &target.inputs {
                let Some(via) = route(g, ws, n, out, target, input) else {
                    continue;
                };
                let mut label = if duplicates.contains(target.label.as_str()) {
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
                let route = if via {
                    let Ok(plan) = g.connection_route(ws, n, out, target, input) else {
                        continue;
                    };
                    label = format!("{} · {label}", bridge_label(g, &plan));
                    plan
                } else {
                    ConnectionRoute::Direct
                };
                choices.push(LinkChoice {
                    edge: Edge {
                        from_node: n.node_id.clone(),
                        from_port: out.port_id.clone(),
                        to_node: target.node_id.clone(),
                        to_port: input.port_id.clone(),
                        ..Default::default()
                    },
                    route,
                    label,
                });
            }
        }
    }
    choices.sort_by_key(LinkChoice::via_tokenizer);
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
    fn bar_edit_retires_only_newly_inactive_bounds_and_runs_again() -> anyhow::Result<()> {
        use textflow_core::engine::{Action::*, Config, Session};
        let root = tempfile::tempdir()?;
        let mut session = Session::new(Config {
            resources: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources"),
            workspace: root.path().join("workspace"),
        });
        session.execute(LoadWorkspace, &json!({}), |_| {})?;
        let ws = session
            .execute(
                CreateProject,
                &json!({"name":"条柱图参数","empty":true}),
                |_| {},
            )?
            .workspace
            .unwrap();
        let project = ws.current_project.as_ref().unwrap();
        let mut graph = ws.workflow().unwrap().clone();
        let source = graph.add(ws.definition("table_input").unwrap(), Default::default());
        graph.node_mut(&source).unwrap().config["table_text"] =
            "term,tf,lo,hi\na,2,1,3\nb,5,3,6".into();
        let def = ws.definition("value_chart").unwrap();
        let id = graph.add(def, Default::default());
        graph.connect(
            &source,
            "source_rows",
            &id,
            "table_in",
            &ws.port_compatibility,
        )?;
        let original = update_config(
            def,
            &graph.node(&id).unwrap().config,
            &json!({"lower_field":"lo","upper_field":"hi"}),
        )?;
        graph.node_mut(&id).unwrap().config = original.clone();
        assert!(ws.inspect_workflow(&graph).is_ok());

        for data in [
            json!({"share":true}),
            json!({"combine":"sum"}),
            json!({"plot_mode":"stacked"}),
        ] {
            let next = update_config(def, &original, &data)?;
            assert_eq!(next["lower_field"], "");
            assert_eq!(next["upper_field"], "");
            graph.node_mut(&id).unwrap().config = next;
            let check = ws.inspect_workflow(&graph).unwrap();
            let bounds = check.bindings.nodes[&id]
                .parameters
                .iter()
                .filter(|p| matches!(p.key.as_str(), "lower_field" | "upper_field"))
                .collect::<Vec<_>>();
            assert_eq!(bounds.len(), 2);
            assert!(bounds.iter().all(|p| !p.active));
        }
        assert_eq!(original["lower_field"], "lo");
        assert_eq!(original["upper_field"], "hi");
        assert_eq!(
            update_config(def, &original, &json!({"view_title":"保留误差"}))?["lower_field"],
            "lo"
        );
        assert!(update_config(def, &original, &json!({"plot_mode":"unknown"})).is_err());
        let explicit = update_config(
            def,
            &original,
            &json!({"plot_mode":"stacked","lower_field":"lo","upper_field":"hi"}),
        )?;
        let old = update_config(def, &explicit, &json!({"view_title":"旧档冲突"}))?;
        assert_eq!(old["lower_field"], "lo");
        assert_eq!(old["upper_field"], "hi");
        let mut bad = graph.clone();
        bad.node_mut(&id).unwrap().config = old;
        assert!(ws.inspect_workflow(&bad).is_err());
        let mut sparse = original.clone();
        sparse.as_object_mut().unwrap().remove("upper_field");
        let invalid = update_config(def, &sparse, &json!({"plot_mode":"stacked"}))?;
        assert_eq!(invalid["lower_field"], "lo");
        assert!(invalid.get("upper_field").is_none());

        // Only the edited graph has no error-bar inputs. Keep the previous
        // columns out of the source to detect any stale reads at execution.
        graph.node_mut(&source).unwrap().config["table_text"] = "term,tf\na,2\nb,5".into();
        session.execute(SaveProject, &project.workflow_patch(&graph), |_| {})?;
        let saved = session
            .execute(
                RunWorkflow,
                &json!({"project_id":project.id,"execution_mode":"rust"}),
                |_| {},
            )?
            .workspace
            .unwrap();
        let result = saved.current_project.as_ref().unwrap();
        assert_eq!(result.latest().unwrap()["status"], "completed");
        assert_eq!(result.result_counts["value_plot"], 2);
        Ok(())
    }

    #[test]
    fn sparse_tokenizer_shows_legacy_and_persists_explicit_new_default() {
        let definition = CatalogEntry {
            kind: "tokenize".into(),
            params: vec![serde_json::from_value(json!({
                "param_id":"phrase_matching","label":"短语匹配","kind":"enum","default_value":"word",
                "options":[{"value":"word","label":"词界"},{"value":"legacy","label":"旧版"}]
            })).unwrap()],
            ..Default::default()
        };
        let initial = json!({"other":true});
        let field = super::schema_field(
            &definition.params[0],
            &initial["phrase_matching"],
            &definition,
        );
        assert_eq!(field.value, "legacy");
        assert_eq!(
            update_config(&definition, &initial, &json!({"phrase_matching":"legacy"})).unwrap(),
            initial
        );
        assert_eq!(
            update_config(&definition, &initial, &json!({"phrase_matching":"word"})).unwrap(),
            json!({"other":true,"phrase_matching":"word"})
        );
    }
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

    #[test]
    fn table_transform_editor_matches_plan_active_tiers_defaults_and_values() -> anyhow::Result<()>
    {
        use super::{CatalogEntry, fields};
        use crate::forms::{Form, Item};
        use anyhow::Context;
        use serde_json::{Value, json};
        use textflow_core::engine::{Action::*, Config, Session};
        use textflow_core::views::TableTransform as Step;
        use textflow_core::workflow::{ParameterState, Tier, parameter_state, parameter_tier};
        let root = tempfile::tempdir()?;
        let mut session = Session::new(Config {
            resources: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources"),
            workspace: root.path().join("workspace"),
        });
        session.execute(LoadWorkspace, &json!({}), |_| {})?;
        let ws = session
            .execute(
                CreateProject,
                &json!({"name":"表变换编辑器","empty":true}),
                |_| {},
            )?
            .workspace
            .unwrap();
        let mut states: Vec<(String, &'static str, Value)> = vec![
            (
                "fill_flag".into(),
                "fill_missing",
                json!({"field":"text","missing_mode":"flag","new_field":"missing","replacement":"0","data_type":"text"}),
            ),
            (
                "fill_fill".into(),
                "fill_missing",
                json!({"field":"text","missing_mode":"fill","replacement":"空白","data_type":"text","new_field":"missing"}),
            ),
            (
                "fill_mean".into(),
                "fill_missing",
                json!({"field":"tf","missing_mode":"mean","new_field":"missing","replacement":"0","data_type":"number"}),
            ),
            (
                "fill_drop".into(),
                "fill_missing",
                json!({"field":"text","missing_mode":"drop","new_field":"missing","replacement":"0","data_type":"number"}),
            ),
            (
                "filter_missing".into(),
                "filter_rows",
                json!({"field":"text","operator":"missing","values_text":""}),
            ),
            (
                "filter_present".into(),
                "filter_rows",
                json!({"field":"text","operator":"present","values_text":""}),
            ),
            (
                "filter_eq".into(),
                "filter_rows",
                json!({"field":"id","operator":"eq","values_text":"a"}),
            ),
            (
                "derive_length".into(),
                "derive_column",
                json!({"field":"text","calculation":"length","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            ),
            (
                "derive_ln".into(),
                "derive_column",
                json!({"field":"tf","calculation":"ln","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            ),
            (
                "derive_add_other".into(),
                "derive_column",
                json!({"field":"tf","calculation":"add","other_field":"lo","constant":"5","concat_separator":"-","new_field":"n","invalid":"error"}),
            ),
            (
                "derive_concat".into(),
                "derive_column",
                json!({"field":"text","calculation":"concat","other_field":"id","constant":"X","concat_separator":"-","new_field":"n","invalid":"error"}),
            ),
            (
                "aggregate_count".into(),
                "aggregate_rows",
                json!({"group_by":"id","value_field":"tf","aggregation":"count","new_field":"汇总值"}),
            ),
            (
                "aggregate_sum".into(),
                "aggregate_rows",
                json!({"group_by":"id","value_field":"tf","aggregation":"sum","new_field":"汇总值"}),
            ),
            (
                "pivot_count".into(),
                "pivot_rows",
                json!({"group_by":"id","pivot_field":"tf","value_field":"tf","aggregation":"count"}),
            ),
            (
                "pivot_sum".into(),
                "pivot_rows",
                json!({"group_by":"id","pivot_field":"tf","value_field":"tf","aggregation":"sum"}),
            ),
        ];
        for &step in Step::ALL {
            states.push((
                format!("default/{}", step.spec().kind),
                step.spec().kind,
                json!({}),
            ));
        }
        let check = |def: &CatalogEntry,
                     cfg: &Value,
                     binding: Option<&textflow_core::NodeBinding>,
                     name: &str|
         -> anyhow::Result<()> {
            let mut controls = vec![
                Item::line("_label", "节点名称", ""),
                Item::flag("_enabled", "执行此节点", true),
            ];
            let mut items = fields::items(def, cfg, None);
            let keys: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
            let params: Vec<&str> = def.params.iter().map(|p| p.param_id.as_str()).collect();
            assert_eq!(
                keys, params,
                "{name} editor controls differ from catalog params"
            );
            controls.append(&mut items);
            let end = controls.len();
            let mut form = Form::new("", controls).node(def.kind.as_str(), false, end, vec![]);
            let expert = form.test_control_visibility(Tier::Expert);
            let basic = form.test_control_visibility(Tier::Basic);
            assert_eq!(expert.len(), basic.len(), "{name} visibility shape");
            for ((key, active, visible), (basic_key, basic_active, basic_visible)) in
                expert.iter().zip(&basic)
            {
                assert_eq!(key, basic_key, "{name} key order");
                if key.starts_with('_') {
                    continue;
                }
                let raw = cfg
                    .get(key)
                    .or_else(|| def.parameter(key).map(|p| &p.default_value))
                    .with_context(|| format!("{name}/{key} missing declared value"))?;
                let expected = match raw {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => n.to_string(),
                    other => other.to_string(),
                };
                let item = form
                    .fields
                    .iter()
                    .find(|item| item.key == *key)
                    .with_context(|| format!("{name}/{key} missing editor control"))?;
                assert_eq!(item.value, expected, "{name}/{key} editor value");
                let get = |name: &str| {
                    cfg.get(name)
                        .or_else(|| def.parameter(name).map(|p| &p.default_value))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                };
                let state = parameter_state(&def.kind, key, get);
                assert_eq!(
                    *active,
                    state == ParameterState::Shown,
                    "{name}/{key} editor active disagrees with {state:?}"
                );
                assert_eq!(*visible, *active, "{name}/{key} expert visibility");
                let tier = parameter_tier(&def.kind, key);
                assert_eq!(*basic_active, *active, "{name}/{key} basic active");
                assert_eq!(
                    *basic_visible,
                    *active && tier == Tier::Basic,
                    "{name}/{key} basic visibility at {tier:?}"
                );
                if let Some(binding) = binding {
                    let planned = binding
                        .parameters
                        .iter()
                        .find(|p| p.key == *key)
                        .with_context(|| format!("{name}/{key} missing plan parameter"))?;
                    assert_eq!(
                        planned.active, *active,
                        "{name}/{key} plan active vs editor"
                    );
                    assert_eq!(planned.level, tier.label(), "{name}/{key} plan level");
                    assert_eq!(
                        planned.condition.is_empty(),
                        *active,
                        "{name}/{key} plan condition presence"
                    );
                    if !*active {
                        assert_eq!(planned.value, "不参与", "{name}/{key} plan value");
                        assert_eq!(planned.source, "未启用", "{name}/{key} plan source");
                    }
                }
            }
            Ok(())
        };
        for (name, kind, overrides) in states {
            let def = ws.definition(kind).expect("table definition");
            if name.starts_with("default/") {
                let mut dummy = textflow_core::workflow::Workflow::default();
                let id = dummy.add(def, Default::default());
                let cfg = dummy.node(&id).unwrap().config.clone();
                check(def, &cfg, None, &name)?;
                continue;
            }
            let mut graph = ws.workflow().unwrap().clone();
            let source = graph.add(ws.definition("table_input").unwrap(), Default::default());
            graph.node_mut(&source).unwrap().config["table_text"] =
                "id,tf,text,lo\na,2,alpha,1\nb,6,beta,3\nc,4,,4\nd,2,gamma,5".into();
            let id = graph.add(def, Default::default());
            if let Some(map) = overrides.as_object() {
                for (key, value) in map {
                    graph.node_mut(&id).unwrap().config[key] = value.clone();
                }
            }
            graph.connect(
                &source,
                "source_rows",
                &id,
                "table_in",
                &ws.port_compatibility,
            )?;
            let cfg = graph.node(&id).unwrap().config.clone();
            let inspected = ws.inspect_workflow(&graph).map_err(|error| {
                anyhow::anyhow!("{name}: {} at {:?}", error.message, error.node_id)
            })?;
            let binding = &inspected.bindings.nodes[&id];
            check(def, &cfg, Some(binding), &name)?;
        }
        Ok(())
    }
}
