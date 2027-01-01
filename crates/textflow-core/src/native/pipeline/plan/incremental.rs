//! Only cache unbound plans on one live project connection. No row, approval,
//! model inventory, table handle or result is authorized by these fingerprints.
use super::*;
use std::io::{self, BufWriter, Write};

type Key = [u8; 32];

#[derive(Default)]
pub(in crate::native::pipeline) struct Compilation {
    previous: Option<Box<Plan>>,
    digests: Option<(String, String, String)>,
    prefixes: Prefixes,
    changed: Vec<String>,
    reused: bool,
}

/// Route projections use the same stable IDs as their parent. A key includes
/// every selected producer, including disconnected corpus side operations.
#[derive(Default)]
pub(super) struct Prefixes {
    keys: HashMap<String, Key>,
    prepared: HashMap<Vec<Key>, Options>,
    built: usize,
}

impl Prefixes {
    pub(super) fn prepare(&mut self, plan: &Plan) -> Result<Options> {
        if self.keys.is_empty() {
            return plan.preparation();
        }
        let key = plan
            .ordered()
            .filter(|n| {
                let kind = n.node_type.as_str();
                kind == "corpus_input"
                    || paths::PREP.contains(&kind)
                    || RESOURCES.contains(&kind)
                    || CORPUS.contains(&kind)
                    || branches::BRANCHES.contains(&kind)
                    || branches::is_route(n)
            })
            .map(|n| self.keys[&n.node_id])
            .collect::<Vec<_>>();
        if let Some(options) = self.prepared.get(&key) {
            return Ok(options.clone());
        }
        self.built += 1;
        let options = plan.preparation()?;
        if self.prepared.len() < 32 && super::super::memo::fits(&options, 128 << 10) {
            self.prepared.insert(key, options.clone());
        }
        Ok(options)
    }
}

fn same_config(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((k, v), (l, w))| k == l && same_config(v, w))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same_config(v, w))
        }
        (Value::Number(x), Value::Number(y)) if x.is_f64() && y.is_f64() => {
            x.as_f64().map(f64::to_bits) == y.as_f64().map(f64::to_bits)
        }
        _ => a == b,
    }
}

fn same_shape(a: &Workflow, b: &Workflow) -> bool {
    a.workflow_id == b.workflow_id
        && a.name == b.name
        && a.meta == b.meta
        && a.edges == b.edges
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|(x, y)| {
            x.node_id == y.node_id
                && x.node_type == y.node_type
                && x.label == y.label
                && x.inputs == y.inputs
                && x.outputs == y.outputs
                && x.ui_state == y.ui_state
                && x.extra == y.extra
        })
}

impl CheckedGraph {
    fn node_key(&self, n: &Node, keys: &HashMap<String, Key>) -> Result<Key> {
        let inputs = self
            .wires(n)
            .map(|(parent, e)| (&e.from_port, &e.to_port, &keys[&parent.node_id]))
            .collect::<Vec<_>>();
        // Only omit fields whose compiler explicitly uses this same guard.
        // A hidden control or an unknown plug-in field alone is not proof.
        let knobs = textflow_compute::AnalysisTuning::parameters(&n.node_type);
        let mut effective;
        let config = if !checked::enabled(n) {
            &Value::Null
        } else if knobs.is_empty() {
            &n.config
        } else {
            effective = n.config.clone();
            if let Some(map) = effective.as_object_mut() {
                for &key in knobs {
                    if !self.tuning_active(n, key) {
                        map.remove(key);
                    }
                }
            }
            &effective
        };
        let mut hash = super::super::store::DigestIo::new(io::sink());
        let mut writer = BufWriter::new(&mut hash);
        serde_json::to_writer(
            &mut writer,
            &(
                &n.node_id,
                &n.node_type,
                &n.label,
                &n.inputs,
                &n.outputs,
                &n.ui_state,
                &n.extra,
                config,
                inputs,
            ),
        )?;
        writer.flush()?;
        drop(writer);
        Ok(hash.finish())
    }
}

