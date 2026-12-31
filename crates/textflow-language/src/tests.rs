use super::*;
use models::{Model, Task};
use std::path::Path;
#[derive(Default)]
struct Fake {
    current: Option<Task>,
    max_chars: Option<usize>,
    group_size: usize,
    inferences: usize,
    gpu: Option<(&'static str, &'static str)>,
    active: bool,
}
impl Runtime for Fake {
    fn group_size(&self) -> usize {
        self.group_size.max(1)
    }
    fn start(&mut self, spec: &Model, _: &Check<'_>) -> Result<String> {
        self.current = Some(spec.task);
        self.active = true;
        Ok(match self.gpu {
            Some((kernel, _)) => format!("{}+{kernel}", Backend::SpecializedGpu.cache_namespace()),
            None => "fixture/1".into(),
        })
    }
    fn gpu_profile(&self) -> Option<&str> {
        self.gpu.map(|(_, profile)| profile)
    }
    fn predict(&mut self, items: &[Input], _: &Check<'_>) -> Result<Vec<Prediction>> {
        self.inferences += items.len();
        Ok(items
            .iter()
            .map(|x| {
                let mut p = Prediction {
                    tokens: x.text.chars().count() + 2,
                    truncated: self.max_chars.is_some_and(|n| {
                        let part = if self.current == Some(Task::Rerank) {
                            x.pair.as_deref().unwrap()
                        } else {
                            &x.text
                        };
                        part.chars().count() > n
                    }),
                    ..Default::default()
                };
                if p.truncated {
                    return p;
                }
                match self.current.unwrap() {
                    Task::Embedding => {
                        let mut v = vec![0.; 512];
                        v[usize::from(x.text.contains('水'))] = 1.;
                        p.values = v;
                    }
                    Task::Sentiment => p.values = vec![-1., 1.],
                    Task::Ner => {
                        if let Some(start) = x.text.find("张三") {
                            p.entities.push(textflow_neural::Entity {
                                start,
                                end: start + "张三".len(),
                                label: "PER".into(),
                                score: 0.9,
                            });
                        }
                    }
                    Task::ZeroShot => {
                        p.values = if x.pair.as_ref().unwrap().contains("环境") {
                            vec![3., 0., -1.]
                        } else {
                            vec![0., 2., 0.]
                        }
                    }
                    Task::Rerank => {
                        p.values = vec![if x.pair.as_ref().unwrap().contains("河流") {
                            2.
                        } else {
                            0.
                        }]
                    }
                    #[allow(unreachable_patterns)]
                    _ => panic!("unexpected task"),
                }
                p
            })
            .collect())
    }
    fn finish(&mut self) {
        self.active = false;
    }
}
fn doc<'a>(id: &'a str, text: &'a str) -> Document<'a> {
    Document {
        id,
        title: id,
        text,
        tokens: &[],
        year: Some(2025),
        institution: "",
        kind: "",
        discipline: "",
        research_group: "",
    }
}
fn test_run(plan: &Plan, docs: &[Document], f: &mut Fake, path: Option<&Path>) -> Result<Output> {
    analyze(
        plan,
        docs,
        f,
        Context {
            cache: path,
            refresh: None,
            tokenize: &|s| vec![s.into()],
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )
}
fn plan() -> Plan {
    Plan {
        embedding: Some(Default::default()),
        ..Default::default()
    }
}
#[test]
fn runtime_and_plan_must_agree_before_opening_a_cache() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("untouched.db");
    let mut runtime = Local::new(2, Backend::Rten);
    let mut p = plan();
    p.backend = Backend::SpecializedQ8;
    let result = analyze(
        &p,
        &[doc("x", "文本向量")],
        &mut runtime,
        Context {
            cache: Some(&path),
            refresh: None,
            tokenize: &|s| vec![s.into()],
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    );
    assert!(result.is_err_and(|e| e.to_string().contains("引擎不一致")));
    assert!(!path.exists());
    assert_ne!(
        Fake::default().cache_namespace(Backend::Rten)?,
        runtime.cache_namespace(Backend::Rten)?
    );
    Ok(())
}

#[test]
fn fp32_reuse_is_per_input_and_preserves_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("embedding.db");
    let mut f = Fake::default();
    let p = plan();
    let mut rows = [doc("a", "这是水"), doc("b", "测试"), doc("c", "这是水")];
    let one = test_run(&p, &rows, &mut f, Some(&file))?;
    assert_eq!(f.inferences, 2);
    assert!(!f.active);
    let two = test_run(&p, &rows, &mut f, Some(&file))?;
    assert_eq!(one.tables, two.tables);
    assert_eq!(two.details["batches"][0]["cache_hits"], 2);
    rows[1] = doc("b", "第二版");
    let three = test_run(&p, &rows, &mut f, Some(&file))?;
    let vectors = &three.tables["semantic_embedding"];
    assert_eq!(vectors[1]["snippet"], "第二版");
    assert_eq!(vectors[1]["input_digest"], input_digest("第二版"));
    assert_eq!(vectors[2]["input_digest"], vectors[0]["input_digest"]);
    for (i, row) in vectors.iter().enumerate() {
        assert_eq!(row["document_order"], i + 1);
        assert_eq!(row["vector_order"], i + 1);
    }
    assert_eq!(f.inferences, 3);
    Ok(())
}
#[test]
fn gpu_cache_tracks_the_live_kernel_and_driver_even_on_full_hits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("embedding.db");
    let mut f = Fake::default();
    let mut p = plan();
    p.backend = Backend::SpecializedGpu;
    let rows = [doc("a", "这是水"), doc("b", "测试")];
    for (kernel, driver, precision, hits) in [
        ("fp16+vk-coop", "a1", "fp16", 0),
        ("fp16+vk-coop", "a1", "fp16", 2),
        ("fp32+vk-tiled", "a1", "fp32", 0),
        ("fp32+vk-tiled", "a1", "fp32", 2),
        ("fp32+vk-tiled", "a2", "fp32", 0),
        ("fp16+vk-coop", "a1", "fp16", 2),
    ] {
        f.gpu = Some((kernel, driver));
        let out = test_run(&p, &rows, &mut f, Some(&file))?;
        let audit = &out.details["batches"][0];
        assert_eq!(audit["cache_hits"], hits);
        assert_eq!(audit["precision"], precision);
        assert_eq!(audit["gpu_profile"], driver);
        assert_eq!(audit["engine"].is_null(), hits != 0);
        assert!(audit["cache_engine"].as_str().unwrap().ends_with(kernel));
        assert!(!f.active);
    }
    assert_eq!(f.inferences, 6);
    f.gpu = Some(("fp16+vk-tiled", "a1"));
    assert!(test_run(&p, &rows, &mut f, Some(&file)).is_err());
    assert_eq!(f.inferences, 6);
    assert!(!f.active);
    Ok(())
}

