//! Real local model smoke tests. No network calls and no writes to a project.
use std::io::Write;
use std::process::{Command, Stdio};
use textflow_neural::{Batch, FRAME_BYTES, Input, MAX_BATCH, PROTOCOL, Prediction, Reply};

fn cli(id: &str, backend: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_textflow-infer"));
    command
        .args(["--model", id, "--backend", backend, "--threads", "4"])
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("RTEN_NUM_THREADS", "4")
        .env("RAYON_NUM_THREADS", "4")
        // The worker must not use an environment-provided runtime library.
        .env("ORT_DYLIB_PATH", "not-an-onnx-runtime.dll");
    command
}

fn verify(id: &str, backend: &str, items: Vec<Input>) -> Vec<Prediction> {
    let root = std::env::var_os("TEXTFLOW_MODEL_DIR")
        .expect("Set TEXTFLOW_MODEL_DIR to a verified offline model directory");
    let meta = textflow_models::model(id).unwrap();
    let mut child = cli(id, backend)
        .env("TEXTFLOW_MODEL_DIR", &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let size = items.len();
    // Prove a malformed request does not poison the next valid frame.
    stdin.write_all(b"{invalid}\n").unwrap();
    serde_json::to_writer(
        &mut stdin,
        &Batch {
            items: vec![Input::default(); MAX_BATCH + 1],
        },
    )
    .unwrap();
    stdin.write_all(b"\n").unwrap();
    let batch = Batch { items };
    serde_json::to_writer(&mut stdin, &batch).unwrap();
    stdin.write_all(b"\r\n").unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{id}/{backend} failed: {text} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut messages = text
        .lines()
        .map(|s| serde_json::from_str::<Reply>(s).unwrap());
    match messages.next().unwrap() {
        Reply::Ready {
            protocol,
            engine,
            fingerprint,
        } => {
            assert_eq!(protocol, PROTOCOL);
            assert!(engine.starts_with(&format!("{backend}/")));
            assert_eq!(meta.fingerprint(), fingerprint);
        }
        other => panic!("expected ready, received {other:?}"),
    }
    for _ in 0..2 {
        assert!(matches!(messages.next(), Some(Reply::Error { .. })));
    }
    let rows = match messages.next().unwrap() {
        Reply::Predictions { rows } => rows,
        other => panic!("expected predictions, received {other:?}"),
    };
    assert!(messages.next().is_none());
    assert_eq!(rows.len(), size);
    // Compare the worker's manual overflow handling with the tokenizer's
    // ordinary paired template. Count non-padding tokens including prefixes.
    // The worker can run offline with an empty user library. The integration
    // test executable lives in a different directory, so resolve the bundled
    // reference relative to the worker, not relative to the test runner.
    let user_path = std::path::PathBuf::from(&root)
        .join(id)
        .join("tokenizer.json");
    let path = if user_path.is_file() {
        user_path
    } else {
        std::path::Path::new(env!("CARGO_BIN_EXE_textflow-infer"))
            .parent()
            .unwrap()
            .join(textflow_models::BUNDLED_DIR)
            .join(id)
            .join("tokenizer.json")
    };
    let mut tokenizer = tokenizers::Tokenizer::from_file(path).unwrap();
    tokenizer.with_padding(None);
    tokenizer.with_truncation(None).unwrap();
    for (row, item) in rows.iter().zip(&batch.items) {
        let prefix = if item.query {
            &meta.query_prefix
        } else {
            &meta.document_prefix
        };
        let text = format!("{prefix}{}", item.text);
        let direct = match item.pair.as_deref() {
            Some(pair) => tokenizer.encode((text.as_str(), pair), true),
            None => tokenizer.encode(text.as_str(), true),
        }
        .unwrap();
        assert_eq!(row.tokens, direct.len().min(meta.max_tokens), "{id}");
        assert_eq!(
            row.truncated,
            direct.len() > meta.max_tokens.min(2048),
            "{id}"
        );
        if row.truncated {
            assert!(
                row.values.is_empty() && row.entities.is_empty(),
                "{id} returned a partial prediction"
            );
        } else if meta.task != textflow_models::Task::Ner {
            assert_eq!(row.values.len(), meta.dimensions);
        }
        assert!(row.values.iter().all(|x| x.is_finite()));
        for entity in &row.entities {
            assert!(entity.start < entity.end && item.text.get(entity.start..entity.end).is_some());
            assert!((0.0..=1.0).contains(&entity.score));
        }
    }
    rows
}

fn input(text: &str) -> Input {
    Input {
        text: text.into(),
        ..Default::default()
    }
}
fn pair(text: &str, second: &str) -> Input {
    Input {
        text: text.into(),
        pair: Some(second.into()),
        query: false,
    }
}

fn check_catalog(backend: &str) {
    for id in [
        "bge-small-zh-v1.5",
        "bge-small-zh-v1.5-int8",
        "multilingual-e5-small",
        "bge-m3",
    ] {
        let expected = textflow_models::model(id).unwrap().dimensions;
        let rows = verify(
            id,
            backend,
            vec![
                Input {
                    query: true,
                    ..input("新能源汽车电池技术研究")
                },
                input("新能源汽车动力电池技术的新进展"),
                input("锅包肉做法"),
            ],
        );
        assert!(
            rows.iter()
                .all(|r| r.values.len() == expected && !r.truncated)
        );
        let dot = |i: usize, j: usize| -> f32 {
            rows[i]
                .values
                .iter()
                .zip(&rows[j].values)
                .map(|(x, y)| x * y)
                .sum()
        };
        for i in 0..rows.len() {
            assert!((dot(i, i) - 1.).abs() < 1e-4);
        }
        assert!(
            dot(0, 1) > dot(0, 2),
            "{id} gave an unrelated passage higher relevance"
        );
    }
    let cases = [
        ("李明在北京大学工作，张伟住在上海。", "北京大学", "ORG"),
        ("   🚄李明从北京出发，到达上海。  ", "李明", "PER"),
        ("上海的 Apple 公司和微软公司达成协议。", "Apple 公司", "ORG"),
        ("A\u{301}lice和李明都在北京大学工作。", "李明", "PER"),
        ("👩🏽‍🔬在北京工作，李明住在上海。", "上海", "LOC"),
        ("张三去了New York，然后去了上海。", "New York", "LOC"),
        ("我在北京住，北京的天气不错。", "北京", "LOC"),
    ];
    let rows = verify(
        "chinese-ner",
        backend,
        cases.iter().map(|(s, ..)| input(s)).collect(),
    );
    for (row, (text, word, label)) in rows.iter().zip(cases) {
        for (start, _) in text.match_indices(word) {
            assert!(
                row.entities.iter().any(|e| {
                    e.start == start && e.end == start + word.len() && e.label == label
                }),
                "{backend}: {text} missing {word} at {start}: {:?}",
                row.entities
            );
        }
    }
    let rows = verify(
        "chinese-sentiment-bert",
        backend,
        vec![
            input("这家餐厅很好吃，服务热情，太棒了！"),
            input("这个产品太糟糕了，服务很差，非常失望。"),
        ],
    );
    assert!(rows[0].values[1] > rows[0].values[0] && rows[1].values[0] > rows[1].values[1]);
    let premise = "一只猫坐在沙发上。";
    let english = "A cat is sitting on the sofa.";
    let meta = textflow_models::model("minilm-xnli").unwrap();
    assert_eq!(meta.labels, ["entailment", "neutral", "contradiction"]);
    assert_eq!(meta.precision, "fp32", "use the stable NLI export");
    let rows = verify(
        "minilm-xnli",
        backend,
        vec![
            pair(premise, premise),
            pair(premise, "这只猫是黄色的。"),
            pair(premise, "房间里没有猫。"),
            pair(english, "There is a cat on a sofa."),
            pair(english, "The cat is yellow."),
            pair(english, "There is no cat in the room."),
        ],
    );
    let winner = |i: usize| {
        rows[i]
            .values
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap()
            .0
    };
    assert_eq!(
        (0..6).map(winner).collect::<Vec<_>>(),
        [0, 1, 2, 0, 1, 2],
        "NLI label ordering changed"
    );
    let alone = verify("minilm-xnli", backend, vec![pair(premise, premise)]);
    assert!(
        alone[0]
            .values
            .iter()
            .zip(&rows[0].values)
            .all(|(x, y)| (x - y).abs() < 1e-3),
        "NLI unstable across batches"
    );
    let query = "中国的首都是哪里？";
    let rows = verify(
        "mmarco-reranker",
        backend,
        vec![
            pair(query, "中国的首都是北京。"),
            pair(query, "苹果是一种很甜的水果。"),
        ],
    );
    assert!(rows[0].values[0] > rows[1].values[0]);
}

#[test]
fn model_identifiers_never_resolve_as_external_paths() {
    for id in [
        "../../no-such-file.onnx",
        "http://127.0.0.1/model",
        "untested.dll",
    ] {
        let out = cli(id, "rten").output().unwrap();
        assert!(!out.status.success());
        assert!(matches!(
            serde_json::from_slice::<Reply>(&out.stdout).unwrap(),
            Reply::Error { .. }
        ));
    }
}

#[cfg(all(windows, target_env = "msvc", debug_assertions))]
#[test]
#[ignore = "requires the verified BGE-M3 model"]
fn largest_debug_graph_reaches_ready_even_with_closed_input() {
    let model = textflow_models::model("bge-m3").unwrap();
    for backend in [
        textflow_neural::Backend::Rten,
        textflow_neural::Backend::RtenParallel,
    ] {
        let output = cli(&model.id, backend.name())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} startup failed ({}) {} {}",
            backend.name(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let reply: Reply = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            matches!(reply, Reply::Ready { protocol: PROTOCOL, engine, fingerprint }
            if backend.accepts_model(&engine, &model.id, &model.precision)
                && fingerprint == model.fingerprint())
        );
    }
}