impl Compilation {
    // The saved digest uses sorted keys, the delivery digest also strips
    // layout. Reuse the pair only for the exact, final, unmodified canvas.
    pub(in crate::native::pipeline) fn hashes(
        &mut self,
        graph: &Workflow,
    ) -> Result<(String, String)> {
        let identity = textflow_compute::fingerprint(graph)?;
        if let Some((key, draft, execution)) = &self.digests
            && key == &identity
        {
            return Ok((draft.clone(), execution.clone()));
        }
        let draft = graph.snapshot_hash()?;
        let execution = super::super::memo::layout_independent_hash(graph)?;
        self.digests = Some((identity, draft.clone(), execution.clone()));
        Ok((draft, execution))
    }

    pub(in crate::native::pipeline) fn compile(
        &mut self,
        graph: Workflow,
        incremental: bool,
    ) -> Result<Plan> {
        self.changed.clear();
        self.prefixes.built = 0;
        self.reused = false;
        let previous = self
            .previous
            .take()
            .filter(|old| incremental && same_shape(&old.graph, &graph));
        if previous.is_none() {
            self.prefixes = Prefixes::default();
        }
        let mut local = vec![true; graph.nodes.len()];
        if let Some(old) = &previous {
            for (changed, (before, after)) in local
                .iter_mut()
                .zip(old.graph.nodes.iter().zip(&graph.nodes))
            {
                // serde_json object equality ignores key order, but embedded
                // table columns and plug-in arguments can depend on it.
                *changed = !same_config(&before.config, &after.config);
            }
            if !local.contains(&true) {
                let plan = old.unbound(old.checked.with_canvas(graph));
                self.previous = previous;
                self.reused = true;
                return Ok(plan);
            }
        }
        // Recheck links: configuration may change a port's role even if all
        // edge IDs are identical. A topology change always rebuilds ordinals.
        let checked = CheckedGraph::new(graph)?;
        let mut dirty = vec![false; local.len()];
        let mut delivery_only = previous.is_some();
        for &i in &checked.order {
            let n = &checked.graph.nodes[i];
            if !local[i]
                && !checked
                    .wires(n)
                    .any(|(parent, _)| dirty[checked.indices[&parent.node_id]])
            {
                continue;
            }
            let key = checked.node_key(n, &self.prefixes.keys)?;
            dirty[i] = self.prefixes.keys.insert(n.node_id.clone(), key) != Some(key);
            if dirty[i] && checked::enabled(n) {
                self.changed.push(n.node_id.clone());
                delivery_only &= SINKS.contains(&n.node_type.as_str())
                    || (crate::views::is_view(&n.node_type)
                        && !matches!(n.node_type.as_str(), "term_set" | "table_input"));
            }
        }
        // A new version cannot grow an unbounded collection of old routes.
        if !self.changed.is_empty() {
            let live = self.prefixes.keys.values().copied().collect::<HashSet<_>>();
            self.prefixes
                .prepared
                .retain(|key, _| key.iter().all(|k| live.contains(k)));
        }
        let plan = if let Some(old) = previous.filter(|_| delivery_only) {
            let mut plan = old.unbound(checked);
            if !self.changed.is_empty() {
                super::super::views::validate(&plan)?;
                plan.prerequisites = super::super::views::prerequisites(&plan)?;
                plan.validate_outputs()?;
            }
            self.reused = true;
            plan
        } else {
            Plan::lower(checked, &mut self.prefixes)?
        };
        if super::super::memo::fits(&(&plan.graph, &plan.options, &plan.after), 2 << 20) {
            self.previous = Some(Box::new(
                plan.unbound(plan.checked.with_canvas(plan.graph.clone())),
            ));
        } else {
            self.prefixes = Prefixes::default();
        }
        Ok(plan)
    }

    pub(in crate::native::pipeline) fn receipt(&self) -> Value {
        json!({"changed_nodes":self.changed, "plan_reused":self.reused, "preparations_compiled":self.prefixes.built})
    }
}