#[test]
fn quantized_cache_requires_the_whole_batch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cache.db");
    let mut f = Fake::default();
    let mut p = plan();
    p.embedding.as_mut().unwrap().model = "bge-small-zh-v1.5-int8".into();
    let mut data = [doc("one", "目标"), doc("two", "另一内容")];
    test_run(&p, &data, &mut f, Some(&path))?;
    test_run(&p, &data, &mut f, Some(&path))?;
    assert_eq!(f.inferences, 2);
    data[1] = doc("two", "修改");
    test_run(&p, &data, &mut f, Some(&path))?;
    assert_eq!(f.inferences, 4);
    Ok(())
}

#[test]
fn parallel_rten_groups_keep_threads_busy_under_the_row_limit() -> Result<()> {
    let rows: Vec<_> = (0..256).map(|i| format!("测试文本{i:03}")).collect();
    let docs: Vec<_> = rows.iter().map(|s| doc(s, s)).collect();
    let mut p = plan();
    let mut f = Fake {
        group_size: 6,
        ..Default::default()
    };
    for (backend, batch_size, groups) in [
        (Backend::Rten, 32, 8),
        (Backend::RtenParallel, 32, 3),
        (Backend::Specialized, 32, 2),
        (Backend::RtenParallel, 16, 3),
        (Backend::RtenParallel, 64, 2),
    ] {
        p.backend = backend;
        p.batch_size = batch_size;
        let out = test_run(&p, &docs, &mut f, None)?;
        let batch = &out.details["batches"][0];
        assert_eq!(batch["batches"], docs.len() / batch_size);
        assert_eq!(batch["groups"], groups, "{backend:?}, batch {batch_size}");
    }
    Ok(())
}

#[test]
fn grouped_inference_restores_duplicate_rows_and_keeps_cache_policies_separate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("group.db");
    let mut f = Fake {
        group_size: 3,
        ..Default::default()
    };
    let mut p = plan();
    p.embedding.as_mut().unwrap().model = "bge-small-zh-v1.5-int8".into();
    p.batch_size = 2;
    let mut docs = [
        doc("1", "长文本有水"),
        doc("2", "甲"),
        doc("3", "长文本有水"),
        doc("4", "二字"),
        doc("5", "短"),
        doc("6", "水资源"),
    ];
    let base = test_run(&p, &docs, &mut f, Some(&path))?;
    p.backend = Backend::RtenParallel;
    let fast = test_run(&p, &docs, &mut f, Some(&path))?;
    assert_eq!(base.tables, fast.tables);
    let batch = &fast.details["batches"][0];
    assert_eq!(batch["repeated"], 1);
    assert_eq!(batch["batches"], 3);
    assert_eq!(batch["groups"], 1);
    assert_eq!(batch["cache_hits"], 0);
    assert_eq!(batch["cache_policy"], "batch");
    docs[1] = doc("2", "乙");
    let repeat = test_run(&p, &docs, &mut f, Some(&path))?;
    assert_eq!(repeat.details["batches"][0]["cache_hits"], 3);
    assert_eq!(f.inferences, 12);
    p.backend = Backend::Specialized;
    let token = test_run(&p, &docs, &mut f, Some(&path))?;
    assert_eq!(token.tables, repeat.tables);
    assert_eq!(token.details["batches"][0]["cache_policy"], "item");
    assert_eq!(token.details["batches"][0]["precision"], "int8");
    assert_eq!(
        token.details["batches"][0]["activation_quantization"],
        "per_token"
    );
    assert_eq!(f.inferences, 17);
    p.batch_size = 3;
    docs[1] = doc("2", "丙");
    let hit = test_run(&p, &docs, &mut f, Some(&path))?;
    assert_eq!(hit.details["batches"][0]["cache_hits"], 4);
    assert_eq!(f.inferences, 18);
    Ok(())
}

#[test]
fn explicit_bge_requantization_cannot_reuse_fp32_vectors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fp32.db");
    let mut f = Fake::default();
    let mut p = plan();
    let docs = [doc("x", "文本向量")];
    for b in [Backend::Rten, Backend::Specialized, Backend::SpecializedQ8] {
        p.backend = b;
        let result = test_run(&p, &docs, &mut f, Some(&path))?;
        let batch = &result.details["batches"][0];
        assert_eq!(batch["weight_precision"], "fp32");
        assert_eq!(
            batch["precision"],
            if b == Backend::SpecializedQ8 {
                "int8"
            } else {
                "fp32"
            }
        );
        assert_eq!(batch["cache_hits"], 0);
        let again = test_run(&p, &docs, &mut f, Some(&path))?;
        assert_eq!(again.details["batches"][0]["cache_hits"], 1);
        assert_eq!(again.details["batches"][0]["groups"], 0);
    }
    assert_eq!(f.inferences, 3);
    Ok(())
}
#[test]
fn bound_models_cover_every_launched_operator_and_share_xnli() -> Result<()> {
    let mut p = Plan {
        query: "水".into(),
        rerank: true,
        sentiment: true,
        ner: true,
        labels: vec!["机械".into(), "环境".into()],
        stance: "谈论环境问题".into(),
        ..plan()
    };
    p.analysis.search = true;
    p.bind()?;
    let expected = [
        "bge-small-zh-v1.5",
        "mmarco-reranker",
        "chinese-sentiment-bert",
        "chinese-ner",
        "minilm-xnli",
    ];
    assert_eq!(p.required(), expected);
    assert_eq!(p.model_versions.len(), expected.len());
    assert_eq!(p.model_for_operator("semantic_search"), None);
    let out = test_run(
        &p,
        &[doc("a", "张三提到水环境")],
        &mut Fake::default(),
        None,
    )?;
    let mut actual = Vec::new();
    for batch in out.details["batches"].as_array().unwrap() {
        let id = batch["model"].as_str().unwrap();
        assert_eq!(batch["model_sha256"], p.model_versions[id]);
        if !actual.contains(&id) {
            actual.push(id);
        }
    }
    assert_eq!(actual, expected);
    for key in ["semantic_zero_shot", "semantic_stance"] {
        assert_eq!(
            out.details[key]["model"],
            p.model_for_operator(key).unwrap()
        );
    }
    Ok(())
}

