//! Density topics. Build an HDBSCAN-style condensed hierarchy on mutual
//! reachability edges of the 15-neighbour graph, then name stable subtrees
//! with class-based TF-IDF in the *original* document token space.
use super::{
    Check, Document, Options,
    cluster::center,
    index::Graph,
    matrix::{Unit, distance},
};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) struct Topics {
    pub documents: Vec<Value>,
    pub terms: Vec<Value>,
    pub labels: Vec<i64>,
    pub audit: Value,
}

const WIDTH: usize = 15;
#[derive(Clone, Copy)]
struct Node {
    children: Option<[usize; 2]>,
    size: usize,
    lambda: f64,
}

struct Tree {
    nodes: Vec<Node>,
    roots: Vec<usize>,
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn forest(graph: &Graph, samples: usize, check: &Check<'_>) -> Result<Tree> {
    let n = graph.len();
    let mut edges = Vec::new();
    let core: Vec<_> = graph
        .iter()
        .map(|row| {
            row.get(samples - 1)
                .map_or(f32::INFINITY, |hit| distance(hit.score))
        })
        .collect();
    for (i, row) in graph.iter().enumerate() {
        if i % 128 == 0 {
            check()?;
        }
        for hit in row.iter().take(WIDTH) {
            let j = hit.index();
            if i > j && graph[j].iter().take(WIDTH).any(|h| h.index() == i) {
                continue;
            }
            let mutual = distance(hit.score).max(core[i]).max(core[j]);
            if mutual.is_finite() {
                edges.push((mutual, i.min(j) as u32, i.max(j) as u32));
            }
        }
    }
    if edges.len() >= 8192 && rayon::current_num_threads() > 1 {
        edges.par_sort_unstable_by(|a, b| {
            a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
        });
    } else {
        edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    }
    let mut parent: Vec<_> = (0..n).collect();
    let mut roots = parent.clone();
    let mut nodes = vec![
        Node {
            children: None,
            size: 1,
            lambda: 0.
        };
        n
    ];
    for (k, (distance, u, v)) in edges.into_iter().enumerate() {
        if k % 4096 == 0 {
            check()?;
        }
        let (mut a, mut b) = (find(&mut parent, u as usize), find(&mut parent, v as usize));
        if a == b {
            continue;
        }
        if nodes[roots[a]].size < nodes[roots[b]].size {
            std::mem::swap(&mut a, &mut b);
        }
        let children = [roots[a], roots[b]];
        let size = nodes[roots[a]].size + nodes[roots[b]].size;
        parent[b] = a;
        roots[a] = nodes.len();
        // Equal vectors have zero distance; cap their lifetime explicitly.
        nodes.push(Node {
            children: Some(children),
            size,
            lambda: 1. / f64::from(distance).max(1e-6),
        });
    }
    let roots = (0..n)
        .filter(|&i| parent[i] == i)
        .map(|i| roots[i])
        .collect();
    Ok(Tree { nodes, roots })
}

struct Branch {
    root: usize,
    birth: f64,
    mass: f64,
    children: Option<[usize; 2]>,
    choose: bool,
}

impl Branch {
    fn new(root: usize, birth: f64) -> Self {
        Self {
            root,
            birth,
            mass: 0.,
            children: None,
            choose: true,
        }
    }
}

/// Condense by the minimum cluster size. When only one branch survives it
/// keeps its identity. Compute excess of mass bottom-up without recursion,
/// including highly skewed linkages caused by near-duplicate documents.
fn stable(tree: &Tree, minimum: usize, check: &Check<'_>) -> Result<(Vec<Vec<usize>>, bool)> {
    let mut branches: Vec<_> = tree
        .roots
        .iter()
        .copied()
        .filter(|&i| tree.nodes[i].size >= minimum)
        .map(|root| Branch::new(root, 0.))
        .collect();
    let root_count = branches.len();
    let mut i = 0;
    while i < branches.len() {
        check()?;
        let mut node = tree.nodes[branches[i].root];
        let birth = branches[i].birth;
        while let Some([a, b]) = node.children {
            let (left, right) = (tree.nodes[a], tree.nodes[b]);
            let life = (node.lambda - birth).max(0.);
            match (left.size >= minimum, right.size >= minimum) {
                (true, true) => {
                    branches[i].mass += node.size as f64 * life;
                    branches[i].children = Some([branches.len(), branches.len() + 1]);
                    branches.push(Branch::new(a, node.lambda));
                    branches.push(Branch::new(b, node.lambda));
                    break;
                }
                (false, false) => {
                    branches[i].mass += node.size as f64 * life;
                    break;
                }
                (true, false) => {
                    branches[i].mass += right.size as f64 * life;
                    node = left;
                }
                (false, true) => {
                    branches[i].mass += left.size as f64 * life;
                    node = right;
                }
            }
            if node.size % 1024 == 0 {
                check()?;
            }
        }
        i += 1;
    }
    for i in (0..branches.len()).rev() {
        if i % 1024 == 0 {
            check()?;
        }
        if let Some([a, b]) = branches[i].children {
            let descendants = branches[a].mass + branches[b].mass;
            let root = tree.roots.len() == 1 && i == 0;
            // The single connected root has no parent density comparison.
            // Prefer proper branches whenever they have positive stability.
            if descendants > branches[i].mass || (root && descendants > 0.) {
                branches[i].mass = descendants;
                branches[i].choose = false;
            }
        }
    }
    let single = tree.roots.len() == 1 && root_count == 1 && branches[0].choose;
    let mut work: Vec<_> = (0..root_count).collect();
    let mut groups = Vec::new();
    while let Some(i) = work.pop() {
        check()?;
        if !branches[i].choose {
            work.extend(branches[i].children.expect("split branch"));
            continue;
        }
        let mut members = Vec::new();
        let mut stack = vec![branches[i].root];
        while let Some(id) = stack.pop() {
            if members.len() % 4096 == 0 {
                check()?;
            }
            if let Some(children) = tree.nodes[id].children {
                stack.extend(children);
            } else {
                members.push(id);
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    groups.sort_unstable_by_key(|group| group[0]);
    Ok((groups, single))
}

pub(super) fn fit(
    docs: &[Document<'_>],
    matrix: &[Unit<'_>],
    graph: &Graph,
    options: &Options,
    budget: &super::budget::Budget,
    check: &Check<'_>,
) -> Result<Topics> {
    let minimum = options.min_topic_size;
    let samples = (minimum - 1).min(5);
    let scratch = budget.reserve("主题密度树", docs.len().saturating_mul(WIDTH * 48 + 256))?;
    let tree = forest(graph, samples, check)?;
    let components = tree.roots.len();
    let (groups, single) = stable(&tree, minimum, check)?;
    drop(tree);
    drop(scratch);
    let noise = docs.len() - groups.iter().map(Vec::len).sum::<usize>();
    let mut labels = vec![-1; docs.len()];
    let mut representative = vec![false; docs.len()];
    let mut frequencies = Vec::with_capacity(groups.len());
    let mut frequency_space = budget.reserve("主题词频表", 0)?;
    let mut global = HashMap::new();
    let mut total = 0.;
    let group_results: Vec<(usize, HashMap<&str, usize>, usize)> =
        if groups.len() > 1 && rayon::current_num_threads() > 1 {
            groups
                .par_iter()
                .map(|group| -> Result<_> {
                    let (mean, _) = center(matrix, group, check)?;
                    let unit = Unit::new(&mean, "主题中心")?;
                    let mut best = f32::NEG_INFINITY;
                    let mut exemplar = group[0];
                    let mut counts = HashMap::new();
                    let mut size = 0usize;
                    for (j, &id) in group.iter().enumerate() {
                        if j % 128 == 0 {
                            check()?;
                        }
                        let similarity = unit.similarity(matrix[id]);
                        if similarity > best {
                            best = similarity;
                            exemplar = id;
                        }
                        for (position, term) in docs[id]
                            .tokens
                            .iter()
                            .map(|v| v.trim())
                            .filter(|s| !s.is_empty())
                            .enumerate()
                        {
                            if position > 0 && position.is_multiple_of(4096) {
                                check()?;
                            }
                            *counts.entry(term).or_insert(0usize) += 1;
                            size += 1;
                        }
                    }
                    Ok((exemplar, counts, size))
                })
                .collect::<Result<_>>()?
        } else {
            groups
                .iter()
                .map(|group| -> Result<_> {
                    let (mean, _) = center(matrix, group, check)?;
                    let unit = Unit::new(&mean, "主题中心")?;
                    let mut best = f32::NEG_INFINITY;
                    let mut exemplar = group[0];
                    let mut counts = HashMap::new();
                    let mut size = 0usize;
                    for (j, &id) in group.iter().enumerate() {
                        if j % 128 == 0 {
                            check()?;
                        }
                        let similarity = unit.similarity(matrix[id]);
                        if similarity > best {
                            best = similarity;
                            exemplar = id;
                        }
                        for (position, term) in docs[id]
                            .tokens
                            .iter()
                            .map(|v| v.trim())
                            .filter(|s| !s.is_empty())
                            .enumerate()
                        {
                            if position > 0 && position.is_multiple_of(4096) {
                                check()?;
                            }
                            *counts.entry(term).or_insert(0usize) += 1;
                            size += 1;
                        }
                    }
                    Ok((exemplar, counts, size))
                })
                .collect::<Result<_>>()?
        };
    for (i, (group, (exemplar, counts, size))) in groups.iter().zip(group_results).enumerate() {
        for &id in group {
            labels[id] = (i + 1) as i64;
        }
        representative[exemplar] = true;
        let mut added_entries = counts.len();
        for (&term, &tf) in &counts {
            let entry = global.entry(term).or_insert(0usize);
            if *entry == 0 {
                added_entries += 1;
            }
            *entry += tf;
        }
        if added_entries > 0 {
            frequency_space.grow("主题词频表", added_entries.saturating_mul(56))?;
        }
        total += size as f64;
        frequencies.push((counts, size));
    }
    let average = total / groups.len().max(1) as f64;
    let limit = options.terms_per_topic();
    let mut terms = Vec::new();
    let mut names = Vec::new();
    for (j, (counts, size)) in frequencies.into_iter().enumerate() {
        check()?;
        let mut words: Vec<_> = counts
            .into_iter()
            .map(|(word, tf)| {
                let score = tf as f64 / size as f64 * (average / global[word] as f64).ln_1p();
                (word, tf, score)
            })
            .collect();
        let order =
            |a: &(&str, usize, f64), b: &(&str, usize, f64)| b.2.total_cmp(&a.2).then(a.0.cmp(b.0));
        if words.len() > limit {
            words.select_nth_unstable_by(limit, order);
            words.truncate(limit);
        }
        words.sort_unstable_by(order);
        let title = if words.is_empty() {
            format!("主题 {}", j + 1)
        } else {
            words
                .iter()
                .take(3)
                .map(|w| w.0)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        for (rank, (term, tf, score)) in words.into_iter().enumerate() {
            budget.push(
                "主题代表词",
                &mut terms,
                json!({
                    "topic_id":j+1,"label":title,"rank":rank+1,"term":term,"tf":tf,"score":score,
                }),
            )?;
        }
        names.push(title);
    }
    drop(global);
    drop(frequency_space);
    let mut documents = Vec::with_capacity(docs.len());
    for (i, d) in docs.iter().enumerate() {
        if i % 512 == 0 {
            check()?;
        }
        let id = labels[i];
        let (label, size) = if id < 0 {
            ("未归入主题", noise)
        } else {
            (
                names[id as usize - 1].as_str(),
                groups[id as usize - 1].len(),
            )
        };
        budget.push(
            "语义主题",
            &mut documents,
            json!({
                "doc_id":d.id,"title":d.title, "topic_id":id,"label":label,
                "size":size,"representative":representative[i],
            }),
        )?;
    }
    let audit = json!({
        "method":"mutual_reachability_eom_ctfidf","neighbors":WIDTH.min(docs.len().saturating_sub(1)),
        "core_neighbors":samples,"minimum_size":minimum,"components":components,
        "topics":groups.len(),"unassigned":noise,"single_unsplit_component":single,
        "mean_topic_tokens":average,"terms_per_topic":limit,
    });
    Ok(Topics {
        documents,
        terms,
        labels,
        audit,
    })
}
