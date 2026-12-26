//! Exercise the nine tables with real 512-dimensional sentence embeddings
//! and synthetic metadata. This is a reproducibility check, not a study.
use anyhow::{Context, Result, ensure};
use rayon::ThreadPoolBuilder;
use serde_json::json;
use std::collections::BTreeMap;
use textflow_semantic::{
    Document,
    research::{Options, Record, analyze},
};

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("Expected 512×512 row-major f32 fixture")?;
    let bytes = std::fs::read(path)?;
    ensure!(bytes.len() == 512 * 512 * 4);
    let rows: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| f32::from_le_bytes(*v))
        .collect();
    let ids: Vec<_> = (0..512).map(|i| format!("fictional-{i}")).collect();
    let records: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| Record {
            doc: Document {
                id,
                title: "",
                tokens: &[],
                vector: &rows[i * 512..(i + 1) * 512],
            },
            year: Some(2010 + (i % 11) as i64),
            institution: ["A", "B", "C", "A;C"][i % 4],
            discipline: ["X", "Y", "Z", "X;Y", "W"][i % 5],
            kind: if i % 3 == 0 { "paper" } else { "patent" },
            group: None,
        })
        .collect();
    let run = |threads| {
        ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| analyze(&records, &Options::default(), &|| Ok(()), &mut |_, _| {}))
    };
    let a = run(1)?;
    let b = run(6)?;
    ensure!(a == b, "Per-thread difference");
    let counts: BTreeMap<_, _> = a.tables.iter().map(|(k, v)| (k, v.len())).collect();
    ensure!(
        counts.len() == 9 && counts.values().all(|&n| n > 0),
        "Missing tables: {counts:?}"
    );
    for k in ["research_transfer", "research_routes", "research_drift"] {
        for row in &a.tables[k] {
            ensure!(row["source_year"].as_i64().unwrap() < row["target_year"].as_i64().unwrap());
        }
    }
    ensure!(
        a.tables["research_novelty"]
            .iter()
            .all(|r| r["matched_year"].is_null()
                || r["matched_year"].as_i64().unwrap() < r["year"].as_i64().unwrap())
    );
    println!(
        "{}",
        json!({"documents":512,"fictional_metadata":true,
        "threads":[1,6],"identical":true,"counts":counts})
    );
    Ok(())
}