#[test]
fn classification_uses_task_heads_and_offsets() -> Result<()> {
    let docs = [doc("a", "🙂张三提到环境"), doc("b", "")];
    let p = Plan {
        ner: true,
        sentiment: true,
        labels: vec!["机械".into(), "环境".into()],
        stance: "谈论环境问题".into(),
        ..Default::default()
    };
    let out = test_run(&p, &docs, &mut Fake::default(), None)?;
    assert_eq!(out.tables["semantic_ner"][0]["start_byte"], 4);
    assert_eq!(out.tables["semantic_ner"][0]["entity"], "张三");
    assert_eq!(out.tables["semantic_sentiment"][0]["sentiment"], "正向");
    assert_eq!(out.tables["semantic_zero_shot"][0]["label"], "环境");
    assert_eq!(out.tables["semantic_stance"][0]["stance"], "支持");
    assert_eq!(out.details["semantic_ner"]["empty_documents"], 1);
    Ok(())
}
#[test]
fn classification_input_window_scores_and_margin_are_reproducible() -> Result<()> {
    let body = "背景第一句。第二句！\n我完全赞同，应当取消停车收费。";
    let text = format!("案例 E\n\n{body}");
    let docs = [Document {
        title: "案例 E",
        ..doc("a", &text)
    }];
    let plan = Plan {
        stance: "应当取消停车收费。".into(),
        stance_options: Classification {
            source: ClassificationSource::Body,
            unit: Unit::Sentence,
            min_margin: 1.0,
        },
        sentiment: true,
        sentiment_options: Classification {
            source: ClassificationSource::Title,
            ..Default::default()
        },
        labels: vec!["机械".into(), "环境".into()],
        ..Default::default()
    };
    let out = test_run(&plan, &docs, &mut Fake::default(), None)?;
    let row = &out.tables["semantic_stance"][0];
    assert_eq!(row["input_digest"], input_digest(body));
    assert_eq!(row["input_source"], "body");
    assert_eq!(row["windows"], 3);
    let windows: Vec<WindowEvidence> =
        serde_json::from_str(row["window_evidence"].as_str().unwrap())?;
    assert_eq!(
        &body[windows[2].start_byte..windows[2].end_byte],
        "我完全赞同，应当取消停车收费。"
    );
    let weight = windows.iter().map(|w| w.chars).sum::<usize>() as f32;
    for (i, column) in ["entailment", "neutral", "contradiction"]
        .iter()
        .enumerate()
    {
        let mean = windows
            .iter()
            .map(|w| w.scores[i] * w.chars as f32)
            .sum::<f32>()
            / weight;
        assert!((row[column].as_f64().unwrap() - f64::from(mean)).abs() < 1e-6);
    }
    assert_eq!(row["stance"], "待确认");
    assert_eq!(row["model_label"], "未表明");
    assert_eq!(row["withheld_reason"], "前两名分差低于阈值");
    assert_eq!(out.details["semantic_stance"]["low_confidence"], 1);
    assert_eq!(
        out.tables["semantic_sentiment"][0]["input_digest"],
        input_digest("案例 E")
    );
    assert_eq!(
        out.tables["semantic_zero_shot"][0]["input_digest"],
        input_digest(&text)
    );
    assert!((score_margin(&[0.4663423, 0.0688756, 0.46478215]) - 0.00156015).abs() < 1e-6);
    assert_eq!(score_margin(&[0.5, 0.5]), 0.);
    assert_eq!(withheld_reason(0.8, 0.2, 0.8, 0.2), "");
    assert_eq!(
        ClassificationSource::Body.input("案例 E", "案例 E 不是标题\n下一行"),
        "案例 E 不是标题\n下一行"
    );
    assert_eq!(
        ClassificationSource::Body.input("案例 E", "案例 E\r\n\r\n正文"),
        "正文"
    );
    Ok(())
}
#[test]
fn classification_retries_produce_ordered_evidence_covering_every_nonspace() -> Result<()> {
    let text = "这很长的一篇🙂标题。\n还有一行。";
    let p = Plan {
        labels: vec!["科技".into(), "教育".into(), "环境".into()],
        zero_shot_options: Classification {
            unit: Unit::Paragraph,
            ..Default::default()
        },
        ..Default::default()
    };
    let out = test_run(
        &p,
        &[doc("a", text)],
        &mut Fake {
            max_chars: Some(4),
            ..Default::default()
        },
        None,
    )?;
    let r = &out.tables["semantic_zero_shot"][0];
    let windows: Vec<WindowEvidence> =
        serde_json::from_str(r["window_evidence"].as_str().unwrap())?;
    assert!(windows.iter().all(|w| w.chars <= 4 && w.scores.len() == 3));
    assert_eq!(
        windows
            .iter()
            .map(|w| &text[w.start_byte..w.end_byte])
            .collect::<String>(),
        text.replace('\n', "")
    );
    assert!(
        (f64::from(windows[0].probabilities(true)[2]) - r["model_score"].as_f64().unwrap()).abs()
            < 1e-6
    );
    Ok(())
}
#[test]
fn confidence_checks_preserve_scores_and_filter_entity_mentions() -> Result<()> {
    let docs = [doc("a", "🙂张三提到环境")];
    let mut p = Plan {
        ner: true,
        sentiment: true,
        labels: vec!["机械".into(), "环境".into()],
        stance: "谈论环境问题".into(),
        ..Default::default()
    };
    let run = |p: &Plan| test_run(p, &docs, &mut Fake::default(), None);
    let original = run(&p)?;
    p.entity_types = vec!["PER".into()];
    p.ner_min_confidence = 0.9;
    p.sentiment_min_confidence = 1.;
    p.zero_shot_min_confidence = 1.;
    p.stance_min_confidence = 1.;
    let marked = run(&p)?;
    assert_eq!(
        marked.tables["semantic_ner"],
        original.tables["semantic_ner"]
    );
    assert_eq!(marked.details["semantic_ner"]["low_confidence"], 0);
    for (op, label, score) in [
        ("semantic_sentiment", "sentiment", "positive_score"),
        ("semantic_zero_shot", "label", "label_scores"),
        ("semantic_stance", "stance", "entailment"),
    ] {
        let row = &marked.tables[op][0];
        assert_eq!(row[label], "待确认");
        assert_eq!(row[score], original.tables[op][0][score]);
        assert_eq!(marked.details[op]["low_confidence"], 1);
    }
    p.ner_min_confidence = 0.91;
    p.stance_min_confidence = 0.5;
    let filtered = run(&p)?;
    assert!(filtered.tables["semantic_ner"].is_empty());
    assert_eq!(filtered.details["semantic_ner"]["low_confidence"], 1);
    assert_eq!(filtered.tables["semantic_stance"][0]["stance"], "支持");
    assert_eq!(filtered.tables["semantic_zero_shot"][0]["label"], "待确认");
    p.entity_types = vec!["LOC".into()];
    let filtered = run(&p)?;
    assert!(filtered.tables["semantic_ner"].is_empty());
    assert_eq!(filtered.details["semantic_ner"]["excluded_types"], 1);
    assert_eq!(filtered.details["semantic_ner"]["low_confidence"], 0);
    Ok(())
}

