use super::*;
use KeywordMethod::*;

const METHODS: [KeywordMethod; 4] = [TextRank, PositionRank, TopicRank, MultipartiteRank];

fn tokens(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn run(words: &[String], method: KeywordMethod, k: usize) -> Vec<(String, f64)> {
    rank(
        words,
        &[],
        method,
        k,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap()
}

#[test]
fn all_graph_methods_use_configured_windows_damping_and_iteration_limits() {
    let words = tokens("alpha . beta . gamma . . . delta");
    let control = RunControl::default();
    for method in METHODS {
        let scoped = |window, damping, iterations| {
            let cfg = AnalysisTuning {
                rank_window: window,
                rank_damping: damping,
                rank_iterations: iterations,
                ..Default::default()
            };
            let metadata = parameters(method, &cfg);
            assert_eq!(metadata["damping"], damping);
            assert_eq!(metadata["max_iterations"], iterations);
            assert_eq!(metadata["requested_window"], window);
            let output = rank(&words, &[], method, 10, &cfg, &control).unwrap();
            assert_eq!(output.len(), 4);
            assert!(
                output
                    .iter()
                    .all(|(_, value)| value.is_finite() && *value > 0.)
            );
            output
        };
        let automatic = scoped(0, 0.85, 100);
        assert_eq!(automatic, run(&words, method, 10));
        let local = scoped(3, 0.85, 100);
        assert_ne!(automatic, local, "{method:?}");
        assert_ne!(local, scoped(3, 0., 100), "{method:?}");
        assert_ne!(local, scoped(3, 0.85, 1), "{method:?}");
        let _ = scoped(64, 0.99, 1);
    }
}

#[test]
fn internal_phrase_support_is_distinct_from_whole_runs() {
    let words = tokens("alpha beta gamma delta epsilon . solar cell");
    for method in METHODS {
        let extract = |support| {
            let cfg = AnalysisTuning {
                term_support: support,
                ..Default::default()
            };
            let output = rank(&words, &[], method, 20, &cfg, &RunControl::default()).unwrap();
            assert_eq!(
                parameters(method, &cfg)["min_repeated_occurrences"],
                support
            );
            output
        };
        let flexible = extract(1);
        let strict = extract(3);
        assert!(
            flexible
                .iter()
                .any(|(name, _)| name.split_whitespace().count() == 3),
            "{method:?}"
        );
        assert!(
            strict
                .iter()
                .all(|(name, _)| name.split_whitespace().count() < 3),
            "{method:?}"
        );
    }
}

#[test]
fn page_rank_preserves_mass_and_handles_dangling_vertices() {
    let control = RunControl::default();
    let graph = vec![vec![(1, 1.)], vec![(0, 1.), (2, 1.)], vec![(1, 1.)]];
    let scores = page_rank(graph, vec![1.; 3], &AnalysisTuning::default(), &control).unwrap();
    // The center receives every vote from the other two nodes.
    let damping = AnalysisTuning::default().rank_damping;
    let expected = ((1. - damping) / 3. + damping) / (1. + damping);
    assert!((scores[1] - expected).abs() < TOLERANCE);
    assert_eq!(scores[0], scores[2]);
    assert!((scores.iter().sum::<f64>() - 1.).abs() < 1e-12);
    let isolated = page_rank(
        vec![vec![]; 2],
        vec![1., 3.],
        &AnalysisTuning::default(),
        &control,
    )
    .unwrap();
    assert!((isolated[0] - 0.25).abs() < 1e-12);
    assert!((isolated[1] - 0.75).abs() < 1e-12);
}

#[test]
fn window_and_prior_use_input_positions_including_gaps() {
    let words = tokens(". Signal . . SIGNAL . . . . signal model kernel");
    let control = RunControl::default();
    let doc = Document::scan(
        &words,
        &[],
        PositionRank,
        &AnalysisTuning::default(),
        &control,
    )
    .unwrap();
    assert!((doc.words["signal"].prior - 0.8).abs() < 1e-12);
    assert_eq!(doc.pairs[&(0, 1)], 3); // distances 9, 6, 1
    assert_eq!(doc.pairs[&(0, 2)], 2); // distance 10 is outside the window
    assert!(!doc.pairs.contains_key(&(0, 0)));
    let doc = Document::scan(&words, &[], TextRank, &AnalysisTuning::default(), &control).unwrap();
    assert_eq!(doc.pairs[&(0, 1)], 1);
    assert!(!doc.pairs.contains_key(&(0, 2)));
}

#[test]
fn position_bias_breaks_a_symmetric_unweighted_tie() {
    let words = tokens("graph . . . . . . . . . . signal . . . . . . . . . . graph");
    let text = run(&words, TextRank, 10);
    let pos = run(&words, PositionRank, 10);
    assert_eq!(text[0], ("graph".into(), 0.5));
    assert_eq!(text[1], ("signal".into(), 0.5));
    assert_eq!(pos[0].0, "graph");
    assert!(pos[0].1 > 0.9);
    assert_eq!(pos[1].0, "signal");
}

#[test]
fn topics_choose_one_representative_but_multipartite_keeps_variants() {
    let words = tokens("machine learning . deep learning . battery storage");
    let topic = run(&words, TopicRank, 10);
    assert_eq!(topic.len(), 2);
    assert_eq!(topic[0].0, "machine learning");
    assert_eq!(topic[1].0, "battery storage");
    let multi = run(&words, MultipartiteRank, 10);
    let order = |name: &str| multi.iter().position(|(s, _)| s == name).unwrap();
    assert!(order("machine learning") < order("deep learning"));
    assert!(order("machine learning") < order("learning"));
}

#[test]
fn adjacent_duplicates_split_phrases_without_changing_positions() {
    let words = tokens("solar energy ENERGY storage proposed 机器 学习 采用 稀土");
    let doc = Document::scan(
        &words,
        &[],
        PositionRank,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap();
    assert!(!doc.words.contains_key("proposed"));
    assert!(!doc.words.contains_key("采用"));
    assert_eq!(doc.words["energy"].count, 2);
    assert_eq!(doc.words["storage"].first, 4);
    assert_eq!(doc.pairs[&(0, 1)], 2);
    let terms: Vec<_> = doc
        .candidates(&AnalysisTuning::default(), |_| true)
        .iter()
        .map(|cand| doc.render(&cand.key))
        .collect();
    assert_eq!(
        terms,
        [
            "energy",
            "稀土",
            "solar energy",
            "energy storage",
            "机器学习"
        ]
    );
}

#[test]
fn text_rank_joins_repeated_neighbors_but_keeps_unjoined_words() {
    // The two-node component and the center of the star outrank its leaves.
    // Only "data" has evidence from more than one occurrence.
    let words = tokens("cloud data . cloud data . cloud graph . cloud vector . edge node");
    let rows = run(&words, TextRank, 20);
    let contains = |term: &str| rows.iter().any(|(s, _)| s == term);
    assert!(contains("cloud data"));
    assert!(contains("cloud"));
    assert!(contains("graph"));
    assert!(!contains("data"));
    assert!(!contains("cloud graph"));
}

#[test]
fn nested_phrases_and_identical_spellings_do_not_use_extra_slots() {
    let triple = tokens("solar energy storage . solar energy storage . wind");
    let spellings = ["机器学习", ".", "机器", "学习", ".", "稀土"].map(String::from);
    for method in METHODS {
        let result = run(&triple, method, 20);
        assert_eq!(result.len(), 2);
        assert!(result.iter().any(|(s, _)| s == "solar energy storage"));
        let result = run(&spellings, method, 2);
        assert_eq!(result.len(), 2);
        assert!(result.iter().any(|(s, _)| s == "机器学习"));
        assert!(result.iter().any(|(s, _)| s == "稀土"));
    }
}

#[test]
fn one_topic_has_no_cross_topic_votes() {
    let words = tokens("machine learning . deep learning");
    assert_eq!(
        run(&words, TopicRank, 10),
        [("machine learning".to_owned(), 1.)]
    );
    let multi = run(&words, MultipartiteRank, 10);
    assert_eq!(multi.len(), 3);
    assert!(
        multi
            .iter()
            .all(|(_, score)| (score - 1. / 3.).abs() < 1e-12)
    );
}

#[test]
fn multilingual_phrases_are_contiguous_and_results_are_reproducible() {
    let words = tokens("机器 学习 。 Neural Networks . 机器 学习 。 NEURAL Networks . 稀土");
    for method in METHODS {
        let rows = run(&words, method, 100);
        assert!(rows.iter().any(|(s, _)| s == "机器学习"));
        assert!(rows.iter().any(|(s, _)| s == "neural networks"));
        assert!(rows.iter().any(|(s, _)| s == "稀土"));
        assert!(
            !rows
                .iter()
                .any(|(s, _)| s.contains("学习neural") || s.contains("学习 neural"))
        );
        assert!(rows.iter().all(|(_, s)| s.is_finite() && *s > 0.));
        assert!(rows.windows(2).all(|pair| pair[0].1 >= pair[1].1));
        assert_eq!(&rows[..2], run(&words, method, 2).as_slice());
        assert_eq!(rows, run(&words, method, 100));
    }
}

#[test]
fn limits_and_cancellation_apply_even_on_degenerate_input() {
    let stop = RunControl::watched();
    stop.start();
    assert!(stop.request_stop());
    for method in METHODS {
        assert!(run(&[], method, 10).is_empty());
        assert!(run(&tokens("， 。 ! ."), method, 10).is_empty());
        assert!(run(&tokens("graph"), method, 0).is_empty());
        assert!(run(&["x".repeat(MAX_TOKEN_BYTES + 1)], method, 10).is_empty());
        assert_eq!(
            run(&tokens("图谱 图谱 图谱 图谱"), method, 10),
            vec![("图谱".to_owned(), 1.)]
        );
        assert!(
            rank(&[], &[], method, 0, &AnalysisTuning::default(), &stop)
                .unwrap_err()
                .is::<crate::Stopped>()
        );
    }
}

#[test]
fn long_document_keeps_existing_words_and_bounds_new_allocations() {
    let mut words: Vec<_> = [1, 17, 101]
        .into_iter()
        .flat_map(|step| (0..MAX_WORDS).map(move |i| format!("concept{}", i * step % MAX_WORDS)))
        .collect();
    words.extend(tokens("unseen concept0 concept1"));
    let doc = Document::scan(
        &words,
        &[],
        PositionRank,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap();
    assert_eq!(doc.words.len(), MAX_WORDS);
    assert_eq!(doc.words["concept0"].count, 4);
    assert!(!doc.words.contains_key("unseen"));
    assert_eq!(doc.pairs.len(), MAX_PAIRS);
    assert_eq!(doc.phrases.len(), MAX_PHRASES);
    assert_eq!(run(&words, TopicRank, 5).len(), 5);
}
