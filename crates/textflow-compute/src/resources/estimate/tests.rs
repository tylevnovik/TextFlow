use super::*;
use crate::semantic::{Embedding, Plan, Unit};
use crate::{AnalysisBinding, AnalysisPass, KeywordMethod, TextRoute, TopicModel};
use serde_json::json;

fn raw(docs: u64, bytes: u64) -> InputSize {
    InputSize {
        documents: docs,
        text_bytes: docs * bytes,
        max_text_bytes: bytes,
        ..Default::default()
    }
}

fn sparse() -> Options {
    Options {
        frequency: false,
        term_document: false,
        term_year: false,
        cooccurrence: false,
        include_tokens: true,
        ..Default::default()
    }
}

fn models(report: &Estimate) -> u64 {
    report
        .parts
        .iter()
        .find(|part| part.label == "模型与推理批次")
        .map_or(0, |part| part.bytes)
}

#[test]
fn metadata_is_part_of_the_loaded_request_estimate() {
    let options = sparse();
    let raw: Vec<Document> = (0..4)
        .map(|_| Document {
            doc_id: "a".into(),
            raw_text: Some("text".repeat(4).into()),
            ..Default::default()
        })
        .collect();
    let plain = Query {
        documents: raw.clone(),
        options: options.clone(),
        ..Default::default()
    };
    let heavy = Query {
        documents: raw
            .into_iter()
            .enumerate()
            .map(|(i, mut doc)| {
                doc.metadata = json!({"note": format!("{i:0>64}")});
                doc
            })
            .collect(),
        options: options.clone(),
        ..Default::default()
    };
    let base = measure(&plain);
    let with_meta = measure(&heavy);
    assert_eq!(base.metadata_bytes, 0);
    assert_eq!(with_meta.metadata_bytes, 4 * (64 + 4 + 64));
    let low = estimate(base, &options, 1);
    let high = estimate(with_meta, &options, 1);
    assert_eq!(
        high.request_bytes - low.request_bytes,
        with_meta.metadata_bytes
    );
    assert_eq!(high.bytes() - low.bytes(), with_meta.metadata_bytes);
}

#[test]
fn measure_uses_actual_selected_stream_and_utf8_fallback() {
    let mut q: Query = serde_json::from_value(json!({
        "documents":[{"doc_id":"a","raw_text":"太阳能","tokens":["太阳","能"],"filtered_tokens":["太阳能"]},
            {"doc_id":"b","raw_text":"solar","tokens":["solar"],"filtered_tokens":[]}],
        "rules":[{"kind":"stopwords","source":"the"},{"kind":"stopwords","source":"of","enabled":false}]
    })).unwrap();
    let size = measure(&q);
    assert_eq!(
        (
            size.documents,
            size.text_bytes,
            size.max_text_bytes,
            size.rules
        ),
        (2, 14, 9, 1)
    );
    assert!(size.cjk);
    assert_eq!(size.tokens, None);
    assert_eq!(
        (size.sampled_vocabulary, size.sampled_bigrams),
        (None, None)
    );
    q.stage = Stage::Tokens;
    q.documents[0].raw_text = None;
    assert_eq!(measure(&q).tokens, Some(3));
    assert_eq!(measure(&q).sampled_vocabulary, Some(3));
    assert_eq!(measure(&q).sampled_bigrams, Some(1));
    assert!(measure(&q).cjk);
    assert_eq!(measure(&q).text_bytes, 14);
    q.stage = Stage::Filtered;
    assert_eq!(measure(&q).tokens, Some(1));
    assert_eq!(measure(&q).sampled_bigrams, Some(0));
    q.documents[0].filtered_tokens = Some(vec![]);
    let empty = measure(&q);
    assert_eq!(
        (empty.tokens, empty.text_bytes, empty.cjk),
        (Some(0), 5, false)
    );
    assert_eq!(empty.sampled_vocabulary, None);
}

