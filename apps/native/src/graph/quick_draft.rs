use super::*;
use anyhow::{Result, ensure};

fn workflow_options(meta: &Value) -> Value {
    let mut options = meta["options"].clone();
    // The compute report omits the default TF-IDF for digest compatibility.
    // A user can still explicitly pin the algorithm in the workflow.
    if options["keywords"] == true
        && options.get("keyword_method").is_none()
        && meta["form_values"]["keyword_method"] == "tfidf"
    {
        options["keyword_method"] = "tfidf".into();
    }
    options
}

fn value_label(p: &workflow::Param, value: &Value) -> String {
    if let Some(named) = p.options.iter().find(|o| o["value"] == *value) {
        return field(named, "label").to_owned();
    }
    match value {
        Value::Bool(true) => "开".into(),
        Value::Bool(false) => "关".into(),
        Value::Null => "未设置".into(),
        _ if value == "all" => "不限".into(),
        _ => clip(&string(value), 48),
    }
}

/// Read from the actual nodes so the check stays accurate after editing,
/// saving, reopening, or changing the local defaults.
pub(super) fn parameter_changes(g: &Workflow, ws: &Workspace) -> String {
    let mut lines = Vec::new();
    for node in g.nodes.iter().filter(|n| !n.bypassed()) {
        let Some(def) = ws.definition(&node.node_type) else {
            continue;
        };
        let defaults = def.initial_config(&ws.corpus);
        for p in &def.params {
            let key = p.param_id.as_str();
            if key == "mode" && node.node_type == "corpus_input" {
                continue;
            }
            let Some(actual) = node.config.get(key) else {
                continue;
            };
            if key == "table_text"
                && let Some(text) = actual.as_str().filter(|s| !s.is_empty())
            {
                lines.push(format!(
                    "{} · {}    已粘贴 {} 字节，内容随流程保存",
                    node.label,
                    p.label,
                    text.len()
                ));
                continue;
            }
            let default = &defaults[key];
            if default != actual {
                lines.push(format!(
                    "{} · {}    {} → {}",
                    node.label,
                    p.label,
                    value_label(p, default),
                    value_label(p, actual)
                ));
            }
        }
    }
    lines.join("\n")
}

impl Graph {
    fn reserved_draft_id(&self, id: &str) -> bool {
        self.draft.workflow_id == id
            || self.prior_drafts.contains_key(id)
            || self.prior_drafts.values().any(|wf| wf.workflow_id == id)
    }
    fn install_quick(&mut self, mut draft: Workflow) -> Result<()> {
        ensure!(
            !self.reserved_draft_id(&draft.workflow_id),
            "草稿编号已经使用，请重新生成"
        );
        let positions = arrange::place(&draft)?;
        for (n, p) in draft.nodes.iter_mut().zip(positions) {
            n.position = p;
        }
        if self.dirty {
            self.prior_drafts
                .insert(draft.workflow_id.clone(), self.draft.clone());
        }
        self.start_edit();
        self.draft = draft;
        self.selected = self
            .draft
            .nodes
            .first()
            .map(|n| n.node_id.clone())
            .unwrap_or_default();
        self.refresh_projection();
        self.tree_hidden = false;
        self.pending_camera = true;
        self.traced_from = None;
        self.tree.set_offset(point(px(0.), px(0.)));
        self.incremental = self.draft.native_profile();
        Ok(())
    }
    pub(super) fn save_patch(&self, project_id: &str, copy: Option<&Workflow>) -> Value {
        // Other commands may refresh the workspace while the canvas stays dirty.
        // Only the graph loaded into this editor is the base of its changes.
        let edit = if let Some(draft) = copy {
            model::WorkflowEdit::Copy { draft }
        } else if self.saved.workflow_id == self.draft.workflow_id {
            model::WorkflowEdit::Update {
                base: &self.saved,
                draft: &self.draft,
            }
        } else {
            model::WorkflowEdit::Create { draft: &self.draft }
        };
        let mut copies = Vec::new();
        let mut id = &self.draft.workflow_id;
        while let Some(prior) = self.prior_drafts.get(id) {
            copies.push(prior);
            id = &prior.workflow_id;
        }
        edit.patch(project_id, &copies)
    }
}

