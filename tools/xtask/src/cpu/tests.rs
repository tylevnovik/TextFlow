use super::{Model, Task};

pub(super) fn model(task: Task) -> Model {
    let labels = match task {
        Task::Ner => vec!["O", "B-PER", "B-LOC"],
        Task::ZeroShot | Task::Sentiment => vec!["yes", "no"],
        _ => Vec::new(),
    };
    Model {
        id: "test".into(),
        task,
        dimensions: if task == Task::Rerank { 1 } else { 2 },
        max_tokens: 16,
        precision: "fp32".into(),
        labels: labels.into_iter().map(String::from).collect(),
    }
}

use super::{
    corpus::{Plan, Span, prepare},
    main::predictions,
    metrics::{Entity, Row, auc, compare},
    selected_backends,
};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

fn row(values: impl Into<Vec<f64>>) -> Row {
    Row {
        values: values.into(),
        entities: Vec::new(),
        tokens: 2,
        truncated: false,
    }
}
fn corpus(items: Value, model: &Model) -> Result<Plan> {
    prepare(&serde_json::to_vec(&items)?, model, 2, "length")
}
fn wire(frames: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        serde_json::to_writer(&mut bytes, frame).unwrap();
        bytes.extend(b"\r\n");
    }
    bytes
}
fn ready(engine: &str) -> Value {
    json!({"event":"ready","protocol":2,"engine":engine,"fingerprint":"a".repeat(64)})
}

#[test]
fn q8_defaults_skip_already_quantized_weights() -> Result<()> {
    for id in ["bge-small-zh-v1.5", "minilm-xnli"] {
        assert_eq!(
            selected_backends(id, None)?,
            ["rten", "rten_parallel", "specialized", "specialized_q8"]
        );
    }
    let id = "bge-small-zh-v1.5-int8";
    assert!(!selected_backends(id, None)?.contains(&"specialized_q8"));
    assert_eq!(
        selected_backends(id, Some("specialized_q8"))?,
        ["rten", "specialized_q8"]
    );
    for invalid in ["rten,rten", "unknown", ""] {
        assert!(selected_backends(id, Some(invalid)).is_err());
    }
    Ok(())
}

#[test]
fn gpu_requires_opt_in_and_known_precision_kernel_pairs() -> Result<()> {
    let id = "bge-small-zh-v1.5";
    assert!(!selected_backends(id, None)?.contains(&"specialized_gpu"));
    assert_eq!(
        selected_backends(id, Some("specialized_gpu"))?,
        ["rten", "specialized_gpu"]
    );
    let plan = corpus(json!([{"text":"a"}]), &model(Task::Embedding))?;
    let check = |suffix: &str| {
        let bytes = wire(&[
            ready(&format!("specialized_gpu/2+{suffix}")),
            json!({"event":"predictions","rows":[{"tokens":2,"values":[1,0],"truncated":false}]}),
        ]);
        predictions(
            &bytes,
            "specialized_gpu",
            &"a".repeat(64),
            &plan.indices,
            &plan.frames,
        )
    };
    for suffix in ["fp16+vk-coop", "fp32+vk-tiled"] {
        assert_eq!(check(suffix)?.rows.len(), 1);
    }
    for suffix in ["fp32+vk-coop", "fp16+vk-tiled", "fp16+other"] {
        assert!(check(suffix).is_err());
    }
    Ok(())
}