#[test]
fn output_filters_validate_before_loading_any_model_and_omit_defaults() -> Result<()> {
    let original = serde_json::to_value(plan())?;
    for key in [
        "rerank_limit",
        "entity_types",
        "ner_min_confidence",
        "sentiment_min_confidence",
        "stance_min_confidence",
        "zero_shot_min_confidence",
    ] {
        assert!(original.get(key).is_none(), "unexpected default {key}");
    }
    for invalid in [
        json!({"ner":true,"entity_types":["OTHER"]}),
        json!({"ner":true,"entity_types":["PER","PER"]}),
        json!({"sentiment":true,"entity_types":["ORG"]}),
        json!({"sentiment":true,"sentiment_min_confidence":1.01}),
        json!({"ner":true,"ner_min_confidence":-0.1}),
        json!({"ner":true,"stance_min_confidence":0.1}),
        json!({"ner":true,"stance_options":{"unit":"sentence"}}),
        json!({"stance":"观点","stance_options":{"min_margin":1.001}}),
        json!({"labels":["待确认","环境"],"zero_shot_options":{"min_margin":0.5}}),
        json!({"labels":["待确认","环境"],"zero_shot_min_confidence":0.5}),
        json!({"embedding":{},"rerank_limit":1}),
        json!({"embedding":{},"rerank":true,"query":"a","analysis":{"search":true},"rerank_limit":257}),
    ] {
        assert!(
            serde_json::from_value::<Plan>(invalid.clone())?
                .validate()
                .is_err(),
            "{invalid}"
        );
    }
    Ok(())
}

#[test]
fn rerank_limit_applies_after_scoring_and_allows_empty_search_results() -> Result<()> {
    let mut p = plan();
    p.analysis.search = true;
    p.analysis.search_limit = 2;
    p.analysis.search_min_similarity = 1.;
    p.query = "流域".into();
    p.rerank = true;
    p.rerank_limit = 1;
    let docs = [doc("a", "山脉"), doc("b", "河流"), doc("c", "高原")];
    let out = test_run(&p, &docs, &mut Fake::default(), None)?;
    assert_eq!(out.tables["semantic_search"].len(), 2);
    assert_eq!(out.tables["semantic_rerank"].len(), 1);
    assert_eq!(out.tables["semantic_rerank"][0]["doc_id"], "b");
    assert_eq!(out.tables["semantic_rerank"][0]["first_rank"], 2);
    assert_eq!(out.tables["semantic_rerank"][0]["rank"], 1);
    assert_eq!(
        out.details["analysis"]["rerank"],
        json!({"limit":1,"candidates":2,"retained":1})
    );
    p.query = "水".into();
    let out = test_run(&p, &docs, &mut Fake::default(), None)?;
    assert!(out.tables["semantic_search"].is_empty());
    assert!(out.tables["semantic_rerank"].is_empty());
    assert_eq!(out.details["analysis"]["rerank"]["retained"], 0);
    Ok(())
}

#[test]
fn sentence_search_and_reranking_propagate_original_ids() -> Result<()> {
    let mut p = plan();
    p.embedding.as_mut().unwrap().unit = Unit::Sentence;
    p.analysis.search = true;
    p.query = "水".into();
    p.rerank = true;
    let out = test_run(
        &p,
        &[doc("id", "河流。水资源。")],
        &mut Fake::default(),
        None,
    )?;
    assert_eq!(out.tables["semantic_embedding"].len(), 2);
    assert_eq!(out.tables["semantic_search"][0]["unit_id"], "id#2");
    assert_eq!(out.tables["semantic_rerank"][0]["unit_id"], "id#1");
    assert_eq!(out.tables["semantic_rerank"][0]["doc_id"], "id");
    Ok(())
}

