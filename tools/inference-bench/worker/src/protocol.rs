use super::{Options, corpus::Corpus};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, Read, Write},
    time::Instant,
};
use textflow_neural::{FRAME_BYTES, PROTOCOL, Prediction, Reply};

fn read(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> Result<Reply> {
    buffer.clear();
    let size = input
        .by_ref()
        .take(FRAME_BYTES as u64 + 1)
        .read_until(b'\n', buffer)?;
    ensure!(size > 0, "Worker closed stdout");
    ensure!(
        buffer.last() == Some(&b'\n'),
        "Incomplete or oversized worker reply"
    );
    let message = serde_json::from_slice(buffer).context("Invalid worker reply")?;
    if let Reply::Error { message } = message {
        bail!("Worker error: {message}")
    }
    Ok(message)
}

pub(super) fn validate(row: &Prediction, options: &Options) -> Result<f64> {
    ensure!(
        !row.truncated,
        "Input exceeded the token or attention budget"
    );
    ensure!(
        (1..=options.model.max_tokens).contains(&row.tokens),
        "Invalid token count"
    );
    ensure!(
        row.entities.is_empty() && row.values.len() == options.model.dimensions,
        "Wrong embedding shape"
    );
    let length = row
        .values
        .iter()
        .map(|&x| f64::from(x).powi(2))
        .sum::<f64>()
        .sqrt();
    let deviation = (length - 1.).abs();
    ensure!(
        deviation.is_finite() && deviation <= 1e-5,
        "Invalid L2 length {length}"
    );
    Ok(deviation)
}

pub(super) fn median(samples: &[f64]) -> f64 {
    let mut values = samples.to_vec();
    values.sort_unstable_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.
    } else {
        values[mid]
    }
}

pub(super) fn run(
    options: &Options,
    corpus: &Corpus,
    start: Instant,
    mut input: impl BufRead,
    mut output: impl Write,
    mut progress: impl FnMut(),
) -> Result<Value> {
    let mut buffer = Vec::new();
    let Reply::Ready {
        protocol,
        engine,
        fingerprint,
    } = read(&mut input, &mut buffer)?
    else {
        bail!("Expected ready handshake")
    };
    let startup = start.elapsed();
    ensure!(
        protocol == PROTOCOL && protocol == 2,
        "Expected worker protocol 2, received {protocol}"
    );
    ensure!(
        engine
            .split_once('/')
            .is_some_and(|(name, version)| name == options.backend && !version.is_empty()),
        "Requested {}, got {engine}",
        options.backend
    );
    ensure!(
        fingerprint.len() == 64 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid model fingerprint"
    );
    progress();
    let mut seconds = Vec::with_capacity(options.repeats + 1);
    let mut expected_tokens = None;
    let mut norm_error = 0.0_f64;
    for pass in 0..=options.repeats {
        let mut tokens = 0_u64;
        let mut texts = 0;
        let timer = Instant::now();
        for frame in &corpus.frames {
            output.write_all(&frame.bytes)?;
            output.flush()?;
            let Reply::Predictions { rows } = read(&mut input, &mut buffer)? else {
                bail!("Expected predictions")
            };
            ensure!(
                rows.len() == frame.count,
                "Expected {} rows, got {}",
                frame.count,
                rows.len()
            );
            for row in rows {
                texts += 1;
                norm_error = norm_error.max(
                    validate(&row, options)
                        .with_context(|| format!("Pass {pass}, document {texts}"))?,
                );
                tokens += row.tokens as u64;
            }
            progress();
        }
        seconds.push(timer.elapsed().as_secs_f64());
        ensure!(texts == corpus.texts, "Incomplete pass");
        ensure!(
            *expected_tokens.get_or_insert(tokens) == tokens,
            "Token count changed between passes"
        );
    }
    drop(output);
    ensure!(
        input.fill_buf()?.is_empty(),
        "Unexpected data after final reply"
    );
    let warmup = seconds.remove(0);
    let median = median(&seconds);
    ensure!(median > 0., "Measurement below clock resolution");
    let tokens = expected_tokens.context("Missing token count")?;
    Ok(json!({
        "protocol":protocol,"model":options.model.id,"precision":options.model.precision,
        "fingerprint":fingerprint,"backend":options.backend,"engine":engine,
        "corpus_sha256":corpus.sha256,"texts":corpus.texts,"skipped_blank_lines":corpus.skipped,
        "tokens":tokens,"threads":options.threads,"batch":options.batch,"repeats":options.repeats,
        "batches_per_pass":corpus.frames.len(),"last_batch":corpus.frames.last().unwrap().count,
        "startup_ms":startup.as_secs_f64()*1000.,"warmup_seconds":warmup,"passes_seconds":seconds,
        "median_seconds":median,"texts_per_second":corpus.texts as f64/median,"tokens_per_second":tokens as f64/median,
        "dimensions":options.model.dimensions,"max_abs_l2_error":norm_error,"truncated":0
    }))
}