#[test]
fn grouped_vectors_keep_batch_boundaries_little_endian_floats_and_order() -> Result<()> {
    let spec = model(Task::Embedding);
    let mut plan = corpus(
        json!(["aa", "e", "ccccc", "ddd", "bbbb"].map(|t| json!({"text":t}))),
        &spec,
    )?;
    let grouped = plan.frames.grouped(&spec, 2)?;
    let requests = super::corpus::parse(grouped.input.as_bytes())?;
    assert_eq!(
        requests
            .iter()
            .map(|r| r["vectors"]["batches"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["items"].as_array().unwrap().len())
                .collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        [vec![2, 2], vec![1]]
    );
    let vectors = |values: &[f32]| {
        let bytes = values
            .iter()
            .flat_map(|&v| [v, 0.])
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        json!({"event":"vectors","dimensions":2,"rows":vec![json!({"tokens":3,"truncated":false});values.len()],"values":STANDARD.encode(bytes)})
    };
    let check = |tail: Value| {
        predictions(
            &wire(&[
                ready("rten_parallel/0.28.0+pack"),
                vectors(&[0.1, 0.2, 0.3, 0.4]),
                tail,
            ]),
            "rten_parallel",
            &"a".repeat(64),
            &plan.indices,
            &grouped,
        )
    };
    let tail = vectors(&[0.5]);
    assert_eq!(
        check(tail.clone())?
            .rows
            .iter()
            .map(|r| r.values[0])
            .collect::<Vec<_>>(),
        [0.2f32, 0.1, 0.5, 0.3, 0.4].map(f64::from)
    );
    for (field, value) in [
        ("dimensions", json!(3)),
        ("values", json!("!!!!")),
        (
            "values",
            json!(format!("{}!", tail["values"].as_str().unwrap())),
        ),
        ("rows", json!([{"tokens":3,"truncated":true}])),
    ] {
        let mut changed = tail.clone();
        changed[field] = value;
        assert!(check(changed).is_err());
    }
    let plain = plan.frames.grouped(&model(Task::Sentiment), 2)?;
    let frames = super::corpus::parse(plain.input.as_bytes())?;
    assert_eq!(frames[0]["batches"].as_array().unwrap().len(), 2);
    assert_eq!(frames[1]["items"].as_array().unwrap().len(), 1);
    for n in [0, 9] {
        assert!(plan.frames.grouped(&spec, n).is_err());
    }
    plan.frames.batch = 64;
    assert!(plan.frames.grouped(&spec, 3).is_err());
    Ok(())
}

#[test]
fn scalar_sort_and_worker_frame_checks_preserve_original_order() -> Result<()> {
    let spec = model(Task::Embedding);
    let bytes = wire(&["a文字", "🔬", "b"].map(|text| json!({"text":text})));
    let plan = prepare(&bytes, &spec, 2, "length")?;
    assert_eq!(plan.indices, [1, 2, 0]);
    assert_ne!(
        plan.frames.sha256,
        prepare(&bytes, &spec, 3, "length")?.frames.sha256
    );
    assert_ne!(
        plan.frames.sha256,
        prepare(&bytes, &spec, 2, "source")?.frames.sha256
    );
    assert_eq!(
        plan.frames.input,
        "{\"items\":[{\"text\":\"🔬\",\"query\":false},{\"text\":\"b\",\"query\":false}]}\n{\"items\":[{\"text\":\"a文字\",\"query\":false}]}\n"
    );
    let rows = [
        Row {
            tokens: 4,
            ..row([1., 0.])
        },
        row([0., 1.]),
        Row {
            tokens: 3,
            ..row([0., -1.])
        },
    ];
    let packet = |items: &[Row]| json!({"event":"predictions","rows":items.iter().map(|r|json!({"tokens":r.tokens,"truncated":r.truncated,"values":r.values})).collect::<Vec<_>>()});
    let handshake = ready("rten/0.28.0");
    let good = wire(&[handshake.clone(), packet(&rows[1..]), packet(&rows[..1])]);
    let fp = "a".repeat(64);
    let read = |data: &[u8]| predictions(data, "rten", &fp, &plan.indices, &plan.frames);
    assert_eq!(read(&good)?.rows, rows);
    assert!(read(&good[..good.len() - 1]).is_err());
    assert!(read(&wire(&[handshake.clone(), packet(&rows[1..]), packet(&[])])).is_err());
    assert!(read(&wire(&[handshake, packet(&rows), packet(&[]), packet(&[])])).is_err());
    assert!(predictions(&good, "specialized", &fp, &plan.indices, &plan.frames).is_err());
    assert!(predictions(&good, "rten", &"b".repeat(64), &plan.indices, &plan.frames).is_err());
    let mut changed = rows.clone();
    changed.swap(1, 2);
    assert!(compare(&spec, &plan, &rows, &changed, false).is_err());
    Ok(())
}

#[test]
fn auc_ties_single_class_and_invalid_scores() -> Result<()> {
    assert_eq!(auc(&[0., 1.], &[0, 1])?, Some(1.));
    assert_eq!(auc(&[0., 1.], &[1, 0])?, Some(0.));
    assert_eq!(auc(&[0., 0., 1.], &[1, 0, 1])?, Some(0.75));
    assert_eq!(auc(&[1., 2.], &[1, 1])?, None);
    assert!(auc(&[f64::NAN], &[1]).is_err());
    Ok(())
}

#[test]
fn paired_documents_are_independent_and_workers_receive_no_labels() -> Result<()> {
    let spec = model(Task::Embedding);
    let plan = corpus(
        json!([{"sentence1":"first","sentence2":"a","score":1,"query":true},
        {"sentence1":"other","sentence2":"b","score":0}]),
        &spec,
    )?;
    assert!(!plan.frames.input.contains("score"));
    assert!(plan.frames.input.contains("\"query\":true"));
    let rows = [row([1., 0.]), row([1., 0.]), row([1., 0.]), row([0., 1.])];
    let base = compare(&spec, &plan, &rows, &rows, false)?;
    assert_eq!(base["auc"], 1.);
    assert_eq!(base["hits_at_1"], 1);
    assert_eq!(base["positives"], 1);
    let mut changed = rows.clone();
    changed[0] = rows[3].clone();
    let diff = compare(&spec, &plan, &changed, &rows, false)?;
    assert_eq!(diff["max_abs_vs_rten"], 1.);
    assert_eq!(diff["min_cosine"], 0.);
    assert_eq!(diff["mean_cosine"], 0.75);
    assert_eq!(diff["auc"], 0.5);
    assert_eq!(diff["hits_at_1"], 0);
    Ok(())
}

#[test]
fn retrieval_ranks_each_direction_and_breaks_ties_by_input_order() -> Result<()> {
    let spec = model(Task::Embedding);
    let pair = json!({"sentence1":"A","sentence2":"B","score":1});
    let plan = corpus(json!(vec![pair.clone(); 2]), &spec)?;
    let rows = [[1., 0.], [1., 0.], [0., 1.], [0.8, 0.6]].map(row);
    let report = compare(&spec, &plan, &rows, &rows, false)?;
    assert!(report["auc"].is_null());
    assert_eq!(report["hits_at_1"], 2);
    assert_eq!(report["hits_at_5"], 2);
    assert_eq!(report["mrr"], 1.);
    assert_eq!(
        report["reverse"],
        json!({"hits_at_1":1,"hits_at_5":2,"mrr":0.75})
    );
    let plan = corpus(json!(vec![pair; 6]), &spec)?;
    let rows = vec![rows[0].clone(); 12];
    let report = compare(&spec, &plan, &rows, &rows, false)?;
    for direction in [&report, &report["reverse"]] {
        assert_eq!(direction["hits_at_1"], 1);
        assert_eq!(direction["hits_at_5"], 5);
    }
    Ok(())
}

#[test]
fn reject_incomplete_unscaled_and_truncated_rows_and_invalid_inputs() -> Result<()> {
    let spec = model(Task::Embedding);
    let plan = corpus(json!([{"text":"test"}]), &spec)?;
    for bad in [
        Row {
            truncated: true,
            ..row([1., 0.])
        },
        row([1.]),
        row([f64::NAN, 0.]),
        row([0., 0.]),
        Row {
            tokens: 0,
            ..row([1., 0.])
        },
        Row {
            tokens: 17,
            ..row([1., 0.])
        },
    ] {
        assert!(compare(&spec, &plan, &[bad], &[row([1., 0.])], false).is_err());
    }
    for bad in [
        json!([{"sentence1":"a","sentence2":"b","score":2}]),
        json!([{"text":"a","pair":"b"}]),
        json!([{"text":""}]),
        json!([]),
    ] {
        assert!(corpus(bad, &spec).is_err());
    }
    Ok(())
}

#[test]
fn classification_counts_changes_and_true_by_predicted_confusion() -> Result<()> {
    let spec = model(Task::ZeroShot);
    let plan = corpus(
        json!([{"text":"a","pair":"b","label":1},{"text":"d","pair":"e","label":"yes"}]),
        &spec,
    )?;
    let base = [row([1., 3.]), row([0., -1.])];
    let report = compare(
        &spec,
        &plan,
        &[row([0., 0.]), base[1].clone()],
        &base,
        false,
    )?;
    assert_eq!(report["changed"], 1);
    assert_eq!(report["accuracy"], 0.5);
    assert_eq!(report["confusion"], json!([[1, 0], [1, 0]]));
    assert_eq!(report["labels"], json!(spec.labels));
    assert!(corpus(json!([{"text":"a","pair":"b","label":"other"}]), &spec).is_err());
    assert!(
        corpus(
            json!([{"text":"a","pair":"b","label":0},{"text":"a","pair":"c"}]),
            &spec
        )
        .is_err()
    );
    Ok(())
}

fn tagged(start: usize, end: usize, label: &str, score: f64) -> Row {
    Row {
        entities: vec![Entity {
            span: Span {
                start,
                end,
                label: label.into(),
            },
            score,
        }],
        ..row([])
    }
}

#[test]
fn stability_detects_changed_logits_and_entity_scores_even_with_same_decisions() -> Result<()> {
    let spec = model(Task::ZeroShot);
    let plan = corpus(json!([{"text":"a","pair":"b"}]), &spec)?;
    let base = [row([1., 2.])];
    let alt = [row([1., 2.001])];
    assert_eq!(
        compare(&spec, &plan, &base, &base, true)?["changed_rows"],
        0
    );
    let report = compare(&spec, &plan, &alt, &base, true)?;
    assert_eq!(report["changed_rows"], 1);
    assert_eq!(report["labels_changed"], 0);
    assert_eq!(compare(&spec, &plan, &alt, &base, false)?["changed"], 0);
    assert!(
        compare(
            &spec,
            &plan,
            &[Row {
                tokens: 3,
                ..row([1., 2.])
            }],
            &base,
            true
        )
        .is_err()
    );
    let ner = model(Task::Ner);
    let plan = corpus(json!([{"text":"李"}]), &ner)?;
    let base = [tagged(0, 3, "PER", 1.)];
    let alt = [tagged(0, 3, "PER", 0.9)];
    for (rows, changed, f1) in [(&alt, 0, 1.), (&[row([])], 1, 0.)] {
        let diff = compare(&ner, &plan, rows, &base, true)?;
        assert_eq!(diff["changed_rows"], 1);
        assert_eq!(diff["spans"]["changed"], changed);
        assert_eq!(diff["spans"]["f1"], f1);
    }
    assert_eq!(
        compare(&ner, &plan, &alt, &base, false)?["vs_rten"]["changed"],
        0
    );
    Ok(())
}

#[test]
fn ranking_uses_source_order_for_tied_scores() -> Result<()> {
    let spec = model(Task::Rerank);
    let plan = corpus(
        json!([{"text":"Q","pair":"B","score":0},{"text":"R","pair":"other","score":0},
        {"text":"Q","pair":"A","score":1}]),
        &spec,
    )?;
    let base = [row([1.]), row([2.]), row([3.])];
    let report = compare(
        &spec,
        &plan,
        &[row([3.]), row([2.]), row([3.])],
        &base,
        false,
    )?;
    assert_eq!(report["groups"], 1);
    assert_eq!(report["top1_changed"], 1);
    assert_eq!(report["positive_groups"], 1);
    assert_eq!(report["mrr"], 0.5);
    Ok(())
}

#[test]
fn ner_requires_exact_span_labels_utf8_boundaries_and_confidence() -> Result<()> {
    let spec = model(Task::Ner);
    let plan = corpus(
        json!([{"text":"🚄李明","entities":[{"label":"PER","start":4,"end":10}]}]),
        &spec,
    )?;
    let base = [tagged(4, 10, "PER", 0.9)];
    let report = compare(&spec, &plan, &[tagged(4, 10, "LOC", 0.9)], &base, false)?;
    assert_eq!(report["vs_rten"]["changed"], 1);
    assert_eq!(report["vs_rten"]["matched"], 0);
    assert_eq!(report["vs_rten"]["f1"], 0.);
    assert_eq!(report["vs_labels"]["predicted"], 1);
    assert_eq!(report["vs_labels"]["expected"], 1);
    assert_eq!(report["vs_labels"]["f1"], 0.);
    for bad in [
        tagged(1, 10, "PER", 0.9),
        tagged(4, 8, "PER", 0.9),
        tagged(4, 10, "UNK", 0.9),
        tagged(4, 10, "PER", 2.),
    ] {
        assert!(compare(&spec, &plan, &[bad], &base, false).is_err());
    }
    Ok(())
}

#[test]
fn ner_protocol_preserves_entity_scores_and_excludes_text_from_reports() -> Result<()> {
    let spec = model(Task::Ner);
    let plan = corpus(json!([{"text":"🚄李明"}]), &spec)?;
    let reply = wire(&[
        ready("rten/0.28.0"),
        json!({"event":"predictions","rows":[{
            "truncated":false,"tokens":4,"values":[],
            "entities":[{"start":4,"end":10,"label":"PER","score":0.9123456789}]
        }]}),
    ]);
    let results = predictions(&reply, "rten", &"a".repeat(64), &plan.indices, &plan.frames)?;
    assert_eq!(results.rows[0].entities[0].score, 0.9123456789);
    let report = compare(&spec, &plan, &results.rows, &results.rows, false)?;
    assert_eq!(report["vs_rten"]["f1"], 1.);
    assert_eq!(report["max_matched_score_delta"], 0.);
    assert!(report.get("vs_labels").is_none());
    assert!(!report.to_string().contains("李明"));
    Ok(())
}

#[test]
fn commands_use_the_checked_in_catalog_and_reject_existing_reports() -> Result<()> {
    let mut args = super::Inputs {
        worker: "worker".into(),
        model_dir: "models".into(),
        model: "chinese-ner".into(),
        corpus: "test".into(),
        backends: None,
        output: None,
    };
    let (spec, backends) = args.validate()?;
    assert_eq!(spec.task, Task::Ner);
    assert_eq!(backends, ["rten", "rten_parallel", "specialized"]);
    let temp = tempfile::tempdir()?;
    let output = temp.path().join("report.json");
    std::fs::write(&output, b"existing")?;
    args.output = Some(output.clone());
    assert!(args.validate().is_err());
    assert!(args.report(&json!({}), &json!({})).is_err());
    assert_eq!(std::fs::read(output)?, b"existing");
    Ok(())
}