#[test]
fn segmentation_checks_each_unit_before_tokenizing_and_recovers_after_stop() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    let mut p = plan();
    let mut runtime = Fake::default();
    for (unit, fragment) in [(Unit::Sentence, "水!"), (Unit::Paragraph, "水\n")] {
        p.embedding.as_mut().unwrap().unit = unit;
        let text = fragment.repeat(20_000);
        let docs = [doc("id", &text)];
        for (limit, expected) in [(Some(0), 0), (Some(4096), 1), (None, 128)] {
            let tokenized = AtomicUsize::new(0);
            let result = semantic::with_host_budget(limit, || {
                analyze(
                    &p,
                    &docs,
                    &mut runtime,
                    Context {
                        cache: None,
                        refresh: None,
                        tokenize: &|s| {
                            tokenized.fetch_add(1, Relaxed);
                            vec![s.to_owned()]
                        },
                        check: &|| {
                            if limit.is_none() && tokenized.load(Relaxed) != 0 {
                                anyhow::bail!("cancelled while splitting")
                            }
                            Ok(())
                        },
                        progress: &mut |_, _| {},
                    },
                )
            });
            let reason = if limit.is_some() {
                "文档向量"
            } else {
                "cancelled while splitting"
            };
            assert!(result.is_err_and(|e| e.to_string().contains(reason)));
            assert_eq!(tokenized.load(Relaxed), expected);
            assert!(!runtime.active);
            assert_eq!(runtime.inferences, 0);
        }
    }
    let docs = [doc("empty", " \n"), doc("id", " 水 \r\n\n 空气 ")];
    let out = test_run(&p, &docs, &mut runtime, None)?;
    let rows = &out.tables["semantic_embedding"];
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["unit_id"], "id#1");
    assert_eq!(rows[1]["unit_id"], "id#2");
    assert_eq!(rows[1]["start_byte"], " 水 \r\n\n ".len());
    assert_eq!(out.details["embedding"]["skipped_empty"], 1);
    let expected = semantic::Budget::new()?;
    for row in rows {
        expected.row("文本向量结果", row)?;
    }
    let audit = &out.details["embedding_budget"];
    let vector_bytes = 2 * 512 * size_of::<f32>();
    assert_eq!(audit["document_vector_bytes"], vector_bytes);
    assert_eq!(
        audit["estimate_bytes"],
        expected.audit()["estimate_bytes"].as_u64().unwrap() + vector_bytes as u64
    );
    Ok(())
}

#[test]
fn embedding_budget_counts_each_distinct_keyword_vector_once() -> Result<()> {
    let mut p = plan();
    let tokens = ["rare", "earth"].map(str::to_owned);
    let records = ["first", "second"].map(|id| Document {
        tokens: &tokens,
        ..doc(id, "rare earth")
    });
    let mut runtime = Fake::default();
    let base = test_run(&p, &records, &mut runtime, None)?;
    let vector_bytes =
        base.details["embedding"]["dimensions"].as_u64().unwrap() * size_of::<f32>() as u64;
    let initial = &base.details["embedding_budget"];
    assert_eq!(initial["document_vector_bytes"], 2 * vector_bytes);
    assert_eq!(initial["candidate_vector_bytes"], 0);
    let initial_bytes = initial["estimate_bytes"].as_u64().unwrap();

    p.analysis.keywords = true;
    for method in [
        semantic::KeywordMethod::KeyBert,
        semantic::KeywordMethod::EmbedRank,
    ] {
        p.analysis.keyword_method = method;
        let out = test_run(&p, &records, &mut runtime, None)?;
        let keywords = &out.details["analysis"]["keywords"];
        let unique = keywords["unique_candidates"].as_u64().unwrap();
        assert!(unique > 0);
        assert_eq!(keywords["comparisons"], 2 * unique);
        let budget = &out.details["embedding_budget"];
        assert_eq!(budget["candidate_vector_bytes"], unique * vector_bytes);
        let total = budget["estimate_bytes"].as_u64().unwrap();
        let expected = initial_bytes + unique * vector_bytes;
        match method {
            semantic::KeywordMethod::KeyBert => assert_eq!(total, expected),
            // Content vectors and role masks are also charged.
            semantic::KeywordMethod::EmbedRank => assert!(total > expected),
        }
        assert_eq!(
            out.tables["semantic_embedding"],
            base.tables["semantic_embedding"]
        );
    }
    Ok(())
}

#[test]
fn embedrank_reuses_vectors_across_mmr_changes_but_observes_content_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("keyword-vectors.db");
    let mut p = plan();
    p.analysis.keywords = true;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    p.analysis.mmr = true;
    p.analysis.search = true;
    p.query = "水".into();
    let tokens = ["the", "rare", "earth", "and", "水"].map(str::to_owned);
    let records = [Document {
        tokens: &tokens,
        ..doc("id", "raw document")
    }];
    let mut runtime = Fake::default();
    let cold = test_run(&p, &records, &mut runtime, Some(&path))?;
    // Document, content reference, three distinct phrases and one query.
    assert_eq!(runtime.inferences, 6);
    let row = &cold.tables["semantic_keywords"][0];
    assert_eq!(row["term"], "水");
    assert_eq!(row["score"], 1.);
    assert_eq!(row["mmr_score"], 0.7);
    assert_eq!(cold.tables["semantic_search"][0]["similarity"], 0.);
    assert_eq!(
        cold.details["analysis"]["keywords"]["content_embedding"]["encoded_units"],
        1
    );
    p.analysis.mmr_lambda = 0.25;
    let warm = test_run(&p, &records, &mut runtime, Some(&path))?;
    assert_eq!(runtime.inferences, 6);
    assert_eq!(
        warm.details["embedding_budget"],
        cold.details["embedding_budget"]
    );
    assert_eq!(warm.tables["semantic_keywords"][0]["mmr_score"], 0.25);
    assert_eq!(
        warm.tables["semantic_embedding"],
        cold.tables["semantic_embedding"]
    );
    assert_eq!(
        warm.tables["semantic_search"],
        cold.tables["semantic_search"]
    );
    let reordered = ["水", "and", "the", "rare", "earth"].map(str::to_owned);
    let changed = [Document {
        tokens: &reordered,
        ..records[0]
    }];
    p.analysis.mmr = false;
    let out = test_run(&p, &changed, &mut runtime, Some(&path))?;
    assert_eq!(runtime.inferences, 7, "only the reference text changed");
    assert!(
        out.tables["semantic_keywords"][0]
            .get("mmr_score")
            .is_none()
    );
    assert_eq!(
        out.tables["semantic_embedding"],
        cold.tables["semantic_embedding"]
    );
    Ok(())
}

