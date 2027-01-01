//! Resolve token streams by actual port ownership. Compile each projection
//! with exactly the preprocessing ancestors that reach it. Corpus operators,
//! project rules, output sinks and table decisions remain owned by the graph.
use super::checked::enabled;
use super::*;
use schedule::Slot;
use std::collections::{BTreeMap, BTreeSet};
use textflow_compute::{AnalysisBinding, RouteOutput, TextRoute, analysis_outputs, result_key};

pub(super) const PREP: [&str; 5] = [
    "clean_text",
    "normalize_text",
    "tokenize",
    "apply_dictionary_rules",
    "filter_terms",
];
const TOKEN: [&str; 3] = ["tokenize", "apply_dictionary_rules", "filter_terms"];

#[derive(Clone, Debug, Default)]
pub(super) struct Streams {
    pub source: HashMap<String, usize>,
    pub owners: Vec<(usize, usize)>,
    pub passes: Vec<usize>,
}

pub(super) fn table(n: &Node) -> bool {
    (branches::TABLES.contains(&n.node_type.as_str()) || plugin(&n.node_type).is_some())
        && !branches::is_route(n)
}

#[derive(Default)]
struct Chain {
    prep: BTreeMap<String, usize>,
    analytics: HashSet<usize>,
}

impl Plan {
    pub(super) fn endpoints(&self) -> BTreeSet<&str> {
        let mut endpoints = BTreeSet::new();
        let mut earlier = HashSet::new();
        let mut consumed = HashSet::new();
        for n in self.ordered() {
            if TOKEN.contains(&n.node_type.as_str()) {
                endpoints.insert(n.node_id.as_str());
            }
            if let Some((parent, _)) = self.producer_of(n, "token_corpus_in")
                && TOKEN.contains(&parent.node_type.as_str())
            {
                if TOKEN.contains(&n.node_type.as_str()) {
                    earlier.insert(parent.node_id.as_str());
                } else if !analysis_outputs(&n.node_type).is_empty() {
                    consumed.insert(parent.node_id.as_str());
                }
            }
        }
        endpoints.retain(|id| !earlier.contains(id) || consumed.contains(id));
        endpoints
    }
    fn paths(&self) -> Result<Vec<(usize, Chain)>> {
        let endpoints = self.endpoints();
        ensure!(
            endpoints.len() > 1,
            "重复的文本处理步骤需要分别接入不同分词路径"
        );
        let mut owner = HashMap::<&str, usize>::new();
        let mut used = HashSet::new();
        let mut paths = Vec::<(usize, Chain)>::new();
        for end in endpoints {
            let mut path = Chain::default();
            let mut node = self.node_by_id(end);
            while PREP.contains(&node.node_type.as_str()) {
                let i = self.indices[&node.node_id];
                ensure!(
                    path.prep.insert(node.node_type.clone(), i).is_none(),
                    "同一条分词链只能使用一次「{}」",
                    node.label
                );
                used.insert(i);
                let port = if matches!(
                    node.node_type.as_str(),
                    "apply_dictionary_rules" | "filter_terms"
                ) {
                    "token_corpus_in"
                } else {
                    "corpus_in"
                };
                let Some((parent, _)) = self.producer_of(node, port) else {
                    break;
                };
                node = parent;
            }
            ensure!(
                path.prep.contains_key("tokenize"),
                "请将「{}」接到分词节点",
                self.node_by_id(end).label
            );
            owner.insert(end, paths.len());
            paths.push((self.indices[end], path));
        }
        for n in self.ordered() {
            if PREP.contains(&n.node_type.as_str()) {
                if !used.contains(&self.indices[&n.node_id]) {
                    return Err(super::super::check::failure(
                        n,
                        format!("「{}」未连到有效分词路径", n.label),
                    ));
                }
                // A branch cannot hide two inputs by pruning one of them
                // during projection. Check the original cardinality first.
                let port = if matches!(
                    n.node_type.as_str(),
                    "filter_terms" | "apply_dictionary_rules"
                ) {
                    "token_corpus_in"
                } else {
                    "corpus_in"
                };
                if self.inputs(n).filter(|v| v.2 == port).count() != 1 {
                    return Err(super::super::check::failure(
                        n,
                        format!("「{}」需要一个语料输入", n.label),
                    ));
                }
            }
            if analysis_outputs(&n.node_type).is_empty() {
                continue;
            }
            let mut from = BTreeSet::new();
            for (parent, _, port) in self.inputs(n) {
                let parent = if parent.bypassed() {
                    self.producer_of(n, port).map_or(parent, |v| v.0)
                } else {
                    parent
                };
                if let Some(&route) = owner.get(parent.node_id.as_str()) {
                    from.insert(route);
                }
            }
            if from.len() != 1 {
                return Err(super::super::check::failure(
                    n,
                    format!(
                        "请为「{}」选择一条分词路径。多路结果可通过表格连接节点合并。",
                        n.label
                    ),
                ));
            }
            let which = *from.first().unwrap();
            paths[which].1.analytics.insert(self.indices[&n.node_id]);
            owner.insert(&n.node_id, which);
        }
        Ok(paths)
    }

    fn node_by_id(&self, id: &str) -> &Node {
        &self.graph.nodes[self.indices[id]]
    }