#[test]
fn bounded_probe_separates_periodic_and_rare_streams_without_changing_the_request() {
    let mut q = Query {
        stage: Stage::Filtered,
        options: Options {
            cooccurrence: true,
            ..sparse()
        },
        documents: (0..256)
            .map(|i| Document {
                doc_id: i.to_string(),
                filtered_tokens: Some((0..128).map(|j| format!("s{:05}", j % 32)).collect()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let dense = measure(&q);
    assert_eq!(
        (dense.sampled_vocabulary, dense.sampled_bigrams),
        (Some(32), Some(32))
    );
    for (i, doc) in q.documents.iter_mut().enumerate() {
        doc.filtered_tokens = Some((0..128).map(|j| format!("s{:05}", i * 128 + j)).collect());
    }
    let wide = measure(&q);
    assert_eq!(wide.tokens, dense.tokens);
    assert_eq!(wide.text_bytes, dense.text_bytes);
    assert_eq!(wide.sampled_vocabulary, Some(32_768));
    assert_eq!(wide.sampled_bigrams, Some(256 * 127));
    assert_eq!(wide.sampled_bigrams, measure(&q).sampled_bigrams);
    let baseline = InputSize {
        sampled_vocabulary: None,
        sampled_bigrams: None,
        ..wide
    };
    for threads in [1, 6] {
        let low = estimate(dense, &q.options, threads);
        let old = estimate(baseline, &q.options, threads);
        let high = estimate(wide, &q.options, threads);
        assert_eq!(high.request_bytes, low.request_bytes);
        assert_eq!(high.request_bytes, old.request_bytes);
        assert!(low.bytes() < old.bytes());
        assert!(old.bytes() < high.bytes());
    }
    q.options = sparse();
    assert_eq!(measure(&q).sampled_vocabulary, None);
    for keyword_method in [KeywordMethod::CValue, KeywordMethod::NcValue] {
        q.options = Options {
            keywords: true,
            keyword_method,
            ..sparse()
        };
        let original = estimate(baseline, &q.options, 6);
        let repeated = estimate(dense, &q.options, 6);
        let rare = estimate(measure(&q), &q.options, 6);
        assert!(rare.bytes() > original.bytes());
        assert!(repeated.bytes() <= original.bytes());
    }
}

#[test]
fn secondary_analysis_samples_within_documents_and_accepts_old_summaries() {
    let old: InputSize = serde_json::from_value(json!({
        "stage":"filtered", "documents":2, "tokens":4, "text_bytes":4,
        "max_text_bytes":2, "rules":0, "cjk":false
    }))
    .unwrap();
    assert_eq!(old.sampled_vocabulary, None);
    let mut q = Query {
        stage: Stage::Filtered,
        options: sparse(),
        documents: vec![
            Document {
                filtered_tokens: Some(vec!["a".into(), "b".into()]),
                ..Default::default()
            };
            2
        ],
        ..Default::default()
    };
    q.options.analysis_passes.push(AnalysisPass {
        options: Options {
            cooccurrence: true,
            ..sparse()
        },
        bindings: vec![],
    });
    let input = measure(&q);
    assert_eq!(
        (input.sampled_vocabulary, input.sampled_bigrams),
        (Some(2), Some(1))
    );
    assert_eq!(
        estimate(input, &q.options, 1).request_bytes,
        estimate(old, &q.options, 1).request_bytes
    );
}

#[test]
fn zero_and_untrusted_sizes_never_wrap_or_allocate_proportionally() {
    let empty = estimate(InputSize::default(), &Options::default(), 0);
    assert_eq!((empty.threads, empty.bytes()), (1, 0));
    let o = Options {
        enable_ngrams: true,
        ngram_max: usize::MAX,
        similarity: true,
        similarity_top_k: usize::MAX,
        cooccurrence_window: usize::MAX,
        keywords: true,
        keyword_method: KeywordMethod::PositionRank,
        top_k_per_doc: usize::MAX,
        document_clusters: true,
        topic_model: Some(TopicModel::default()),
        ..Default::default()
    };
    let huge = estimate(
        InputSize {
            documents: u64::MAX,
            text_bytes: u64::MAX,
            max_text_bytes: u64::MAX,
            rules: u64::MAX,
            cjk: true,
            ..Default::default()
        },
        &o,
        usize::MAX,
    );
    assert_eq!(huge.threads, 32);
    assert_eq!(huge.bytes(), u64::MAX);
    assert!(
        huge.parts
            .iter()
            .all(|cost| cost.bytes > 0 && !cost.label.is_empty() && !cost.advice.is_empty())
    );
}

#[test]
fn chinese_tokenizer_is_cold_once_and_filtered_tokens_bypass_it() {
    let input = InputSize {
        cjk: true,
        ..raw(1, 120)
    };
    let chinese = estimate(input, &sparse(), 8);
    assert!(chinese.bytes() >= 24 * MIB);
    assert_eq!(chinese.bytes(), estimate(input, &sparse(), 1).bytes());
    let en = Options {
        language_mode: LanguageMode::En,
        ..sparse()
    };
    assert!(estimate(input, &en, 8).bytes() < MIB);
    let provided = InputSize {
        stage: Stage::Filtered,
        tokens: Some(20),
        ..input
    };
    let expanded = Options {
        enable_ngrams: true,
        ngram_max: 5,
        ..sparse()
    };
    assert_eq!(
        estimate(provided, &expanded, 8).bytes(),
        estimate(provided, &sparse(), 8).bytes()
    );
    assert!(estimate(provided, &expanded, 8).bytes() < MIB);
}

#[test]
fn filtering_rule_hits_and_ordered_ngrams_cost_memory() {
    let input = InputSize {
        rules: 1500,
        ..raw(1000, 900)
    };
    let quiet = Options {
        audit: false,
        ..sparse()
    };
    let expanded = Options {
        enable_ngrams: true,
        ngram_max: 4,
        ..sparse()
    };
    let baseline = estimate(input, &sparse(), 6).bytes();
    assert!(estimate(input, &quiet, 6).bytes() < baseline);
    assert!(estimate(input, &expanded, 6).bytes() > baseline);
    let prepaid = InputSize {
        stage: Stage::Tokens,
        tokens: Some(200_000),
        ..input
    };
    let filtered = Options {
        min_term_frequency: 3,
        ..sparse()
    };
    assert!(estimate(prepaid, &filtered, 6).bytes() > estimate(prepaid, &filtered, 1).bytes());
}

#[test]
fn window_cost_respects_boundaries_threshold_and_sparse_updates() {
    let o = Options {
        cooccurrence: true,
        cooccurrence_window: 1,
        ..sparse()
    };
    let input = raw(20_000, 600);
    let empty = estimate(input, &o, 6).bytes();
    let wide = Options {
        cooccurrence_window: 8,
        ..o.clone()
    };
    let loose = estimate(input, &wide, 6).bytes();
    assert!(loose > empty);
    assert!(loose < 2 * 1024 * MIB);
    let strict = Options {
        min_cooccurrence: usize::MAX,
        ..wide
    };
    assert_eq!(estimate(input, &strict, 6).bytes(), empty);
    let singletons = raw(3_000, 6);
    let windows = Options {
        cooccurrence: true,
        ..sparse()
    };
    assert_eq!(
        estimate(singletons, &windows, 4).bytes(),
        estimate(singletons, &o, 4).bytes()
    );
}

#[test]
fn sparse_similarity_keeps_a_global_heap_and_a_bounded_worker_pool() {
    let o = Options {
        similarity: true,
        similarity_top_k: 100,
        min_similarity: 0.,
        ..sparse()
    };
    let input = raw(100_000, 60);
    let serial = estimate(input, &o, 1).bytes();
    let parallel = estimate(input, &o, 8).bytes();
    assert!(serial < parallel && parallel < 512 * MIB);
    assert!(parallel - serial < 65 * MIB);
    let all = Options {
        similarity_top_k: usize::MAX,
        ..o
    };
    assert!(estimate(raw(1000, 60), &all, 6).bytes() > 60 * MIB);
}

#[test]
fn shared_features_are_charged_once_and_routes_keep_their_own_tables() {
    let input = raw(2000, 600);
    let base = Options {
        similarity: true,
        ..sparse()
    };
    let binding = AnalysisBinding {
        node_id: "other".into(),
        operator: "similarity_analysis".into(),
        ordinal: 2,
        label: "对照".into(),
    };
    let pair = Options {
        analysis_passes: vec![AnalysisPass {
            options: base.clone(),
            bindings: vec![binding.clone()],
        }],
        ..base.clone()
    };
    let split = Options {
        text_routes: vec![TextRoute {
            options: base.clone(),
            name: "分词二".into(),
            steps: Default::default(),
            outputs: vec![crate::RouteOutput { local: 1, binding }],
        }],
        ..base.clone()
    };
    let alone = estimate(input, &base, 1).bytes();
    let passes = estimate(input, &pair, 1).bytes();
    assert!(alone < passes && passes < 2 * alone);
    assert!(estimate(input, &split, 1).bytes() > passes);
}

#[test]
fn corpus_terms_and_topics_are_separate_from_per_document_ranking() {
    let input = raw(1500, 900);
    let rank = Options {
        keywords: true,
        keyword_method: KeywordMethod::Rake,
        ..sparse()
    };
    let corpus = Options {
        keyword_method: KeywordMethod::NcValue,
        ..rank.clone()
    };
    assert!(estimate(input, &corpus, 4).bytes() > estimate(input, &rank, 4).bytes());
    let topic = Options {
        document_clusters: true,
        topic_model: Some(TopicModel {
            topic_model_k: 24,
            topic_algorithm: crate::Algorithm::Lda,
            ..Default::default()
        }),
        ..sparse()
    };
    assert!(estimate(input, &topic, 4).bytes() > estimate(input, &sparse(), 4).bytes());
}

fn semantic(plan: Plan) -> Options {
    Options {
        semantic: Some(Box::new(plan)),
        ..sparse()
    }
}

#[test]
fn catalog_weights_and_batch_limits_are_independent_of_cpu_fallback() {
    let input = InputSize {
        cjk: true,
        stage: Stage::Filtered,
        tokens: Some(0),
        ..raw(256, 960)
    };
    let short = Plan {
        embedding: Some(Embedding::default()),
        batch_size: 1,
        ..Default::default()
    };
    let batch = Plan {
        batch_size: 16,
        ..short.clone()
    };
    let serial = estimate(input, &semantic(batch.clone()), 1);
    let parallel = estimate(input, &semantic(batch.clone()), 8);
    assert_eq!(serial.bytes(), parallel.bytes());
    assert!(models(&serial) > models(&estimate(input, &semantic(short), 8)));
    let m3 = Plan {
        embedding: Some(Embedding {
            model: "bge-m3".into(),
            ..Default::default()
        }),
        ..batch
    };
    let heavy = estimate(input, &semantic(m3), 8);
    assert!(models(&heavy) > 1024 * MIB && models(&heavy) < 2048 * MIB);
}

#[test]
fn grouped_inference_uses_the_widest_worker_group_that_fits() -> anyhow::Result<()> {
    use crate::{
        resources::{Budget, Forecast, Memory, Mode},
        semantic::{Backend, Local, Runtime},
    };
    use textflow_kernels::runtime;

    let input = InputSize {
        cjk: true,
        stage: Stage::Filtered,
        tokens: Some(0),
        ..raw(256, 960)
    };
    let backend = Backend::RtenParallel;
    let plan = Plan {
        backend,
        batch_size: 4,
        embedding: Some(Embedding {
            model: "bge-small-zh-v1.5-int8".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    plan.validate()?;
    let options = semantic(plan);
    let forecast = Forecast::new(input, &options, 8);
    // Real catalog weights and 320-character inputs. The model still needs
    // its full cold-start allowance, even when only one batch can run.
    assert!(models(&forecast.serial) > 64 * MIB);
    assert!(models(&forecast.normal) > models(&forecast.serial));
    for (available, mode, width) in [
        (512, Mode::Normal, 8),
        (200, Mode::Reduced, 2),
        (128, Mode::Serial, 1),
        (64, Mode::Blocked, 1),
    ] {
        let memory = Memory {
            total_bytes: 8 << 30,
            available_bytes: (1024 + available) * MIB,
        };
        let decision = forecast.decide(Budget::from_sample(Some(memory), Some(1024))?);
        assert_eq!(decision.mode, mode);
        assert_eq!(decision.estimate.threads, width);
        if matches!(mode, Mode::Reduced | Mode::Serial) {
            let groups = decision.run(|| {
                let worker = Local::new(runtime::threads(), backend);
                Ok(worker.group_size())
            })?;
            assert_eq!(groups, width.min(runtime::effective_limit()));
        }
    }
    Ok(())
}

#[test]
fn reranker_forecasts_selected_text_windows_and_query_pairs() -> anyhow::Result<()> {
    use crate::resources::{Budget, Forecast, Memory, Mode};

    let mut plan = Plan {
        backend: crate::semantic::Backend::RtenParallel,
        batch_size: 8,
        embedding: Some(Embedding {
            model: "bge-small-zh-v1.5-int8".into(),
            window_chars: 32,
            ..Default::default()
        }),
        query: "水".repeat(180),
        rerank: true,
        ..Default::default()
    };
    plan.analysis.search = true;
    plan.validate()?;
    let input = |docs: u64, chars: u64| InputSize {
        cjk: true,
        stage: Stage::Filtered,
        tokens: Some(0),
        ..raw(docs, chars * 3)
    };
    // One hit still makes twenty cross-encoder inputs of 320 + 180 chars.
    let long = input(1, 6400);
    let forecast = Forecast::new(long, &semantic(plan.clone()), 8);
    let memory = Memory {
        total_bytes: 8 << 30,
        available_bytes: (1024 + 500) * MIB,
    };
    let decision = forecast.decide(Budget::from_sample(Some(memory), Some(1024))?);
    assert_eq!(decision.mode, Mode::Serial);
    let peak = models(&forecast.normal);
    plan.embedding.as_mut().unwrap().window_chars = 320;
    assert_eq!(models(&estimate(long, &semantic(plan.clone()), 8)), peak);

    // A few short hits fit the cold-start allowance. Unselected documents
    // must not contribute windows to the reranker.
    let short = input(3, 32);
    let floor = models(&estimate(short, &semantic(plan.clone()), 1));
    assert_eq!(models(&estimate(short, &semantic(plan.clone()), 8)), floor);
    assert!(peak > floor + 100 * MIB);
    plan.analysis.search_limit = 1;
    let narrowed = estimate(input(256, 32), &semantic(plan.clone()), 8);
    plan.analysis.search_limit = 0;
    plan.analysis.top_k = 1;
    assert_eq!(
        narrowed.bytes(),
        estimate(input(256, 32), &semantic(plan.clone()), 8).bytes()
    );
    assert_eq!(
        models(&estimate(input(256, 32), &semantic(plan.clone()), 8)),
        floor
    );
    plan.query = "水".into();
    assert!(models(&estimate(long, &semantic(plan), 8)) < peak);
    Ok(())
}

#[test]
fn neighbor_and_duplicate_estimates_use_their_effective_candidate_counts() {
    let mut p = Plan {
        embedding: Some(Embedding::default()),
        ..Default::default()
    };
    p.analysis.neighbors = true;
    p.analysis.duplicates = true;
    p.analysis.top_k = 32;
    // With a small corpus the earlier inference worker can dominate peak
    // memory regardless of how many neighbor rows the graph later retains.
    let input = raw(2048, 128);
    let retained = |p: &Plan| {
        let corpus = Corpus::new(input, &semantic(p.clone()));
        neural::analyze(input, corpus, p, 4).kept.semantic
    };
    // Also check the public forecast when graph construction dominates.
    // This is just a size descriptor, no actual corpus is allocated.
    let peak = |p: &Plan| estimate(raw(65_536, 128), &semantic(p.clone()), 4).bytes();
    let original = (retained(&p), peak(&p));
    p.analysis.neighbor_limit = 2;
    let fewer_neighbors = retained(&p);
    p.analysis.duplicate_limit = 2;
    let small = (retained(&p), peak(&p));
    assert!(original.0 > fewer_neighbors && fewer_neighbors > small.0);
    assert!(original.1 > small.1);
    p.analysis.top_k = 2;
    p.analysis.neighbor_limit = 0;
    p.analysis.duplicate_limit = 5;
    assert_eq!(small, (retained(&p), peak(&p)));
}

#[test]
fn sequential_models_are_replaced_and_vector_output_uses_real_dimensions() {
    let input = raw(5000, 850);
    let base = Plan {
        embedding: Some(Embedding {
            export_vectors: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    let bare = estimate(input, &semantic(base.clone()), 6);
    let full = Plan {
        embedding: Some(Embedding::default()),
        ..base.clone()
    };
    let extra = estimate(input, &semantic(full), 6).bytes() - bare.bytes();
    assert_eq!(extra, 5000 * 512 * 12);
    let classifier = Plan {
        sentiment: true,
        ..Default::default()
    };
    let both = Plan {
        sentiment: true,
        ..base.clone()
    };
    let combined = estimate(input, &semantic(both), 6);
    assert_eq!(
        models(&combined),
        models(&bare).max(models(&estimate(input, &semantic(classifier), 6)))
    );
    let fine = Plan {
        embedding: Some(Embedding {
            unit: Unit::Sentence,
            ..Default::default()
        }),
        ..base
    };
    assert!(estimate(input, &semantic(fine), 6).bytes() > bare.bytes() + extra);
}

#[test]
fn synced_estimates_cover_pair_support_gpu_load_and_exact_local_reduction() {
    use crate::semantic::semantic::IndexKind;

    // 1. One ordered sparse sweep handles unit and document support at every thread count.
    let cooc = Options {
        cooccurrence: true,
        cooccurrence_window: 12,
        min_cooccurrence: 1,
        frequency: false,
        term_document: false,
        term_year: false,
        ..Default::default()
    };
    let input = InputSize {
        stage: Stage::Filtered,
        documents: 64,
        tokens: Some(120_000),
        text_bytes: 600_000,
        max_text_bytes: 12_000,
        sampled_vocabulary: Some(1_000),
        sampled_bigrams: Some(60_000),
        ..Default::default()
    };
    let est_1t = estimate(input, &cooc, 1).bytes();
    let est_6t = estimate(input, &cooc, 6).bytes();
    assert_eq!(est_1t, est_6t);
    assert!(est_1t > 499_500 * (80 + std::mem::size_of::<crate::Cooccurrence>() as u64));
    let mut narrow = cooc.clone();
    narrow.cooccurrence_window = 2;
    let adjacencies = estimate(input, &narrow, 1).bytes();
    narrow.tuning.cooccurrence_unit = crate::tuning::PairUnit::Document;
    assert!(estimate(input, &narrow, 1).bytes() > adjacencies);

    // 2. SpecializedGpu cold-start model allowance covers 2.1x ONNX packing peak for bge-m3.
    let m3_spec = crate::semantic::models::model("bge-m3").expect("bge-m3 catalog entry");
    let m3_onnx = m3_spec
        .files
        .iter()
        .find(|f| f.name == "model.onnx")
        .map_or(0, |f| f.size);
    let gpu_plan = Plan {
        backend: crate::semantic::Backend::SpecializedGpu,
        embedding: Some(Embedding {
            model: "bge-m3".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let gpu_models = models(&estimate(raw(64, 128), &semantic(gpu_plan), 6));
    assert!(
        gpu_models >= m3_onnx * 210 / 100,
        "GPU load estimate ({gpu_models}) should cover 2.1x ONNX ({})",
        m3_onnx * 210 / 100
    );

    // 3. Explicit Exact graph working set scales with worker threads when units <= 16_384.
    let mut exact_plan = Plan {
        embedding: Some(Embedding {
            export_vectors: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    exact_plan.analysis.neighbors = true;
    exact_plan.analysis.top_k = 32;
    exact_plan.analysis.index = IndexKind::Exact;
    let exact_input = raw(16_000, 128);
    let exact_corpus = Corpus::new(exact_input, &semantic(exact_plan.clone()));
    let w1 = neural::analyze(exact_input, exact_corpus, &exact_plan, 1)
        .peak
        .semantic;
    let w6 = neural::analyze(exact_input, exact_corpus, &exact_plan, 6)
        .peak
        .semantic;
    assert!(
        w6 > w1,
        "6T exact working set ({w6}) should exceed 1T ({w1})"
    );
}
