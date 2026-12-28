//! Look up the live draft at inspection time. Only identifiers travel with a
//! hit target. Never copy project labels, document text or plugin metadata.
use super::*;
use workflow::{CatalogEntry, Param};

struct NodeInfo<'a> {
    ws: &'a Workspace,
    flow: &'a Workflow,
    node: &'a Node,
    number: usize,
    definition: Option<&'a CatalogEntry>,
}

impl<'a> NodeInfo<'a> {
    fn find(ws: &'a Workspace, flow: &'a Workflow, id: &str) -> Option<Self> {
        let index = flow.nodes.iter().position(|n| n.node_id == id)?;
        let node = &flow.nodes[index];
        let definition = ws
            .definition(&node.node_type)
            .filter(|def| !def.kind.starts_with("wasm_"));
        Some(Self {
            ws,
            flow,
            node,
            number: index + 1,
            definition,
        })
    }

    fn title(&self) -> String {
        let label = self.definition.map_or_else(
            || {
                if self.node.node_type.starts_with("wasm_") {
                    "插件节点"
                } else {
                    "未识别的节点"
                }
            },
            |def| def.title.as_str(),
        );
        format!("{:02} · {label}", self.number)
    }

    fn links(&self, output: bool) -> impl Iterator<Item = (&str, &str)> {
        self.flow.edges.iter().filter_map(move |edge| {
            if output && edge.from_node == self.node.node_id {
                Some((edge.from_port.as_str(), edge.to_node.as_str()))
            } else if !output && edge.to_node == self.node.node_id {
                Some((edge.to_port.as_str(), edge.from_node.as_str()))
            } else {
                None
            }
        })
    }

    fn overview(&self, phase: &str, live: bool, selected: bool, dirty: bool) -> (String, String) {
        let purpose = match self.definition {
            Some(def) => def.description.as_str(),
            None if self.node.node_type.starts_with("wasm_") => {
                "由本地插件处理上游表格。请到设置的「表格插件」核对插件和启用状态。"
            }
            None => "当前工作区缺少节点定义。请核对工作流版本和表格插件的启用状态。",
        };
        let state = match phase {
            "running" | "completed" | "success" | "failed" | "error" | "partial" | "skipped"
            | "warning" | "ready" | "cancelled" | "pending" => {
                let when = if live { "本次运行" } else { "上次运行" };
                format!("{when}{}。", results::status(phase))
            }
            _ => "暂无运行状态。".into(),
        };
        let incoming = self.links(false).count();
        let outgoing = self.links(true).count();
        let next = if self.node.bypassed() {
            "已旁路，依赖它的路径可能跳过。到「参数」勾选「执行此节点」可恢复。"
        } else if self.definition.is_none() {
            ""
        } else if !self.node.inputs.is_empty() && incoming == 0 {
            "尚未接入数据。选中上游节点，点「从选中节点连线」选择兼容的输入。"
        } else if matches!(phase, "failed" | "error") {
            "在运行历史里查看这个节点的日志，再检查输入和参数。"
        } else if live {
            "运行时可查看节点产物，结束后再调整参数。"
        } else if selected {
            "点「参数」调整设置，按 F 高亮上下游路径。"
        } else {
            "单击选中，双击查看参数。按 F 高亮选中节点的上下游路径。"
        };
        let change = if dirty {
            "草稿有未保存修改。"
        } else {
            ""
        };
        let body = format!(
            "{purpose}\n输入连线 {incoming} 条，输出连线 {outgoing} 条。{state}{change}\n{next}"
        );
        let mut title = self.title();
        if selected {
            title.push_str(" · 已选中");
        }
        (title, clip(body.trim_end(), 199))
    }

    fn ports(&self, output: bool) -> Option<(String, String)> {
        let ports = if output {
            &self.node.outputs
        } else {
            &self.node.inputs
        };
        if ports.is_empty() {
            return None;
        }
        let side = if output { "输出" } else { "输入" };
        let export = output
            && self
                .definition
                .is_some_and(|def| def.runtime["output_node"] == true);
        let mut lines = Vec::new();
        for (i, port) in ports.iter().take(5).enumerate() {
            let label = self
                .definition
                .and_then(|def| {
                    let known = if output { &def.outputs } else { &def.inputs };
                    known.iter().find(|p| p.port_id == port.port_id)
                })
                .map_or_else(|| format!("{side} {}", i + 1), |p| p.label.clone());
            let mut links = self.links(output).filter(|(id, _)| *id == port.port_id);
            let detail = if let Some((_, other)) = links.next() {
                let peer = Self::find(self.ws, self.flow, other)
                    .map_or_else(|| "缺失的节点".into(), |n| n.title());
                let direction = if output { "送往" } else { "来自" };
                let more = links.count();
                if more > 0 {
                    format!("{direction} {peer} 等，共 {} 条线", more + 1)
                } else {
                    format!("{direction} {peer}")
                }
            } else if export {
                "用于保存文件".into()
            } else if output {
                "尚未连接下游".into()
            } else {
                "尚未接入".into()
            };
            lines.push(format!("「{label}」{detail}。"));
        }
        if ports.len() > 5 {
            lines.push(format!("另有 {} 个{side}端口。", ports.len() - 5));
        }
        lines.push(
            if export {
                "右侧圆点表示导出产物，无需再连线。请先确认节点的导出开关和文件格式。"
            } else if output {
                "右侧圆点代表本节点的输出。选中该节点，点「从选中节点连线」可选下游。"
            } else {
                "左侧圆点接收上游数据。要补线，先选上游节点，再点「从选中节点连线」。"
            }
            .into(),
        );
        Some((
            format!("{} · {side}端口", self.title()),
            clip(&lines.join("\n"), 199),
        ))
    }

