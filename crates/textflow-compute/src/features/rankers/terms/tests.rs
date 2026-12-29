use super::*;
use KeywordMethod::{CValue, NcValue, Rake};

fn tokens(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_owned).collect()
}

fn doc(raw: &str) -> Prepared {
    Prepared {
        synthetic_title: false,
        id: "test".into(),
        year: None,
        source: "".into(),
        institution: None,
        title: "unused".into(),
        keyword_field: Some("not used for ranking".into()),
        tokens: tokens(raw),
        keyword_end: None,
        keyword_gaps: Vec::new(),
        phrases: Vec::new(),
        audit: Vec::new(),
        preview: None,
        early: Default::default(),
    }
}

fn all(raw: &str, method: KeywordMethod) -> Vec<(String, f64)> {
    rank(
        &tokens(raw),
        &[],
        method,
        usize::MAX,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap()
}

fn get(rows: &[(String, f64)], key: &str) -> f64 {
    rows.iter().find(|(k, _)| k == key).unwrap().1
}

#[test]
fn higher_support_blocks_unattested_fragments_without_losing_whole_phrases() {
    let words = tokens("alpha beta gamma delta epsilon . solar cell");
    for method in [Rake, CValue, NcValue] {
        let extract = |support| {
            let cfg = AnalysisTuning {
                term_support: support,
                ..Default::default()
            };
            assert_eq!(parameters(method, &cfg)["min_support"], support);
            rank(&words, &[], method, 20, &cfg, &RunControl::default()).unwrap()
        };
        let flexible = extract(1);
        let strict = extract(3);
        assert!(
            flexible
                .iter()
                .any(|(name, _)| name.split_whitespace().count() == 4),
            "{method:?}"
        );
        assert!(
            strict
                .iter()
                .all(|(name, _)| !name.contains(' ') || name == "solar cell"),
            "{method:?}"
        );
        assert!(
            strict.iter().any(|(name, _)| name == "solar cell"),
            "{method:?}"
        );
    }
}

#[test]
fn corpus_coverage_counts_documents_not_repeated_phrases_or_punctuation() {
    let docs = [
        doc("rare isotope . rare isotope . rare isotope . solar energy"),
        doc(""),
        doc("solar energy . wind turbine"),
    ];
    let ctl = RunControl::default();
    for method in [CValue, NcValue] {
        let cfg = AnalysisTuning {
            project_min_docs: 2,
            ..Default::default()
        };
        let local = rank(&docs[0].tokens, &[], method, 1, &cfg, &ctl).unwrap();
        assert_eq!(local[0].0, "rare isotope");
        let eligible = project(&docs, method, 1, &cfg, &ctl).unwrap();
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].0, "solar energy");
        let cfg = AnalysisTuning {
            project_min_docs: 3,
            ..cfg
        };
        assert!(project(&docs, method, 10, &cfg, &ctl).unwrap().is_empty());
    }
}

#[test]
fn nc_weight_endpoints_select_pure_c_value_or_context_evidence() {
    let docs = [
        doc("solar energy"),
        doc("solar energy storage"),
        doc("wind turbine"),
    ];
    let ctl = RunControl::default();
    let c_only = AnalysisTuning {
        nc_context_weight: 0.,
        ..Default::default()
    };
    assert_eq!(
        project(&docs, NcValue, 10, &c_only, &ctl).unwrap(),
        project(&docs, CValue, 10, &c_only, &ctl).unwrap()
    );
    let context = AnalysisTuning {
        nc_context_weight: 1.,
        ..c_only
    };
    let rows = project(&docs, NcValue, 10, &context, &ctl).unwrap();
    assert_eq!(get(&rows, "solar energy"), 1. / 3.);
    assert_eq!(get(&rows, "wind turbine"), 0.);
    let metadata = parameters(NcValue, &context);
    assert_eq!(metadata["c_weight"], 0.);
    assert_eq!(metadata["context_weight"], 1.);
}

