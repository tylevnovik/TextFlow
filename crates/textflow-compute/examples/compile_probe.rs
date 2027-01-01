//! Cost of preparing one changed Chinese document against an existing rule
//! snapshot. Build input digests before timing to isolate processing work.
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{env, path::Path, time::Instant};
use textflow_compute::{Document, Options, Query, RowCache, Snapshot, exchange};
#[derive(Default)]
struct Scratch {
    compiled: Option<textflow_compute::ProgramCache>,
}
impl RowCache for Scratch {
    fn programs(&mut self) -> Option<&mut textflow_compute::ProgramCache> {
        self.compiled.as_mut()
    }
    fn load(&mut self, _: &str, _: &[u8; 32]) -> Option<Vec<u8>> {
        None
    }
    fn put(&mut self, _: &str, _: &[u8; 32], _: &[u8]) {}
}
fn main() -> Result<()> {
    let file = env::args_os()
        .nth(1)
        .context("supply a local request.json.gz")?;
    let rounds = env::args().nth(2).map_or(Ok(7), |n| n.parse::<usize>())?;
    ensure!((2..=100).contains(&rounds), "choose 2..100 trials");
    let input = exchange::load(Path::new(&file))?;
    let mut results = vec![];
    for use_custom_lexicon in [false, true] {
        let mut reference = None;
        for caching in [false, true] {
            let mut scratch = Scratch {
                compiled: caching.then(Default::default),
            };
            let mut hits = 0;
            let mut timed = vec![];
            let mut output = vec![];
            for i in 0..=rounds {
                let query = Query {
                    documents: vec![Document {
                        doc_id: "D000000".into(),
                        raw_text: Some(format!(
                            "沿海城市的绿色交通与可持续发展。长江流域治理、技术创新与知识传播。 case{i}"
                        ).into()),
                        ..Default::default()
                    }],
                    rules: input.rules.clone(),
                    options: Options {
                        use_custom_lexicon,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let snap = Snapshot::capture(query, std::io::sink())?;
                let started = Instant::now();
                let report = snap.analyze(Some(&mut scratch), |_, _| {})?;
                let t = started.elapsed().as_secs_f64() * 1000.;
                hits += usize::from(report.reuse.as_ref().is_some_and(|r| r.program_reused));
                output.push(serde_json::to_value(&report.tables)?);
                timed.push(t);
            }
            let digest = serde_json::to_vec(&output)?;
            use sha2::{Digest, Sha256};
            use std::fmt::Write;
            let mut hash = String::new();
            for b in Sha256::digest(digest) {
                write!(&mut hash, "{b:02x}")?;
            }
            if let Some(expected) = &reference {
                ensure!(expected == &hash, "compilation changed table output");
            } else {
                reference = Some(hash.clone());
            }
            let first = timed.remove(0);
            timed.sort_by(f64::total_cmp);
            results.push(json!({"use_custom_lexicon":use_custom_lexicon,"cache":caching,"program_hits":hits,"first_ms":first,
            "median_ms":(timed[(timed.len()-1)/2]+timed[timed.len()/2])*0.5,"sorted_ms":timed,"table_sha256":hash}));
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"rules":input.rules.len(),"trials":rounds,"measurements":results})
        )?
    );
    Ok(())
}
