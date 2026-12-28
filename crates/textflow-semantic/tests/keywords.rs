use anyhow::Result;
use serde_json::json;
use std::collections::BTreeMap;
use textflow_semantic::{
    Document, KeywordContent, KeywordMethod, KeywordRole, KeywordVectors, Options, analyze,
    analyze_with_keywords, candidates, candidates_for, cosine, keyword_role,
};

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

fn doc(tokens: &[String]) -> Document<'_> {
    Document {
        id: "d",
        title: "示例",
        tokens,
        vector: &[1., 0.],
    }
}

#[test]
fn reporting_context_is_local_and_never_overrides_a_source_gap() -> Result<()> {
    let tokens = words(
        "本文 研究 城市交通 我们 分析 能源 本文 研究 方法 研究 机构 我们 研究 能源 本文研究 研究生",
    );
    let (content, text) = KeywordContent::prepare(&tokens, &keyword_role, &|| Ok(()))?;
    assert_eq!(text, "城市交通能源研究方法研究机构能源本文研究研究生");
    assert_eq!(content.roles[1], KeywordRole::Boundary);
    assert_eq!(content.roles[9], KeywordRole::Head);
    let mut gaps = vec![false; tokens.len()];
    gaps[12] = true;
    let (with_gap, _) =
        KeywordContent::prepare_with_gaps(&tokens, gaps, &keyword_role, &|| Ok(()))?;
    assert_eq!(with_gap.roles[12], KeywordRole::Head);
    assert!(
        KeywordContent::prepare_with_gaps(&tokens, vec![true], &keyword_role, &|| Ok(())).is_err()
    );
    Ok(())
}

#[test]
fn legacy_json_roundtrips_and_invalid_settings_are_rejected() -> Result<()> {
    let original = json!({
        "neighbors":false, "duplicates":false, "search":false, "hybrid":false,
        "clusters":false, "projection":"none", "topics":false, "keywords":true,
        "top_k":10, "min_similarity":0.5, "duplicate_threshold":0.94_f32,
        "cluster_k":5, "min_topic_size":3, "keyword_k":5, "candidate_limit":16, "index":"auto"
    });
    let mut opts: Options = serde_json::from_value(original.clone())?;
    assert_eq!(opts.keyword_method, KeywordMethod::KeyBert);
    assert!(!opts.mmr);
    assert_eq!(opts.mmr_lambda, 0.7);
    assert_eq!(serde_json::to_value(&opts)?, original);
    assert!(serde_json::from_value::<Options>(json!({"keyword_method":"yake"})).is_err());
    opts.mmr = true;
    opts.keyword_method = KeywordMethod::EmbedRank;
    for weight in [-0.001, 1.001, f64::NAN, f64::INFINITY] {
        opts.mmr_lambda = weight;
        assert!(opts.validate().is_err());
        assert!(candidates_for(&[], &opts, &[], &|| Ok(())).is_err());
    }
    for weight in [0., 0.7, 1.] {
        opts.mmr_lambda = weight;
        opts.validate()?;
        let value = serde_json::to_value(&opts)?;
        assert_eq!(value["keyword_method"], "embedrank");
        assert_eq!(serde_json::from_value::<Options>(value)?, opts);
    }
    opts.keywords = false;
    assert!(opts.validate().is_err());
    Ok(())
}

#[test]
fn mmr_selects_by_cosine_and_preserves_the_relevance_column() -> Result<()> {
    let tokens = words("储能 ! 光伏 ! 太阳能");
    let docs = [Document {
        vector: &[3., 4.],
        ..doc(&tokens)
    }];
    // Unequal norms make a dot-product implementation pick the wrong seed.
    let phrases = BTreeMap::from([
        ("储能".into(), vec![25., 0.]),
        ("光伏".into(), vec![0., 7.]),
        ("太阳能".into(), vec![0., 2.]),
    ]);
    let opts = Options {
        keywords: true,
        mmr: true,
        mmr_lambda: 0.7,
        ..Default::default()
    };
    let out = analyze(&docs, &opts, None, &phrases, &|| Ok(()), &mut |_, _| {})?;
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows.len(), 3);
    for (row, (term, relevance, similarity, marginal)) in rows.iter().zip([
        ("光伏", 0.8, 0., 0.56),
        ("储能", 0.6, 0., 0.42),
        ("太阳能", 0.8, 1., 0.26),
    ]) {
        assert_eq!(row["term"], term);
        assert!((row["score"].as_f64().unwrap() - relevance).abs() < 1e-6);
        assert_eq!(row["max_similarity"], similarity);
        assert!((row["mmr_score"].as_f64().unwrap() - marginal).abs() < 1e-6);
    }
    Ok(())
}

