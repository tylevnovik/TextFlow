//! Frozen, display-independent evidence from a compiled plan. Never recompile today's
//! graph to describe an older run, and never copy input text or arbitrary plugin options.
mod delta;
mod parameters;
use super::{Plan, outputs, plan::SINKS};
use crate::workflow::Node;
pub(super) use parameters::effective_config;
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
    #[serde(default)]
    pub engine: String,
    /// An explanation aid only. The execution cache uses its own complete
    /// input identity. Do not use this digest as proof that data is current.
    #[serde(default)]
    pub configuration: String,
    #[serde(default)]
    pub parameters: Vec<parameters::Setting>,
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
        // Each analysis round has its own options, even on a shared text path.
        let rounds = std::iter::once(&self.options)
            .chain(self.options.text_routes.iter().map(|r| &r.options))
            .flat_map(|o| std::iter::once(o).chain(o.analysis_passes.iter().map(|p| &p.options)))
            .collect::<Vec<_>>();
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
            b.configuration =
                textflow_compute::fingerprint(&(kind, effective_config(n))).unwrap_or_default();
            b.explain(n, opt);
            if kind == "table_input" {
                let id = crate::model::field(&n.config, "artifact_id");
                let title = if id.is_empty() {
                    "嵌入工作流的表格".into()
                } else if let Some(source) = self.project().source(id) {
                    if let Some(count) = source.rows {
                        b.settings.insert("接入时行数".into(), count.to_string());
                    }
                    if let Some(size) = source.stored {
                        b.settings.insert("压缩快照".into(), format!("{size} 字节"));
                    }
                    if let Some(hash) = &source.sha256 {
                        b.settings.insert("来源 SHA-256".into(), hash.clone());
                    }
                    format!("{} · {id}", source.kind)
                } else if crate::native::table_source::is_input(id) {
                    format!("项目数据源 · {id}")
                } else {
                    format!("历史产物 · {id}")
                };
                b.settings.insert("表格来源".into(), title);
            }
            if kind == "keyword_extraction" {
                b.notices.push("逐篇关键词按文档分别排名，项目关键词在整批语料中排名。全部关键词同时包含两种范围，不可直接相加。分范围端口未连接时保存预览，接入下游或单独运行该端口可保存完整表。".into());
            }
            if self.prerequisites.required.contains(&n.node_id) {
                b.notices
                    .push("此表先于文本分析生成。运行请求会保存实际使用的编号或词集合。".into());
            }
            if kind == "select_documents" {
                b.notices.push(
                    "按当前分支的原始顺序回选文档。请确认表格中的编号与当前项目指向同一批文档。"
                        .into(),
                );
            }
            if kind == "focus_terms"
                && let Some(focus) = &opt.focus
            {
                let note = match focus.from {
                    textflow_compute::Candidates::TermSet => {
                        if focus.term_set.as_ref().is_some_and(|t| t.case_sensitive) {
                            "完整词匹配，区分大小写，不拆分短语。"
                        } else {
                            "完整词匹配，转为小写后比较，不拆分短语。"
                        }
                    }
                    textflow_compute::Candidates::DocumentKeywords => {
                        "只取逐篇关键词，按原记录顺序去重。限制数量可能遗漏后续文档。"
                    }
                    textflow_compute::Candidates::ProjectKeywords => {
                        "只取项目关键词。逐篇记录不参与。"
                    }
                    _ => "按候选词及词组变体匹配分词结果。",
                };
                b.notices.push(note.into());
                if focus.on_empty == "pass_through" {
                    b.notices.push("候选集合为空时会沿用上游全部词项。".into());
                }
            }
            if kind == "select_partition"
                && let Some((group, _)) = self.producer_of(n, "assignment_in")
                && let Some((base, port)) = self.producer_of(group, "corpus_in")
            {
                b.notices.push(format!(
                    "按分配表中的文档编号回到「{}」的 {port} 端口，沿用当时的文档顺序。",
                    base.label
                ));
            }
            for (parent, edge) in self.wires(n) {
                let (outlet, inlet) = (edge.from_port.as_str(), edge.to_port.as_str());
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
                    let via = edge.reason().unwrap_or_default();
                    (parent, outlet, via.to_owned())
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
            if matches!(kind, "tokenize" | "normalize_text")
                && !b.inputs.iter().any(|i| i.port == "dictionary_set_in")
                && let Some(id) = self.dictionaries.for_node(&n.node_id).last()
                && let Some(source) = self.graph.node(id)
            {
                b.inputs.push(Input {
                    port: "dictionary_set_in".into(),
                    label: "词表来源".into(),
                    source: Some(id.clone()),
                    upstream: source.label.clone(),
                    outlet: "dictionary_set".into(),
                    key: self.result_key(source, "dictionary_set"),
                    via: "同一条文本处理路径使用同一套规则".into(),
                });
            }
            if kind == "result_gate"
                && !b.inputs.iter().any(|i| i.port == "payload_in")
                && let Some(mut same) = b
                    .inputs
                    .iter()
                    .find(|i| i.port == "metric_table_in")
                    .cloned()
            {
                same.port = "payload_in".into();
                same.label = "待放行表".into();
                same.via = "沿用指标表".into();
                b.notices.push("未另接待放行表，沿用指标表。".into());
                b.inputs.push(same);
            }
            if SINKS.contains(&kind) {
                if outputs::enabled(n) {
                    let keys = outputs::delivery_keys(self, n);
                    b.delivery = keys.into_iter().collect();
                    b.delivery.sort();
                } else {
                    b.notices.push("已关闭写出，不生成文件。".into());
                }
            }
            b.resolve(n, opt);
            if kind == "network_chart" && b.inputs.iter().any(|i| i.port == "vertices_in") {
                b.notices.push("顶点属性按编号对齐，先核对整份网络再限制显示范围。边的来源与顶点的组别、大小和坐标分别回查。".into());
            }
            b.outputs = n
                .outputs
                .iter()
                .filter(|p| n.port_enabled(&p.port_id))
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
                    } else if !o.checks_after_rewrite() {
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
                if o.institution_keyword_members {
                    value(
                        "分组依据",
                        "直接沿用上游关键词聚类的成员和编号，不重新拟合".into(),
                    );
                    self.notices.push(
                        "每篇文档对同一个词簇只计一次。它可以覆盖多个词簇，跨簇合计可大于文档数。"
                            .into(),
                    );
                } else if let Some(k) = o.institution_topic_k {
                    value("内部拟合主题数", k.to_string());
                    self.notices
                        .push("用候选词重新拟合主题。上游词簇编号不会作为机构主题编号。".into());
                } else {
                    value("分组依据", "已接入的文档聚类成员，不另行拟合".into());
                }
            }
            "main_path_analysis" => {
                value("实际算法", "无向最大生成森林 · Kruskal".into());
                self.notices.push(
                    "共现只表示词项一起出现。骨干表一行是一条无向边，顺序不代表引用或先后。".into(),
                );
            }
            "technology_indicators" => {
                if let Some(tech) = &o.technology {
                    let end = tech.indicator_current_year;
                    let first = end + 1 - o.tuning.recent_years;
                    value("近期年份", format!("{first}–{end}"));
                    value(
                        "基期年份",
                        format!("{}–{}", first - o.tuning.baseline_years, first - 1),
                    );
                    value("增长倍数", "（近期总次数 + 1）÷（基期总次数 + 1）".into());
                    if !tech.use_graph_metrics {
                        self.notices.push(
                            "未接网络指标，中心性留空，颠覆性得分中的网络贡献按 0 计算。".into(),
                        );
                    }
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
