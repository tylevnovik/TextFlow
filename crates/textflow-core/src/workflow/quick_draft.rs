//! Materialize a quick computation as ordinary, independently editable nodes.
//! Only catalog parameters cross the boundary. Neither UI state nor copies of
//! the quick tables are embedded in the project.
use super::{Position, Workflow};
use crate::model::Workspace;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use textflow_compute::Options;

struct Builder<'a> {
    ws: &'a Workspace,
    graph: Workflow,
    options: Value,
    tuning: Value,
}

impl Builder<'_> {
    fn add(&mut self, kind: &str) -> Result<String> {
        let def = self
            .ws
            .definition(kind)
            .with_context(|| format!("缺少流程节点 {kind}"))?;
        let id = self
            .graph
            .add_for_corpus(def, Position::default(), &self.ws.corpus);
        let node = self.graph.node_mut(&id).expect("just inserted");
        for p in &def.params {
            let key = p.param_id.as_str();
            let value = match key {
                "document_cluster_k" | "keyword_cluster_k" => self.options.get("cluster_k"),
                "topic_model_k" => self
                    .options
                    .get("institution_topic_k")
                    .filter(|v| !v.is_null()),
                "feature_term_count" if self.options[key].is_null() => {
                    // The catalog suggests 1,000. Quick statistics ranks the full vocabulary.
                    node.config[key] = json!("all");
                    continue;
                }
                "regex_rule_priority" => {
                    node.config[key] = json!(if self.options["first_match"] == true {
                        "first_match"
                    } else {
                        "rule_order"
                    });
                    continue;
                }
                _ => self.options.get(key).or_else(|| self.tuning.get(key)),
            };
            if let Some(value) = value.filter(|v| !v.is_null()) {
                node.config[key] = value.clone();
            }
        }
        Ok(id)
    }
    fn append(&mut self, parent: &str, output: &str, kind: &str, input: &str) -> Result<String> {
        let id = self.add(kind)?;
        self.graph
            .connect(parent, output, &id, input, &self.ws.port_compatibility)?;
        Ok(id)
    }
}

