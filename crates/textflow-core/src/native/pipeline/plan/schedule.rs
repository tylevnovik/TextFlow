//! Allocate compatible sets of analytics in topological order. An input
//! belongs to a concrete node, never to "the last node of this type".
//! Common ancestors can be prerequisites in multiple passes. Each result
//! has exactly one publishing pass, even if a dependent pass needs it too.
use super::*;
use textflow_compute::{AnalysisBinding, AnalysisPass, analysis_outputs};

#[derive(Debug, Clone, Copy)]
pub(super) struct Slot {
    pub pass: usize,
    pub ordinal: usize,
}

#[derive(Default)]
struct Allocation {
    // Type -> actual source in the original project graph.
    required: HashMap<String, usize>,
    emit: Vec<usize>,
    backend: Option<crate::semantic::Backend>,
}

fn compatible(current: &HashMap<String, usize>, needs: &HashMap<String, usize>) -> bool {
    needs
        .iter()
        .all(|(kind, index)| current.get(kind).is_none_or(|old| old == index))
}

impl Plan {
    fn allocate(&self) -> Result<Vec<Allocation>> {
        let mut passes = vec![Allocation::default()];
        let mut dependencies = HashMap::<usize, HashMap<String, usize>>::new();
        for batch in &self.batches {
            let mut order = batch.clone();
            order.sort_by_key(|&i| &self.graph.nodes[i].node_id);
            for i in order {
                let node = &self.graph.nodes[i];
                if analysis_outputs(&node.node_type).is_empty() {
                    continue;
                }
                let mut needs = HashMap::from([(node.node_type.clone(), i)]);
                for (parent, _, _) in self.inputs(node) {
                    if let Some(ancestors) = dependencies.get(&self.indices[&parent.node_id]) {
                        if !compatible(&needs, ancestors) {
                            return Err(super::super::check::failure(
                                node,
                                format!(
                                    "「{}」同时依赖两组不同的同类分析。请核对相关输入是否来自同一分支。",
                                    node.label
                                ),
                            ));
                        }
                        needs.extend(ancestors.clone());
                    }
                }
                // Include dependencies so a consumer of a second embedding
                // cannot pull that embedding into a pass using another engine.
                let mut backend = None;
                for &idx in needs.values() {
                    if let Some(b) = super::semantics::requested_backend(&self.graph.nodes[idx])? {
                        ensure!(
                            backend.is_none_or(|other| other == b),
                            "分析输入指定了不同的推理引擎"
                        );
                        backend = Some(b);
                    }
                }
                let at = passes
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| compatible(&p.required, &needs))
                    .filter(|(_, p)| p.backend.zip(backend).is_none_or(|(a, b)| a == b))
                    .max_by_key(|(at, p)| {
                        (
                            needs.keys().filter(|k| p.required.contains_key(*k)).count(),
                            std::cmp::Reverse(*at),
                        )
                    })
                    .map(|(at, _)| at)
                    .unwrap_or_else(|| {
                        passes.push(Allocation::default());
                        passes.len() - 1
                    });
                passes[at].required.extend(needs.clone());
                passes[at].backend = passes[at].backend.or(backend);
                passes[at].emit.push(i);
                dependencies.insert(i, needs);
            }
        }
        Ok(passes)
    }

    pub(super) fn compile_passes(&mut self, preparation: &Options) -> Result<()> {
        let passes = self.allocate()?;
        let mut ordinals = HashMap::new();
        let mut first = HashMap::new();
        for (index, pass) in passes.iter().enumerate() {
            for &i in &pass.emit {
                let node = &self.checked.graph.nodes[i];
                let ordinal = ordinals.entry(node.node_type.clone()).or_insert(0);
                *ordinal += 1;
                self.slots.insert(
                    node.node_id.clone(),
                    Slot {
                        pass: index + 1,
                        ordinal: *ordinal,
                    },
                );
                first.entry(node.node_type.clone()).or_insert(i);
            }
        }
        let mut common = std::mem::take(&mut self.kinds);
        common.retain(|kind, _| analysis_outputs(kind).is_empty());
        for (index, pass) in passes.into_iter().enumerate() {
            self.kinds.clone_from(&common);
            self.kinds.extend(pass.required);
            self.validate()?;
            let mut options = self.configure(preparation.clone())?;
            if index == 0 {
                self.options = options;
                continue;
            }
            // Selection, rule application and cross-branch table operations
            // are owned by the outer request, not independently replayed.
            options.corpus_graph = None;
            options.corpus_stages.clear();
            options.table_steps.clear();
            let bindings = pass
                .emit
                .iter()
                .map(|&i| {
                    let node = &self.checked.graph.nodes[i];
                    AnalysisBinding {
                        node_id: node.node_id.clone(),
                        operator: node.node_type.clone(),
                        label: node.label.clone(),
                        ordinal: self.slots[&node.node_id].ordinal,
                    }
                })
                .collect();
            self.options
                .analysis_passes
                .push(AnalysisPass { options, bindings });
        }
        common.extend(first);
        self.kinds = common;
        Ok(())
    }

    pub fn pass(&self, node: &Node) -> usize {
        self.slots.get(&node.node_id).map_or(1, |slot| slot.pass)
    }
    pub fn result_key(&self, node: &Node, port: &str) -> String {
        if let Some(key) = self.target_output(node, port) {
            return key.to_owned();
        }
        use textflow_compute::DocumentOutput as D;
        if self.target.is_none()
            && matches!(
                (self.options.document_output, node.node_type.as_str(), port),
                (Some(D::Clean), "clean_text", "clean_corpus")
                    | (Some(D::Normalized), "normalize_text", "normalized_corpus")
                    | (Some(D::Corpus), "corpus_input", "corpus")
            )
        {
            return "text_documents".into();
        }
        if super::plugin(&node.node_type).is_some() {
            return textflow_compute::result_key("wasm_table", self.plugin_ordinal(node));
        }
        if crate::views::is_view(&node.node_type)
            || super::is_table_step(node)
            || matches!(
                node.node_type.as_str(),
                "split_corpus" | "bucket_by_time" | "document_metadata"
            )
        {
            let ordinal = self
                .ordered()
                .take_while(|n| n.node_id != node.node_id)
                .filter(|n| n.node_type == node.node_type)
                .count()
                + 1;
            return textflow_compute::result_key(key(port), ordinal);
        }
        let base = key(port);
        if base == "audit_table" {
            return textflow_compute::result_key(base, self.stream_of(node));
        }
        if let Some(slot) = self.slots.get(&node.node_id)
            && (analysis_outputs(&node.node_type).contains(&base)
                || node.node_type == "keyword_extraction"
                    && textflow_compute::KEYWORD_SCOPES.contains(&base))
        {
            return textflow_compute::result_key(base, slot.ordinal);
        }
        base.to_owned()
    }
    pub fn count_inputs(&self) -> Value {
        let mut out = serde_json::Map::new();
        for node in self
            .ordered()
            .filter(|n| COUNTS.contains(&n.node_type.as_str()))
        {
            let key = self.result_key(node, analysis_outputs(&node.node_type)[0]);
            let mut info = json!({"route":self.stream_of(node)});
            if node.node_type == "cooccurrence_analysis" {
                info["cooccurrence_unit"] = node
                    .config
                    .get("cooccurrence_unit")
                    .cloned()
                    .unwrap_or_else(|| json!("window"));
                info["cross_sentence"] = node
                    .config
                    .get("cross_sentence")
                    .cloned()
                    .unwrap_or_else(|| json!(true));
                info["window"] = node
                    .config
                    .get("cooccurrence_window")
                    .cloned()
                    .unwrap_or_else(|| json!(Options::default().cooccurrence_window));
            }
            if let Some((parent, _)) = self.producer_of(node, "token_corpus_in")
                && parent.node_type == "focus_terms"
                && let Some((provider, port)) = self.producer_of(parent, "term_table_in")
            {
                info["focus"] = parent.config.clone();
                if provider.node_type == "term_set" {
                    info["focus"]["from"] = "term_set".into();
                    info["focus"]["term_set"] = json!({"source_node":provider.node_id,"case_sensitive":provider.config["case_sensitive"]!=false});
                }
                info["candidates"] = self.result_key(provider, port).into();
            }
            out.insert(key, info);
        }
        Value::Object(out)
    }
    pub fn published(&self) -> Value {
        let mut out = serde_json::Map::new();
        for n in self.ordered() {
            if n.node_type == "keyword_extraction" {
                for port in n
                    .outputs
                    .iter()
                    .filter(|p| textflow_compute::KEYWORD_SCOPES.contains(&p.port_id.as_str()))
                {
                    let key = self.result_key(n, &port.port_id);
                    let primary = self.result_key(n, "keyword_table");
                    let ordinal = self.slots.get(&n.node_id).map_or(1, |slot| slot.ordinal);
                    out.insert(key,json!({"pass":self.pass(n),"ordinal":ordinal,"route":self.stream_of(n),"node_id":n.node_id,
                        "base":port.port_id,"label":n.label,"source":primary,"scope":if port.port_id=="document_keyword_rows"{"doc"}else{"project"}}));
                }
            }
            if let Some(hash) = super::plugin(&n.node_type) {
                let i = self.plugin_ordinal(n);
                out.insert(
                    textflow_compute::result_key("wasm_table", i),
                    json!({
                        "ordinal":i,"base":"wasm_table","node_id":n.node_id,"label":n.label,
                        "plugin_sha256":hash
                    }),
                );
            }
        }
        for (i, &(end, audit)) in self.streams.owners.iter().enumerate() {
            for (base, index) in [("filtered_documents", end), ("audit_table", audit)] {
                let n = &self.graph.nodes[index];
                out.insert(
                    textflow_compute::result_key(base, i + 1),
                    json!({
                        "route":i+1,"ordinal":i+1,"base":base,"node_id":n.node_id,"label":n.label
                    }),
                );
            }
        }
        if !self.slots.is_empty() {
            for node in self.ordered() {
                let Some(slot) = self.slots.get(&node.node_id) else {
                    continue;
                };
                for base in analysis_outputs(&node.node_type) {
                    out.insert(
                        textflow_compute::result_key(base, slot.ordinal),
                        json!({"pass":slot.pass,"ordinal":slot.ordinal,
                        "route":self.stream_of(node),"node_id":node.node_id,"base":base,"label":node.label,"top_n":node.config["top_n"],"window":node.config["cooccurrence_window"]}),
                    );
                }
            }
        }
        Value::Object(out)
    }
}
