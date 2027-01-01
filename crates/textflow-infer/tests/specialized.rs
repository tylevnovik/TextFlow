//! Offline comparisons against the default RTen worker. Keep all workers
//! sequential, including for the 585 MB model. Never fetch or install weights.
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};
use textflow_models::{Model, Task, model};
use textflow_neural::{Backend, Input, PROTOCOL, Prediction, Reply};

fn infer(m: &Model, backend: Backend, threads: &str, frames: &[Value]) -> Vec<Vec<Prediction>> {
    let directory = std::env::var_os("TEXTFLOW_MODEL_DIR")
        .expect("set TEXTFLOW_MODEL_DIR to a provisioned, verified model library");
    let mut child = Command::new(env!("CARGO_BIN_EXE_textflow-infer"))
        .args([
            "--model",
            &m.id,
            "--backend",
            backend.name(),
            "--threads",
            threads,
        ])
        .env("TEXTFLOW_MODEL_DIR", directory)
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("RTEN_NUM_THREADS", threads)
        .env("RAYON_NUM_THREADS", threads)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let out = std::thread::scope(|scope| {
        // Drain predictions while sending subsequent requests, including on
        // Windows where a single embedding batch can fill the pipe.
        scope.spawn(move || {
            for frame in frames {
                writeln!(stdin, "{frame}").unwrap();
            }
        });
        child.wait_with_output().unwrap()
    });
    let stdout = std::str::from_utf8(&out.stdout).unwrap();
    let mut lines = stdout
        .lines()
        .map(|s| serde_json::from_str::<Reply>(s).unwrap());
    let Some(Reply::Ready {
        protocol,
        engine,
        fingerprint,
    }) = lines.next()
    else {
        panic!("{} {backend:?} startup failed: {stdout}", m.id);
    };
    assert_eq!(protocol, PROTOCOL);
    assert_eq!(fingerprint, m.fingerprint());
    assert!(backend.accepts_model(&engine, &m.id, &m.precision));
    if backend.specialized() {
        let precision = if m.precision == "int8" || backend.requantizes(&m.id) {
            "int8-token"
        } else {
            "fp32"
        };
        assert!(
            engine.split('+').any(|tag| tag == precision),
            "{} expected {precision} in {engine}",
            m.id
        );
    }
    let results = lines
        .enumerate()
        .map(|(i, reply)| {
            let compact = frames[i].get("vectors").is_some();
            match &reply {
                Reply::Predictions { .. } => assert!(!compact),
                Reply::Vectors { dimensions, .. } => {
                    assert!(compact);
                    assert_eq!(*dimensions, m.dimensions);
                }
                Reply::Error { message } => panic!("{} {backend:?}: {message}", m.id),
                Reply::Ready { .. } | Reply::GpuReady { .. } => {
                    panic!("unexpected second handshake")
                }
            }
            reply.into_predictions().unwrap()
        })
        .collect::<Vec<_>>();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(results.len(), frames.len());
    results
}

fn single(text: &str) -> Input {
    Input {
        text: text.into(),
        ..Input::default()
    }
}

fn pair(text: &str, other: &str) -> Input {
    Input {
        pair: Some(other.into()),
        ..single(text)
    }
}

fn samples(m: &Model) -> Vec<Input> {
    match m.task {
        Task::Embedding => vec![
            Input {
                query: true,
                ..single("新能源汽车电池技术研究")
            },
            single("新能源汽车动力电池技术的新进展"),
            single("锅包肉做法"),
            single("🚄 Multilingual 研究 2026"),
        ],
        Task::Ner => vec![
            single("李明在北京大学工作，张伟住在上海。"),
            single("   🚄李明从北京出发，到达上海。  "),
            single("A\u{301}lice和李明都在北京大学工作。"),
            single("我在北京住，北京的天气不错。"),
        ],
        Task::Sentiment => vec![
            single("这家餐厅很好吃，服务热情，太棒了！"),
            single("这个产品太糟糕了，服务很差，非常失望。"),
        ],
        Task::ZeroShot => vec![
            pair("一只猫坐在沙发上。", "一只猫坐在沙发上。"),
            pair("一只猫坐在沙发上。", "这只猫是黄色的。"),
            pair(
                "A cat is sitting on the sofa.",
                "There is no cat in the room.",
            ),
        ],
        Task::Rerank => vec![
            pair("中国的首都是哪里？", "中国的首都是北京。"),
            pair("中国的首都是哪里？", "苹果是一种很甜的水果。"),
        ],
        Task::Speech | Task::Acceleration => unreachable!(),
    }
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum()
}

