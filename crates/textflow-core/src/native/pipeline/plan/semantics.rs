use super::*;
use crate::{
    semantic::{self, semantic::Projection},
    semantic_nodes::INPUTS,
};
use serde::de::DeserializeOwned;

fn setting<T: DeserializeOwned>(node: &Node, key: &str, default: T) -> Result<T> {
    let Some(value) = node.config.get(key) else {
        return Ok(default);
    };
    serde_json::from_value(value.clone())
        .with_context(|| format!("请检查「{}」的参数 {key}", node.label))
        .context(super::super::check::At(node.node_id.clone()))
}

impl Plan {
    /// Lower only the live instances in this pass. Repeated embedding nodes
    /// may have different models, segment lengths, backends or source streams.
    pub(super) fn compile_semantic(&self) -> Result<Option<Box<semantic::Plan>>> {
        let mut plan = semantic::Plan::default();
        let mut first = None;
        for &(kind, _) in semantic::NODES {
            let Some(node) = self.node(kind) else {
                continue;
            };
            first.get_or_insert(node);
            let outputs = textflow_compute::analysis_outputs(kind);
            let (input, input_type, _) = crate::semantic_nodes::input(kind);
            if !matches!(node.inputs.as_slice(),[p] if p.port_id==input && p.port_type==input_type)
                || node.outputs.len() != outputs.len()
                || !outputs.iter().all(|&key| {
                    node.outputs.iter().any(|p| {
                        p.port_id == key && p.port_type == crate::semantic_nodes::output_type(key)
                    })
                })
            {
                return Err(super::super::check::failure(
                    node,
                    format!(
                        "「{}」的端口与原生语义节点定义不符，请从节点库重新添加。",
                        node.label
                    ),
                ));
            }
            if INPUTS.contains(&kind) {
                let (parent, port) = self.producer(kind, input).context("缺少上游文本处理节点")?;
                let expected = if parent.node_type == "filter_terms" {
                    ("filtered_token_corpus", "FilteredTokenCorpus")
                } else {
                    ("token_corpus", "TokenCorpus")
                };
                if port != expected.0
                    || !parent
                        .outputs
                        .iter()
                        .any(|p| p.port_id == port && p.port_type == expected.1)
                {
                    return Err(super::super::check::failure(
                        node,
                        format!("请为「{}」连接分词或过滤后的词项端口。", node.label),
                    ));
                }
            } else {
                let (port, upstream) = if kind == "semantic_rerank" {
                    ("search_in", "semantic_search")
                } else {
                    ("embedding_in", "semantic_embedding")
                };
                self.require(kind, port, &[upstream])?;
                if !self
                    .producer(kind, port)
                    .is_some_and(|(_, source)| source == upstream)
                {
                    return Err(super::super::check::failure(
                        node,
                        format!("「{}」的上游端口不匹配，请重新连线", node.label),
                    ));
                }
            }
            let opts = &mut plan.analysis;
            match kind {
                "semantic_embedding" => {
                    let default = semantic::Embedding::default();
                    plan.embedding = Some(semantic::Embedding {
                        model: setting(node, "model", default.model)?,
                        source: setting(node, "source", default.source)?,
                        unit: setting(node, "unit", default.unit)?,
                        window_chars: setting(node, "window_chars", default.window_chars)?,
                        export_vectors: setting(node, "export_vectors", default.export_vectors)?,
                    });
                    opts.index = setting(node, "index", opts.index)?;
                    opts.top_k = setting(node, "top_k", opts.top_k)?;
                    plan.batch_size = setting(node, "batch_size", plan.batch_size)?;
                    plan.backend = setting(node, "backend", plan.backend)?;
                }
                "semantic_neighbors" => {
                    opts.neighbors = true;
                    opts.min_similarity = setting(node, "min_similarity", opts.min_similarity)?;
                }
                "semantic_duplicates" => {
                    opts.duplicates = true;
                    opts.duplicate_threshold =
                        setting(node, "duplicate_threshold", opts.duplicate_threshold)?;
                }
                "semantic_search" => {
                    opts.search = true;
                    plan.query = setting(node, "query", String::new())?.trim().to_owned();
                    opts.hybrid = setting(node, "hybrid", true)?;
                    if plan.query.is_empty() || plan.query.chars().count() > 384 {
                        return Err(super::super::check::failure(
                            node,
                            "请输入 1 至 384 字的语义检索内容".into(),
                        ));
                    }
                }
                "semantic_rerank" => plan.rerank = true,
                "semantic_clusters" => {
                    opts.clusters = true;
                    opts.cluster_k = setting(node, "cluster_k", opts.cluster_k)?;
                }
                "semantic_projection" => {
                    opts.projection = setting(node, "projection", Projection::Umap)?;
                    ensure!(
                        opts.projection != Projection::None,
                        "请选择 UMAP 或 PCA 降维"
                    );
                }
                "semantic_topics" => {
                    opts.topics = true;
                    opts.min_topic_size = setting(node, "min_topic_size", opts.min_topic_size)?;
                }
                "semantic_keywords" => {
                    opts.keywords = true;
                    opts.keyword_k = setting(node, "keyword_k", opts.keyword_k)?;
                    opts.candidate_limit = setting(node, "candidate_limit", opts.candidate_limit)?;
                }
                "semantic_research" => {
                    let mut r = semantic::Research::default();
                    r.kind_field = setting(node, "kind_field", r.kind_field)?;
                    r.discipline_field = setting(node, "discipline_field", r.discipline_field)?;
                    let o = &mut r.options;
                    o.min_similarity = setting(node, "min_similarity", o.min_similarity)?;
                    o.top_k = setting(node, "top_k", o.top_k)?;
                    o.prior_limit = setting(node, "prior_limit", o.prior_limit)?;
                    o.cluster_k = setting(node, "cluster_k", o.cluster_k)?;
                    plan.research = Some(r);
                }
                "semantic_sentiment" => plan.sentiment = true,
                "semantic_ner" => plan.ner = true,
                "semantic_zero_shot" => {
                    plan.labels =
                        crate::model::split_terms(&setting(node, "labels", String::new())?);
                    if plan.labels.len() < 2 {
                        return Err(super::super::check::failure(
                            node,
                            "请至少输入两个不重复的分类标签，用逗号分隔".into(),
                        ));
                    }
                }
                "semantic_stance" => {
                    plan.stance = setting(node, "claim", String::new())?.trim().to_owned();
                    if plan.stance.is_empty() {
                        return Err(super::super::check::failure(
                            node,
                            "请输入要判断的目标观点".into(),
                        ));
                    }
                }
                _ => anyhow::bail!("此版本无法编译节点 {}", node.label),
            }
        }
        let Some(node) = first else { return Ok(None) };
        plan.bind()
            .context(super::super::check::At(node.node_id.clone()))?;
        Ok(Some(Box::new(plan)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{CatalogEntry, Edge};
    fn graph() -> Workflow {
        let mut g = super::super::tests::graph();
        let p = &mut g.node_mut("filter_terms").unwrap().outputs[0];
        p.port_id = "filtered_token_corpus".into();
        p.port_type = "FilteredTokenCorpus".into();
        for e in g.edges.iter_mut().filter(|e| e.from_node == "filter_terms") {
            e.from_port = "filtered_token_corpus".into();
        }
        let mut ids = HashMap::new();
        for item in crate::semantic_nodes::definitions() {
            let d: CatalogEntry = serde_json::from_value(item).unwrap();
            let id = g.add(&d, Default::default());
            ids.insert(d.kind.clone(), id.clone());
            let input = &d.inputs[0].port_id;
            let (src, out) = match input.as_str() {
                "embedding_in" => (&ids["semantic_embedding"], "semantic_embedding"),
                "search_in" => (&ids["semantic_search"], "semantic_search"),
                _ => (
                    &g.node("filter_terms").unwrap().node_id,
                    "filtered_token_corpus",
                ),
            };
            g.edges.push(Edge {
                edge_id: format!("edge-{id}"),
                from_node: src.to_owned(),
                to_node: id.clone(),
                from_port: out.into(),
                to_port: input.clone(),
                ..Edge::default()
            });
            let config = &mut g.node_mut(&id).unwrap().config;
            match d.kind.as_str() {
                "semantic_search" => config["query"] = json!("绿色交通"),
                "semantic_stance" => config["claim"] = json!("城市需要公共交通"),
                "semantic_embedding" => config["backend"] = json!("directml"),
                _ => {}
            }
        }
        g
    }
    #[test]
    fn share_one_embedding_and_pin_every_required_model() -> Result<()> {
        let g = graph();
        let p = Plan::compile(g.clone())?;
        let s = p.options.semantic.as_ref().unwrap();
        assert!(semantic::NODES.iter().all(|&(id, _)| s.enabled(id)));
        assert_eq!(s.model_versions.len(), 6);
        assert_eq!(s.required().len(), 6);
        assert_eq!(s.backend, semantic::Backend::Directml);
        assert_eq!(s.analysis.projection, Projection::Umap);
        assert!(s.analysis.hybrid);
        assert_eq!(s.labels.len(), 4);
        assert!(p.options.analysis_passes.is_empty());
        let mut bad = g.clone();
        bad.edges.retain(|e| e.to_port != "search_in");
        let err = format!("{:#}", Plan::compile(bad).unwrap_err());
        assert!(err.contains("检索候选"), "{err}");
        let mut bad = g;
        bad.nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_search")
            .unwrap()
            .config["query"] = json!(" ");
        assert!(Plan::compile(bad).is_err());
        Ok(())
    }
    #[test]
    fn imported_graph_cannot_relabel_tables_or_consume_audit_instead_of_tokens() {
        let original = graph();
        for output in [None, Some("semantic_search")] {
            let mut bad = original.clone();
            let n = bad
                .nodes
                .iter_mut()
                .find(|n| n.node_type == "semantic_projection")
                .unwrap();
            if let Some(id) = output {
                n.outputs[0].port_id = id.to_owned()
            } else {
                n.outputs.clear();
            }
            assert!(format!("{:#}", Plan::compile(bad).unwrap_err()).contains("端口"));
        }
        let mut bad = original;
        bad.node_mut("filter_terms")
            .unwrap()
            .outputs
            .push(crate::workflow::Port {
                port_id: "audit_table".into(),
                port_type: "AuditTable".into(),
                ..Default::default()
            });
        bad.edges
            .iter_mut()
            .find(|edge| edge.to_node.contains("semantic_embedding"))
            .unwrap()
            .from_port = "audit_table".into();
        assert!(format!("{:#}", Plan::compile(bad).unwrap_err()).contains("词项端口"));
    }
    #[test]
    fn repeats_bind_to_their_actual_model_and_one_shared_token_stream() -> Result<()> {
        let mut g = graph();
        for k in ["semantic_embedding", "semantic_search"] {
            let mut node = g.nodes.iter().find(|n| n.node_type == k).unwrap().clone();
            let mut edge = g
                .edges
                .iter()
                .find(|e| e.to_node == node.node_id)
                .unwrap()
                .clone();
            node.node_id.push_str("-repeat");
            edge.edge_id.push_str("-repeat");
            edge.to_node.clone_from(&node.node_id);
            if k == "semantic_search" {
                edge.from_node.push_str("-repeat");
                node.config["query"] = json!("第二个检索问题");
            } else {
                node.config["model"] = json!("multilingual-e5-small");
            }
            g.nodes.push(node);
            g.edges.push(edge);
        }
        let p = Plan::compile(g)?;
        let mut all = vec![p.options.semantic.as_ref().unwrap()];
        all.extend(
            p.options
                .analysis_passes
                .iter()
                .filter_map(|p| p.options.semantic.as_ref()),
        );
        assert_eq!(all.len(), 2);
        let two = all.iter().find(|s| s.query == "第二个检索问题").unwrap();
        assert_eq!(
            two.embedding.as_ref().unwrap().model,
            "multilingual-e5-small"
        );
        assert!(!two.rerank);
        Ok(())
    }
}
