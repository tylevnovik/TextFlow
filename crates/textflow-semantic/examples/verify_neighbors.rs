//! Compare directed HNSW top-K with exact cosine on a saved inference matrix.
//! Usage: cargo run -p textflow-semantic --release --example verify_neighbors -- rows.f32 512 10 6
//! The input is row-major, little-endian, IEEE f32, with no header.
//! The report contains aggregate metrics only. It never prints model inputs.
use anyhow::{Context, Result, ensure};
use rayon::ThreadPoolBuilder;
use serde_json::json;
use std::{collections::BTreeSet, path::PathBuf, time::Instant};
use textflow_semantic::{Document, IndexKind, Options, Output, analyze};

fn directed(out: &Output) -> Result<BTreeSet<(usize, usize)>> {
    let mut pairs = BTreeSet::new();
    for row in &out.tables["semantic_neighbors"] {
        let source = row["source_doc_id"]
            .as_str()
            .context("Missing source")?
            .parse()?;
        let target = row["target_doc_id"]
            .as_str()
            .context("Missing target")?
            .parse()?;
        if row["source_rank"].is_number() {
            ensure!(pairs.insert((source, target)));
        }
        if row["target_rank"].is_number() {
            ensure!(pairs.insert((target, source)));
        }
    }
    Ok(pairs)
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let file = PathBuf::from(
        args.next()
            .context("Specify the path to a row-major .f32 matrix")?,
    );
    let mut number = |fallback: usize| -> Result<usize> {
        Ok(if let Some(value) = args.next() {
            value.to_string_lossy().parse()?
        } else {
            fallback
        })
    };
    let dim = number(512)?;
    let k = number(10)?;
    let threads = number(6)?;
    ensure!((1..=65536).contains(&dim) && (1..=256).contains(&k) && (1..=128).contains(&threads));
    let data = std::fs::read(file)?;
    ensure!(data.len().is_multiple_of(dim * 4), "Partial row");
    let values: Vec<_> = data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect();
    drop(data);
    let n = values.len() / dim;
    ensure!(n > k, "Need at least k+1 documents");
    let ids: Vec<_> = (0..n).map(|i| i.to_string()).collect();
    let docs: Vec<_> = values
        .chunks_exact(dim)
        .zip(&ids)
        .map(|(vector, id)| Document {
            id,
            title: "",
            vector,
            tokens: &[],
        })
        .collect();
    let pool = ThreadPoolBuilder::new().num_threads(threads).build()?;
    let trial = |index| -> Result<_> {
        let start = Instant::now();
        let output = pool.install(|| {
            analyze(
                &docs,
                &Options {
                    index,
                    neighbors: true,
                    min_similarity: -1.,
                    top_k: k,
                    ..Options::default()
                },
                None,
                &Default::default(),
                &|| Ok(()),
                &mut |_, _| {},
            )
        })?;
        let elapsed = start.elapsed().as_secs_f64();
        let pairs = directed(&output)?;
        ensure!(
            pairs.len() == n * k,
            "Missing or duplicate directed neighbours"
        );
        Ok((pairs, elapsed))
    };
    let (exact, exact_seconds) = trial(IndexKind::Exact)?;
    let (ann, ann_seconds) = trial(IndexKind::Hnsw)?;
    let found = exact.intersection(&ann).count();
    println!(
        "{}",
        json!({"documents":n,"dimensions":dim,"threads":threads,"top_k":k,
        "exact_seconds":exact_seconds,"hnsw_seconds":ann_seconds,
        "directed_matches":found,"compared":exact.len(),"recall":found as f64/exact.len() as f64})
    );
    Ok(())
}