impl Plan {
    /// Called only before binding. Explicit construction keeps project and
    /// recovery state out of the reusable plan even when new fields are added.
    fn unbound(&self, checked: CheckedGraph) -> Self {
        let mut plan = Self {
            checked,
            target: None,
            partial: None,
            selection: self.selection.clone(),
            slots: self.slots.clone(),
            streams: self.streams.clone(),
            dictionaries: self.dictionaries.clone(),
            kinds: self.kinds.clone(),
            options: self.options.clone(),
            project: Default::default(),
            after: self.after.clone(),
            prerequisites: Default::default(),
        };
        plan.prerequisites
            .required
            .clone_from(&self.prerequisites.required);
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::graph;
    use super::*;

    fn check(plan: &Plan) -> Result<()> {
        let cold = Plan::compile(plan.graph.clone())?;
        assert_eq!(
            serde_json::to_vec(&plan.options)?,
            serde_json::to_vec(&cold.options)?
        );
        assert_eq!(
            serde_json::to_value(plan.bindings())?,
            serde_json::to_value(cold.bindings())?
        );
        Ok(())
    }

    #[test]
    fn moving_nodes_and_changing_one_consumer_keep_preparation() -> Result<()> {
        let mut draft = graph();
        let mut cache = Compilation::default();
        let mut first = cache.compile(draft.clone(), false)?;
        assert_eq!(cache.prefixes.built, 1);
        let before = cache.hashes(&first.graph)?;
        first.options.dictionary_spans = Some(vec![]);
        draft.nodes[0].position.x += 15.;
        let moved = cache.compile(draft.clone(), true)?;
        assert_eq!(draft, moved.graph);
        let after = cache.hashes(&moved.graph)?;
        assert_ne!(before.0, after.0);
        assert_eq!(before.1, after.1);
        assert_eq!(cache.hashes(&moved.graph)?, after);
        assert!(cache.reused && cache.changed.is_empty() && cache.prefixes.built == 0);
        check(&moved)?;
        draft.node_mut("cooccurrence_analysis").unwrap().config["cooccurrence_window"] = json!(19);
        let changed = cache.compile(draft.clone(), true)?;
        assert_eq!(cache.changed, ["cooccurrence_analysis"]);
        assert_eq!(cache.prefixes.built, 0);
        assert_eq!(changed.options.cooccurrence_window, 19);
        check(&changed)?;
        draft.node_mut("filter_terms").unwrap().config["min_term_frequency"] = json!(3);
        check(&cache.compile(draft.clone(), true)?)?;
        assert_eq!(cache.prefixes.built, 1);
        assert_eq!(cache.changed.len(), 5);
        assert!(!cache.changed.iter().any(|id| id == "tokenize"));
        draft.node_mut("filter_terms").unwrap().ui_state["bypassed"] = true.into();
        check(&cache.compile(draft.clone(), true)?)?;
        assert_eq!(cache.prefixes.built, 1);
        draft.edges[0].to_port = "bad".into();
        assert!(cache.compile(draft, true).is_err());
        Ok(())
    }

    #[test]
    fn dictionary_veto_still_precedes_legacy_option_decoding() -> Result<()> {
        let mut draft = graph();
        draft.node_mut("tokenize").unwrap().config["use_custom_lexicon"] = json!("invalid");
        draft.nodes.push(Node {
            node_id: "rules".into(),
            node_type: "dictionary_input".into(),
            config: json!({"use_custom_lexicon":false}),
            ..Default::default()
        });
        let mut cache = Compilation::default();
        assert!(
            !cache
                .compile(draft.clone(), true)?
                .options
                .use_custom_lexicon
        );
        draft.node_mut("rules").unwrap().config["use_custom_lexicon"] = true.into();
        assert!(cache.compile(draft, true).is_err());
        Ok(())
    }

    #[test]
    fn inactive_tuning_is_audited_and_revalidated_when_enabled() -> Result<()> {
        let mut draft = graph();
        let mut cache = Compilation::default();
        let node = draft.node_mut("frequency_statistics").unwrap();
        node.node_type = "keyword_extraction".into();
        node.config = json!({"keyword_method":"tfidf","rank_window":2});
        cache.compile(draft.clone(), true)?;
        draft.node_mut("frequency_statistics").unwrap().config["rank_window"] = json!("invalid");
        let inactive = cache.compile(draft.clone(), true)?;
        assert!(cache.reused && cache.changed.is_empty());
        check(&inactive)?;
        draft.node_mut("frequency_statistics").unwrap().config["keyword_method"] =
            json!("textrank");
        assert!(cache.compile(draft, true).is_err());
        Ok(())
    }
}