#[test]
fn content_references_reuse_exact_units_split_overflow_and_skip_empty_units() -> Result<()> {
    let mut p = plan();
    p.analysis.keywords = true;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    let terms = ["水", "质"].map(str::to_owned);
    let long = ["生态", "的", "治理", "和", "城市", "与", "工业"].map(str::to_owned);
    let empty = ["the", "and", "的"].map(str::to_owned);
    let records = [
        Document {
            tokens: &terms,
            ..doc("same", "水质")
        },
        Document {
            tokens: &long,
            ..doc("long", "测试")
        },
        Document {
            tokens: &empty,
            ..doc("empty", "无")
        },
    ];
    let mut runtime = Fake {
        max_chars: Some(4),
        ..Default::default()
    };
    let out = test_run(&p, &records, &mut runtime, None)?;
    let audit = &out.details["analysis"]["keywords"];
    assert_eq!(audit["empty_documents"], 1);
    assert_eq!(audit["content_embedding"]["encoded_units"], 1);
    assert_eq!(audit["content_embedding"]["reused_units"], 1);
    assert_eq!(audit["content_embedding"]["windows"], 2);
    assert!(
        out.tables["semantic_keywords"]
            .iter()
            .all(|r| r["doc_id"] != "empty")
    );
    Ok(())
}

#[test]
fn embedrank_recovers_filtered_gaps_without_changing_the_reference_or_keybert() -> Result<()> {
    let mut p = plan();
    p.analysis.keywords = true;
    p.analysis.keyword_k = 64;
    p.analysis.candidate_limit = 256;
    let tokens = "本文 研究 城市交通 轨道交通 换乘 网络 城市 通勤 时间 公共交通 线路 密度 相关 客流 数据 用于 优化 站点 布局"
        .split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let record = Document {
        tokens: &tokens,
        ..doc(
            "A01",
            "本文研究城市交通与轨道交通的换乘网络。城市通勤时间与公共交通线路密度相关，客流数据可用于优化站点布局。",
        )
    };
    let legacy = test_run(&p, &[record], &mut Fake::default(), None)?;
    assert!(
        legacy.tables["semantic_keywords"]
            .iter()
            .any(|row| row["term"] == "网络城市")
    );
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    p.analysis.mmr = true;
    p.analysis.mmr_lambda = 0.65;
    let result = test_run(&p, &[record], &mut Fake::default(), None)?;
    let rows = &result.tables["semantic_keywords"];
    assert!(rows.iter().any(|row| row["term"] == "换乘网络"));
    assert!(rows.iter().any(|row| row["term"] == "城市通勤时间"));
    assert!(
        rows.iter()
            .all(|row| record.text.contains(row["term"].as_str().unwrap()))
    );
    assert_eq!(
        legacy.tables["semantic_embedding"],
        result.tables["semantic_embedding"]
    );
    let bounds = &result.details["analysis"]["keywords"]["content_embedding"]["boundaries"];
    assert_eq!(bounds["aligned_units"], 1);
    assert_eq!(bounds["gap_count"], 6);
    Ok(())
}

