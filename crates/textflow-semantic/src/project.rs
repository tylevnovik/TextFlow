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
    // Fused single-pass mean + variance via Chan's parallel formula in fixed 1024-row blocks.
    let stats: Vec<(usize, Vec<f64>, Vec<f64>)> = matrix
        .par_chunks(1024)
        .map(|block| -> Result<(usize, Vec<f64>, Vec<f64>)> {
            check()?;
            let mut mean = vec![0.0f64; dim];
            let mut m2 = vec![0.0f64; dim];
            let mut k = 0usize;
            for row in block {
                k += 1;
                let inv_k = 1.0 / (k as f64);
                for ((m, s), x) in mean.iter_mut().zip(&mut m2).zip(row.iter()) {
                    let delta = x - *m;
                    *m += delta * inv_k;
                    *s += delta * (x - *m);
                }
            }
            Ok((k, mean, m2))
        })
        .collect::<Result<_>>()?;
    let mut n_acc = 0usize;
    let mut mean = vec![0.0f64; dim];
    let mut variance = vec![0.0f64; dim];
    for (nb, mb, m2b) in stats {
        if n_acc == 0 {
            n_acc = nb;
            mean = mb;
            variance = m2b;
            continue;
        }
        let na = n_acc as f64;
        let nbf = nb as f64;
        let nt = na + nbf;
        let factor = na * nbf / nt;
        for j in 0..dim {
            let delta = mb[j] - mean[j];
            mean[j] += delta * (nbf / nt);
            variance[j] += m2b[j] + delta * delta * factor;
        }
        n_acc += nb;
    }
    let total: f64 = variance.iter().sum();
    if total < 1e-24 {
        return Ok((xy, explained));
    }
    let mut previous = Vec::new();
    let mut random = Sequence::new(SEED);
    let n_blocks = n.div_ceil(1024);
    let mut scratch_pool: Vec<Vec<f64>> = (0..n_blocks).map(|_| vec![0.; dim]).collect();
    let mut next = vec![0.; dim];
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
            // Reuse per-block accumulators to eliminate repeated heap allocations.
            let mean_dot_v: f64 = inner(&mean, &vector);
            let w_sums: Vec<f64> = matrix
                .par_chunks(1024)
                .zip(scratch_pool.par_iter_mut())
                .map(|(block, scratch)| -> Result<f64> {
                    check()?;
                    scratch.fill(0.);
                    let mut sum_w = 0.0f64;
                    let (quads, rem) = block.as_chunks::<4>();
                    for quad in quads {
                        let [r0, r1, r2, r3] = [quad[0].row, quad[1].row, quad[2].row, quad[3].row];
                        let (mut d0, mut d1, mut d2, mut d3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                        for j in 0..dim {
                            let v = vector[j];
                            d0 += (r0[j] as f64) * v;
                            d1 += (r1[j] as f64) * v;
                            d2 += (r2[j] as f64) * v;
                            d3 += (r3[j] as f64) * v;
                        }
                        let w0 = d0 * quad[0].scale - mean_dot_v;
                        let w1 = d1 * quad[1].scale - mean_dot_v;
                        let w2 = d2 * quad[2].scale - mean_dot_v;
                        let w3 = d3 * quad[3].scale - mean_dot_v;
                        sum_w = (((sum_w + w0) + w1) + w2) + w3;
                        let (ws0, ws1, ws2, ws3) = (
                            w0 * quad[0].scale,
                            w1 * quad[1].scale,
                            w2 * quad[2].scale,
                            w3 * quad[3].scale,
                        );
                        for j in 0..dim {
                            let acc = scratch[j];
                            scratch[j] = (((acc + (r0[j] as f64) * ws0) + (r1[j] as f64) * ws1)
                                + (r2[j] as f64) * ws2)
                                + (r3[j] as f64) * ws3;
                        }
                    }
                    for row in rem {
                        let weight = row
                            .row
                            .iter()
                            .zip(&vector)
                            .map(|(&x, &v)| (x as f64) * v)
                            .sum::<f64>()
                            * row.scale
                            - mean_dot_v;
                        sum_w += weight;
                        let ws = weight * row.scale;
                        for (g, &x) in scratch.iter_mut().zip(row.row) {
                            *g += (x as f64) * ws;
                        }
                    }
                    Ok(sum_w)
                })
                .collect::<Result<_>>()?;
            next.fill(0.);
            let mut total_w = 0.0f64;
            for (buffer, sw) in scratch_pool.iter().zip(w_sums) {
                total_w += sw;
                for (a, &x) in next.iter_mut().zip(buffer) {
                    *a += x;
                }
            }
            for (a, &m) in next.iter_mut().zip(&mean) {
                *a -= m * total_w;
            }
            if orthonormalize(&mut next, &previous) <= total * 1e-12 {
                vector.fill(0.);
                break;
            }
            let change = inner(&vector, &next).abs();
            std::mem::swap(&mut vector, &mut next);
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
        let mean_dot_v: f64 = inner(&mean, &vector);
        xy.par_chunks_mut(1024)
            .zip(matrix.par_chunks(1024))
            .try_for_each(|(pts, rows)| -> Result<()> {
                check()?;
                let (p_quads, p_rem) = pts.as_chunks_mut::<4>();
                let (r_quads, r_rem) = rows.as_chunks::<4>();
                for (pq, rq) in p_quads.iter_mut().zip(r_quads) {
                    let [r0, r1, r2, r3] = [rq[0].row, rq[1].row, rq[2].row, rq[3].row];
                    let (mut d0, mut d1, mut d2, mut d3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                    for j in 0..dim {
                        let v = vector[j];
                        d0 += (r0[j] as f64) * v;
                        d1 += (r1[j] as f64) * v;
                        d2 += (r2[j] as f64) * v;
                        d3 += (r3[j] as f64) * v;
                    }
                    pq[0][axis] = d0 * rq[0].scale - mean_dot_v;
                    pq[1][axis] = d1 * rq[1].scale - mean_dot_v;
                    pq[2][axis] = d2 * rq[2].scale - mean_dot_v;
                    pq[3][axis] = d3 * rq[3].scale - mean_dot_v;
                }
                for (point, row) in p_rem.iter_mut().zip(r_rem) {
                    point[axis] = row
                        .row
                        .iter()
                        .zip(&vector)
                        .map(|(&x, &v)| (x as f64) * v)
                        .sum::<f64>()
                        * row.scale
                        - mean_dot_v;
                }
                Ok(())
            })?;
        explained[axis] += xy.iter().map(|p| p[axis] * p[axis]).sum::<f64>() / total;
        previous = vector;
    }
    Ok((xy, explained))
}

