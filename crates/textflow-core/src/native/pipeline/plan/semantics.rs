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

fn classifier(node: &Node) -> Result<semantic::Classification> {
    Ok(semantic::Classification {
        source: setting(
            node,
            "input_source",
            semantic::ClassificationSource::Original,
        )?,
        unit: setting(node, "classification_unit", semantic::Unit::Document)?,
        min_margin: setting(node, "min_margin", 0.)?,
    })
}

/// A single analysis pass owns a single worker configuration. Standalone
/// classifiers in older projects did not specify an engine and followed the
/// embedding node if it was in the same pass.
pub(super) fn requested_backend(node: &Node) -> Result<Option<semantic::Backend>> {
    if !INPUTS.contains(&node.node_type.as_str()) {
        return Ok(None);
    }
    if node.node_type != "semantic_embedding"
        && node.config.get("backend").is_none_or(|x| x == "inherit")
    {
        return Ok(None);
    }
    setting(node, "backend", semantic::Backend::default()).map(Some)
}

impl Plan {
    /// Lower only the live instances in this pass. Repeated embedding nodes
    /// may have different models, segment lengths, backends or source streams.
    pub(super) fn compile_semantic(&self) -> Result<Option<Box<semantic::Plan>>> {
        let mut plan = semantic::Plan::default();
        let mut first = None;
        let mut backend = None;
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
                if let Some(b) = requested_backend(node)? {
                    ensure!(
                        backend.is_none_or(|other| other == b),
                        "同一组语义分析不能混用多个推理引擎"
                    );
                    plan.backend = b;
                    backend = Some(b);
                }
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
                }
                "semantic_neighbors" => {
                    opts.neighbors = true;
                    opts.min_similarity = setting(node, "min_similarity", opts.min_similarity)?;
                    opts.neighbor_limit = setting(node, "neighbor_limit", opts.neighbor_limit)?;
                }
                "semantic_duplicates" => {
                    opts.duplicates = true;
                    opts.duplicate_threshold =
                        setting(node, "duplicate_threshold", opts.duplicate_threshold)?;
                    opts.duplicate_limit = setting(node, "duplicate_limit", opts.duplicate_limit)?;
                }
                "semantic_search" => {
                    opts.search = true;
                    plan.query = setting(node, "query", String::new())?.trim().to_owned();
                    opts.hybrid = setting(node, "hybrid", true)?;
                    if opts.hybrid {
                        opts.bm25_k1 = setting(node, "bm25_k1", opts.bm25_k1)?;
                        opts.bm25_b = setting(node, "bm25_b", opts.bm25_b)?;
                        opts.rrf_constant = setting(node, "rrf_constant", opts.rrf_constant)?;
                        opts.semantic_weight =
                            setting(node, "semantic_weight", opts.semantic_weight)?;
                        opts.lexical_weight = setting(node, "lexical_weight", opts.lexical_weight)?;
                    }
                    opts.search_limit = setting(node, "search_limit", opts.search_limit)?;
                    opts.search_min_similarity =
                        setting(node, "search_min_similarity", opts.search_min_similarity)?;
                    if plan.query.is_empty() || plan.query.chars().count() > 384 {
                        return Err(super::super::check::failure(
                            node,
                            "请输入 1 至 384 字的语义检索内容".into(),
                        ));
                    }
                }
                "semantic_rerank" => {
                    plan.rerank = true;
                    plan.rerank_limit = setting(node, "rerank_limit", 0)?;
                }
                "semantic_clusters" => {
                    opts.clusters = true;
                    opts.cluster_k = setting(node, "cluster_k", opts.cluster_k)?;
                    opts.cluster_iterations =
                        setting(node, "cluster_iterations", opts.cluster_iterations)?;
                }
                "semantic_projection" => {
                    opts.projection = setting(node, "projection", Projection::Umap)?;
                    opts.projection_iterations =
                        setting(node, "projection_iterations", opts.projection_iterations)?;
                    ensure!(
                        opts.projection != Projection::None,
                        "请选择 UMAP 或 PCA 降维"
                    );
                }
                "semantic_topics" => {
                    opts.topics = true;
                    opts.min_topic_size = setting(node, "min_topic_size", opts.min_topic_size)?;
                    opts.topic_terms = setting(node, "topic_terms", opts.topic_terms)?;
                }
                "semantic_keywords" => {
                    opts.keywords = true;
                    opts.keyword_method = setting(node, "keyword_method", opts.keyword_method)?;
                    opts.keyword_k = setting(node, "keyword_k", opts.keyword_k)?;
                    opts.candidate_limit = setting(node, "candidate_limit", opts.candidate_limit)?;
                    opts.mmr = setting(node, "mmr", opts.mmr)?;
                    opts.mmr_lambda = setting(node, "mmr_lambda", opts.mmr_lambda)?;
                }
                "semantic_research" => {
                    let mut r = semantic::Research::default();
                    r.kind_field = setting(node, "kind_field", r.kind_field)?;
                    r.discipline_field = setting(node, "discipline_field", r.discipline_field)?;
                    r.group_field = setting(node, "research_group_field", String::new())?;
                    let o = &mut r.options;
                    o.kind_aliases = semantic::semantic::research::Options::parse_aliases(
                        &setting(node, "kind_aliases", String::new())?,
                    )?;
                    o.min_similarity = setting(node, "min_similarity", o.min_similarity)?;
                    o.top_k = setting(node, "top_k", o.top_k)?;
                    o.prior_limit = setting(node, "prior_limit", o.prior_limit)?;
                    if r.group_field.is_empty() {
                        o.cluster_k = setting(node, "cluster_k", o.cluster_k)?;
                    }
                    plan.research = Some(r);
                }
                "semantic_sentiment" => {
                    plan.sentiment = true;
                    plan.sentiment_options = classifier(node)?;
                    plan.sentiment_min_confidence = setting(node, "min_confidence", 0.)?;
                }
                "semantic_ner" => {
                    plan.ner = true;
                    plan.ner_min_confidence = setting(node, "min_confidence", 0.)?;
                    plan.entity_types = setting(node, "entity_types", vec![])?;
                }
                "semantic_zero_shot" => {
                    plan.zero_shot_options = classifier(node)?;
                    plan.zero_shot_min_confidence = setting(node, "min_confidence", 0.)?;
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
                    plan.stance_options = classifier(node)?;
                    plan.stance_min_confidence = setting(node, "min_confidence", 0.)?;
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
            // Check limits as they are read to point to the offending node,
            // before the worker and model versions are bound as one group.
            plan.validate_output_filters()
                .context(super::super::check::At(node.node_id.clone()))?;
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
                "semantic_embedding" => config["backend"] = json!("ort"),
                _ => {}
            }
        }
        g
    }
    #[test]
    fn research_preflight_uses_the_actual_kind_field_and_exact_aliases() {
        let mut g = graph();
        let docs = [
            json!({"doc_id":"1","source":"NTRS","extra_metadata":{"research_kind":"patent"}}),
            json!({"doc_id":"2","source":"paper about patents","extra_metadata":{"research_kind":"Conference Paper"}}),
        ];
        let preview = |g: &Workflow| {
            crate::inspect_workflow(g)
                .unwrap()
                .preview_input(&docs)
                .research_coverage
                .join("")
        };
        let node = g
            .nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_research")
            .unwrap();
        node.config["kind_field"] = "source".into();
        assert!(preview(&g).contains("未识别 2 篇"));
        g.nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_research")
            .unwrap()
            .config["kind_field"] = "research_kind".into();
        assert!(preview(&g).contains("论文 1 篇、专利 1 篇、未识别 0 篇"));
    }
    #[test]
    fn local_limits_bind_to_their_own_node_and_defaults_keep_the_input_digest() -> Result<()> {
        let digest = |graph: Workflow| -> Result<String> {
            let request = textflow_compute::Query {
                options: Plan::compile(graph)?.options,
                ..Default::default()
            };
            let snapshot = textflow_compute::Snapshot::capture(request, std::io::sink())?;
            Ok(snapshot.input_sha256().to_owned())
        };
        let full = graph();
        let mut old = full.clone();
        let mut tuned = full.clone();
        for (kind, key, value) in [
            ("semantic_neighbors", "neighbor_limit", json!(8)),
            ("semantic_duplicates", "duplicate_limit", json!(3)),
            ("semantic_search", "search_limit", json!(6)),
            ("semantic_search", "search_min_similarity", json!(0.75)),
            ("semantic_search", "bm25_k1", json!(1.9)),
            ("semantic_search", "bm25_b", json!(0.55)),
            ("semantic_search", "rrf_constant", json!(3)),
            ("semantic_search", "semantic_weight", json!(0.5)),
            ("semantic_search", "lexical_weight", json!(2.5)),
            ("semantic_rerank", "rerank_limit", json!(2)),
            ("semantic_clusters", "cluster_iterations", json!(12)),
            ("semantic_projection", "projection_iterations", json!(37)),
            ("semantic_topics", "topic_terms", json!(9)),
            ("semantic_ner", "entity_types", json!(["PER", "LOC"])),
            ("semantic_ner", "min_confidence", json!(0.4)),
            ("semantic_sentiment", "min_confidence", json!(0.6)),
            ("semantic_stance", "min_confidence", json!(0.7)),
            ("semantic_zero_shot", "min_confidence", json!(0.8)),
            ("semantic_sentiment", "input_source", json!("title")),
            ("semantic_stance", "input_source", json!("body")),
            ("semantic_stance", "classification_unit", json!("sentence")),
            ("semantic_stance", "min_margin", json!(0.002)),
            (
                "semantic_zero_shot",
                "classification_unit",
                json!("paragraph"),
            ),
        ] {
            let node = old.nodes.iter_mut().find(|n| n.node_type == kind).unwrap();
            assert!(node.config.as_object_mut().unwrap().remove(key).is_some());
            tuned.node_mut(&node.node_id).unwrap().config[key] = value;
        }
        let expected = digest(full)?;
        assert_eq!(expected, digest(old)?);
        assert_ne!(expected, digest(tuned.clone())?);
        let p = Plan::compile(tuned)?.options.semantic.unwrap();
        let a = &p.analysis;
        assert_eq!((a.neighbor_k(), a.duplicate_k(), a.search_k()), (8, 3, 6));
        assert_eq!(a.search_min_similarity, 0.75);
        assert_eq!((a.bm25_k1, a.bm25_b, a.rrf_constant), (1.9, 0.55, 3));
        assert_eq!((a.semantic_weight, a.lexical_weight), (0.5, 2.5));
        assert_eq!(p.rerank_limit, 2);
        assert_eq!(
            (
                a.cluster_iterations,
                a.projection_iterations,
                a.terms_per_topic()
            ),
            (12, 37, 9)
        );
        assert_eq!(p.entity_types, ["PER", "LOC"]);
        assert_eq!(p.ner_min_confidence, 0.4);
        assert_eq!(p.sentiment_min_confidence, 0.6);
        assert_eq!(p.stance_min_confidence, 0.7);
        assert_eq!(p.zero_shot_min_confidence, 0.8);
        assert_eq!(
            p.sentiment_options.source,
            semantic::ClassificationSource::Title
        );
        assert_eq!(
            p.stance_options.source,
            semantic::ClassificationSource::Body
        );
        assert_eq!(p.stance_options.unit, semantic::Unit::Sentence);
        assert_eq!(p.stance_options.min_margin, 0.002);
        assert_eq!(p.zero_shot_options.unit, semantic::Unit::Paragraph);
        Ok(())
    }

    #[test]
    fn invalid_semantic_filters_reject_graphs_instead_of_silently_defaulting() {
        let original = graph();
        for (kind, key, bad) in [
            ("semantic_search", "search_min_similarity", json!(-1.1)),
            ("semantic_search", "bm25_k1", json!(101)),
            ("semantic_search", "bm25_b", json!(1.01)),
            ("semantic_search", "rrf_constant", json!(1.25)),
            ("semantic_search", "semantic_weight", json!(-1)),
            ("semantic_search", "lexical_weight", json!(120)),
            ("semantic_neighbors", "neighbor_limit", json!(-1)),
            ("semantic_duplicates", "duplicate_limit", json!(1.25)),
            ("semantic_rerank", "rerank_limit", json!(257)),
            ("semantic_topics", "topic_terms", json!(65)),
            ("semantic_clusters", "cluster_iterations", json!(0)),
            ("semantic_projection", "projection_iterations", json!(1001)),
            ("semantic_sentiment", "min_confidence", json!(1.01)),
            ("semantic_sentiment", "min_margin", json!(-0.1)),
            ("semantic_stance", "input_source", json!("terms")),
            (
                "semantic_zero_shot",
                "classification_unit",
                json!("unknown"),
            ),
            ("semantic_ner", "entity_types", json!(["PER", "PER"])),
            ("semantic_ner", "entity_types", json!("PER")),
            ("semantic_ner", "entity_types", json!(["PERSON"])),
        ] {
            let mut graph = original.clone();
            graph
                .nodes
                .iter_mut()
                .find(|n| n.node_type == kind)
                .unwrap()
                .config[key] = bad;
            assert!(Plan::compile(graph).is_err(), "accepted {kind}.{key}");
        }
    }

    #[test]
    fn keyword_options_upgrade_old_nodes_and_reject_invalid_graph_values() -> Result<()> {
        use semantic::semantic::KeywordMethod;
        let mut g = graph();
        let id = g
            .nodes
            .iter()
            .find(|n| n.node_type == "semantic_keywords")
            .unwrap()
            .node_id
            .clone();
        let config = json!({"keyword_k":3,"candidate_limit":17});
        g.node_mut(&id).unwrap().config = config;
        let old = Plan::compile(g.clone())?.options.semantic.unwrap().analysis;
        assert_eq!(old.keyword_method, KeywordMethod::KeyBert);
        assert_eq!(old.keyword_k, 3);
        assert_eq!(old.candidate_limit, 17);
        assert!(!old.mmr);
        assert_eq!(old.mmr_lambda, 0.7);

        let config = &mut g.node_mut(&id).unwrap().config;
        config["keyword_method"] = json!("embedrank");
        config["mmr"] = json!(true);
        config["mmr_lambda"] = json!(0.43);
        let new = Plan::compile(g.clone())?.options.semantic.unwrap().analysis;
        assert_eq!(new.keyword_method, KeywordMethod::EmbedRank);
        assert!(new.mmr);
        assert_eq!(new.mmr_lambda, 0.43);
        for (key, value) in [
            ("keyword_method", json!("yake")),
            ("mmr", json!("false")),
            ("mmr_lambda", json!(1.001)),
            ("mmr_lambda", json!(-0.01)),
            ("candidate_limit", json!(0)),
        ] {
            let mut bad = g.clone();
            bad.node_mut(&id).unwrap().config[key] = value;
            assert!(Plan::compile(bad).is_err(), "accepted {key}");
        }
        Ok(())
    }
    #[test]
    fn keyword_nodes_sharing_one_embedding_keep_independent_results() -> Result<()> {
        use semantic::semantic::KeywordMethod;
        let mut g = graph();
        let mut other = g
            .nodes
            .iter()
            .find(|n| n.node_type == "semantic_keywords")
            .unwrap()
            .clone();
        let original = other.node_id.clone();
        let mut edge = g
            .edges
            .iter()
            .find(|e| e.to_node == original)
            .unwrap()
            .clone();
        other.node_id.push_str("-embedrank");
        edge.edge_id.push_str("-embedrank");
        edge.to_node.clone_from(&other.node_id);
        other.config =
            json!({"keyword_method":"embedrank","mmr":true,"mmr_lambda":0.25,"keyword_k":8});
        g.nodes.push(other);
        g.edges.push(edge);
        let p = Plan::compile(g)?;
        let first = p.options.semantic.as_ref().unwrap();
        assert_eq!(first.analysis.keyword_method, KeywordMethod::KeyBert);
        assert!(!first.analysis.mmr);
        assert_eq!(first.analysis.keyword_k, 5);
        assert_eq!(p.options.analysis_passes.len(), 1);
        let pass = &p.options.analysis_passes[0];
        assert_eq!(pass.bindings.len(), 1);
        let binding = &pass.bindings[0];
        assert_eq!(binding.operator, "semantic_keywords");
        assert_eq!(binding.ordinal, 2);
        let second = pass.options.semantic.as_ref().unwrap();
        assert_eq!(second.model_versions.len(), 2); // embedding plus ORT CPU runtime
        assert_eq!(
            second.embedding.as_ref().unwrap().model,
            first.embedding.as_ref().unwrap().model
        );
        assert_eq!(second.analysis.keyword_method, KeywordMethod::EmbedRank);
        assert!(second.analysis.mmr);
        assert_eq!(second.analysis.mmr_lambda, 0.25);
        assert_eq!(second.analysis.keyword_k, 8);
        Ok(())
    }
    #[test]
    fn inherited_and_explicit_engines_keep_their_own_dependencies() -> Result<()> {
        let mut g = graph();
        for node in &mut g.nodes {
            match node.node_type.as_str() {
                "semantic_sentiment" | "semantic_ner" => {
                    node.config["backend"] = json!("specialized")
                }
                "semantic_zero_shot" => node.config["backend"] = json!("rten_parallel"),
                "semantic_stance" => {
                    // A project saved before classifiers had an engine field.
                    node.config.as_object_mut().unwrap().remove("backend");
                }
                _ => {}
            }
        }
        let p = Plan::compile(g.clone())?;
        let runs = std::iter::once(&p.options)
            .chain(p.options.analysis_passes.iter().map(|a| &a.options))
            .filter_map(|opts| opts.semantic.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(runs.len(), 3);
        let run_for = |kind| *runs.iter().find(|s| s.enabled(kind)).unwrap();
        let vectors = run_for("semantic_embedding");
        assert_eq!(vectors.backend, semantic::Backend::Ort);
        assert!(vectors.rerank && vectors.analysis.keywords);
        let read = run_for("semantic_ner");
        assert_eq!(read.backend, semantic::Backend::Specialized);
        assert!(read.sentiment && read.embedding.is_none());
        let classify = run_for("semantic_zero_shot");
        assert_eq!(classify.backend, semantic::Backend::RtenParallel);
        for run in [read, classify] {
            assert!(!run.required().contains(&textflow_models::acceleration::ID));
        }
        let invalid = g
            .nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_ner")
            .unwrap();
        invalid.config["backend"] = json!("unknown");
        assert!(Plan::compile(g).is_err());
        Ok(())
    }
    #[test]
    fn retired_backend_requires_an_explicit_edit_before_compilation() {
        let mut old = graph();
        let embedding = old
            .nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_embedding")
            .unwrap();
        embedding.config["backend"] = json!("directml");
        let saved = serde_json::to_vec(&old).unwrap();
        let mut reopened: Workflow = serde_json::from_slice(&saved).unwrap();
        let error = format!("{:#}", Plan::compile(reopened.clone()).unwrap_err());
        assert!(
            error.contains("DirectML") && error.contains("specialized_gpu"),
            "{error}"
        );
        let node = reopened
            .nodes
            .iter_mut()
            .find(|n| n.node_type == "semantic_embedding")
            .unwrap();
        assert_eq!(node.config["backend"], "directml");
        node.config["backend"] = json!("rten");
        let plan = Plan::compile(reopened).unwrap();
        assert!(
            !plan
                .options
                .required_models()
                .contains(textflow_models::acceleration::ID)
        );
    }

    #[test]
    fn share_one_embedding_and_pin_every_required_model() -> Result<()> {
        let g = graph();
        let p = Plan::compile(g.clone())?;
        let s = p.options.semantic.as_ref().unwrap();
        assert!(semantic::NODES.iter().all(|&(id, _)| s.enabled(id)));
        assert_eq!(s.model_versions.len(), 6);
        assert_eq!(s.required().len(), 6);
        assert!(
            s.model_versions
                .contains_key(textflow_models::acceleration::ID)
        );
        assert!(
            !p.unavailable_models(&[textflow_models::acceleration::ID.to_owned()].into())
                .is_empty()
        );
        assert_eq!(s.backend, semantic::Backend::Ort);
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