#[test]
fn rake_counts_degree_including_self_without_multiplying_phrase_score() {
    let rows = all("Solar energy and solar . SOLAR energy , 风能", Rake);
    let solar = 5. / 3.;
    assert_eq!(
        rows,
        [
            ("solar energy".to_owned(), solar + 2.),
            ("solar".to_owned(), solar),
            ("风能".to_owned(), 1.)
        ]
    );
}

#[test]
fn rake_uses_local_evidence_for_runs_without_stopwords() {
    let rows = all(
        "solar energy powers homes wind turbines solar energy storage",
        Rake,
    );
    assert_eq!(rows[0], ("solar energy".to_owned(), 4.));
    assert!(
        rows[1..]
            .iter()
            .all(|(word, score)| !word.contains(' ') && *score == 1.)
    );
    let rows = all("稀土 永磁 材料 的 光伏 ， AI 芯片", Rake);
    assert_eq!(rows[0], ("稀土永磁材料".to_owned(), 9.));
    assert_eq!(rows[1], ("ai 芯片".to_owned(), 4.));
}

#[test]
fn reporting_words_split_runs_but_do_not_split_dictionary_phrases() {
    for method in [Rake, CValue, NcValue] {
        let rows = all(
            "solar energy shows wind power 研究表明 储能 系统 进行 应用 研究",
            method,
        );
        let expected = match method {
            Rake => 4.,
            CValue => 1.,
            _ => 0.8,
        };
        assert_eq!(rows.len(), 4);
        for key in ["solar energy", "wind power", "储能系统", "应用研究"] {
            assert_eq!(get(&rows, key), expected);
        }
        let protected = rank(
            &["Using Data".into(), "，".into(), "发现学习".into()],
            &[],
            method,
            10,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(protected[0].0, "using data");
        assert_eq!(protected[1].0, "发现学习");
        assert!(
            parameters(method, &AnalysisTuning::default())["zh_boundaries"]
                .as_array()
                .unwrap()
                .contains(&json!("进行"))
        );
    }
}

#[test]
fn longer_compact_runs_need_a_clear_edge_or_repetition() {
    for method in [Rake, CValue, NcValue] {
        let uncertain = all("风能 的 稀土 永磁 材料 和 光伏", method);
        assert!(uncertain.iter().all(|(term, _)| term != "稀土永磁材料"));
        for input in [
            "稀土 永磁 材料 和 光伏",
            "风能 的 稀土 永磁 材料",
            "风能 ， 的 稀土 永磁 材料 和 光伏",
            "风能 的 稀土 永磁 材料 和 稀土 永磁 材料 和 光伏",
        ] {
            let rows = all(input, method);
            assert_eq!(rows[0].0, "稀土永磁材料", "{input}");
        }
        assert!(get(&all("风能 的 节能 系统 和 光伏", method), "节能系统") > 0.);
        assert_eq!(
            parameters(method, &AnalysisTuning::default())["max_unconfirmed_interior_compact_words"],
            2
        );
    }
}

#[test]
fn nc_counts_both_sides_but_only_one_seed_for_the_same_neighbor() {
    let rows = all("solar energy . fuel solar energy fuel", NcValue);
    // Two occurrences of the neighbor fuel, one distinct seed out of two.
    assert_eq!(get(&rows, "solar energy"), 0.8 + 0.2 * (2. / 2.));
    assert_eq!(get(&rows, "fuel solar energy fuel"), 1.6);
}

#[test]
fn distinct_longer_terms_contribute_their_mean_frequency() {
    let rows = all(
        "solar energy . solar energy . solar energy storage . solar energy storage . clean solar energy",
        CValue,
    );
    assert_eq!(get(&rows, "solar energy"), 5. - (2. + 1.) / 2.);
    assert_eq!(get(&rows, "solar energy storage"), 2. * 3f64.log2());
    assert_eq!(get(&rows, "clean solar energy"), 3f64.log2());
    assert!(!rows.iter().any(|(s, _)| s == "energy storage"));
}

#[test]
fn nested_subsequence_occurring_twice_still_has_one_parent() {
    let rows = all(
        "alpha beta alpha beta . alpha beta . alpha beta gamma . alpha beta gamma",
        CValue,
    );
    assert_eq!(get(&rows, "alpha beta"), 5. - (1. + 2.) / 2.);
}

#[test]
fn all_document_evidence_is_used_without_joining_adjacent_documents() {
    let docs = [
        doc("solar energy"),
        doc("solar energy storage"),
        doc("wind turbine"),
    ];
    let ctl = RunControl::default();
    let c = project(&docs, CValue, 20, &AnalysisTuning::default(), &ctl).unwrap();
    assert_eq!(c.len(), 3);
    assert_eq!(get(&c, "solar energy"), 1.);
    assert_eq!(get(&c, "solar energy storage"), 3f64.log2());
    assert_eq!(get(&c, "wind turbine"), 1.);
    let nc = project(&docs, NcValue, 20, &AnalysisTuning::default(), &ctl).unwrap();
    assert_eq!(get(&nc, "solar energy"), 0.8 + 0.2 * (1. / 3.));
    assert_eq!(get(&nc, "wind turbine"), 0.8);
    assert_eq!(
        project(&docs, NcValue, 1, &AnalysisTuning::default(), &ctl).unwrap(),
        nc[..1]
    );
}

#[test]
fn source_gaps_split_phrases_and_context_in_both_scopes() {
    let ctl = RunControl::default();
    let mut joined = doc("solar energy 风能 储能");
    joined.keyword_gaps = vec![false, false, true, false];
    let docs = [joined, doc("solar energy")];
    let words = &docs[0].tokens;
    let gaps = &docs[0].keyword_gaps;
    for method in [Rake, CValue, NcValue] {
        let ranked = rank(words, gaps, method, 10, &AnalysisTuning::default(), &ctl).unwrap();
        assert_eq!(ranked, all("solar energy and 风能 储能", method));
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].0, "solar energy");
        assert_eq!(ranked[1].0, "风能储能");
        assert_eq!(
            rank(
                words,
                &[false; 4],
                method,
                10,
                &AnalysisTuning::default(),
                &ctl
            )
            .unwrap(),
            all("solar energy 风能 储能", method)
        );
        assert!(rank(words, &[true], method, 10, &AnalysisTuning::default(), &ctl).is_err());
    }
    for method in [CValue, NcValue] {
        let expected = if method == CValue { 1. } else { 0.8 };
        let rows = project(&docs, method, 10, &AnalysisTuning::default(), &ctl).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(get(&rows, "solar energy"), 2. * expected);
        assert_eq!(get(&rows, "风能储能"), expected);
    }
}

