use super::*;
use textflow_neural::BatchGroup;

#[test]
fn backend_and_group_limits_are_enforced_before_launch() -> Result<()> {
    for backend in Backend::ALL {
        assert_eq!(options(&["--backend", backend.name()])?.backend, backend);
        let grouped = |batch, group| {
            options(&[
                "--backend",
                backend.name(),
                "--batch",
                batch,
                "--group",
                group,
            ])
        };
        assert!(grouped("64", "1").is_ok());
        assert_eq!(grouped("16", "8").is_ok(), backend.grouped());
        assert_eq!(grouped("64", "2").is_ok(), backend.grouped());
        for (batch, group) in [("1", "0"), ("1", "9"), ("17", "8"), ("64", "3")] {
            assert!(grouped(batch, group).is_err());
        }
    }
    Ok(())
}

#[test]
fn one_reply_per_frame_preserves_batches_and_singleton_tail() -> Result<()> {
    let mut opt = options(&[
        "--backend",
        "specialized_q8",
        "--plain",
        "--batch",
        "2",
        "--group",
        "2",
        "--repeats",
        "1",
    ])?;
    opt.model.dimensions = 2;
    let handshake = ready_with(&format!(
        "{}+int8-token+rten-i8",
        opt.backend.cache_namespace()
    ));
    let raw = b"a\nb\nc\nd\ne";
    let (report, wire) = simulate_with(
        &opt,
        raw,
        &[handshake.clone(), rows(4), rows(1), rows(4), rows(1)],
    )?;
    assert_eq!(report["backend"], "specialized_q8");
    assert_eq!(report["reply_format"], "json");
    assert_eq!(report["source_precision"], "fp32");
    assert_eq!(report["precision"], "int8");
    assert_eq!(report["activation_quantization"], "per_token");
    assert_eq!(report["group"], 2);
    assert_eq!(report["batches_per_pass"], 3);
    assert_eq!(report["frames_per_pass"], 2);
    assert_eq!(report["last_batch"], 1);
    assert_eq!(report["tokens"], 25);
    let frames: Vec<_> = std::str::from_utf8(&wire)?.lines().collect();
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0..2], frames[2..4]);
    let group: BatchGroup = serde_json::from_str(frames[0])?;
    assert!(group.valid());
    assert_eq!(group.batches.len(), 2);
    assert_eq!(group.batches[0].items[1].text, "b");
    assert_eq!(group.batches[1].items[0].text, "c");
    let tail: Batch = serde_json::from_str(frames[1])?;
    assert_eq!(tail.items[0].text, "e");
    assert!(simulate_with(&opt, raw, &[handshake, rows(2)]).is_err());
    assert!(simulate_with(&opt, raw, &[ready()]).is_err());
    Ok(())
}

#[test]
fn grouped_tail_keeps_its_short_last_batch() -> Result<()> {
    for (backend, mode) in [
        ("specialized", "per_token"),
        ("rten_parallel", "onnx_dynamic"),
    ] {
        let mut opt = options(&[
            "--backend",
            backend,
            "--plain",
            "--model",
            "bge-small-zh-v1.5-int8",
            "--batch",
            "2",
            "--group",
            "4",
            "--repeats",
            "1",
        ])?;
        opt.model.dimensions = 2;
        let handshake = if opt.backend.specialized() {
            ready_with(&format!(
                "{}+int8-token+rten-i8",
                opt.backend.cache_namespace()
            ))
        } else {
            ready_with("rten_parallel/0.28.0+pack")
        };
        let (report, wire) = simulate_with(&opt, b"a\nb\nc", &[handshake, rows(3), rows(3)])?;
        assert_eq!(report["precision"], "int8");
        assert_eq!(report["source_precision"], "int8");
        assert_eq!(report["activation_quantization"], mode);
        assert_eq!(report["frames_per_pass"], 1);
        assert_eq!(report["batches_per_pass"], 2);
        assert_eq!(report["last_batch"], 1);
        let first = std::str::from_utf8(&wire)?.lines().next().unwrap();
        let group: BatchGroup = serde_json::from_str(first)?;
        assert_eq!(group.batches[0].items.len(), 2);
        assert_eq!(group.batches[1].items.len(), 1);
    }
    Ok(())
}

#[test]
fn specialized_requires_matching_revision_cpu_and_precision() -> Result<()> {
    let mut opt = options(&["--backend", "specialized", "--repeats", "1", "--plain"])?;
    opt.model.dimensions = 2;
    let namespace = opt.backend.cache_namespace();
    let run = |name: &str| simulate_with(&opt, b"a", &[ready_with(name), rows(1), rows(1)]);
    let (report, _) = run(&format!("{namespace}+fp32+rten-f32"))?;
    assert_eq!(report["precision"], "fp32");
    assert_eq!(report["activation_quantization"], "none");
    for bad in [
        "specialized/2+fp32+rten-f32".to_owned(),
        "specialized/99+other-cpu+fp32+rten-f32".to_owned(),
        format!("{namespace}+int8-token+rten-i8"),
        format!("{namespace}+fp32+"),
    ] {
        assert!(run(&bad).is_err());
    }
    let (report, _) = run(&format!("{namespace}+fp32+avx512f"))?;
    assert_eq!(report["precision"], "fp32");
    Ok(())
}

#[test]
fn specialized_gpu_requires_matching_revision_and_kernel() -> Result<()> {
    let mut opt = options(&["--backend", "specialized_gpu", "--repeats", "1", "--plain"])?;
    opt.model.dimensions = 2;
    let namespace = opt.backend.cache_namespace();
    let run = |name: &str| simulate_with(&opt, b"a", &[ready_with(name), rows(1), rows(1)]);
    for (ok, precision) in [("+fp16+vk-coop", "fp16"), ("+fp32+vk-tiled", "fp32")] {
        let (report, _) = run(&format!("{namespace}{ok}"))?;
        assert_eq!(report["precision"], precision);
        assert_eq!(report["activation_quantization"], "none");
    }
    for bad in [
        "specialized_gpu/99+fp16+vk-coop".to_owned(),
        format!("{namespace}+fp16+other"),
        format!("{namespace}+fp16+"),
    ] {
        assert!(run(&bad).is_err());
    }
    Ok(())
}
