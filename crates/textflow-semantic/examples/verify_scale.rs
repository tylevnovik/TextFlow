//! Exercise the large-corpus path without bundling a model or a corpus.
//! Input rows are real vectors; additional rows have deterministic jitter.
//! Years, kinds and labels here are fictional, for load testing only.
//! Usage: cargo run --release -p textflow-semantic --example verify_scale -- rows.f32 512 16 4
use anyhow::{Context, Result, ensure};
use rayon::ThreadPoolBuilder;
use serde_json::json;
use std::{env, fs, time::Instant};
use textflow_semantic::{Document, Options, Projection, analyze, research};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let data = fs::read(
        args.next()
            .context("Provide a row-major little-endian f32 matrix")?,
    )?;
    let mut number = |fallback: usize| -> Result<usize> {
        Ok(if let Some(v) = args.next() {
            v.to_string_lossy().parse()?
        } else {
            fallback
        })
    };
    let width = number(512)?;
    let repeat = number(16)?;
    let threads = number(4)?;
    ensure!(
        (1..=65536).contains(&width) && (1..=128).contains(&repeat) && (1..=128).contains(&threads)
    );
    ensure!(
        !data.is_empty() && data.len().is_multiple_of(width * 4),
        "Incomplete matrix"
    );
    let n = data.len() / width / 4;
    let copies = n.checked_mul(repeat).context("Row count overflow")?;
    let mut vectors = Vec::new();
    vectors.try_reserve_exact(
        copies
            .checked_mul(width)
            .context("Matrix exceeds addressable size")?,
    )?;
    let mut seed = 20261226u64;
    for copy in 0..repeat {
        for bytes in data.as_chunks::<4>().0 {
            let mut x = f32::from_le_bytes(*bytes);
            if copy > 0 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let noise = (seed >> 40) as f32 / (1u32 << 24) as f32 - 0.5;
                x += noise * 0.2 / (width as f32).sqrt();
            }
            vectors.push(x);
        }
    }
    drop(data);
    let ids: Vec<_> = (1..=copies).map(|i| format!("sample{i}")).collect();
    let text: Vec<_> = ["示例", "扩增", "向量"].map(String::from).into();
    let docs: Vec<_> = vectors
        .chunks_exact(width)
        .zip(&ids)
        .map(|(v, id)| Document {
            id,
            title: "用于验证资源占用的合成记录",
            vector: v,
            tokens: &text,
        })
        .collect();
    let pool = ThreadPoolBuilder::new().num_threads(threads).build()?;
    let at = Instant::now();
    let options = Options {
        neighbors: true,
        duplicates: true,
        clusters: true,
        projection: Projection::Umap,
        topics: true,
        top_k: 10,
        cluster_k: 8,
        ..Default::default()
    };
    let out = pool.install(|| {
        analyze(
            &docs,
            &options,
            None,
            &Default::default(),
            &|| Ok(()),
            &mut |_, _| {},
        )
    })?;
    let analysis_seconds = at.elapsed().as_secs_f64();
    ensure!(
        out.tables["semantic_projection"].len() == copies
            && out.tables["semantic_topics"].len() == copies
    );
    let mut audit = json!({"original":n,"synthetic_rows":copies-n,"dimensions":width,"threads":threads,
        "analysis_seconds":analysis_seconds,"index":out.details["neighbors"],"analysis_memory":out.details["memory"],
        "projection":out.details["projection"],"neighbors":out.tables["semantic_neighbors"].len(),
        "duplicates":out.tables["semantic_duplicates"].len(),"metadata":"fictional"});
    let records: Vec<_> = docs
        .into_iter()
        .enumerate()
        .map(|(i, doc)| research::Record {
            doc,
            year: Some(1990 + (i % 30) as i64),
            kind: if i.is_multiple_of(7) {
                "patent"
            } else {
                "paper"
            },
            institution: ["X", "Y", "Z"][i % 3],
            discipline: ["A", "B", "C", "D"][i % 4],
            group: out.tables["semantic_clusters"][i]["cluster_id"].as_i64(),
        })
        .collect();
    drop(out);
    let at = Instant::now();
    let report = pool
        .install(|| research::analyze(&records, &Default::default(), &|| Ok(()), &mut |_, _| {}))?;
    ensure!(report.tables["research_novelty"].len() == copies);
    audit["research_seconds"] = json!(at.elapsed().as_secs_f64());
    audit["research_rows"] = json!(report.tables.values().map(Vec::len).sum::<usize>());
    audit["history"] = report.details["history"].clone();
    audit["research_memory"] = report.details["memory"].clone();
    println!("{audit}");
    Ok(())
}