#[derive(Clone, Copy)]
struct Edge {
    a: u32,
    b: u32,
    weight: f32,
    credit: f32,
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
    let outgoing: Vec<Vec<(usize, f64)>> = graph
        .par_iter()
        .map(|row| -> Result<Vec<(usize, f64)>> {
            check()?;
            let mut distances = [0.0f64; K];
            let dlen = row.len().min(K);
            for (slot, hit) in distances[..dlen].iter_mut().zip(row.iter().take(dlen)) {
                *slot = distance(hit.score) as f64;
            }
            let mut weights: Vec<_> = row
                .iter()
                .zip(membership(&distances[..dlen]))
                .map(|(hit, w)| (hit.index(), w))
                .collect();
            weights.sort_unstable_by_key(|&(id, _)| id);
            Ok(weights)
        })
        .collect::<Result<_>>()?;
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
                    a: i as u32,
                    b: j as u32,
                    weight: weight as f32,
                    credit: 0.,
                });
            }
        }
    }
    Ok(edges)
}

/// Deterministic IEEE-754 `x^B` (`exp2(B * log2(x))`) avoiding libm `powf`
/// overhead in the UMAP SGD inner loop (max relative error < 2e-7 on finite positive x).
#[inline]
fn fast_pow_b(x: f64) -> f64 {
    if !(x.is_finite() && x > 0.0) {
        return x.powf(B);
    }
    let bits = x.to_bits();
    let exp = (((bits >> 52) & 0x7ff) as i32) - 1023;
    let m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    // Reduce m into [sqrt(0.5), sqrt(2)] for symmetric log2 accuracy.
    let (m, e) = if m > std::f64::consts::SQRT_2 {
        (m * 0.5, exp + 1)
    } else {
        (m, exp)
    };
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    // log2(m) = (2/ln2) * z * (1 + z^2/3 + z^4/5 + z^6/7 + z^8/9)
    let p = 1.0 / 9.0;
    let p = p * z2 + 1.0 / 7.0;
    let p = p * z2 + 1.0 / 5.0;
    let p = p * z2 + 1.0 / 3.0;
    let p = p * z2 + 1.0;
    let log2_x = (e as f64) + (2.0 * std::f64::consts::LOG2_E) * z * p;
    let y = B * log2_x;
    if y < -1020.0 {
        return 0.0;
    }
    if y > 1020.0 {
        return f64::INFINITY;
    }
    let yi = (if y >= 0.0 { y + 0.5 } else { y - 0.5 }) as i64 as f64;
    let yf = y - yi; // [-0.5, 0.5]
    let t = yf * std::f64::consts::LN_2;
    // degree-7 Taylor for exp(t) on |t| <= 0.347 (err < 5e-9)
    let mut e_t = 1.0 / 5040.0;
    e_t = e_t * t + 1.0 / 720.0;
    e_t = e_t * t + 1.0 / 120.0;
    e_t = e_t * t + 1.0 / 24.0;
    e_t = e_t * t + 1.0 / 6.0;
    e_t = e_t * t + 0.5;
    e_t = e_t * t + 1.0;
    e_t = e_t * t + 1.0;
    let scale = f64::from_bits((((yi as i64) + 1023) as u64) << 52);
    e_t * scale
}

