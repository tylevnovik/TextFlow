//! Centered PCA with implicit covariance multiplication. UMAP uses a fuzzy
//! union of directed neighbourhoods, then sampled cross-entropy gradients.
use super::{
    Check, Options, Progress, Projection,
    index::Graph,
    matrix::{Sequence, Unit, distance},
};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};

type Point = [f64; 2];
const SEED: u64 = 20261226;
const K: usize = 15;
const NEGATIVE: usize = 5;
// Smooth approximation to spread=1.0, min_dist=0.1.
const A: f64 = 1.576943460;
const B: f64 = 0.895060879;

fn inner(x: &[f64], y: &[f64]) -> f64 {
    x.iter().zip(y).map(|(x, y)| x * y).sum()
}

fn orthonormalize(x: &mut [f64], against: &[f64]) -> f64 {
    let projection = inner(x, against);
    for (v, &base) in x.iter_mut().zip(against) {
        *v -= projection * base;
    }
    let magnitude = inner(x, x).sqrt();
    if magnitude > 0. {
        for v in x {
            *v /= magnitude;
        }
    }
    magnitude
}

fn pca(
    matrix: &[Unit<'_>],
    iterations: usize,
    check: &Check<'_>,
) -> Result<(Vec<Point>, [f64; 2])> {
    let n = matrix.len();
    let mut xy = vec![[0.; 2]; n];
    let mut explained = [0.; 2];
    if n < 2 {
        return Ok((xy, explained));
    }
    let dim = matrix[0].row.len();
    let mut mean = vec![0.; dim];
    for (i, row) in matrix.iter().enumerate() {
        if i % 512 == 0 {
            check()?;
        }
        for (m, v) in mean.iter_mut().zip(row.iter()) {
            *m += v;
        }
    }
    for m in &mut mean {
        *m /= n as f64;
    }
    let mut variance = vec![0.; dim];
    for (i, row) in matrix.iter().enumerate() {
        if i % 512 == 0 {
            check()?;
        }
        for ((v, m), x) in variance.iter_mut().zip(&mean).zip(row.iter()) {
            *v += (x - m) * (x - m);
        }
    }
    let total: f64 = variance.iter().sum();
    if total < 1e-24 {
        return Ok((xy, explained));
    }
    let mut previous = Vec::new();
    let mut random = Sequence::new(SEED);
    for axis in 0..2.min(dim) {
        let mut vector: Vec<_> = variance
            .iter()
            .map(|v| v.sqrt() * (random.uniform() - 0.5))
            .collect();
        if orthonormalize(&mut vector, &previous) < 1e-18 {
            break;
        }
        for _ in 0..iterations {
            check()?;
            // Fixed row blocks give the same reduction order at 1 and N threads.
            let buffers: Vec<Vec<f64>> = matrix
                .par_chunks(1024)
                .map(|block| -> Result<Vec<f64>> {
                    check()?;
                    let mut scratch = vec![0.; dim];
                    for row in block {
                        let weight: f64 = row
                            .iter()
                            .zip(&mean)
                            .zip(&vector)
                            .map(|((x, m), v)| (x - m) * v)
                            .sum();
                        for ((g, x), &m) in scratch.iter_mut().zip(row.iter()).zip(&mean) {
                            *g += (x - m) * weight;
                        }
                    }
                    Ok(scratch)
                })
                .collect::<Result<_>>()?;
            let mut next = vec![0.; dim];
            for buffer in buffers {
                for (a, x) in next.iter_mut().zip(buffer) {
                    *a += x;
                }
            }
            if orthonormalize(&mut next, &previous) <= total * 1e-12 {
                vector.fill(0.);
                break;
            }
            let change = inner(&vector, &next).abs();
            vector = next;
            if change > 1. - 1e-9 {
                break;
            }
        }
        // Resolve the arbitrary sign with the largest absolute loading.
        if vector
            .iter()
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
            .is_some_and(|v| *v < 0.)
        {
            for v in &mut vector {
                *v = -*v;
            }
        }
        for (i, (row, point)) in matrix.iter().zip(&mut xy).enumerate() {
            if i % 512 == 0 {
                check()?;
            }
            point[axis] = row
                .iter()
                .zip(&mean)
                .zip(&vector)
                .map(|((x, m), v)| (x - m) * v)
                .sum();
            explained[axis] += point[axis] * point[axis] / total;
        }
        previous = vector;
    }
    Ok((xy, explained))
}

struct Edge {
    a: usize,
    b: usize,
    weight: f64,
    credit: f64,
}

/// Local connectivity one. Positive distances are measured between unit
/// vectors. Estimate the bandwidth that yields log2(k) effective neighbours.
fn membership(dist: &[f64]) -> Vec<f64> {
    let rho = dist.iter().copied().find(|&d| d > 0.).unwrap_or(0.);
    let k = dist.len();
    let target = (k as f64).log2().max(1.);
    let mut lower = 0.;
    let mut upper = 64.;
    for _ in 0..40 {
        let sigma = 0.5 * (lower + upper);
        let sum: f64 = dist
            .iter()
            .map(|&d| (-(d - rho).max(0.) / sigma).exp())
            .sum();
        if sum > target {
            upper = sigma;
        } else {
            lower = sigma;
        }
    }
    let sigma = upper.max(0.001 * dist.iter().sum::<f64>() / k as f64);
    dist.iter()
        .map(|&d| (-(d - rho).max(0.) / sigma).exp())
        .collect()
}

fn fuzzy(graph: &Graph, epochs: usize, check: &Check<'_>) -> Result<Vec<Edge>> {
    let mut outgoing = Vec::with_capacity(graph.len());
    for (i, row) in graph.iter().enumerate() {
        if i % 64 == 0 {
            check()?;
        }
        let distances: Vec<_> = row
            .iter()
            .take(K)
            .map(|hit| distance(hit.score) as f64)
            .collect();
        let mut weights: Vec<_> = row
            .iter()
            .zip(membership(&distances))
            .map(|(hit, w)| (hit.id, w))
            .collect();
        weights.sort_unstable_by_key(|&(id, _)| id);
        outgoing.push(weights);
    }
    let mut edges = Vec::new();
    for (i, links) in outgoing.iter().enumerate() {
        if i % 512 == 0 {
            check()?;
        }
        for &(j, forward) in links {
            let backward = outgoing[j]
                .binary_search_by_key(&i, |&(id, _)| id)
                .ok()
                .map(|r| outgoing[j][r].1);
            if j < i && backward.is_some() {
                continue;
            }
            let weight = forward + backward.unwrap_or(0.) * (1. - forward);
            if weight >= 1. / epochs as f64 {
                edges.push(Edge {
                    a: i,
                    b: j,
                    weight,
                    credit: 0.,
                });
            }
        }
    }
    Ok(edges)
}

fn step(points: &mut [Point], i: usize, j: usize, alpha: f64, attract: bool) {
    let x = points[i][0] - points[j][0];
    let y = points[i][1] - points[j][1];
    let dist = x * x + y * y;
    if dist == 0. {
        return;
    }
    let strength = A * dist.powf(B);
    let direction = if attract {
        -strength / dist
    } else {
        (0.001 + dist).recip()
    };
    let coeff = 2. * B * direction / (1. + strength);
    for (axis, delta) in [x, y].into_iter().enumerate() {
        let update = alpha * (coeff * delta).clamp(-4., 4.);
        points[i][axis] += update;
        if attract {
            points[j][axis] -= update;
        }
    }
}

pub(super) fn embed(
    matrix: &[Unit<'_>],
    graph: &Graph,
    options: &Options,
    budget: &super::budget::Budget,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<(Vec<Point>, Value)> {
    let method = options.projection;
    // UMAP has a separate PCA initialization. An epoch override applies
    // only to the selected method, not to this initialization.
    let iterations = if method == Projection::Pca && options.projection_iterations != 0 {
        options.projection_iterations
    } else {
        48
    };
    let (mut points, explained) = pca(matrix, iterations, check)?;
    let n = points.len();
    if method == Projection::Pca || n < 3 || explained[0] == 0. {
        return Ok((
            points,
            json!({"method":"pca","requested":method,
            "explained_variance_ratio":explained,"constant":explained[0]==0.}),
        ));
    }
    let epochs = match n {
        _ if options.projection_iterations != 0 => options.projection_iterations,
        0..=5000 => 200,
        5001..=30000 => 120,
        _ => 60,
    };
    // At most K outgoing weights and K undirected edges per source. The
    // vectors may temporarily hold slack while the sparse union grows.
    let _workspace = budget.reserve("UMAP 稀疏邻域", n.saturating_mul(K * 64))?;
    let mut edges = fuzzy(graph, epochs, check)?;
    let mut rng = Sequence::new(SEED);
    let range = points.iter().flatten().map(|x| x.abs()).fold(0., f64::max);
    for x in points.iter_mut().flatten() {
        *x = (*x / range) * 6. + (rng.uniform() - 0.5) * 0.001;
    }
    for epoch in 0..epochs {
        check()?;
        let elapsed = epoch as f32 / epochs as f32;
        if epoch % 4 == 0 {
            progress(0.25 + 0.75 * elapsed, "优化 UMAP 邻域布局");
        }
        let alpha = 1. - elapsed as f64;
        for i in (1..edges.len()).rev() {
            edges.swap(i, rng.index(i + 1));
        }
        for (i, edge) in edges.iter_mut().enumerate() {
            if i % 1024 == 0 {
                check()?;
            }
            edge.credit += edge.weight;
            if edge.credit < 1. {
                continue;
            }
            edge.credit -= 1.;
            let (a, b) = if rng.index(2) == 0 {
                (edge.a, edge.b)
            } else {
                (edge.b, edge.a)
            };
            step(&mut points, a, b, alpha, true);
            for _ in 0..NEGATIVE {
                let negative = rng.index(n);
                if negative != a {
                    step(&mut points, a, negative, alpha, false);
                }
            }
        }
    }
    for j in 0..2 {
        let mean = points.iter().map(|p| p[j]).sum::<f64>() / n as f64;
        for p in &mut points {
            p[j] -= mean;
        }
    }
    Ok((
        points,
        json!({"method":"umap","initialization":"pca","seed":SEED,
        "neighbors":K.min(n-1),"epochs":epochs,"spread":1.0,"min_dist":0.1,
        "negative_sample_rate":NEGATIVE,"fuzzy_edges":edges.len()}),
    ))
}