    fn subgraph(&self, path: &Chain) -> Workflow {
        let mut graph = self.graph.clone();
        let dictionary = self
            .dictionaries
            .for_node(&self.graph.nodes[path.prep["tokenize"]].node_id);
        graph.nodes.retain(|n| {
            if !enabled(n) {
                return true;
            }
            let i = self.indices[&n.node_id];
            let k = n.node_type.as_str();
            if RESOURCES.contains(&k) {
                return dictionary.contains(&n.node_id);
            }
            if PREP.contains(&k) {
                return path.prep.get(k) == Some(&i);
            }
            if !analysis_outputs(k).is_empty() {
                return path.analytics.contains(&i);
            }
            self.prerequisites.required.contains(&n.node_id)
                || !SINKS.contains(&k) && !table(n) && !crate::views::is_view(k)
        });
        let keep = graph
            .nodes
            .iter()
            .map(|n| n.node_id.as_str())
            .collect::<HashSet<_>>();
        graph
            .edges
            .retain(|e| keep.contains(e.from_node.as_str()) && keep.contains(e.to_node.as_str()));
        graph
    }

    pub fn stream_of(&self, node: &Node) -> usize {
        self.streams.source.get(&node.node_id).copied().unwrap_or(1)
    }

    pub(super) fn compile_routes(&mut self, prefixes: &mut incremental::Prefixes) -> Result<()> {
        let paths = self.paths()?;
        let mut ordinals = HashMap::new();
        let mut chosen = HashMap::new();
        let mut groups = 0;
        let mut already = HashSet::new();
        for (index, (endpoint, path)) in paths.into_iter().enumerate() {
            let ordinal = index + 1;
            let endpoint_node = &self.checked.graph.nodes[endpoint];
            let audit = path
                .prep
                .get("apply_dictionary_rules")
                .or_else(|| path.prep.get("normalize_text"))
                .copied()
                .unwrap_or(endpoint);
            self.streams.owners.push((endpoint, audit));
            let mut unique = BTreeMap::new();
            for (kind, &i) in &path.prep {
                if !already.insert(i) {
                    continue;
                }
                let n = &self.checked.graph.nodes[i];
                unique.insert(kind.clone(), n.node_id.clone());
                chosen.entry(kind.clone()).or_insert(i);
                self.streams.source.insert(n.node_id.clone(), ordinal);
            }
            let name = PREP.iter().find_map(|kind| unique.get(*kind)).map_or_else(
                || endpoint_node.label.clone(),
                |id| self.node_by_id(id).label.clone(),
            );
            let child = Plan::lower(CheckedGraph::new(self.subgraph(&path))?, prefixes)?;
            let mut bindings = vec![];
            let mut ordered = path.analytics.into_iter().collect::<Vec<_>>();
            ordered.sort_by_key(|&i| {
                let id = &self.checked.graph.nodes[i].node_id;
                (child.slots.get(id).map_or(1, |s| s.pass), id)
            });
            for i in ordered {
                let n = &self.checked.graph.nodes[i];
                let kind = &n.node_type;
                let count = ordinals.entry(kind.clone()).or_insert(0);
                *count += 1;
                let original = child.slots.get(&n.node_id);
                let pass = groups + original.map_or(1, |s| s.pass);
                let local = original.map_or(1, |s| s.ordinal);
                self.slots.insert(
                    n.node_id.clone(),
                    Slot {
                        pass,
                        ordinal: *count,
                    },
                );
                self.streams.source.insert(n.node_id.clone(), ordinal);
                chosen.entry(kind.clone()).or_insert(i);
                bindings.push(RouteOutput {
                    local,
                    binding: AnalysisBinding {
                        node_id: n.node_id.clone(),
                        operator: kind.clone(),
                        ordinal: *count,
                        label: n.label.clone(),
                    },
                });
            }
            // Use the stable node ID for ties. JSON snapshots and CLI output
            // must not depend on the random hash seed or canvas row order.
            bindings.sort_by(|a, b| a.binding.node_id.cmp(&b.binding.node_id));
            let passes = child.options.analysis_passes.len() + 1;
            self.streams
                .passes
                .extend(std::iter::repeat_n(ordinal, passes));
            groups += passes;
            if index == 0 {
                self.options = child.options;
            } else {
                self.options.text_routes.push(TextRoute {
                    options: child.options,
                    name,
                    steps: unique,
                    outputs: bindings,
                });
            }
        }
        self.kinds.extend(chosen);
        self.validate_outputs()?;
        Ok(())
    }

    pub fn pass_count(&self) -> usize {
        self.streams
            .passes
            .len()
            .max(self.options.analysis_passes.len() + 1)
    }

    pub fn route_names(&self) -> Vec<&str> {
        if self.options.text_routes.is_empty() {
            return Vec::new();
        }
        std::iter::once("原路径")
            .chain(self.options.text_routes.iter().map(|r| r.name.as_str()))
            .collect()
    }

    pub fn pass_routes(&self) -> Vec<usize> {
        self.streams.passes.clone()
    }

    pub(super) fn own_streams(&self, owners: &mut HashMap<String, usize>) {
        for (i, &(end, audit)) in self.streams.owners.iter().enumerate() {
            owners.insert(result_key("filtered_documents", i + 1), end);
            owners.insert(result_key("audit_table", i + 1), audit);
        }
    }
}