fn step(points: &mut [Point], i: usize, j: usize, alpha: f64, attract: bool) {
    let x = points[i][0] - points[j][0];
    let y = points[i][1] - points[j][1];
    let dist = x * x + y * y;
    if dist == 0. {
        return;
    }
    let strength = A * fast_pow_b(dist);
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
    const MINI: usize = 512;
    type EdgeDelta = (usize, usize, [f64; 2], [[f64; 2]; NEGATIVE]);
    let mut deltas: Vec<EdgeDelta> = Vec::new();
    let mut active: Vec<(usize, u32, u32)> = Vec::new();
    for epoch in 0..epochs {
        check()?;
        let elapsed = epoch as f32 / epochs as f32;
        if epoch % 4 == 0 {
            progress(0.25 + 0.75 * elapsed, "优化 UMAP 邻域布局");
        }
        let alpha = 1. - elapsed as f64;
        // Gather active edges for this epoch in deterministic order.
        active.clear();
        for (idx, edge) in edges.iter_mut().enumerate() {
            edge.credit += edge.weight;
            if edge.credit >= 1. {
                edge.credit -= 1.;
                active.push((idx, edge.a, edge.b));
            }
        }
        // Deterministic counter-based SplitMix64 per (SEED, epoch, edge_idx).
        // When active.len() >= 1024, both 1T and NT use the exact same MINI=512
        // synchronous mini-batch update so coordinates match bit-for-bit.
        let hash_edge = |edge_idx: usize, salt: u64| -> u64 {
            let mut v = SEED
                ^ (epoch as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (edge_idx as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
                ^ salt.wrapping_mul(0x94d0_49bb_1331_11eb);
            v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            v ^ (v >> 31)
        };
        if active.len() >= 1024 {
            let use_par = rayon::current_num_threads() > 1;
            let calc_delta = |pts: &[Point], i: usize, j: usize, attract: bool| -> [f64; 2] {
                let x = pts[i][0] - pts[j][0];
                let y = pts[i][1] - pts[j][1];
                let dist = x * x + y * y;
                if dist == 0. {
                    return [0., 0.];
                }
                let strength = A * fast_pow_b(dist);
                let direction = if attract {
                    -strength / dist
                } else {
                    (0.001 + dist).recip()
                };
                let coeff = 2. * B * direction / (1. + strength);
                [
                    alpha * (coeff * x).clamp(-4., 4.),
                    alpha * (coeff * y).clamp(-4., 4.),
                ]
            };
            let eval_edge = |pts: &[Point], &(edge_idx, ea, eb): &(usize, u32, u32)| -> EdgeDelta {
                let flip = hash_edge(edge_idx, 0) & 1 == 0;
                let (a, b) = if flip {
                    (ea as usize, eb as usize)
                } else {
                    (eb as usize, ea as usize)
                };
                let attr = calc_delta(pts, a, b, true);
                let mut rep = [[0.; 2]; NEGATIVE];
                for (s, slot) in rep.iter_mut().enumerate().take(NEGATIVE) {
                    let neg =
                        ((hash_edge(edge_idx, (s + 1) as u64) as u128 * n as u128) >> 64) as usize;
                    if neg != a {
                        *slot = calc_delta(pts, a, neg, false);
                    }
                }
                (a, b, attr, rep)
            };
            for chunk in active.chunks(MINI) {
                check()?;
                let pts: &[Point] = &points;
                deltas.clear();
                if use_par {
                    chunk
                        .par_iter()
                        .map(|edge| eval_edge(pts, edge))
                        .collect_into_vec(&mut deltas);
                } else {
                    deltas.extend(chunk.iter().map(|edge| eval_edge(pts, edge)));
                }
                for (a, b, attr, rep) in deltas.drain(..) {
                    points[a][0] += attr[0];
                    points[a][1] += attr[1];
                    points[b][0] -= attr[0];
                    points[b][1] -= attr[1];
                    for d in rep {
                        points[a][0] += d[0];
                        points[a][1] += d[1];
                    }
                }
            }
        } else {
            for (i, (edge_idx, ea, eb)) in active.iter().copied().enumerate() {
                if i % 1024 == 0 {
                    check()?;
                }
                let flip = hash_edge(edge_idx, 0) & 1 == 0;
                let (a, b) = if flip {
                    (ea as usize, eb as usize)
                } else {
                    (eb as usize, ea as usize)
                };
                step(&mut points, a, b, alpha, true);
                for s in 0..NEGATIVE {
                    let negative =
                        ((hash_edge(edge_idx, (s + 1) as u64) as u128 * n as u128) >> 64) as usize;
                    if negative != a {
                        step(&mut points, a, negative, alpha, false);
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_pow_b_matches_libm_within_tolerance() {
        let mut x = 1e-6f64;
        while x <= 1e6 {
            let got = fast_pow_b(x);
            let want = x.powf(B);
            let rel = (got - want).abs() / want;
            assert!(rel < 2e-7, "x={x} got={got} want={want} rel={rel}");
            x *= 1.13;
        }
    }

    fn umap_coords(n: usize, dim: usize, seed: u64, threads: usize) -> (Vec<[f64; 2]>, usize) {
        let mut rng = Sequence::new(seed);
        let ids: Vec<String> = (0..n).map(|i| format!("doc-{i}")).collect();
        let vectors: Vec<Vec<f32>> = (0..n)
            .map(|_| (0..dim).map(|_| (rng.uniform() - 0.5) as f32).collect())
            .collect();
        let docs: Vec<crate::Document<'_>> = ids
            .iter()
            .zip(&vectors)
            .map(|(id, v)| crate::Document {
                id,
                title: id,
                vector: v,
                tokens: &[],
            })
            .collect();
        let opts = Options {
            projection: Projection::Umap,
            index: crate::IndexKind::Exact,
            ..Options::default()
        };
        let out = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                crate::analyze(
                    &docs,
                    &opts,
                    None,
                    &std::collections::BTreeMap::new(),
                    &|| Ok(()),
                    &mut |_, _| {},
                )
                .unwrap()
            });
        let rows = &out.tables["semantic_projection"];
        let coords = rows
            .iter()
            .map(|r| [r["x"].as_f64().unwrap(), r["y"].as_f64().unwrap()])
            .collect();
        let fuzzy_edges = out.details["projection"]["fuzzy_edges"].as_u64().unwrap() as usize;
        (coords, fuzzy_edges)
    }

    #[test]
    fn umap_1t_and_nt_coordinates_are_bitwise_identical_above_minibatch_threshold() {
        let n = 360;
        let dim = 64;
        // Verify the fixture actually hits active.len() >= 1024 in at least one epoch.
        let mut rng = Sequence::new(20261231);
        let vectors: Vec<Vec<f32>> = (0..n)
            .map(|_| (0..dim).map(|_| (rng.uniform() - 0.5) as f32).collect())
            .collect();
        let units: Vec<Unit<'_>> = vectors
            .iter()
            .map(|v| Unit::new(v, "vec").unwrap())
            .collect();
        let budget = crate::budget::Budget::new().unwrap();
        let (graph, _) = crate::index::build(
            &units,
            K,
            crate::IndexKind::Exact,
            &budget,
            &|| Ok(()),
            &mut |_, _| {},
        )
        .unwrap();
        let mut edges = fuzzy(&graph, 200, &|| Ok(())).unwrap();
        let mut max_active = 0usize;
        for _ in 0..200 {
            let mut active = 0usize;
            for edge in &mut edges {
                edge.credit += edge.weight;
                if edge.credit >= 1. {
                    edge.credit -= 1.;
                    active += 1;
                }
            }
            max_active = max_active.max(active);
        }
        assert!(
            max_active >= 1024,
            "fixture must trigger mini-batch path (max_active={max_active})"
        );

        let (c1, e1) = umap_coords(n, dim, 20261231, 1);
        let (c2, e2) = umap_coords(n, dim, 20261231, 2);
        let (c4, e4) = umap_coords(n, dim, 20261231, 4);
        assert_eq!(e1, e2);
        assert_eq!(e1, e4);
        let mut spread = 0.0f64;
        for i in 0..n {
            for axis in 0..2 {
                assert!(c1[i][axis].is_finite(), "non-finite coord at ({i}, {axis})");
                assert_eq!(
                    c1[i][axis].to_bits(),
                    c2[i][axis].to_bits(),
                    "1T vs 2T mismatch at ({i}, {axis}): {} vs {}",
                    c1[i][axis],
                    c2[i][axis]
                );
                assert_eq!(
                    c1[i][axis].to_bits(),
                    c4[i][axis].to_bits(),
                    "1T vs 4T mismatch at ({i}, {axis}): {} vs {}",
                    c1[i][axis],
                    c4[i][axis]
                );
                spread = spread.max(c1[i][axis].abs());
            }
        }
        assert!(spread > 0.1, "degenerate UMAP layout: max|coord|={spread}");
    }

    #[test]
    fn umap_below_minibatch_threshold_is_bitwise_identical_across_threads() {
        let (c1, e1) = umap_coords(48, 32, 42, 1);
        let (c4, e4) = umap_coords(48, 32, 42, 4);
        assert_eq!(e1, e4);
        assert!(
            e1 < 1024,
            "fixture must stay below mini-batch threshold: {e1}"
        );
        for i in 0..48 {
            for axis in 0..2 {
                assert!(c1[i][axis].is_finite());
                assert_eq!(
                    c1[i][axis].to_bits(),
                    c4[i][axis].to_bits(),
                    "below-threshold 1T vs 4T mismatch at ({i}, {axis})"
                );
            }
        }
    }
}