impl Workspace {
    /// The caller may rename/reposition this graph before the first save.
    /// Preserve the list order, since sampling and ties can depend on it.
    pub fn quick_workflow(
        &self,
        ids: Vec<String>,
        dictionary: bool,
        options: &Value,
    ) -> Result<Workflow> {
        let o: Options = serde_json::from_value(options.clone()).context("快速统计参数不完整")?;
        textflow_compute::validate_options(&o)?;
        ensure!(
            o.analysis_passes.is_empty()
                && o.text_routes.is_empty()
                && o.semantic.is_none()
                && o.corpus_graph.is_none()
                && o.corpus_stages.is_empty()
                && o.table_steps.is_empty()
                && o.topic_model.is_none()
                && o.network.is_none()
                && o.technology.is_none()
                && o.focus.is_none()
                && o.group_compare.is_none()
                && o.keyness.is_none()
                && !o.cluster_evaluation
                && o.branches.is_none(),
            "此统计包含快速统计表单之外的分析分支，无法无损转为草稿"
        );
        let index = (1..)
            .find(|i| {
                self.current_project.as_ref().is_none_or(|pr| {
                    pr.workflow_definitions
                        .iter()
                        .all(|wf| wf.workflow_id != format!("wf-quick-{i}"))
                })
            })
            .unwrap();
        let mut settings = serde_json::to_value(&o)?;
        // Keep explicitly selected TF-IDF distinct from "engine" in the
        // graph. Default-valued methods are omitted on the compute wire.
        if options.get("keyword_method").is_some() {
            settings["keyword_method"] = serde_json::to_value(o.keyword_method)?;
        }
        let mut b = Builder {
            ws: self,
            graph: Workflow {
                workflow_id: format!("wf-quick-{index}"),
                name: format!("快速统计 {index} · {} 篇", ids.len()),
                meta: serde_json::from_value(json!({
                    "version":"2.0.0","graph_mode":"dag","source":"manual",
                    "groups":[],"viewport":{"x":0,"y":0,"zoom":1}
                }))?,
                ..Default::default()
            },
            options: settings,
            tuning: serde_json::to_value(&o.tuning)?,
        };
        b.graph.mark_native()?;
        let source = b.add("corpus_input")?;
        let (_, mut scope) = b.graph.corpus_scope_edit(Some(ids))?;
        scope["preserve_selection_order"] = true.into();
        b.graph.node_mut(&source).expect("source").config = scope;
        let clean = b.append(&source, "corpus", "clean_text", "corpus_in")?;
        let normalized = b.append(&clean, "clean_corpus", "normalize_text", "corpus_in")?;
        let mut words = b.append(&normalized, "normalized_corpus", "tokenize", "corpus_in")?;
        if dictionary {
            let rules = b.add("dictionary_input")?;
            words = b.append(
                &words,
                "token_corpus",
                "apply_dictionary_rules",
                "token_corpus_in",
            )?;
            b.graph.connect(
                &rules,
                "dictionary_set",
                &words,
                "dictionary_set_in",
                &self.port_compatibility,
            )?;
        }
        let filtered = b.append(&words, "token_corpus", "filter_terms", "token_corpus_in")?;
        let preprocessing = b
            .graph
            .nodes
            .iter()
            .filter(|n| !matches!(n.node_type.as_str(), "corpus_input" | "dictionary_input"))
            .map(|n| n.node_id.clone())
            .collect::<Vec<_>>();
        b.graph.group("清洗、切词与筛选", &preprocessing)?;
        for (enabled, kind) in [
            (o.frequency, "frequency_statistics"),
            (o.term_document, "term_document_analysis"),
            (o.term_year, "term_year_analysis"),
            (o.cooccurrence, "cooccurrence_analysis"),
            (o.similarity, "similarity_analysis"),
            (
                o.feature_terms || o.keyword_clusters,
                "feature_term_selection",
            ),
            (o.keywords, "keyword_extraction"),
            (o.document_clusters, "document_clustering"),
        ] {
            if !enabled {
                continue;
            }
            let node = b.append(&filtered, "filtered_token_corpus", kind, "token_corpus_in")?;
            match kind {
                "feature_term_selection" if o.keyword_clusters => {
                    let clusters = b.append(
                        &node,
                        "feature_term_table",
                        "keyword_clustering",
                        "feature_term_table_in",
                    )?;
                    if o.institution_topics
                        && (o.institution_topic_k.is_some() || o.institution_keyword_members)
                    {
                        let target = b.append(
                            &clusters,
                            "keyword_cluster_table",
                            "institution_topic_analysis",
                            "keyword_cluster_table_in",
                        )?;
                        b.graph.node_mut(&target).expect("inserted").config["institution_topic_basis"] =
                            json!(if o.institution_keyword_members {
                                "keyword_members"
                            } else {
                                "refit"
                            });
                    }
                }
                "document_clustering"
                    if o.institution_topics
                        && !o.institution_keyword_members
                        && o.institution_topic_k.is_none() =>
                {
                    b.append(
                        &node,
                        "document_cluster_table",
                        "institution_topic_analysis",
                        "document_cluster_table_in",
                    )?;
                }
                "keyword_extraction" if o.institution_keywords => {
                    b.append(
                        &node,
                        "keyword_table",
                        "institution_keyword_analysis",
                        "keyword_table_in",
                    )?;
                }
                _ => {}
            }
        }
        for (enabled, kind) in [
            (o.institution_topics, "institution_topic_analysis"),
            (o.institution_keywords, "institution_keyword_analysis"),
        ] {
            ensure!(
                !enabled || b.graph.nodes.iter().any(|n| n.node_type == kind),
                "机构分析缺少对应的聚类或关键词节点"
            );
        }
        crate::inspect_workflow(&b.graph).map_err(|issue| anyhow::anyhow!("{}", issue.message))?;
        Ok(b.graph)
    }
}