#[test]
fn embedrank_filters_whole_tokens_and_bounds_noun_phrases() -> Result<()> {
    let mut tokens =
        words("Using rare earth metal oxide coatings -LRB- 123 -RRB- energy rare metals");
    let at_limit = format!("{}AI", "云".repeat(170));
    assert_eq!(at_limit.len(), 512);
    tokens.extend([
        "of".into(),
        at_limit.clone(),
        format!("{at_limit}x"),
        "water and energy".into(),
    ]);
    let (content, text) = KeywordContent::prepare(&tokens, &keyword_role, &|| Ok(()))?;
    let opts = Options {
        keywords: true,
        keyword_method: KeywordMethod::EmbedRank,
        candidate_limit: 256,
        ..Default::default()
    };
    let terms = candidates_for(&[doc(&tokens)], &opts, &[content], &|| Ok(()))?;
    assert!(text.starts_with("rare earth metal oxide coatings energy rare metals"));
    for allowed in [
        "rare earth metal oxide",
        "earth metal oxide coatings",
        "rare metals",
        &at_limit,
        "water and energy",
    ] {
        assert!(terms.iter().any(|s| s == allowed), "missing {allowed}");
    }
    for invalid in [
        "rare",
        "rare earth metal oxide coatings",
        "coatings energy",
        "energy rare metals",
        "Using",
        "123",
        "-LRB-",
    ] {
        assert!(terms.iter().all(|s| s != invalid), "unexpected {invalid}");
    }
    assert!(terms.iter().all(|s| s.len() <= 512));
    Ok(())
}

#[test]
fn embedrank_uses_its_own_reference_and_respects_phrase_boundaries() -> Result<()> {
    let tokens = words("the rare earth and 绿色 城市 的 水");
    let docs = [doc(&tokens)];
    let opts = Options {
        keywords: true,
        keyword_method: KeywordMethod::EmbedRank,
        keyword_k: 8,
        ..Default::default()
    };
    let (mut content, text) = KeywordContent::prepare(
        &tokens,
        &|word| {
            if word == "绿色" {
                KeywordRole::Modifier
            } else {
                keyword_role(word)
            }
        },
        &|| Ok(()),
    )?;
    assert_eq!(text, "rare earth 绿色城市水");
    content.vector = vec![0., 5.];
    let mut views = [content];
    let terms = candidates_for(&docs, &opts, &views, &|| Ok(()))?;
    assert_eq!(terms, ["earth", "rare earth", "城市", "水", "绿色城市"]);
    assert!(candidates(&docs, 64, &|| Ok(()))?.contains(&"the rare".into()));
    let phrases = terms
        .into_iter()
        .map(|term| {
            let vector = if term == "rare earth" {
                vec![0., 1.]
            } else {
                vec![1., 0.]
            };
            (term, vector)
        })
        .collect::<BTreeMap<_, _>>();
    let run = |content: &[KeywordContent], options: &Options| {
        analyze_with_keywords(
            &docs,
            options,
            None,
            KeywordVectors {
                phrases: &phrases,
                content,
            },
            &|| Ok(()),
            &mut |_, _| {},
        )
    };
    let out = run(&views, &opts)?;
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows[0]["term"], "rare earth");
    assert_eq!(rows[0]["score"], 1.);
    assert!(rows[0].get("mmr_score").is_none());
    assert_eq!(out.details["keywords"]["filtered_tokens"], 3);
    assert_eq!(out.details["keywords"]["retained_tokens"], 5);
    let mut with_mmr = opts.clone();
    with_mmr.mmr = true;
    assert_eq!(
        run(&views, &with_mmr)?.tables["semantic_keywords"][0]["mmr_score"],
        0.7
    );
    assert!(run(&[], &opts).is_err());
    views[0].vector.pop();
    assert!(run(&views, &opts).is_err());
    views[0].roles.pop();
    assert!(candidates_for(&docs, &opts, &views, &|| Ok(())).is_err());
    Ok(())
}