    fn parameters(&self) -> (String, String) {
        let title = format!("{} · 参数", self.title());
        let Some(def) = self.definition else {
            return (
                title,
                "请先到设置的「表格插件」核对插件及版本，再打开节点参数检查配置。".into(),
            );
        };
        let mut lines = Vec::new();
        let first = match def.kind.as_str() {
            "tokenize" => "preserve_domain_phrases",
            "frequency_statistics" => "frequency_min_df",
            _ => "",
        };
        let rest = def.params.iter().filter(|p| p.param_id != first);
        for param in def.parameter(first).into_iter().chain(rest) {
            let hint = parameter_hint(def, param);
            if hint.is_empty() {
                continue;
            }
            let setting = setting_label(param, &self.node.config[&param.param_id]);
            lines.push(format!("「{}」{setting}{}", param.label, clip(&hint, 53)));
            if lines.len() == 2 {
                break;
            }
        }
        if lines.is_empty() {
            let fields = def
                .params
                .iter()
                .take(3)
                .map(|p| p.label.as_str())
                .collect::<Vec<_>>();
            if !fields.is_empty() {
                lines.push(format!("可在这里调整「{}」。", fields.join("」「")));
            }
        }
        lines.push("修改只应用到草稿。按 Ctrl+S 保存工作流，重新运行后再比较结果。".into());
        (title, clip(&lines.join("\n"), 199))
    }
}

// Limit the readout to catalog choices, switches and a few analysis counts.
// In particular, never stringify an arbitrary config value, even for a number.
fn setting_label(param: &Param, value: &Value) -> String {
    let label = match param.kind.as_str() {
        "boolean" => value.as_bool().map(|b| {
            if b {
                "已开启".into()
            } else {
                "已关闭".into()
            }
        }),
        "enum" => param
            .options
            .iter()
            .find(|choice| choice["value"] == *value)
            .and_then(|choice| choice["label"].as_str())
            .map(|name| format!("当前为{name}")),
        "number"
            if matches!(
                param.param_id.as_str(),
                "cooccurrence_window"
                    | "min_cooccurrence"
                    | "top_n"
                    | "frequency_min_tf"
                    | "frequency_min_df"
                    | "top_k_per_doc"
                    | "institution_keyword_min_count"
            ) =>
        {
            value
                .as_u64()
                .filter(|n| *n <= 1_000_000)
                .map(|n| format!("当前为 {n}"))
        }
        _ => None,
    };
    label.map_or_else(String::new, |label| format!("{label}。"))
}

fn parameter_hint(def: &CatalogEntry, param: &Param) -> String {
    let hint = match param.param_id.as_str() {
        "cooccurrence_window" => "扩大窗口会让距离更远的词也有机会组成词对。",
        "min_cooccurrence" => "提高门槛可去掉很少同时出现的词对。",
        "frequency_min_df" => "同一篇内出现多次只算一篇。提高门槛可筛出更多文档共同提到的词。",
        "keyword_method" => "算法决定候选词的评分方式。切换后再运行，比较每篇排在前面的词。",
        "apply_standard_terms" => "按词表中的标准词统一写法，合并后再统计。",
        "apply_synonym_map" => "把命中的同义词换成指定写法，汇总到同一词项。",
        "preserve_domain_phrases" => "搭配已启用的领域短语表，让命中的多字词尽量保持完整。",
        "use_phrase_lexicon" => "让流程使用领域短语表。还要在切词节点开启「保留领域短语」。",
        _ => return commands::schema_field(param, &Value::Null, def).hint,
    };
    hint.into()
}