#[test]
fn protected_words_partial_matches_and_token_only_fallback_are_audited() -> Result<()> {
    let mut p = plan();
    p.embedding.as_mut().unwrap().source = TextSource::TitleBody;
    p.analysis.keywords = true;
    p.analysis.keyword_k = 64;
    p.analysis.candidate_limit = 256;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    let tokens = [
        "wind",
        "power",
        "solar energy",
        "grid",
        "electricity",
        "supply",
        "chain",
    ]
    .map(str::to_string);
    let record = Document {
        tokens: &tokens,
        title: "wind power solar energy grid electricity supply chain",
        ..doc("en", "WIND power and solar energy, grid power supply chain")
    };
    let run = |p: &Plan, ordered| {
        analyze_with_token_order(
            p,
            &[record],
            &mut Fake::default(),
            Context {
                cache: None,
                refresh: None,
                tokenize: &|_| unreachable!(),
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
            KeywordTagger {
                name: "test",
                role: &semantic::keyword_role,
            },
            ordered,
            &|_| tokens.len(),
        )
    };
    let output = run(&p, true)?;
    let terms = &output.tables["semantic_keywords"];
    assert_eq!(terms.len(), 9);
    for phrase in [
        "wind power",
        "solar energy",
        "grid",
        "electricity",
        "supply chain",
    ] {
        assert!(
            terms.iter().any(|r| r["term"] == phrase),
            "missing {phrase}"
        );
    }
    let detail = &output.details["analysis"]["keywords"]["content_embedding"]["boundaries"];
    assert_eq!(detail["partial_units"], 1);
    assert_eq!(detail["unmatched_tokens"], 1);
    assert_eq!(detail["gap_count"], 4);
    let unordered = run(&p, false)?;
    p.embedding.as_mut().unwrap().source = TextSource::Terms;
    let terms_only = run(&p, true)?;
    assert_eq!(
        terms_only.tables["semantic_keywords"],
        unordered.tables["semantic_keywords"]
    );
    for result in [&terms_only, &unordered] {
        let detail = &result.details["analysis"]["keywords"]["content_embedding"]["boundaries"];
        assert_eq!(detail["token_only_units"], 1);
        assert_eq!(detail["method"], "token_sequence");
        assert!(
            result.tables["semantic_keywords"]
                .iter()
                .any(|r| r["term"] == "power solar energy")
        );
    }
    Ok(())
}

#[test]
fn embedrank_ignores_only_appended_features_and_preserves_shared_vectors() -> Result<()> {
    let mut p = plan();
    p.analysis.keywords = true;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    p.analysis.keyword_k = 32;
    p.analysis.candidate_limit = 32;
    let tokens = [
        "wind_power",
        "solar",
        "energy",
        "wind_power_solar",
        "solar_energy",
    ]
    .map(str::to_owned);
    let row = Document {
        tokens: &tokens,
        ..doc("en", "wind power. solar energy")
    };
    let run = |plan: &Plan, end| {
        analyze_with_token_order(
            plan,
            &[row],
            &mut Fake::default(),
            Context {
                cache: None,
                refresh: None,
                tokenize: &|_| unreachable!(),
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
            KeywordTagger {
                name: "test",
                role: &semantic::keyword_role,
            },
            true,
            &|i| {
                assert_eq!(i, 0);
                end
            },
        )
    };
    let view = run(&p, 3)?;
    let full = run(&p, tokens.len())?;
    let terms = &view.tables["semantic_keywords"];
    assert!(terms.iter().any(|r| r["term"] == "wind_power"));
    assert!(terms.iter().any(|r| r["term"] == "solar energy"));
    assert!(
        !terms
            .iter()
            .any(|r| r["term"] == "wind_power_solar" || r["term"] == "solar_energy")
    );
    assert_eq!(
        view.tables["semantic_embedding"],
        full.tables["semantic_embedding"]
    );
    let boundaries = &view.details["analysis"]["keywords"]["content_embedding"]["boundaries"];
    assert_eq!(boundaries["excluded_appended_ngrams"], 2);
    assert_eq!(boundaries["unmatched_tokens"], 0);
    assert_eq!(boundaries["gap_count"], 1);
    assert!(run(&p, 0)?.tables["semantic_keywords"].is_empty());
    assert!(run(&p, tokens.len() + 1).is_err());
    p.embedding.as_mut().unwrap().source = TextSource::Terms;
    let from_terms = run(&p, 3)?;
    assert_eq!(
        from_terms.tables["semantic_embedding"],
        run(&p, tokens.len())?.tables["semantic_embedding"]
    );
    assert!(
        !from_terms.tables["semantic_keywords"]
            .iter()
            .any(|r| r["term"] == "wind_power_solar")
    );
    Ok(())
}

#[test]
fn long_embedrank_references_weight_the_tail_and_keep_original_boundaries() -> Result<()> {
    let mut p = plan();
    p.embedding.as_mut().unwrap().window_chars = 32;
    p.analysis.keywords = true;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    p.analysis.mmr = true;
    // The raw document spans seven windows. After removing 的, two full
    // windows map to the first axis and one half-window to the second.
    let mut tokens = vec!["的".to_owned(); 64];
    for (word, count) in [("市", 64), ("水", 16)] {
        for _ in 0..count {
            tokens.extend([word.to_owned(), "的".to_owned()]);
        }
    }
    let text = tokens.concat();
    let record = Document {
        tokens: &tokens,
        text: &text,
        ..doc("city", "")
    };
    let out = test_run(&p, &[record], &mut Fake::default(), None)?;
    assert_eq!(out.tables["semantic_embedding"][0]["windows"], 7);
    let audit = &out.details["analysis"]["keywords"];
    assert_eq!(audit["content_embedding"]["windows"], 3);
    assert_eq!(audit["retained_tokens"], 80);
    assert_eq!(audit["filtered_tokens"], 144);
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows.len(), 2, "no phrase may cross a filtered word");
    for (row, term, count) in [(&rows[0], "市", 64), (&rows[1], "水", 16)] {
        assert_eq!(row["term"], term);
        assert_eq!(row["tf"], count);
        let expected = f64::from(count) / 64.0_f64.hypot(16.);
        assert!((row["score"].as_f64().unwrap() - expected).abs() < 1e-6);
    }
    Ok(())
}

#[test]
fn keyword_units_and_tags_do_not_modify_other_semantic_rows() -> Result<()> {
    let mut p = plan();
    p.embedding.as_mut().unwrap().unit = Unit::Sentence;
    p.analysis.keywords = true;
    p.analysis.keyword_method = semantic::KeywordMethod::EmbedRank;
    p.analysis.mmr = true;
    let out = analyze_with_tagger(
        &p,
        &[doc("id", "城市的水。绿色交通。")],
        &mut Fake::default(),
        Context {
            tokenize: &|s| {
                if s.starts_with("城市") {
                    vec!["城市".into(), "的".into(), "水".into()]
                } else {
                    vec!["绿色".into(), "交通".into()]
                }
            },
            cache: None,
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
        KeywordTagger {
            name: "fixture",
            role: &|word| {
                if word == "绿色" {
                    semantic::KeywordRole::Modifier
                } else {
                    semantic::keyword_role(word)
                }
            },
        },
    )?;
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .all(|row| row["doc_id"] == "id" && row["term"] != "绿色")
    );
    assert_eq!(rows[0]["unit_id"], "id#1");
    assert_eq!(rows[0]["term"], "水");
    assert_eq!(rows[2]["unit_id"], "id#2");
    assert_eq!(rows[2]["term"], "绿色交通");
    assert_eq!(rows[2]["rank"], 1);
    assert_eq!(
        out.details["analysis"]["keywords"]["content_embedding"]["tagger"],
        "fixture"
    );
    Ok(())
}

#[test]
fn tokenizer_overflow_resplits_original_offsets_and_complete_label_groups() -> Result<()> {
    let mut p = Plan {
        ner: true,
        sentiment: true,
        labels: vec!["环境".into(), "教育".into()],
        stance: "环境".into(),
        ..plan()
    };
    p.analysis.search = true;
    p.query = "河流".into();
    p.rerank = true;
    let docs = [doc("doc", "天气很好。张三河流。")];
    let mut f = Fake {
        max_chars: Some(5),
        ..Default::default()
    };
    let output = test_run(&p, &docs, &mut f, None)?;
    assert_eq!(output.tables["semantic_embedding"][0]["windows"], 2);
    let batches = output.details["batches"].as_array().unwrap();
    assert!(
        batches
            .iter()
            .any(|b| b["truncated"] == 1 && b["inferred"] == 0)
    );
    for batch in batches {
        let accounted = ["truncated", "inferred", "repeated", "cache_hits"]
            .iter()
            .map(|k| batch[k].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(batch["inputs"], accounted);
    }
    assert_eq!(
        output.tables["semantic_ner"][0]["start_byte"],
        "天气很好。".len()
    );
    assert_eq!(output.tables["semantic_zero_shot"][0]["windows"], 2);
    assert_eq!(output.tables["semantic_zero_shot"][0]["label"], "环境");
    assert_eq!(output.tables["semantic_stance"][0]["stance"], "支持");
    assert_eq!(output.tables["semantic_rerank"][0]["snippet"], "张三河流。");
    assert_eq!(
        output.tables["semantic_rerank"][0]["match_start_byte"],
        "天气很好。".len()
    );
    assert_eq!(
        output.tables["semantic_rerank"][0]["match_end_byte"],
        docs[0].text.len()
    );
    Ok(())
}
#[test]
fn versions_and_invalid_inputs_are_rejected_before_work() -> Result<()> {
    let mut p = plan();
    p.bind()?;
    assert_eq!(p.model_versions.len(), 1);
    p.model_versions.values_mut().next().unwrap().clear();
    assert!(p.validate().is_err());
    assert!(
        Plan {
            rerank: true,
            ..plan()
        }
        .validate()
        .is_err()
    );
    assert!(
        Plan {
            stance: " ".into(),
            ..plan()
        }
        .validate()
        .is_err()
    );
    let mut f = Fake::default();
    let failed = analyze(
        &plan(),
        &[doc("1", "x")],
        &mut f,
        Context {
            cache: None,
            refresh: None,
            check: &|| anyhow::bail!("stop"),
            progress: &mut |_, _| {},
            tokenize: &|_| vec![],
        },
    );
    assert!(failed.is_err());
    assert_eq!(f.inferences, 0);
    Ok(())
}

#[derive(Default)]
struct LifecycleSpy {
    inner: Fake,
    starts: usize,
    finishes: usize,
    discards: usize,
    sessions: Vec<(Option<std::path::PathBuf>, bool)>,
    fail_after_predicts: Option<usize>,
    calls: usize,
}

impl Runtime for LifecycleSpy {
    fn group_size(&self) -> usize {
        self.inner.group_size()
    }
    fn start(&mut self, spec: &Model, check: &Check<'_>) -> Result<String> {
        self.starts += 1;
        self.inner.start(spec, check)
    }
    fn gpu_profile(&self) -> Option<&str> {
        self.inner.gpu_profile()
    }
    fn predict(&mut self, items: &[Input], check: &Check<'_>) -> Result<Vec<Prediction>> {
        self.calls += 1;
        if self.fail_after_predicts == Some(self.calls) {
            anyhow::bail!("simulated prediction failure");
        }
        self.inner.predict(items, check)
    }
    fn finish(&mut self) {
        self.finishes += 1;
        self.inner.finish();
    }
    fn discard(&mut self) {
        self.discards += 1;
        self.inner.finish();
    }
    fn configure_session(&mut self, cache_scope: Option<&Path>, full_recompute: bool) {
        self.sessions
            .push((cache_scope.map(Path::to_path_buf), full_recompute));
    }
}

#[test]
fn lifecycle_parks_on_clean_embedding_and_discards_on_switch_budget_refresh_or_error() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let cache = dir.path().join("vectors.db");
    let docs = [doc("a", "这是水")];

    // 1. 纯向量且预算充足 -> 正常 park/finish，不调用 discard。
    let mut spy = LifecycleSpy::default();
    let p_emb = plan();
    analyze(
        &p_emb,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    assert_eq!(spy.sessions, vec![(Some(cache.clone()), false)]);
    assert_eq!(spy.discards, 0);
    assert!(spy.finishes >= 1);
    assert!(!spy.inner.active);

    // 2. 开启 rerank -> 在分析关键词/聚类前先 discard 释放向量模型。
    let mut spy = LifecycleSpy::default();
    let mut p_rerank = plan();
    p_rerank.analysis.search = true;
    p_rerank.query = "水".into();
    p_rerank.rerank = true;
    analyze(
        &p_rerank,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    assert!(spy.discards >= 1);
    assert!(!spy.inner.active);

    // 3. 紧缩 host 预算 -> embeddings::run 在 analyze_with_keywords 前 discard。
    let mut spy = LifecycleSpy::default();
    let mut p_tight = plan();
    p_tight.analysis.search = true;
    p_tight.query = "水".into();
    semantic::with_host_budget(Some(64 * 1024 * 1024), || {
        analyze(
            &p_tight,
            &docs,
            &mut spy,
            Context {
                tokenize: &|s| vec![s.into()],
                cache: Some(&cache),
                refresh: None,
                check: &|| Ok(()),
                progress: &mut |_, _| {},
            },
        )
    })?;
    assert!(spy.discards >= 1);
    assert!(!spy.inner.active);

    // 4. 开启分类 (neural == true) -> 在进入 classify::run 前 discard 向量模型。
    let mut spy = LifecycleSpy::default();
    let mut p_neural = plan();
    p_neural.sentiment = true;
    analyze(
        &p_neural,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    assert!(spy.discards >= 1);
    assert!(!spy.inner.active);

    // 5. 全量复算 (refresh.is_some()) -> configure_session 传入 true 且 discard。
    let mut spy = LifecycleSpy::default();
    analyze(
        &p_emb,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: Some(&cache),
            refresh: Some(FreshVectors::default()),
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    )?;
    assert_eq!(spy.sessions, vec![(Some(cache.clone()), true)]);
    assert!(spy.discards >= 1);

    // 6. 推理失败或取消 -> Batches::drop 触发 discard。
    let mut spy = LifecycleSpy {
        fail_after_predicts: Some(1),
        ..Default::default()
    };
    let err = analyze(
        &p_emb,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: None,
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
        },
    );
    assert!(err.is_err());
    assert!(spy.discards >= 1);
    assert!(!spy.inner.active);

    let mut spy = LifecycleSpy::default();
    let err = analyze(
        &p_emb,
        &docs,
        &mut spy,
        Context {
            tokenize: &|s| vec![s.into()],
            cache: None,
            refresh: None,
            check: &|| anyhow::bail!("cancelled"),
            progress: &mut |_, _| {},
        },
    );
    assert!(err.is_err());
    assert!(spy.discards >= 1);
    assert_eq!(spy.starts, 0);
    Ok(())
}
