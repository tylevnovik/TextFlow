//! Fixed-vector release probe. Run the ignored test with --nocapture.
//! Timings exclude generation, hashing and JSON projection.
use super::*;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::Instant,
};

fn fingerprint(values: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    values.hash(&mut hash);
    hash.finish()
}

#[test]
#[ignore = "release measurement on 4096 x 512 deterministic embeddings"]
fn profile_neighbors() -> Result<()> {
    let mut rng = matrix::Sequence::new(20261226);
    let vectors: Vec<Vec<f32>> = (0..4096)
        .map(|_| (0..512).map(|_| (rng.uniform() - 0.5) as f32).collect())
        .collect();
    let units: Vec<_> = vectors
        .iter()
        .map(|v| matrix::Unit::new(v, "fixture"))
        .collect::<Result<_>>()?;
    let docs: Vec<_> = vectors
        .iter()
        .map(|v| Document {
            id: "",
            title: "",
            vector: v,
            tokens: &[],
        })
        .collect();
    let check = || Ok(());
    let budget = Budget::new()?;
    let threads = rayon::current_num_threads();
    for mode in [IndexKind::Exact, IndexKind::Hnsw] {
        let start = Instant::now();
        let (graph, audit) = index::build(&units, 15, mode, &budget, &check, &mut |_, _| {})?;
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let mut hash = DefaultHasher::new();
        audit.to_string().hash(&mut hash);
        for row in &graph {
            row.len().hash(&mut hash);
            for hit in row {
                (hit.id, hit.score.to_bits()).hash(&mut hash);
            }
        }
        println!("PROFILE {threads} {mode:?} {ms} {:016x}", hash.finish());
        if mode == IndexKind::Exact {
            let opts = Options {
                projection: Projection::Umap,
                projection_iterations: 20,
                ..Default::default()
            };
            let start = Instant::now();
            let (coords, audit) =
                project::embed(&units, &graph, &opts, &budget, &check, &mut |_, _| {})?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let bits: Vec<_> = coords.iter().map(|point| point.map(f64::to_bits)).collect();
            println!(
                "PROFILE {threads} Umap {ms} {:016x}",
                fingerprint((audit.to_string(), bits))
            );
        }
    }
    let start = Instant::now();
    let fit = cluster::fit(&units, 32, 24, &check)?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let rows = fit.rows(&docs, &budget, &check)?;
    let tag = fingerprint(serde_json::to_vec(&(fit.audit(), rows))?);
    println!("PROFILE {threads} Cluster {ms} {tag:016x}");
    Ok(())
}
