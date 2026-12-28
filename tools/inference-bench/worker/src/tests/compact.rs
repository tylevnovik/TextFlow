use super::*;
use textflow_neural::{Reply, VectorRequest};

fn vectors(count: usize) -> Value {
    let row = Prediction {
        tokens: 5,
        values: vec![0.6, 0.8],
        ..Default::default()
    };
    serde_json::to_value(Reply::pack_vectors(vec![row; count], 2).unwrap()).unwrap()
}

#[test]
fn compact_is_only_for_opted_in_embedding_backends() -> Result<()> {
    for engine in Backend::ALL {
        let flag = ["--backend", engine.name()];
        assert_eq!(options(&flag)?.compact(), engine.grouped());
        assert!(!options(&["--plain", "--backend", engine.name()])?.compact());
        for model in [
            "chinese-ner",
            "chinese-sentiment-bert",
            "minilm-xnli",
            "mmarco-reranker",
        ] {
            assert!(!options(&["--backend", engine.name(), "--model", model])?.compact());
        }
    }
    assert!(options(&["--plain", "--plain"]).is_err());
    assert!(options(&["--plain", "true"]).is_err());
    Ok(())
}

#[test]
fn compact_groups_include_singletons_and_keep_all_batch_boundaries() -> Result<()> {
    for group in ["1", "2"] {
        let mut opt = options(&[
            "--backend",
            "specialized",
            "--group",
            group,
            "--batch",
            "2",
            "--repeats",
            "1",
        ])?;
        opt.model.dimensions = 2;
        let mut replies = vec![ready_with(&format!(
            "{}+fp32+rten-f32",
            opt.backend.cache_namespace()
        ))];
        let sizes = if group == "1" {
            vec![2, 2, 1]
        } else {
            vec![4, 1]
        };
        for _ in 0..2 {
            replies.extend(sizes.iter().copied().map(vectors));
        }
        let (report, wire) = simulate_with(&opt, b"a\nb\nc\nd\ne", &replies)?;
        assert_eq!(report["reply_format"], "f32_le_base64");
        assert_eq!(report["frames_per_pass"], sizes.len());
        assert_eq!(report["batches_per_pass"], 3);
        assert_eq!(report["last_batch"], 1);
        assert_eq!(report["tokens"], 25);
        let mut sizes_on_wire = vec![];
        for line in std::str::from_utf8(&wire)?.lines() {
            let req: VectorRequest = serde_json::from_str(line)?;
            assert!(req.vectors.valid());
            sizes_on_wire.extend(req.vectors.batches.iter().map(|b| b.items.len()));
        }
        assert_eq!(sizes_on_wire, [2, 2, 1, 2, 2, 1]);
    }
    Ok(())
}

#[test]
fn refuses_wrong_formats_bad_payloads_and_ambiguous_requests() -> Result<()> {
    let mut opt = options(&["--backend", "rten_parallel", "--repeats", "1"])?;
    opt.model.dimensions = 2;
    let ready = ready_with("rten_parallel/0.28.0+pack");
    let run = |opt: &Options, payload: Value| {
        simulate_with(opt, b"a", &[ready.clone(), payload.clone(), payload])
    };
    run(&opt, vectors(1))?;
    assert!(run(&opt, rows(1)).is_err());
    for (key, value) in [
        ("dimensions", json!(3)),
        ("values", json!("bad")),
        ("entities", json!([])),
    ] {
        let mut invalid = vectors(1);
        invalid[key] = value;
        assert!(run(&opt, invalid).is_err());
    }
    let mut invalid = vectors(1);
    invalid["rows"][0]["values"] = json!([1.]);
    assert!(run(&opt, invalid).is_err());
    opt.plain = true;
    assert!(run(&opt, vectors(1)).is_err());
    let mixed = json!({"vectors":{"batches":[{"items":[{"text":"a"}]}]},"items":[]});
    assert!(serde_json::from_value::<VectorRequest>(mixed).is_err());
    Ok(())
}
