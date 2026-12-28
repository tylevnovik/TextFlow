use super::*;
use textflow_neural::Entity;

#[test]
fn pairs_require_two_nonblank_texts_and_keep_order() -> Result<()> {
    for model in ["minilm-xnli", "mmarco-reranker"] {
        let opt = options(&["--model", model])?;
        let raw = "{\"text\":\" 原文 \",\"pair\":\"假设\"}\n\n{\"text\":\"a\",\"pair\":\"b\"}";
        let corpus = corpus::parse(raw.as_bytes(), &opt)?;
        assert_eq!((corpus.texts, corpus.skipped), (2, 1));
        let batch: Batch = serde_json::from_slice(&corpus.frames[0].bytes)?;
        assert_eq!(batch.items[0].text, " 原文 ");
        assert_eq!(batch.items[0].pair.as_deref(), Some("假设"));
        assert_eq!(batch.items[1].pair.as_deref(), Some("b"));
        for bad in [
            "plain text",
            r#"{"text":"a"}"#,
            r#"{"text":"a","pair":" "}"#,
            r#"{"text":" ","pair":"b"}"#,
            r#"{"text":"a","pair":"b","query":true}"#,
            r#"{"text":"a","pair":"b","extra":1}"#,
        ] {
            assert!(corpus::parse(bad.as_bytes(), &opt).is_err());
        }
    }
    Ok(())
}

#[test]
fn logits_are_finite_and_match_task_shape_without_l2_constraint() -> Result<()> {
    for (model, dims) in [
        ("chinese-sentiment-bert", 2),
        ("minilm-xnli", 3),
        ("mmarco-reranker", 1),
    ] {
        let opt = options(&["--model", model, "--repeats", "1"])?;
        let mut good = Prediction {
            tokens: 5,
            values: vec![-3.5; dims],
            ..Default::default()
        };
        let reply = json!({"event":"predictions","rows":[good]});
        let raw = if model == "chinese-sentiment-bert" {
            "original"
        } else {
            r#"{"text":"a","pair":"b"}"#
        };
        let (report, _) = simulate_with(&opt, raw.as_bytes(), &[ready(), reply.clone(), reply])?;
        assert!(report["max_abs_l2_error"].is_null());
        assert_eq!(report["dimensions"], dims);
        good.values[0] = f32::INFINITY;
        assert!(protocol::validate(&good, &opt, None).is_err());
        good.values[0] = 1.;
        good.values.pop();
        assert!(protocol::validate(&good, &opt, None).is_err());
    }
    Ok(())
}

#[test]
fn ner_checks_byte_offsets_labels_and_confidence_for_each_grouped_text() -> Result<()> {
    let opt = options(&[
        "--model",
        "chinese-ner",
        "--backend",
        "specialized",
        "--batch",
        "1",
        "--group",
        "2",
        "--repeats",
        "1",
    ])?;
    let entity = Entity {
        start: 0,
        end: 6,
        label: "LOC".into(),
        score: 0.9,
    };
    let good = Prediction {
        tokens: 5,
        entities: vec![entity.clone()],
        ..Default::default()
    };
    let empty = Prediction {
        tokens: 3,
        ..Default::default()
    };
    let handshake = ready_with(&format!(
        "{}+int8-token+rten-i8",
        opt.backend.cache_namespace()
    ));
    let reply = json!({"event":"predictions","rows":[empty,good]});
    let (report, _) = simulate_with(
        &opt,
        "a\n北京".as_bytes(),
        &[handshake.clone(), reply.clone(), reply.clone()],
    )?;
    assert_eq!(report["task"], "ner");
    assert!(report["max_abs_l2_error"].is_null());
    assert!(simulate_with(&opt, "北京\na".as_bytes(), &[handshake, reply]).is_err());
    for bad in [
        Entity {
            end: 1,
            ..entity.clone()
        },
        Entity {
            start: 6,
            ..entity.clone()
        },
        Entity {
            label: "missing".into(),
            ..entity.clone()
        },
        Entity {
            score: 1.1,
            ..entity.clone()
        },
        Entity {
            score: f32::NAN,
            ..entity
        },
    ] {
        let row = Prediction {
            entities: vec![bad],
            ..good.clone()
        };
        assert!(protocol::validate(&row, &opt, Some("北京")).is_err());
    }
    Ok(())
}