impl Studio {
    fn orb_node(&self, id: &str) -> Option<NodeInfo<'_>> {
        NodeInfo::find(&self.ws, &self.graph.draft, id)
    }

    pub(crate) fn orb_node_explanation(&self, id: &str) -> Option<(String, String)> {
        let info = self.orb_node(id)?;
        Some(info.overview(
            self.node_status(id),
            matches!(self.busy, Some(Op::RunWorkflow | Op::RunExperimentMatrix)),
            self.graph.selected == id,
            self.graph.dirty,
        ))
    }

    pub(crate) fn orb_ports_explanation(&self, id: &str, output: bool) -> Option<(String, String)> {
        self.orb_node(id)?.ports(output)
    }

    pub(crate) fn orb_params_explanation(&self, id: &str) -> Option<(String, String)> {
        Some(self.orb_node(id)?.parameters())
    }
}

#[cfg(test)]
mod tests {
    use super::{NodeInfo, Position, Value, Workflow, Workspace, json};

    fn workspace() -> Workspace {
        let mut catalog: Value =
            serde_json::from_str(include_str!("../../../../resources/native-catalog.json"))
                .unwrap();
        Workspace {
            node_definitions: serde_json::from_value(catalog["node_definitions"].take()).unwrap(),
            port_compatibility: serde_json::from_value(catalog["port_compatibility"].take())
                .unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn every_catalog_node_and_visible_port_has_bounded_explanations() {
        let ws = workspace();
        assert_eq!(ws.node_definitions.len(), 49);
        for def in &ws.node_definitions {
            let mut flow = Workflow::default();
            let id = flow.add(def, Position::default());
            let info = NodeInfo::find(&ws, &flow, &id).unwrap();
            let overview = info.overview("completed", false, true, true);
            assert!(overview.1.contains("上次运行已完成") && overview.1.contains("未保存"));
            let input = info.ports(false);
            let output = info.ports(true);
            assert_eq!(input.is_some(), !def.inputs.is_empty());
            assert_eq!(output.is_some(), !def.outputs.is_empty());
            for (title, body) in [Some(overview), Some(info.parameters()), input, output]
                .into_iter()
                .flatten()
            {
                assert!(title.contains(&def.title));
                assert!((1..=200).contains(&body.chars().count()), "{}", def.title);
            }
        }
    }

    #[test]
    fn ports_resolve_live_connections_by_port_and_node_id() {
        let ws = workspace();
        let mut flow = Workflow::default();
        let source = flow.add(
            ws.definition("dictionary_input").unwrap(),
            Position::default(),
        );
        let target = flow.add(
            ws.definition("apply_dictionary_rules").unwrap(),
            Position::default(),
        );
        flow.connect(
            &source,
            "dictionary_set",
            &target,
            "dictionary_set_in",
            &ws.port_compatibility,
        )
        .unwrap();
        let input = NodeInfo::find(&ws, &flow, &target)
            .unwrap()
            .ports(false)
            .unwrap()
            .1;
        assert!(input.contains("「Token 输入」尚未接入"));
        assert!(input.contains("「词表输入」来自 01 · 词表输入"));
        let output = NodeInfo::find(&ws, &flow, &source)
            .unwrap()
            .ports(true)
            .unwrap()
            .1;
        assert!(output.contains("送往 02 · 套用词表"));
        flow.remove(&target);
        assert!(NodeInfo::find(&ws, &flow, &target).is_none());
        let info = NodeInfo::find(&ws, &flow, &source).unwrap();
        assert!(info.ports(true).unwrap().1.contains("尚未连接下游"));
    }

    #[test]
    fn readout_uses_catalog_labels_and_redacts_arbitrary_draft_text() {
        let mut ws = workspace();
        let mut flow = Workflow::default();
        let id = flow.add(
            ws.definition("cooccurrence_analysis").unwrap(),
            Position::default(),
        );
        let node = flow.node_mut(&id).unwrap();
        node.label = "PRIVATE".into();
        node.config = json!({"cooccurrence_window":7, "min_cooccurrence":"PRIVATE"});
        node.inputs[0].label = "PRIVATE".into();
        node.ui_state["bypassed"] = true.into();
        let info = NodeInfo::find(&ws, &flow, &id).unwrap();
        let overview = info.overview("PRIVATE", false, true, false);
        assert!(overview.1.contains("已旁路"));
        let params = info.parameters();
        assert!(params.1.contains("共现窗口」当前为 7"));
        for (title, body) in [overview, params, info.ports(false).unwrap()] {
            assert!(!title.contains("PRIVATE") && !body.contains("PRIVATE"));
        }
        let mut plugin = ws.definition("cooccurrence_analysis").unwrap().clone();
        plugin.kind = "wasm_PRIVATE".into();
        plugin.title = "PRIVATE".into();
        plugin.description = "PRIVATE".into();
        flow.node_mut(&id).unwrap().node_type = plugin.kind.clone();
        ws.node_definitions.push(plugin);
        let info = NodeInfo::find(&ws, &flow, &id).unwrap();
        for (title, body) in [
            info.overview("running", true, false, false),
            info.parameters(),
            info.ports(false).unwrap(),
        ] {
            assert!(!title.contains("PRIVATE") && !body.contains("PRIVATE"));
        }
    }
}
