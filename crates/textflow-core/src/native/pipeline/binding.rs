//! Frozen, display-independent evidence from a compiled plan. Never recompile today's
//! graph to describe an older run, and never copy input text or arbitrary plugin options.
use super::{Plan, outputs, plan::SINKS};
use crate::workflow::Node;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use textflow_compute::Options;

#[derive(Debug, Default, Serialize)]
pub struct BindingReport {
    pub nodes: BTreeMap<String, NodeBinding>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct NodeBinding {
    pub route: usize,
    pub pass: usize,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Output>,
    pub settings: BTreeMap<String, String>,
    pub notices: Vec<String>,
    pub delivery: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Input {
    pub port: String,
    pub label: String,
    pub source: Option<String>,
    pub upstream: String,
    pub outlet: String,
    pub key: String,
    pub via: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Output {
    pub port: String,
    pub label: String,
    pub kind: String,
    pub key: String,
    pub consumers: Vec<String>,
}
impl Plan {
    pub(super) fn bindings(&self) -> BindingReport {
        let mut report = BindingReport::default();
        let owners = self.owners();
        // Each analysis round has its own options, even on a shared text path.
        let rounds = std::iter::once(&self.options)
            .chain(self.options.text_routes.iter().map(|r| &r.options))
            .flat_map(|o| std::iter::once(o).chain(o.analysis_passes.iter().map(|p| &p.options)))
            .collect::<Vec<_>>();
        let mut steps = self.options.table_steps.iter();
        for n in self.ordered() {
            let route = self.stream_of(n);
            let pass = self.pass(n);
            let mut b = NodeBinding {
                route,
                pass,
                ..Default::default()
            };
            let kind = n.node_type.as_str();
            let opt = if textflow_compute::analysis_outputs(kind).is_empty() {
                route
                    .checked_sub(2)
                    .and_then(|i| self.options.text_routes.get(i))
                    .map_or(&self.options, |r| &r.options)
            } else {
                rounds[pass - 1]
            };
            b.explain(n, opt);
            for (parent, outlet, inlet) in self.inputs(n) {
                let label = n
                    .inputs
                    .iter()
                    .find(|p| p.port_id == inlet)
                    .map_or(inlet, |p| &p.label);
                let (source, port, via) = if parent.bypassed() {
                    let Some((s, p)) = self.producer_of(n, inlet) else {
                        b.notices
                            .push(format!("{label} 的上游已停用，没有传入数据。"));
                        continue;
                    };
                    (s, p, format!("跳过「{}」", parent.label))
                } else {
                    (parent, outlet, String::new())
                };
                b.inputs.push(Input {
                    port: inlet.into(),
                    label: label.into(),
                    source: Some(source.node_id.clone()),
                    upstream: source.label.clone(),
                    outlet: port.into(),
                    key: self.result_key(source, port),
                    via,
                });
            }
            // Use the same ordering predicate as compile_branches / compile_routes.
            if super::plan::is_table_step(n)
                && let Some(step) = steps.next()
            {
                let ports: &[(&str, &str)] = match kind {
                    "join_results" => &[("left_table_in", "左表"), ("right_table_in", "右表")],
                    "result_gate" => &[("metric_table_in", "指标表"), ("payload_in", "待放行表")],
                    _ => &[],
                };
                for &(port, label) in ports {
                    if step.inputs.contains_key(port) {
                        continue;
                    }
                    if let Some(key) = step.input_key(port) {
                        let source = owners
                            .get(key)
                            .map(|&i| &self.graph.nodes[i])
                            .filter(|v| v.node_id != n.node_id);
                        let via = if port == "payload_in" {
                            "沿用指标表"
                        } else {
                            "按表名读取，未画线"
                        };
                        let name =
                            source.map_or("未找到声明此表的节点", |s| s.label.as_str());
                        b.notices
                            .push(format!("{label}{via}，取自「{name}」的 {key}。"));
                        b.inputs.push(Input {
                            port: port.into(),
                            label: label.into(),
                            source: source.map(|v| v.node_id.clone()),
                            upstream: name.into(),
                            outlet: source
                                .and_then(|s| {
                                    s.outputs
                                        .iter()
                                        .find(|o| self.result_key(s, &o.port_id) == key)
                                })
                                .map_or_else(String::new, |p| p.port_id.clone()),
                            key: key.into(),
                            via: via.into(),
                        });
                    }
                }
            }
            if SINKS.contains(&kind) {
                if outputs::enabled(n) {
                    let keys = outputs::delivery_keys(self, n);
                    if keys.contains("topic_summary_table")
                        && !self.output_keys(n).contains("topic_summary_table")
                    {
                        b.notices
                            .push("文档聚类将附带主题摘要。添加主题建模后，需要另接摘要。".into());
                    }
                    b.delivery = keys.into_iter().collect();
                    b.delivery.sort();
                } else {
                    b.notices.push("已关闭写出，不生成文件。".into());
                }
            }
            b.outputs = n
                .outputs
                .iter()
                .map(|p| Output {
                    port: p.port_id.clone(),
                    label: p.label.clone(),
                    kind: p.port_type.clone(),
                    key: self.result_key(n, &p.port_id),
                    consumers: vec![],
                })
                .collect();
            report.nodes.insert(n.node_id.clone(), b);
        }
        for n in self.ordered() {
            for i in &report.nodes[&n.node_id].inputs.clone() {
                if let Some(parent) = i.source.as_ref().and_then(|s| report.nodes.get_mut(s))
                    && let Some(p) = parent.outputs.iter_mut().find(|p| p.port == i.outlet)
                {
                    p.consumers
                        .push(format!("{} · {} → {}", n.label, n.node_id, i.label));
                }
            }
        }
        report
    }
}

impl NodeBinding {
    fn explain(&mut self, n: &Node, o: &Options) {
        let mut value = |label: &str, v: String| {
            self.settings.insert(label.into(), v);
        };
        let on = |b| if b { "开启" } else { "关闭" };
        let mut toggle = |key: &str, name: &str, v: bool| {
            if n.config[key] == true && !v {
                self.notices.push(format!(
                    "本节点开启了「{name}」，词表输入已关闭此项，本次不生效。"
                ));
            }
            value(name, on(v).into());
        };
        match n.node_type.as_str() {
            "table_input" => {
                value(
                    "表格来源",
                    n.config["artifact_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map_or_else(|| "嵌入工作流的表格".into(), |id| format!("历史产物 {id}")),
                );
            }
            "map_terms" => {
                for (k, label) in [
                    ("term_field", "词项列"),
                    ("weight_field", "权重列"),
                    ("minimum", "最低权重"),
                    ("combine", "重复词处理"),
                ] {
                    value(label, crate::model::string(&n.config[k]));
                }
            }
            "word_cloud" | "ranking_chart" => {
                value("展示上限", n.config["view_limit"].to_string());
                value("图名", crate::model::string(&n.config["view_title"]));
            }
            "apply_dictionary_rules" => {
                for (key, name, v) in [
                    ("apply_standard_terms", "标准词", o.apply_standard_terms),
                    ("apply_synonym_map", "同义词", o.apply_synonym_map),
                    ("apply_near_synonym_map", "近义词", o.apply_near_synonym_map),
                    ("apply_stopwords", "停用词", o.apply_stopwords),
                    ("apply_exclusion_terms", "排除词", o.apply_exclusion_terms),
                ] {
                    toggle(key, name, v);
                }
                value(
                    "改写后检查停用词",
                    if !o.apply_stopwords {
                        "已关闭"
                    } else if n.config["conflict_resolution"] == "first_match" {
                        "匹配改写时跳过"
                    } else {
                        "继续检查"
                    }
                    .into(),
                );
            }
            "tokenize" => {
                toggle("use_custom_lexicon", "自定义词典", o.use_custom_lexicon);
                toggle("use_phrase_lexicon", "短语词表", o.use_phrase_lexicon);
                value("分词器", format!("{:?}", o.tokenizer_backend));
            }
            "normalize_text" => toggle("apply_regex_rules", "正则规则", o.apply_regex_rules),
            "filter_terms" => {
                value("最小词长", o.min_token_length.to_string());
                value("最低词频", o.min_term_frequency.to_string());
                value("最少覆盖篇数", o.min_document_frequency.to_string());
            }
            "keyword_extraction" => {
                value("提取方法", format!("{:?}", o.keyword_method));
                if n.config["keyword_method"] == "engine" {
                    self.notices
                        .push("自动提取在当前引擎中使用 TF-IDF。".into());
                }
            }
            "institution_topic_analysis" => {
                if let Some(k) = o.institution_topic_k {
                    value("内部拟合主题数", k.to_string());
                    self.notices
                        .push("用候选词重新拟合主题。上游词簇编号不会作为机构主题编号。".into());
                } else {
                    value("分组依据", "已接入的文档聚类成员，不另行拟合".into());
                }
            }
            "document_clustering" => {
                value("请求分组数", o.cluster_k.to_string());
            }
            "frequency_statistics" => {
                value("展示上限", format!("{}（不截断统计表）", n.config["top_n"]));
            }
            _ => (),
        }
    }
}