impl Studio {
    pub(crate) fn quick_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice.attention("请先等待当前任务完成");
            cx.notify();
            return;
        }
        let Some(meta) = self.analysis.quick.as_ref() else {
            self.notice
                .attention("请先在语料库运行快速统计，再从结果页转为流程草稿");
            cx.notify();
            return;
        };
        let ids = rows(&meta["doc_ids"])
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let dictionary = meta["include_dictionary"] == true;
        let options = workflow_options(meta);
        if ids.len() >= 4096 {
            let stamp = meta["input_sha256"].clone();
            self.notice.done("正在核对统计范围和流程参数…");
            self.inspect_draft(
                move |ws, _, _| ws.quick_workflow(ids, dictionary, &options),
                move |s, candidate, w, cx| {
                    if s.analysis
                        .quick
                        .as_ref()
                        .is_some_and(|m| m["input_sha256"] == stamp)
                    {
                        s.quick_draft_confirmation(candidate, w, cx);
                    }
                },
                w,
                cx,
            );
            return;
        }
        let candidate = self.ws.quick_workflow(ids, dictionary, &options);
        self.quick_draft_confirmation(candidate, w, cx);
    }
    fn quick_draft_confirmation(
        &mut self,
        candidate: Result<Workflow>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(meta) = self.analysis.quick.as_ref() else {
            return;
        };
        let dictionary = meta["include_dictionary"] == true;
        let options = &meta["options"];
        let mut next = match candidate {
            Ok(next) => next,
            Err(error) => {
                self.notice.attention(format!("无法生成草稿：{error:#}"));
                cx.notify();
                return;
            }
        };
        // Repeated conversion before saving must never reuse an unsaved ID.
        if self.graph.reserved_draft_id(&next.workflow_id) {
            let i = (1..)
                .find(|i| {
                    let id = format!("wf-quick-{i}");
                    !self.graph.reserved_draft_id(&id)
                        && self.project().is_none_or(|pr| {
                            pr.workflow_definitions.iter().all(|g| g.workflow_id != id)
                        })
                })
                .unwrap();
            next.workflow_id = format!("wf-quick-{i}");
            next.name = format!("快速统计 {i} · {} 篇", meta["document_count"]);
        }
        let sample = rows(&meta["doc_ids"])
            .iter()
            .take(3)
            .map(|v| clip(&string(v), 28))
            .collect::<Vec<_>>()
            .join("、");
        let rule = if !dictionary {
            "不使用项目词表。"
        } else if options["apply_regex_rules"] == true {
            "运行时读取项目启用的词表和正则替换。"
        } else {
            "运行时读取项目启用的词表，关闭正则替换。"
        };
        let pair_unit = match field(&options["tuning"], "cooccurrence_unit") {
            "document" => "按文档共现".to_owned(),
            "sentence" => "按句子共现".to_owned(),
            _ => format!("共现窗口 {} 个词", options["cooccurrence_window"]),
        };
        let mut fields = vec![
            Item::line("name", "新流程名称", next.name.clone()).required(),
            Item::note(
                "固定本次实际统计的文档",
                format!(
                    "{} / {} 篇 · 示例 {}\n保留文档编号及顺序，运行时读取最新内容。新增文档不自动加入。{}",
                    meta["document_count"],
                    count(self.ws.corpus.len()),
                    sample,
                    if meta["form_values"]["preview_three"] == true {
                        "本次只试切了前三篇，如需全部文档请先点「继续调整」。"
                    } else {
                        ""
                    }
                ),
            ),
            Item::note(
                "处理规则",
                format!(
                    "{rule}\n最小词长 {}，最低词频 {}，{pair_unit}，最低共现次数 {}。",
                    options["min_token_length"],
                    options["min_term_frequency"],
                    options["min_cooccurrence"]
                ),
            ),
            Item::note(
                "带入的分析",
                next.nodes
                    .iter()
                    .filter(|n| {
                        self.ws
                            .definition(&n.node_type)
                            .is_some_and(|d| d.category == "analysis")
                    })
                    .map(|n| match n.node_type.as_str() {
                        "keyword_extraction" => format!(
                            "{}（{}）",
                            n.label,
                            meta["keyword_label"].as_str().unwrap_or("TF-IDF")
                        ),
                        "similarity_analysis" => format!(
                            "{}（{}）",
                            n.label,
                            meta["similarity_label"].as_str().unwrap_or("余弦")
                        ),
                        "document_clustering" | "keyword_clustering" => format!(
                            "{}（球面 K 均值，目标 {} 组）",
                            n.label, options["cluster_k"]
                        ),
                        _ => n.label.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("、"),
            ),
        ];
        let differences = parameter_changes(&next, &self.ws);
        if !differences.is_empty() {
            fields.push(Item::note("与新节点默认参数的差异", differences));
        }
        let mut omitted =
            "预览结果、耗时、图表状态和搜索文字不会带入。流程不自动导出文件。".to_owned();
        if let Some(top) = next
            .nodes
            .iter()
            .find(|n| n.node_type == "frequency_statistics")
            .and_then(|n| n.config["top_n"].as_u64())
        {
            omitted.push_str(&format!("词频表初始显示前 {top} 项，完整结果保留。"));
        }
        if options["institution_keyword_members"] == true {
            omitted.push_str("机构主题沿用词簇，同一篇可以计入多个词簇。");
        } else if options["institution_topics"] == true && options["institution_topic_k"].is_null()
        {
            omitted.push_str("机构主题沿用文档聚类。");
        }
        if options["keyword_clusters"] == true && options["feature_terms"] != true {
            omitted.push_str("为连接特征词聚类，流程会额外显示全部特征词表。");
        }
        fields.push(Item::note("预览与正式流程", omitted));
        if self.graph.dirty {
            fields.push(Item::note("保留未保存的修改",format!("保存或运行新流程时，当前「{}」的未保存内容会另存为独立流程，原流程保持不变。现在可取消，转入后可按 Ctrl+Z 回到原草稿。",self.graph.draft.name)));
        }
        let ws = self.ws.clone();
        self.show(Form::new("转为流程草稿",fields)
            .detail("创建独立草稿。原工作流和历史记录保留。离开结果页会结束临时预览，保存或运行后写入项目。")
            .commit("创建独立草稿",move |s,v,w,cx| {
                ensure!(std::sync::Arc::ptr_eq(&s.ws,&ws),"项目已更新，请重新统计");
                edit::editable(s)?;
                let mut draft = next.clone();
                draft.name = field(&v,"name").trim().to_owned();
                ensure!(!draft.name.is_empty(),"请填写新流程名称");
                s.graph.install_quick(draft)?;
                s.go(Page::Workflow,w,cx);
                s.notice.done("已创建独立草稿。按 Ctrl+K 检查范围和参数，Ctrl+Z 撤销");
                Ok(())
            }),w,cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::commands::link_choices;
    use super::{
        Graph, Position, Result, Value, Workflow, Workspace, json, parameter_changes,
        workflow_options,
    };
    use textflow_core::workflow::{ConnectionRoute, Edge};

    fn workspace() -> Result<Workspace> {
        let mut data: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))?;
        Ok(Workspace {
            node_definitions: serde_json::from_value(data["node_definitions"].take())?,
            port_compatibility: serde_json::from_value(data["port_compatibility"].take())?,
            current_project: Some(serde_json::from_value(json!({
                "id":"p","name":"sample","description":"","updated_at":"","source_files":[],"settings":{},
                "workflow_definitions":[{"name":"旧流程","workflow_id":"wf-quick-1","nodes":[],"edges":[],"plugin_metadata":true}],
                "active_workflow_id":"wf-quick-1","import_template":{},
                "dictionary_set":{"collections":{}},"run_history":[],"results":{},"result_counts":{},
                "corpus_resources":[],"corpus_views":[],"ingestion_specs":[],"review_tasks":[],
                "experiment_specs":[],"artifact_records":[]
            }))?),
            ..Default::default()
        })
    }

    #[test]
    fn draft_keeps_an_explicit_default_and_preserves_automatic_selection() -> Result<()> {
        let ws = workspace()?;
        for chosen in ["engine", "tfidf", "yake", "auto"] {
            let mut meta =
                json!({"options":{"keywords":true},"form_values":{"keyword_method":chosen}});
            if !matches!(chosen, "engine" | "tfidf") {
                meta["options"]["keyword_method"] = chosen.into();
            }
            let draft = ws.quick_workflow(vec!["a".into()], false, &workflow_options(&meta))?;
            let node = draft
                .nodes
                .iter()
                .find(|n| n.node_type == "keyword_extraction")
                .unwrap();
            assert_eq!(node.config["keyword_method"], chosen);
        }
        Ok(())
    }

    #[test]
    fn quick_edit_can_create_an_input_and_undo_in_one_step() -> Result<()> {
        let ws = workspace()?;
        let mut graph = Graph::default();
        graph.load(ws.workflow(), true);
        let original = graph.draft.clone();
        assert!(
            graph
                .select_documents(&ws, Some(vec!["a".into(), "a".into()]), true)
                .is_err()
        );
        assert!(graph.undo.is_empty() && !graph.dirty);
        graph.select_documents(&ws, Some(vec!["b".into(), "a".into()]), true)?;
        assert_eq!(graph.draft.nodes.len(), 1);
        let input = graph.draft.node(&graph.selected).unwrap();
        assert_eq!(input.config["selected_doc_ids"], json!(["b", "a"]));
        assert_eq!(input.config["preserve_selection_order"], true);
        assert!(input.position.x.is_finite() && input.position.y.is_finite());
        graph.history(false);
        assert_eq!(graph.draft, original);
        assert!(!graph.dirty);
        graph.history(true);
        graph.select_documents(&ws, None, false)?;
        assert_eq!(graph.draft.nodes.len(), 1);
        assert_eq!(graph.draft.nodes[0].config["mode"], "all_documents");
        Ok(())
    }

    #[test]
    fn a_workspace_refresh_cannot_rebase_an_unsaved_canvas() -> Result<()> {
        let mut ws = workspace()?;
        let mut graph = Graph::default();
        graph.load(ws.workflow(), true);
        graph.start_edit();
        graph.draft.name = "本地草稿".into();
        let project = ws.current_project.as_mut().unwrap();
        let original = project.workflow_patch(&graph.draft);
        project.workflow_definitions[0].name = "另一窗口".into();
        assert_ne!(original, project.workflow_patch(&graph.draft));
        assert_eq!(graph.save_patch(&project.id, None), original);
        project.workflow_definitions.clear();
        assert_eq!(graph.save_patch(&project.id, None), original);
        Ok(())
    }

    #[test]
    fn quick_graph_never_replaces_a_saved_or_unsaved_sibling() -> Result<()> {
        let ws = workspace()?;
        let project = ws.current_project.as_ref().unwrap();
        let original = project.workflow().unwrap();
        let mut graph = Graph::default();
        graph.load(Some(original), true);
        graph.select_documents(&ws, Some(vec!["a".into()]), false)?;
        let prior = graph.draft.clone();
        let draft = ws.quick_workflow(
            vec!["b".into(), "a".into()],
            false,
            &json!({"min_term_frequency":2,"apply_regex_rules":false}),
        )?;
        assert_ne!(draft.workflow_id, original.workflow_id);
        assert!(parameter_changes(&draft, &ws).contains("1 → 2"));
        graph.install_quick(draft)?;
        let data = graph.save_patch(&project.id, None);
        assert!(data.get("workflow_definitions").is_none());
        assert_eq!(data["workflow_edit"]["create"]["draft"], json!(graph.draft));
        assert_eq!(data["prior_drafts"], json!([prior]));
        let converted = graph.draft.clone();
        graph.history(false);
        assert_eq!(graph.draft, prior);
        let undone = graph.save_patch(&project.id, None);
        assert_eq!(undone, project.workflow_patch(&prior));
        assert_eq!(undone["workflow_edit"]["update"]["base"], json!(original));
        graph.history(true);
        assert_eq!(graph.draft, converted);
        let mut repeated = converted.clone();
        repeated.workflow_id = "wf-quick-3".into();
        graph.install_quick(repeated)?;
        assert!(graph.reserved_draft_id(&converted.workflow_id));
        assert!(graph.install_quick(converted.clone()).is_err());
        let copies = graph.save_patch(&project.id, None);
        assert_eq!(copies["prior_drafts"], json!([converted, prior]));
        let copy = graph.save_patch(&project.id, Some(&graph.draft));
        assert_eq!(copy["prior_drafts"], copies["prior_drafts"]);
        assert_eq!(copy["workflow_edit"]["copy"]["draft"], json!(graph.draft));
        Ok(())
    }

    #[test]
    fn route_summary_stays_available_for_either_conditional_source() -> Result<()> {
        let ws = workspace()?;
        let mut flow = Workflow::default();
        let router = flow.add(
            ws.definition("conditional_router").unwrap(),
            Position::default(),
        );
        flow.add(ws.definition("tokenize").unwrap(), Position::default());
        flow.add(ws.definition("save_csv").unwrap(), Position::default());
        for (mode, table) in [("corpus_metadata", false), ("table_field", true)] {
            flow.node_mut(&router).unwrap().config["source_kind"] = mode.into();
            let choices = link_choices(&flow, &ws, flow.node(&router).unwrap());
            let offers = |port: &str| choices.iter().any(|c| c.endpoints().1 == port);
            assert!(offers("route_summary"));
            assert_eq!(offers("matched_table"), table);
            assert_eq!(offers("matched_corpus"), !table);
        }
        Ok(())
    }

    #[test]
    fn quick_link_menu_orders_direct_ports_first_and_bridges_atomically() -> Result<()> {
        let ws = workspace()?;
        let mut graph = Graph::default();
        graph.load(ws.workflow(), true);
        graph.select_documents(&ws, None, false)?;
        let from = graph.selected.clone();
        let freq = graph.draft.add(
            ws.definition("frequency_statistics").unwrap(),
            Position::default(),
        );
        let choices = link_choices(&graph.draft, &ws, graph.draft.node(&from).unwrap());
        assert_eq!(choices.len(), 1);
        assert!(choices[0].via_tokenizer() && choices[0].label.contains("插入切词"));
        let original = graph.draft.clone();
        let edge = Edge {
            from_node: from.clone(),
            from_port: "corpus".into(),
            to_node: freq.clone(),
            to_port: "token_corpus_in".into(),
            ..Default::default()
        };
        let next = graph.draft.connected(
            &ws,
            &edge,
            &ConnectionRoute::InsertTokenizer,
            graph.insertion_position(),
        )?;
        graph.install_connection(next, &freq);
        textflow_core::inspect_workflow(&graph.draft).unwrap();
        graph.history(false);
        assert_eq!(graph.draft, original);
        let tokenizer = graph
            .draft
            .add(ws.definition("tokenize").unwrap(), Position::default());
        let choices = link_choices(&graph.draft, &ws, graph.draft.node(&from).unwrap());
        assert_eq!(choices.len(), 2);
        assert!(!choices[0].via_tokenizer());
        assert_eq!(choices[0].endpoints().2, tokenizer);
        assert!(choices[1].via_tokenizer() && choices[1].label.contains("复用切词"));
        let next = graph.draft.connected(
            &ws,
            &edge,
            &ConnectionRoute::ViaTokenizer(tokenizer),
            graph.insertion_position(),
        )?;
        graph.install_connection(next, &freq);
        assert_eq!(graph.draft.nodes.len(), 3);
        textflow_core::inspect_workflow(&graph.draft).unwrap();
        Ok(())
    }
}