#[test]
fn repeated_source_gaps_do_not_create_a_supported_pair() {
    let words = tokens("solar energy wind power solar energy wind power");
    let gaps = [false, false, true, false, true, false, true, false];
    for method in [Rake, CValue, NcValue] {
        let rows = rank(
            &words,
            &gaps,
            method,
            10,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(
            rows,
            all(
                "solar energy . wind power . solar energy . wind power",
                method
            )
        );
        assert_eq!(rows.len(), 2);
    }
}

#[test]
fn nc_weights_count_distinct_seeds_then_context_occurrences() {
    // "storage" neighbors two of the four C seeds. It occurs twice to
    // the right of "solar energy" and once to the right of "wind power".
    let docs = [
        doc("solar energy"),
        doc("solar energy storage"),
        doc("solar energy storage"),
        doc("wind power"),
        doc("wind power storage"),
    ];
    let nc = project(
        &docs,
        NcValue,
        20,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap();
    assert_eq!(nc.len(), 4);
    assert_eq!(get(&nc, "solar energy"), 0.8 + 0.2 * (2. * 2. / 4.));
    assert_eq!(get(&nc, "wind power"), 0.8 + 0.2 * (1. * 2. / 4.));
    let one = project(
        &docs,
        NcValue,
        1,
        &AnalysisTuning::default(),
        &RunControl::default(),
    )
    .unwrap();
    assert_eq!(one, nc[..1]);
}

#[test]
fn cjk_and_protected_phrases_survive_as_single_tokens() {
    for method in [CValue, NcValue] {
        let rows = all("稀土 的 稀土 和 锂电池", method);
        assert_eq!(
            rows[0],
            ("稀土".to_owned(), if method == CValue { 2. } else { 1.6 })
        );
        let rows = rank(
            &[
                "Rare Earth".to_owned(),
                "and".to_owned(),
                "锂电池".to_owned(),
            ],
            &[],
            method,
            20,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(rows[0].0, "rare earth");
        assert_eq!(rows[1].0, "锂电池");
    }
}

#[test]
fn equal_spellings_are_published_once_and_limit_is_filled() {
    for method in [Rake, CValue, NcValue] {
        let rows = rank(
            &tokens("稀土 永磁 和 稀土永磁 及 风能"),
            &[],
            method,
            2,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "稀土永磁");
        assert_eq!(rows[1].0, "风能");
    }
}

#[test]
fn fallback_limits_and_boundaries_are_stable() {
    for method in [Rake, CValue, NcValue] {
        assert!(all("the of 和 ， 42", method).is_empty());
        assert!(all("", method).is_empty());
        let words = tokens("solar power systems generate electricity");
        let ctl = RunControl::default();
        assert!(
            rank(&words, &[], method, 0, &AnalysisTuning::default(), &ctl)
                .unwrap()
                .is_empty()
        );
        let rows = rank(&words, &[], method, 10, &AnalysisTuning::default(), &ctl).unwrap();
        assert!(!rows.is_empty());
        assert!(
            rows.iter()
                .all(|(term, _)| term.split_whitespace().count() <= 2)
        );
        for n in 1..=rows.len() {
            assert_eq!(
                rank(&words, &[], method, n, &AnalysisTuning::default(), &ctl).unwrap(),
                rows[..n]
            );
        }
        assert_eq!(
            parameters(method, &AnalysisTuning::default())["max_phrase_words"],
            WIDTH
        );
    }
}

#[test]
fn long_repetitions_remain_bounded_and_cancellable() {
    let words = tokens(&"节能 系统 ".repeat(16_384));
    let cancelled = RunControl::watched();
    cancelled.start();
    assert!(cancelled.request_stop());
    for method in [Rake, CValue, NcValue] {
        assert!(
            rank(
                &words,
                &[],
                method,
                3,
                &AnalysisTuning::default(),
                &cancelled
            )
            .is_err()
        );
        assert!(project(&[], method, 3, &AnalysisTuning::default(), &cancelled).is_err());
        let rows = rank(
            &words,
            &[],
            method,
            3,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(rows[0].0, "节能系统");
        assert!(
            rows.iter()
                .all(|(term, score)| term.chars().count() <= 2 * WIDTH && score.is_finite())
        );
    }
}

#[test]
fn overlong_tokens_are_boundaries_and_limits_are_explicit() {
    let long = "w".repeat(MAX_TOKEN_BYTES + 1);
    let words = tokens(&format!("solar energy {long} wind power"));
    for method in [Rake, CValue, NcValue] {
        let rows = rank(
            &words,
            &[],
            method,
            3,
            &AnalysisTuning::default(),
            &RunControl::default(),
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "solar energy");
        assert_eq!(rows[1].0, "wind power");
    }
    assert!(check_candidates(MAX_CANDIDATES + 1).is_err());
}

#[test]
fn nc_seed_cap_and_selection_are_independent_of_output_limit() {
    let mut docs = (0..MAX_SEEDS + 1)
        .map(|i| doc(&format!("solar research{i}")))
        .collect::<Vec<_>>();
    docs.push(doc("solar research0 storage"));
    let ctl = RunControl::default();
    let full = project(&docs, NcValue, 200, &AnalysisTuning::default(), &ctl).unwrap();
    assert_eq!(full.len(), MAX_SEEDS + 2);
    assert_eq!(get(&full, "solar research0"), 0.8 + 0.2 / MAX_SEEDS as f64);
    for n in [1, 3, MAX_SEEDS - 1, MAX_SEEDS] {
        assert_eq!(
            project(&docs, NcValue, n, &AnalysisTuning::default(), &ctl).unwrap(),
            full[..n]
        );
    }
}
