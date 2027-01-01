//! A dictionary can affect normalization and segmentation, well before
//! replacement. Resolve one dictionary path for every connected text chain.
//! A shared tokenizer cannot silently change its vocabulary for a consumer.
use super::super::{Node, RESOURCES, Workflow};
use crate::native::pipeline::check;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Default, Debug)]
pub(in crate::native::pipeline) struct Routing {
    sources: HashMap<String, Arc<[String]>>,
}

fn text(node: &Node) -> bool {
    matches!(
        node.node_type.as_str(),
        "normalize_text" | "tokenize" | "apply_dictionary_rules" | "filter_terms"
    )
}
fn dictionary(node: &Node) -> bool {
    RESOURCES.contains(&node.node_type.as_str())
}

impl Routing {
    pub(in crate::native::pipeline) fn for_node(&self, id: &str) -> &[String] {
        self.sources.get(id).map_or(&[], AsRef::as_ref)
    }

    pub(in crate::native::pipeline) fn resolve(
        graph: &Workflow,
        targets: Option<&Workflow>,
    ) -> Result<Self> {
        let mut bound = Self::default();
        if !graph.nodes.iter().any(|n| dictionary(n) && !n.bypassed()) {
            return Ok(bound);
        }
        let selected = targets.map(|g| {
            g.nodes
                .iter()
                .map(|n| n.node_id.as_str())
                .collect::<HashSet<_>>()
        });
        let mut adjacent = HashMap::<&str, Vec<&str>>::new();
        let nodes = graph
            .nodes
            .iter()
            .map(|n| (n.node_id.as_str(), n))
            .collect::<HashMap<_, _>>();
        let mut parents = HashMap::new();
        let mut leaves = graph
            .nodes
            .iter()
            .filter(|n| dictionary(n) && !n.bypassed())
            .map(|n| n.node_id.as_str())
            .collect::<HashSet<_>>();
        for e in &graph.edges {
            let (from, to) = (e.from_node.as_str(), e.to_node.as_str());
            let (Some(a), Some(b)) = (nodes.get(from), nodes.get(to)) else {
                continue;
            };
            if e.to_port == "dictionary_set_in" && dictionary(a) {
                parents.insert(to, from);
            } else if text(a)
                && text(b)
                && matches!(e.to_port.as_str(), "corpus_in" | "token_corpus_in")
            {
                adjacent.entry(from).or_default().push(to);
                adjacent.entry(to).or_default().push(from);
            }
        }
        let upstream = |id: &str| {
            let mut head = parents.get(id).copied();
            let mut skipped = 0;
            while let Some(h) = head
                && nodes[h].bypassed()
            {
                skipped += 1;
                if skipped > nodes.len() {
                    return None;
                }
                head = parents.get(h).copied();
            }
            head
        };
        for n in graph
            .nodes
            .iter()
            .filter(|n| dictionary(n) && !n.bypassed())
        {
            if let Some(src) = upstream(&n.node_id) {
                leaves.remove(src);
            }
        }
        let mut seen = HashSet::new();
        for start in graph.nodes.iter().filter(|n| text(n) && !n.bypassed()) {
            if seen.contains(start.node_id.as_str()) {
                continue;
            }
            let mut group = vec![];
            let mut stack = vec![start.node_id.as_str()];
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                if let Some(list) = adjacent.get(id) {
                    stack.extend(list.iter().copied());
                }
                let node = nodes[id];
                if !node.bypassed() {
                    group.push(id);
                }
            }
            if group.is_empty()
                || selected
                    .as_ref()
                    .is_some_and(|s| !group.iter().any(|id| s.contains(id)))
            {
                continue;
            }
            let mut chosen = None;
            for id in &group {
                if let Some(src) = upstream(id)
                    && chosen.replace(src).is_some_and(|old| old != src)
                {
                    return Err(check::failure(nodes[*id],"同一次分词或规范化接到了不同词表。请从语料分出两路，分别接分词和对应词表。也可插入两份“词表规则与词频”。".into()));
                }
            }
            let tail = match chosen {
                Some(id) => id,
                None if leaves.len() == 1 => *leaves.iter().next().unwrap(),
                None => {
                    return Err(check::failure(
                        nodes[group[0]],
                        "有多条可用的词表路径。请把要使用的词表接到本路径的分词或规范化步骤。"
                            .into(),
                    ));
                }
            };
            let mut source = Some(tail);
            let mut ordered = vec![];
            let mut kinds = HashSet::new();
            while let Some(id) = source {
                let node = nodes[id];
                if !kinds.insert(node.node_type.as_str()) {
                    return Err(check::failure(
                        node,
                        format!(
                            "同一套词表中只能使用一次「{}」，请合并设置或另接一路。",
                            node.label
                        ),
                    ));
                }
                ordered.push(id.to_owned());
                source = upstream(id);
            }
            ordered.reverse();
            let ordered: Arc<[String]> = ordered.into();
            for id in group {
                bound.sources.insert(id.into(), ordered.clone());
            }
        }
        if targets.is_none() && !bound.sources.is_empty() {
            let used = bound
                .sources
                .values()
                .flat_map(|ids| ids.iter().map(String::as_str))
                .collect::<HashSet<_>>();
            if let Some(n) = graph
                .nodes
                .iter()
                .find(|n| dictionary(n) && !n.bypassed() && !used.contains(n.node_id.as_str()))
            {
                return Err(check::failure(
                    n,
                    format!(
                        "「{}」没有用于任何路径。请连接到要使用它的规范化或分词步骤，或移除这一步。",
                        n.label
                    ),
                ));
            }
        }
        Ok(bound)
    }
}