#[test]
fn complete_phrases_win_frequency_ties_and_empty_units_are_skipped() -> Result<()> {
    let tokens = words("machine learning and machine learning");
    let modifiers = words("the rare and 123");
    let docs = [
        doc(&tokens),
        Document {
            id: "empty",
            ..doc(&modifiers)
        },
    ];
    let opts = Options {
        keywords: true,
        keyword_method: KeywordMethod::EmbedRank,
        candidate_limit: 1,
        mmr: true,
        ..Default::default()
    };
    let (mut content, _) = KeywordContent::prepare(&tokens, &keyword_role, &|| Ok(()))?;
    content.vector = vec![1., 0.];
    let (empty, text) = KeywordContent::prepare(&modifiers, &keyword_role, &|| Ok(()))?;
    assert!(text.is_empty());
    let views = [content, empty];
    let terms = candidates_for(&docs, &opts, &views, &|| Ok(()))?;
    assert_eq!(terms, ["machine learning"]);
    let phrases = BTreeMap::from([(terms[0].clone(), vec![1., 0.])]);
    let out = analyze_with_keywords(
        &docs,
        &opts,
        None,
        KeywordVectors {
            phrases: &phrases,
            content: &views,
        },
        &|| Ok(()),
        &mut |_, _| {},
    )?;
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["tf"], 2);
    assert_eq!(out.details["keywords"]["empty_documents"], 1);
    assert_eq!(out.details["keywords"]["mmr_comparisons"], 0);
    Ok(())
}

#[test]
fn incremental_mmr_matches_full_recomputation_including_negative_cosines() -> Result<()> {
    // B duplicates A, C is close, D and E are orthogonal, F points away.
    let tokens = words("A ! B ! C ! D ! E ! F");
    let docs = [doc(&tokens)];
    let phrases: BTreeMap<String, Vec<f32>> = [
        ("A", [1., 0.]),
        ("B", [5., 0.]),
        ("C", [3., 1.]),
        ("D", [0., 1.]),
        ("E", [0., -1.]),
        ("F", [-1., 0.]),
    ]
    .into_iter()
    .map(|(term, v)| (term.into(), v.to_vec()))
    .collect();
    let mut opts = Options {
        keywords: true,
        keyword_k: 4,
        ..Default::default()
    };
    let run = |o: &Options| analyze(&docs, o, None, &phrases, &|| Ok(()), &mut |_, _| {});
    let plain = run(&opts)?;
    let baseline = &plain.tables["semantic_keywords"];
    assert_eq!(
        baseline[0],
        json!({"doc_id":"d", "title":"示例", "rank":1,"term":"A","score":1., "tf":1})
    );
    assert_eq!(baseline[1]["term"], "B");
    assert_eq!(
        plain.details["keywords"]["method"],
        "document_phrase_cosine"
    );
    assert!(plain.details["keywords"].get("mmr").is_none());
    opts.mmr = true;
    for lambda in [0., 0.3, 0.5, 0.7, 1.] {
        opts.mmr_lambda = lambda;
        let out = run(&opts)?;
        assert_eq!(run(&opts)?, out);
        let rows = &out.tables["semantic_keywords"];
        let mut selected: Vec<&str> = vec![];
        let mut remaining = vec!["A", "B", "C", "D", "E", "F"];
        for (index, row) in rows.iter().enumerate() {
            let mut expected = None;
            for (i, &term) in remaining.iter().enumerate() {
                let relevance = cosine(docs[0].vector, &phrases[term])? as f64;
                let max_sim = selected
                    .iter()
                    .map(|&other| cosine(&phrases[other], &phrases[term]).unwrap())
                    .reduce(f32::max)
                    .unwrap_or_default() as f64;
                let mmr = lambda * relevance - (1. - lambda) * max_sim;
                if expected.is_none_or(|(_, _, _, best)| mmr > best) {
                    expected = Some((i, relevance, max_sim, mmr));
                }
            }
            let (i, relevance, max_sim, mmr) = expected.unwrap();
            let term = remaining.remove(i);
            assert_eq!(row["term"], term);
            assert_eq!(row["rank"], index + 1);
            assert_eq!(row["score"], relevance);
            assert_eq!(row["max_similarity"], max_sim);
            assert_eq!(row["mmr_score"], mmr);
            selected.push(term);
        }
        let pairs = if lambda == 1. { 3 + 2 + 1 } else { 5 + 4 + 3 };
        assert_eq!(out.details["keywords"]["mmr_comparisons"], pairs);
        if lambda == 0. {
            assert_eq!(rows[1]["term"], "F");
            assert_eq!(rows[1]["max_similarity"], -1.);
        } else if lambda == 1. {
            for (new, old) in rows.iter().zip(baseline) {
                assert_eq!(new["term"], old["term"]);
                assert_eq!(new["score"], old["score"]);
            }
        }
    }
    Ok(())
}
