//! Recompute the exact graph and cluster centroids from exported vectors.
use super::{cutoff, number, rows};
use crate::semantic::cosine;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn vectors(embedding: &[Value]) -> Result<Vec<Vec<f64>>> {
    embedding
        .iter()
        .map(|row| {
            let raw = row["vector"].as_str().context("missing vector")?;
            Ok(serde_json::from_str(raw)?)
        })
        .collect()
}

struct Edge<'a> {
    original: &'a Value,
    similarity: f64,
    left: usize,
    right: usize,
}

pub(super) struct Graph<'a> {
    edges: Vec<Edge<'a>>,
    pub max_error: f64,
}

fn pair_key(row: &Value) -> (&Value, &Value) {
    (&row["source_doc_id"], &row["target_doc_id"])
}

impl<'a> Graph<'a> {
    pub fn new(embedding: &[Value], pairs: &'a [Value]) -> Result<Self> {
        let vectors = vectors(embedding)?;
        let ids: HashMap<_, _> = embedding
            .iter()
            .enumerate()
            .map(|(i, row)| (&row["doc_id"], i))
            .collect();
        let n = vectors.len();
        ensure!(n >= 2 && ids.len() == n, "invalid document ids");
        let mut lists = vec![HashMap::new(); n];
        let mut max_error = 0_f64;
        let mut indexed = Vec::with_capacity(pairs.len());
        for row in pairs {
            let (source, target) = pair_key(row);
            let a = *ids.get(source).context("unknown source")?;
            let b = *ids.get(target).context("unknown target")?;
            let score = number(&row["similarity"])?;
            ensure!(
                a < b && lists[a].insert(b, score).is_none(),
                "duplicate or reversed pair"
            );
            lists[b].insert(a, score);
            max_error = max_error.max((cosine(&vectors[a], &vectors[b])? - score).abs());
            indexed.push((row, a, b, score));
        }
        ensure!(
            max_error < 1e-6 && lists.iter().all(|list| list.len() == n - 1),
            "incomplete or inaccurate graph"
        );
        // Ranks use the displayed model scores, with the input index resolving ties.
        let mut ranks = vec![vec![0; n]; n];
        for (i, list) in lists.into_iter().enumerate() {
            let mut neighbors: Vec<_> = list.into_iter().collect();
            neighbors.sort_by(|(a, x), (b, y)| y.total_cmp(x).then(a.cmp(b)));
            for (index, (j, _)) in neighbors.into_iter().enumerate() {
                ranks[i][j] = index + 1;
            }
        }
        let edges = indexed
            .into_iter()
            .map(|(original, a, b, similarity)| Edge {
                original,
                similarity,
                left: ranks[a][b],
                right: ranks[b][a],
            })
            .collect();
        let graph = Self { edges, max_error };
        graph.verify(pairs, n, -1.0)?;
        Ok(graph)
    }

    pub fn threshold(&self, k: usize) -> Result<f64> {
        cutoff(
            self.edges
                .iter()
                .filter(|e| e.left.min(e.right) <= k)
                .map(|e| e.similarity),
            &format!("top-{k} pairs"),
        )
    }

    pub fn verify(&self, rows: &[Value], limit: usize, threshold: f64) -> Result<()> {
        let mut expected = HashMap::new();
        for edge in &self.edges {
            if (edge.similarity as f32) < threshold as f32 || edge.left.min(edge.right) > limit {
                continue;
            }
            let mut row = edge.original.clone();
            row["source_rank"] = json!((edge.left <= limit).then_some(edge.left));
            row["target_rank"] = json!((edge.right <= limit).then_some(edge.right));
            expected.insert(pair_key(edge.original), row);
        }
        ensure!(rows.len() == expected.len(), "wrong pair count");
        for row in rows {
            ensure!(
                expected.remove(&pair_key(row)).as_ref() == Some(row),
                "directed top-K union differs from the expected output"
            );
        }
        Ok(())
    }
}

// A single iteration can yield the final partition. Check assignments and
// representative scores in both runs without requiring any labels to change.
pub(super) fn verify_clusters(tables: &Value) -> Result<()> {
    let embedding = rows(tables, "semantic_embedding")?;
    let clusters = rows(tables, "semantic_clusters")?;
    let points = rows(tables, "semantic_projection")?;
    let vectors = vectors(embedding)?;
    let mut ids = HashSet::new();
    let mut groups = HashMap::<u64, Vec<usize>>::new();
    ensure!(
        !embedding.is_empty()
            && embedding.len() == clusters.len()
            && points.len() == clusters.len(),
        "cluster coverage"
    );
    for (i, row) in clusters.iter().enumerate() {
        ensure!(
            row["doc_id"] == embedding[i]["doc_id"] && ids.insert(&row["doc_id"]),
            "cluster coverage"
        );
        ensure!(
            points[i]["doc_id"] == row["doc_id"] && points[i]["cluster_id"] == row["cluster_id"],
            "map clusters"
        );
        groups
            .entry(row["cluster_id"].as_u64().context("missing cluster id")?)
            .or_default()
            .push(i);
    }
    for group in groups.values() {
        let mut center = vec![0.0; vectors[group[0]].len()];
        let mut best = None;
        for &i in group {
            ensure!(
                vectors[i].len() == center.len(),
                "cluster vector dimensions"
            );
            for (sum, value) in center.iter_mut().zip(&vectors[i]) {
                *sum += value;
            }
            if clusters[i]["representative"]
                .as_bool()
                .context("missing representative flag")?
            {
                ensure!(best.is_none(), "multiple cluster representatives");
                best = Some(number(&clusters[i]["similarity"])?);
            }
        }
        let best = best.context("missing cluster representative")?;
        for &i in group {
            let score = number(&clusters[i]["similarity"])?;
            ensure!(
                clusters[i]["size"] == group.len()
                    && score <= best
                    && (score - cosine(&vectors[i], &center)?).abs() < 1e-5,
                "cluster centroid or representative"
            );
        }
    }
    Ok(())
}