#[test]
#[ignore = "needs local chinese-ner model"]
fn malformed_or_oversized_frames_cannot_trigger_partial_inference() {
    assert!(std::env::var_os("TEXTFLOW_MODEL_DIR").is_some());
    for payload in [
        br#"{"items":[{"text":"partial"}]}"#.to_vec(),
        vec![b'x'; FRAME_BYTES + 1],
    ] {
        let mut child = cli("chinese-ner", "rten")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&payload).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(!result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        let frames = text
            .lines()
            .map(|line| serde_json::from_str::<Reply>(line).unwrap())
            .collect::<Vec<_>>();
        assert!(matches!(
            frames.as_slice(),
            [Reply::Ready { .. }, Reply::Error { .. }]
        ));
    }
}

#[test]
#[ignore = "requires eight local models (bundled or user) and acceleration for optional backends"]
fn verified_models() {
    let backend = std::env::var("TEXTFLOW_INFER_TEST_BACKEND").unwrap_or_else(|_| "rten".into());
    check_catalog(&backend);
    let long = "人".repeat(511);
    let rows = verify(
        "bge-small-zh-v1.5",
        &backend,
        vec![input(&long), input(&"人".repeat(510)), input("短文")],
    );
    assert!(rows[0].truncated && rows[0].tokens == 512);
    assert!(!rows[1].truncated && rows[1].tokens == 512);
    assert!(!rows[2].truncated && rows[2].tokens == 4);
    let paired = verify(
        "minilm-xnli",
        &backend,
        vec![pair(&"视觉".repeat(1100), "文本与技术有关。")],
    );
    assert!(paired[0].truncated && paired[0].tokens == 512);
    // NFKC expands this ligature to four tokens in the registered tokenizer.
    // Neither the 2k safety case nor model overflow may allocate attention.
    let rows = verify(
        "bge-m3",
        &backend,
        vec![
            input("保留这条输入"),
            input(&"\u{fdfa}".repeat(513)),
            input(&"\u{fdfa}".repeat(2048)),
            input("后一条输入"),
        ],
    );
    assert!(!rows[0].truncated && !rows[3].truncated);
    assert!(rows[1].truncated && (2049..8192).contains(&rows[1].tokens));
    assert!(rows[2].truncated && rows[2].tokens == 8192);
    let rows = verify(
        "chinese-sentiment-bert",
        &backend,
        vec![
            input("服务很好。"),
            input(&"人".repeat(255)),
            input("服务糟糕。"),
        ],
    );
    assert!(rows[1].truncated && rows[1].tokens == 256);
    assert!(rows[0].values[1] > rows[0].values[0] && rows[2].values[0] > rows[2].values[1]);
}
