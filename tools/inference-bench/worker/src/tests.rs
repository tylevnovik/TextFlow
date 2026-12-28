use super::*;
use serde_json::{Value, json};
use std::{io::Cursor, time::Instant};
use textflow_neural::{Batch, Prediction};

mod compact;
mod grouped;
mod tasks;

fn options(extra: &[&str]) -> Result<Options> {
    Options::parse(
        [
            "--worker",
            "worker",
            "--corpus",
            "texts.txt",
            "--model-dir",
            "models",
        ]
        .into_iter()
        .chain(extra.iter().copied())
        .map(OsString::from),
    )
}

#[test]
fn options_check_models_and_worker_limits() {
    assert_eq!(options(&[]).unwrap().model.dimensions, 512);
    assert_eq!(
        options(&["--model", "multilingual-e5-small"])
            .unwrap()
            .model
            .dimensions,
        384
    );
    for args in [
        vec!["--model", "missing-model"],
        vec!["--batch", "0"],
        vec!["--batch", "65"],
        vec!["--threads", "257"],
        vec!["--backend", "auto"],
        vec!["--repeats", "0"],
        vec!["--backend", "ort", "--backend", "rten"],
    ] {
        assert!(options(&args).is_err());
    }
}

#[test]
fn keeps_input_order_whitespace_and_final_partial_batch() -> Result<()> {
    let input = "\u{feff}  交通 🚲  \r\n\t\r\npaper\n研究\n";
    let opt = options(&["--batch", "2"])?;
    let corpus = corpus::parse(input.as_bytes(), &opt)?;
    assert_eq!(
        (
            corpus.texts,
            corpus.skipped,
            corpus.frames.len(),
            corpus.frames[1].count
        ),
        (3, 1, 2, 1)
    );
    let mut texts = vec![];
    for frame in corpus.frames {
        assert_eq!(frame.bytes.last(), Some(&b'\n'));
        let batch: Batch = serde_json::from_slice(&frame.bytes)?;
        assert!(batch.items.iter().all(|i| !i.query && i.pair.is_none()));
        texts.extend(batch.items.into_iter().map(|i| i.text));
    }
    assert_eq!(texts, ["  交通 🚲  ", "paper", "研究"]);
    assert!(corpus::parse(&[0xff], &opt).is_err());
    assert!(corpus::parse(b"\n  \n", &opt).is_err());
    assert!(corpus::parse(&vec![b'a'; 256 * 1024 + 1], &opt).is_err());
    Ok(())
}

#[test]
fn rejects_skipped_invalid_or_non_normalized_predictions() -> Result<()> {
    let mut opt = options(&[])?;
    opt.model.dimensions = 2;
    let good = Prediction {
        tokens: 4,
        values: vec![0.6, 0.8],
        ..Default::default()
    };
    assert!(protocol::validate(&good, &opt, None)? < 1e-5);
    for bad in [
        Prediction {
            tokens: 0,
            ..good.clone()
        },
        Prediction {
            tokens: 513,
            ..good.clone()
        },
        Prediction {
            truncated: true,
            ..good.clone()
        },
        Prediction {
            values: vec![1.],
            ..good.clone()
        },
        Prediction {
            values: vec![0., 0.],
            ..good.clone()
        },
        Prediction {
            values: vec![f32::NAN, 0.],
            ..good
        },
    ] {
        assert!(protocol::validate(&bad, &opt, None).is_err());
    }
    Ok(())
}

fn ready() -> Value {
    json!({"event":"ready","protocol":2,"engine":"rten/0.28.0","fingerprint":"f".repeat(64)})
}
fn ready_with(engine: &str) -> Value {
    let mut message = ready();
    message["engine"] = json!(engine);
    message
}
fn rows(count: usize) -> Value {
    let row = json!({"truncated":false,"tokens":5,"values":[0.6,0.8]});
    json!({"event":"predictions","rows":vec![row;count]})
}
fn simulate(responses: &[Value]) -> Result<(Value, Vec<u8>)> {
    let mut opt = options(&["--batch", "2", "--repeats", "2"])?;
    opt.model.dimensions = 2;
    simulate_with(&opt, b"apple\nbanana\ngrape", responses)
}

fn simulate_with(opt: &Options, raw: &[u8], responses: &[Value]) -> Result<(Value, Vec<u8>)> {
    let corpus = corpus::parse(raw, opt)?;
    let mut output = Vec::new();
    let wire = responses
        .iter()
        .map(|reply| format!("{reply}\n"))
        .collect::<String>();
    let report = protocol::run(
        opt,
        &corpus,
        Instant::now(),
        Cursor::new(wire),
        &mut output,
        || {},
    )?;
    Ok((report, output))
}

#[test]
fn excludes_warmup_and_retains_last_batch() -> Result<()> {
    let (report, wire) = simulate(&[
        ready(),
        rows(2),
        rows(1),
        rows(2),
        rows(1),
        rows(2),
        rows(1),
    ])?;
    assert_eq!(report["passes_seconds"].as_array().unwrap().len(), 2);
    assert_eq!(report["texts"], 3);
    assert_eq!(report["tokens"], 15);
    assert_eq!(report["frames_per_pass"], 2);
    assert_eq!(report["reply_format"], "json");
    assert_eq!(report["batches_per_pass"], 2);
    assert_eq!(report["last_batch"], 1);
    assert_eq!(report["precision"], "fp32");
    assert_eq!(report["source_precision"], "fp32");
    assert_eq!(report["activation_quantization"], "none");
    let requests = std::str::from_utf8(&wire)?
        .lines()
        .map(|line| serde_json::from_str::<Batch>(line).unwrap().items.len())
        .collect::<Vec<_>>();
    assert_eq!(requests, vec![2, 1, 2, 1, 2, 1]);
    assert_eq!(protocol::median(&[4., 2., 8.]), 4.);
    assert_eq!(protocol::median(&[4., 2., 8., 3.]), 3.5);
    Ok(())
}

#[test]
fn rejects_incompatible_workers_errors_and_incomplete_frames() {
    for (key, value, fragment) in [
        ("protocol", json!(1), "protocol"),
        ("engine", json!("ort/1"), "Requested"),
        ("fingerprint", json!(""), "fingerprint"),
    ] {
        let mut bad = ready();
        bad[key] = value;
        assert!(simulate(&[bad]).unwrap_err().to_string().contains(fragment));
    }
    assert!(
        simulate(&[ready(), rows(1)])
            .unwrap_err()
            .to_string()
            .contains("rows")
    );
    assert!(
        simulate(&[ready(), rows(2)])
            .unwrap_err()
            .to_string()
            .contains("closed stdout")
    );
    assert!(
        simulate(&[json!({"event":"error","message":"backend unavailable"})])
            .unwrap_err()
            .to_string()
            .contains("backend unavailable")
    );
    let opt = options(&[]).unwrap();
    let corpus = corpus::parse(b"one", &opt).unwrap();
    let wire = Cursor::new(ready().to_string());
    assert!(
        protocol::run(&opt, &corpus, Instant::now(), wire, Vec::new(), || {})
            .unwrap_err()
            .to_string()
            .contains("Incomplete")
    );
}