fn check_shape(m: &Model, inputs: &[Input], rows: &[Prediction]) {
    assert_eq!(rows.len(), inputs.len(), "{}", m.id);
    for (item, row) in inputs.iter().zip(rows) {
        assert!((1..=m.max_tokens).contains(&row.tokens));
        assert!(row.values.iter().all(|x| x.is_finite()));
        if row.truncated {
            assert!(row.values.is_empty() && row.entities.is_empty());
        } else if m.task == Task::Ner {
            assert!(row.values.is_empty());
            for e in &row.entities {
                assert!(e.start < e.end && item.text.get(e.start..e.end).is_some());
                assert!((0.0..=1.0).contains(&e.score));
                assert!(m.labels.contains(&format!("B-{}", e.label)));
            }
        } else {
            assert!(row.entities.is_empty());
            assert_eq!(row.values.len(), m.dimensions);
            if m.task == Task::Embedding {
                assert!((1. - dot(&row.values, &row.values)).abs() < 2e-5);
            }
        }
    }
}

fn check_semantics(m: &Model, inputs: &[Input], rows: &[Prediction]) {
    let score = |i: usize| rows[i].values.as_slice();
    let best = |i: usize| {
        score(i)
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0
    };
    match m.task {
        Task::Embedding => assert!(
            dot(score(0), score(1)) > dot(score(0), score(2)),
            "{}",
            m.id
        ),
        Task::Sentiment => assert_eq!([best(0), best(1)], [1, 0]),
        Task::ZeroShot => assert_eq!([best(0), best(1), best(2)], [0, 1, 2]),
        Task::Rerank => assert!(score(0)[0] > score(1)[0]),
        Task::Ner => {
            for (i, word, tag) in [
                (0, "北京大学", "ORG"),
                (1, "李明", "PER"),
                (2, "李明", "PER"),
                (3, "北京", "LOC"),
            ] {
                for (offset, _) in inputs[i].text.match_indices(word) {
                    assert!(
                        rows[i].entities.iter().any(|entity| entity.start == offset
                            && entity.end == offset + word.len()
                            && entity.label == tag),
                        "missing {tag} at row {i} byte {offset}"
                    );
                }
            }
        }
        Task::Speech | Task::Acceleration => unreachable!(),
    }
}

fn compare(m: &Model, backend: Backend, rows: &[Prediction], base: &[Prediction]) {
    assert_eq!(rows.len(), base.len());
    for (row, expected) in rows.iter().zip(base) {
        assert_eq!(
            (row.tokens, row.truncated),
            (expected.tokens, expected.truncated)
        );
        if row.truncated {
            continue;
        }
        if m.precision == "fp32" && !backend.requantizes(&m.id) {
            assert!(
                row.values
                    .iter()
                    .zip(&expected.values)
                    .all(|(x, y)| (x - y).abs() < 1e-4),
                "{} FP32 drifted",
                m.id
            );
        }
        if m.task == Task::Embedding {
            let cosine = dot(&row.values, &expected.values);
            let floor = if backend.requantizes(&m.id) {
                0.99
            } else {
                0.90
            };
            assert!(cosine >= floor, "{} {backend:?} cosine {cosine}", m.id);
        }
    }
}

