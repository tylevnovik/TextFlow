//! Vulkan + classical analysis over the same input. Running inside the
//! existing task pool selects the serial coordinator without shrinking it.
use anyhow::{Result, ensure};
use serde_json::json;
use std::time::Instant;
use textflow_compute::{Document, Query, Stage, analyze, fingerprint};
use textflow_kernels::runtime;

fn main() -> Result<()> {
    let mut q = Query {
        stage: Stage::Filtered,
        documents: (0..1536)
            .map(|i| Document {
                doc_id: format!("doc{i}"),
                raw_text: Some(
                    format!("第{i}篇研究探讨轨道交通和新能源技术对绿色城市发展的影响。").into(),
                ),
                filtered_tokens: Some(
                    (0..96)
                        .map(|j| format!("term{}", (i * 17 + j * (i % 43 + 13)) % 2603))
                        .collect(),
                ),
                ..Default::default()
            })
            .collect(),
        options: serde_json::from_value(json!({
            "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "topic_model":{"topic_algorithm":"lda","topic_model_k":16,"top_terms_per_topic":8},
            "tuning":{"lda_iterations":50,"topic_seed":42},
            "semantic":{"backend":"specialized_gpu","embedding":{"model":"bge-small-zh-v1.5-int8","export_vectors":true}}
        }))?,
        ..Default::default()
    };
    q.options.bind_models()?;
    let mut expected = None;
    let mut samples = [Vec::new(), Vec::new()];
    for round in 0..8 {
        for slot in [round % 2, 1 - round % 2] {
            let input = Query {
                stage: q.stage,
                documents: q.documents.clone(),
                options: q.options.clone(),
                rules: q.rules.clone(),
            };
            let start = Instant::now();
            let out = if slot == 0 {
                runtime::install(|| analyze(input))?
            } else {
                analyze(input)?
            };
            let ms = start.elapsed().as_secs_f64() * 1000.;
            ensure!(
                out.batches.contains(&"parallel_inference") == (slot != 0),
                "unexpected schedule {:?}",
                out.batches
            );
            let digest = fingerprint(&(out.input_sha256, out.tables, out.clusters))?;
            ensure!(
                *expected.get_or_insert_with(|| digest.clone()) == digest,
                "different tables"
            );
            if round > 0 {
                samples[slot].push(ms);
            }
            eprintln!(
                "round {round} overlap {slot}: {ms:.2} ms, worker {:.2} ms",
                out.operations["semantic_embedding"].duration_ms
            );
        }
    }
    let [serial, parallel] = samples.clone().map(|mut times| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    });
    println!(
        "{}",
        json!({"threads":runtime::threads(),"digest":expected,"samples_ms":samples,"serial_ms":serial,"parallel_ms":parallel,"reduction_percent":100.*(1.-parallel/serial)})
    );
    Ok(())
}