#[test]
#[ignore = "requires the eight verified models in TEXTFLOW_MODEL_DIR"]
fn cpu_models_match_rten_on_mixed_and_overflow_frames() {
    for id in [
        "bge-small-zh-v1.5",
        "bge-small-zh-v1.5-int8",
        "multilingual-e5-small",
        "chinese-ner",
        "chinese-sentiment-bert",
        "mmarco-reranker",
        "minilm-xnli",
        "bge-m3",
    ] {
        let m = model(id).unwrap();
        let mut input = samples(m);
        let ordinary = input.len();
        let long = if m.id == "bge-m3" {
            "\u{fdfa}".repeat(513)
        } else {
            "人 ".repeat(600)
        };
        input.push(Input {
            text: long,
            ..input[0].clone()
        });
        input.push(input[0].clone());
        let frame = json!({"items": input});
        let base = infer(m, Backend::Rten, "3", std::slice::from_ref(&frame)).remove(0);
        check_shape(m, &input, &base);
        assert!(base[ordinary].truncated);
        assert_eq!(base.iter().filter(|p| p.truncated).count(), 1);
        check_semantics(m, &input, &base);
        let mut backends = vec![Backend::RtenParallel, Backend::Specialized];
        if Backend::SpecializedQ8.requantizes(&m.id) {
            backends.push(Backend::SpecializedQ8);
        }
        for backend in backends {
            let mut result = infer(m, backend, "3", &[frame.clone(), frame.clone()]);
            let rows = result.remove(0);
            check_shape(m, &input, &rows);
            check_semantics(m, &input, &rows);
            compare(m, backend, &rows, &base);
            assert!(
                json!(rows) == json!(result[0]),
                "{} {backend:?} repeated frame changed",
                m.id
            );
            if backend == Backend::RtenParallel {
                assert!(
                    json!(rows) == json!(base),
                    "{} changed batch semantics",
                    m.id
                );
            } else {
                // A cache hit should not depend on the other items that shared a
                // batch when it was written. Check single-row inference and the
                // same mixed frame with a different Rayon thread count.
                let mut frames = input[..ordinary]
                    .iter()
                    .map(|item| json!({"items": [item]}))
                    .collect::<Vec<_>>();
                frames.push(frame.clone());
                let mut serial = infer(m, backend, "1", &frames);
                assert!(
                    json!(rows) == json!(serial.pop().unwrap()),
                    "{} {backend:?} thread count changed predictions",
                    m.id
                );
                assert!(serial.iter().all(|row| row.len() == 1));
                assert!(
                    json!(&rows[..ordinary])
                        == json!(serial.into_iter().flatten().collect::<Vec<_>>())
                        && json!(rows[0]) == json!(rows[ordinary + 1]),
                    "{} {backend:?} neighboring inputs changed predictions",
                    m.id
                );
            }
        }
    }
}

#[test]
#[ignore = "requires the eight verified models in TEXTFLOW_MODEL_DIR"]
fn exact_token_limits_allow_the_last_row_and_skip_only_oversized_inputs() {
    // For the pinned tokenizers, each "a " adds one token. The offset
    // includes the model's prefix, special tokens, and a second "a" for
    // paired models. An oversized item must not consume a neighbor's slot.
    for (id, limit, offset) in [
        ("bge-small-zh-v1.5", 512, 2),
        ("bge-small-zh-v1.5-int8", 512, 2),
        ("multilingual-e5-small", 512, 5),
        ("chinese-ner", 512, 2),
        ("chinese-sentiment-bert", 256, 2),
        ("mmarco-reranker", 512, 5),
        ("minilm-xnli", 512, 5),
        ("bge-m3", 2048, 3),
    ] {
        let m = model(id).unwrap();
        let item = |tokens| {
            let text = "a ".repeat(tokens - offset);
            if matches!(m.task, Task::Rerank | Task::ZeroShot) {
                pair(&text, "a")
            } else {
                single(&text)
            }
        };
        let short = item(offset + 1);
        let inputs = [item(limit + 1), item(limit), item(limit + 1), short.clone()];
        let frames = [json!({"items": inputs}), json!({"items": [short]})];
        for backend in [Backend::Rten, Backend::Specialized, Backend::SpecializedQ8] {
            if backend == Backend::SpecializedQ8 && !backend.requantizes(id) {
                continue;
            }
            let result = infer(m, backend, "4", &frames);
            let rows = &result[0];
            check_shape(m, &inputs, rows);
            assert_eq!(rows[1].tokens, limit, "{id} {backend:?}");
            assert_eq!(rows[3].tokens, offset + 1);
            assert_eq!(
                rows.iter().map(|r| r.truncated).collect::<Vec<_>>(),
                [true, false, true, false],
                "{id} {backend:?}"
            );
            assert!(json!(&rows[3..]) == json!(result[1]), "{id} {backend:?}");
        }
    }
}

#[test]
#[ignore = "requires BGE INT8 and MiniLM XNLI in TEXTFLOW_MODEL_DIR"]
fn independent_batches_recover_source_order_without_combining_quantization_ranges() {
    for id in ["bge-small-zh-v1.5-int8", "minilm-xnli"] {
        let m = model(id).unwrap();
        let mut rows = samples(m);
        if m.task == Task::Embedding {
            rows.push(single(&"人 ".repeat(600)));
        }
        let batches = vec![
            json!({"items": &rows[..1]}),
            json!({"items": &rows[1..]}),
            json!({"items": rows.iter().rev().collect::<Vec<_>>()}),
        ];
        let base = infer(m, Backend::Rten, "3", &batches)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let mut specialized = None;
        for backend in [
            Backend::RtenParallel,
            Backend::Specialized,
            Backend::SpecializedQ8,
        ] {
            let mut frames = batches.clone();
            frames.push(json!({"batches": batches}));
            if m.task == Task::Embedding {
                frames.push(json!({"vectors": {"batches": batches}}));
            }
            let mut results = infer(m, backend, "3", &frames);
            if m.task == Task::Embedding {
                let compact = results.pop().unwrap();
                assert!(
                    json!(compact) == json!(results.last().unwrap()),
                    "{backend:?} {id} compact reply changed vectors or truncation metadata"
                );
            }
            let together = results.pop().unwrap();
            let separate = results.into_iter().flatten().collect::<Vec<_>>();
            assert!(
                json!(together) == json!(separate),
                "{backend:?} {id} reordered or merged batches"
            );
            if backend == Backend::RtenParallel {
                assert!(
                    json!(together) == json!(base),
                    "{id} changed quantization ranges"
                );
            } else if backend == Backend::Specialized {
                specialized = Some(json!(together));
            } else if backend.requantizes(id) {
                // XNLI's opt-in INT8 path can change FP32 logits. Its
                // entailment, neutral and contradiction examples must still
                // classify correctly when sent as independent batches.
                compare(m, backend, &together, &base);
                check_semantics(m, &rows, &together[..rows.len()]);
            } else {
                assert!(
                    specialized.as_ref() == Some(&json!(together)),
                    "{id} unexpectedly changed with specialized_q8"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires BGE INT8 and MiniLM XNLI in TEXTFLOW_MODEL_DIR"]
fn changing_group_widths_keep_the_original_batches_on_one_pool() {
    // A short tail, a skipped row and reused wide groups change which lanes
    // can work. Compare the full rows, including metadata, to a serial oracle.
    for id in ["bge-small-zh-v1.5-int8", "minilm-xnli"] {
        let m = model(id).unwrap();
        let mut rows = samples(m);
        if m.task == Task::Embedding {
            rows.insert(1, single(&"人 ".repeat(600)));
        }
        let batches: Vec<_> = (0..8)
            .map(|i| {
                let n = 1 + i % rows.len();
                json!({"items": rows.iter().cycle().skip(i).take(n).collect::<Vec<_>>()})
            })
            .collect();
        let serial = infer(m, Backend::Rten, "1", &batches);
        let sizes = [1, 4, 2, 8, 3, 1, 8];
        let frames: Vec<_> = sizes
            .iter()
            .map(|&n| json!({"batches": &batches[..n]}))
            .collect();
        for width in ["1", "3", "6"] {
            let actual = infer(m, Backend::RtenParallel, width, &frames);
            assert_eq!(actual.len(), frames.len());
            for (n, result) in sizes.into_iter().zip(&actual) {
                let expected: Vec<_> = serial[..n].iter().flatten().collect();
                assert!(
                    json!(result) == json!(expected),
                    "{id}, {width} threads, {n} batches"
                );
            }
        }
    }
}

fn try_probe_gpu(m: &Model) -> bool {
    let Ok(directory) = std::env::var("TEXTFLOW_MODEL_DIR") else {
        return false;
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_textflow-infer"))
        .args([
            "--model",
            &m.id,
            "--backend",
            Backend::SpecializedGpu.name(),
            "--threads",
            "1",
        ])
        .env("TEXTFLOW_MODEL_DIR", directory)
        .env("TOKENIZERS_PARALLELISM", "false")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = stdout.lines().next()
        && let Ok(Reply::Ready { engine, .. }) = serde_json::from_str::<Reply>(line)
    {
        assert!(out.status.success());
        assert!(Backend::SpecializedGpu.accepts(&engine));
        if std::env::var("TEXTFLOW_GPU_FORCE_TILED").as_deref() == Ok("1") {
            assert_eq!(Backend::SpecializedGpu.gpu_precision(&engine), Some("fp32"));
        }
        eprintln!("Vulkan engine verified: {engine}");
        return true;
    }
    eprintln!(
        "no usable Vulkan GPU for specialized_gpu test ({stdout} {}); skipping",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

fn gpu_available() -> bool {
    if !try_probe_gpu(model("bge-small-zh-v1.5").unwrap()) {
        assert_ne!(
            std::env::var("TEXTFLOW_TEST_VULKAN").as_deref(),
            Ok("1"),
            "Vulkan test requested but no usable device or model was found"
        );
        return false;
    }
    true
}

#[test]
#[ignore = "requires the eight verified models in TEXTFLOW_MODEL_DIR and a Vulkan GPU"]
fn gpu_models_match_rten_on_mixed_and_overflow_frames() {
    if !gpu_available() {
        return;
    }
    for id in [
        "bge-small-zh-v1.5",
        "bge-small-zh-v1.5-int8",
        "multilingual-e5-small",
        "chinese-ner",
        "chinese-sentiment-bert",
        "mmarco-reranker",
        "minilm-xnli",
        "bge-m3",
    ] {
        let m = model(id).unwrap();
        let mut input = samples(m);
        let ordinary = input.len();
        let long = if m.id == "bge-m3" {
            "\u{fdfa}".repeat(513)
        } else {
            "人 ".repeat(600)
        };
        input.push(Input {
            text: long,
            ..input[0].clone()
        });
        input.push(input[0].clone());
        let frame = json!({"items": input});
        let base = infer(m, Backend::Rten, "3", std::slice::from_ref(&frame)).remove(0);
        check_shape(m, &input, &base);
        assert!(base[ordinary].truncated);
        check_semantics(m, &input, &base);

        let mut result = infer(
            m,
            Backend::SpecializedGpu,
            "3",
            &[frame.clone(), frame.clone()],
        );
        let rows = result.remove(0);
        check_shape(m, &input, &rows);
        check_semantics(m, &input, &rows);
        assert_eq!(rows.len(), base.len());
        for (row, expected) in rows.iter().zip(&base) {
            assert_eq!(
                (row.tokens, row.truncated),
                (expected.tokens, expected.truncated),
                "{id} token/truncation mismatch"
            );
            if row.truncated {
                continue;
            }
            if m.task == Task::Embedding {
                let cosine = dot(&row.values, &expected.values);
                let floor = if m.precision == "fp32" { 0.999 } else { 0.90 };
                assert!(cosine >= floor, "{id} specialized_gpu cosine {cosine}");
            }
        }
        assert!(
            json!(rows) == json!(result[0]),
            "{id} specialized_gpu repeated frame changed"
        );

        let mut frames = input[..ordinary]
            .iter()
            .map(|item| json!({"items": [item]}))
            .collect::<Vec<_>>();
        frames.push(frame.clone());
        let mut serial = infer(m, Backend::SpecializedGpu, "1", &frames);
        assert!(
            json!(rows) == json!(serial.pop().unwrap()),
            "{id} specialized_gpu thread count changed predictions"
        );
        assert!(
            json!(&rows[..ordinary]) == json!(serial.into_iter().flatten().collect::<Vec<_>>())
                && json!(rows[0]) == json!(rows[ordinary + 1]),
            "{id} specialized_gpu neighboring inputs changed predictions"
        );

        let batches = vec![json!({"items": &input[..1]}), json!({"items": &input[1..]})];
        let mut gframes = batches.clone();
        gframes.push(json!({"batches": batches}));
        if m.task == Task::Embedding {
            gframes.push(json!({"vectors": {"batches": batches}}));
        }
        let mut gres = infer(m, Backend::SpecializedGpu, "3", &gframes);
        if m.task == Task::Embedding {
            let compact = gres.pop().unwrap();
            assert!(
                json!(compact) == json!(gres.last().unwrap()),
                "{id} specialized_gpu compact reply mismatch"
            );
        }
        let together = gres.pop().unwrap();
        let separate = gres.into_iter().flatten().collect::<Vec<_>>();
        assert!(
            json!(together) == json!(separate),
            "{id} specialized_gpu grouped batches mismatch"
        );
    }
}

#[test]
#[ignore = "requires BGE Small in TEXTFLOW_MODEL_DIR and a Vulkan GPU"]
fn gpu_models_restore_order_across_three_waves_and_reuse_grown_buffers() {
    if !gpu_available() {
        return;
    }
    let model = model("bge-small-zh-v1.5").unwrap();
    let input: Vec<_> = (0..96)
        .map(|i| {
            let n = if matches!(i, 2 | 42 | 87) {
                550
            } else {
                380 + i % 11
            };
            single(&format!("{} 第{i}句", "人 ".repeat(n)))
        })
        .collect();
    let batches: Vec<_> = input
        .chunks(12)
        .map(|items| json!({"items": items}))
        .collect();
    let short = json!({"items": [&input[0], &input[2]]});
    let mut frames = vec![short.clone()];
    frames.extend(batches.iter().cloned());
    frames.push(json!({"batches": batches}));
    frames.push(json!({"vectors": {"batches": batches}}));
    frames.push(short);
    let mut results = infer(model, Backend::SpecializedGpu, "3", &frames);
    let after = results.pop().unwrap();
    let compact = results.pop().unwrap();
    let together = results.pop().unwrap();
    let before = results.remove(0);
    let separate: Vec<_> = results.into_iter().flatten().collect();
    check_shape(model, &input, &together);
    assert_eq!(together.iter().filter(|row| row.truncated).count(), 3);
    let tokens: usize = together
        .iter()
        .filter(|r| !r.truncated)
        .map(|r| r.tokens)
        .sum();
    // Even the largest supported wave (16,384 tokens) must reuse slot zero.
    assert!(tokens > 2 * 16_384, "only {tokens} non-truncated tokens");
    assert!(
        json!(before) == json!(after),
        "small request changed after scratch growth"
    );
    assert!(
        json!(together) == json!(separate),
        "wave boundaries changed predictions"
    );
    assert!(
        json!(compact) == json!(separate),
        "compact multi-wave reply changed"
    );
}
