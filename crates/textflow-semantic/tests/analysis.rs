use anyhow::{Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicUsize, Ordering},
};
use textflow_semantic::{
    Document, IndexKind, Options, Output, Projection, Query, analyze, candidates, cosine,
};

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

fn doc<'a>(id: &'a str, vector: &'a [f32], tokens: &'a [String]) -> Document<'a> {
    Document {
        id,
        title: id,
        vector,
        tokens,
    }
}

fn run(docs: &[Document<'_>], options: &Options) -> Output {
    let mut last = 0.;
    let output = analyze(
        docs,
        options,
        None,
        &BTreeMap::new(),
        &|| Ok(()),
        &mut |p, msg| {
            assert!(!msg.is_empty());
            assert!((last..=1.).contains(&p));
            last = p;
        },
    )
    .unwrap();
    assert_eq!(last, 1.);
    output
}

fn all() -> Options {
    Options {
        neighbors: true,
        duplicates: true,
        clusters: true,
        projection: Projection::Umap,
        topics: true,
        min_topic_size: 3,
        cluster_k: 2,
        top_k: 2,
        min_similarity: 0.5,
        ..Options::default()
    }
}

#[test]
fn cosine_validates_directions_and_handles_tail_lanes() {
    for width in [1, 2, 3, 15, 16, 17, 31, 32, 33, 512, 513, 768, 1024] {
        let a = vec![2.; width];
        let b = vec![-3.; width];
        assert!((cosine(&a, &b).unwrap() + 1.).abs() < 1e-6);
    }
    assert_eq!(cosine(&[0., 1.], &[1., 0.]).unwrap(), 0.);
    assert!(cosine(&[1., 0.], &[0.]).is_err());
    assert!(cosine(&[0., 0.], &[0., 1.]).is_err());
    assert!(cosine(&[f32::INFINITY], &[1.]).is_err());
    assert!(cosine(&[1.], &[f32::NAN]).is_err());
    assert!(cosine(&[], &[]).is_err());
}

#[test]
fn accepts_sane_defaults_rejects_invalid_values_and_bad_inputs() {
    let defaults: Options = serde_json::from_str("{}").unwrap();
    assert_eq!(defaults, Options::default());
    assert!(!defaults.enabled());
    let serialized = serde_json::to_value(&defaults).unwrap();
    for key in [
        "neighbor_limit",
        "duplicate_limit",
        "search_limit",
        "search_min_similarity",
        "bm25_k1",
        "bm25_b",
        "rrf_constant",
        "lexical_weight",
        "semantic_weight",
        "topic_terms",
        "cluster_iterations",
        "projection_iterations",
    ] {
        assert!(
            serialized.get(key).is_none(),
            "default {key} would change old request digests"
        );
    }
    for bad in [
        r#"{"neighbors":true,"top_k":0}"#,
        r#"{"min_similarity":1.1}"#,
        r#"{"duplicate_threshold":-1.1}"#,
        r#"{"cluster_k":129}"#,
        r#"{"keyword_k":65}"#,
        r#"{"min_topic_size":1}"#,
        r#"{"candidate_limit":257}"#,
        r#"{"neighbor_limit":257}"#,
        r#"{"duplicate_limit":257}"#,
        r#"{"search_limit":257}"#,
        r#"{"search_min_similarity":-1.1}"#,
        r#"{"search_min_similarity":1.1}"#,
        r#"{"bm25_k1":-0.01}"#,
        r#"{"bm25_k1":101}"#,
        r#"{"bm25_b":1.05}"#,
        r#"{"rrf_constant":1001}"#,
        r#"{"semantic_weight":-0.05}"#,
        r#"{"lexical_weight":101}"#,
        r#"{"hybrid":true,"semantic_weight":0,"lexical_weight":0}"#,
        r#"{"topic_terms":65}"#,
        r#"{"cluster_iterations":0}"#,
        r#"{"cluster_iterations":513}"#,
        r#"{"projection_iterations":1001}"#,
    ] {
        assert!(
            serde_json::from_str::<Options>(bad)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    assert!(serde_json::from_str::<Options>(r#"{"cluster":true}"#).is_err());
    let a = doc("A", &[1., 2.], &[]);
    let opts = all();
    for d in [
        a,
        doc("", &[1., 0.], &[]),
        doc("B", &[1.], &[]),
        doc("B", &[0., 0.], &[]),
    ] {
        assert!(
            analyze(
                &[a, d],
                &opts,
                None,
                &BTreeMap::new(),
                &|| Ok(()),
                &mut |_, _| {}
            )
            .is_err()
        );
    }
}

#[test]
fn empty_and_singleton_do_not_create_edges_or_topics() {
    let options = all();
    let empty = run(&[], &options);
    assert_eq!(empty.tables.len(), 6);
    assert!(empty.tables.values().all(Vec::is_empty));
    let one = run(&[doc("one", &[1.], &[])], &options);
    assert!(one.tables["semantic_neighbors"].is_empty());
    assert!(one.tables["semantic_duplicates"].is_empty());
    assert_eq!(one.tables["semantic_topics"][0]["topic_id"], -1);
    assert_eq!(one.tables["semantic_clusters"][0]["size"], 1);
    assert_eq!(one.tables["semantic_projection"][0]["x"], 0.);
    assert_eq!(one.details["projection"]["requested"], "umap");
    assert_eq!(one.details["projection"]["method"], "pca");
}

#[test]
fn exact_graph_preserves_reciprocal_ranks_and_union_limit() {
    // 0<->1, 2 -> 1 and 3 -> 2. K=1 even if UMAP requests 15 neighbours.
    let docs = [
        doc("0", &[1., 0.], &[]),
        doc("1", &[1., 0.1], &[]),
        doc("2", &[1., 0.4], &[]),
        doc("3", &[0., 1.], &[]),
    ];
    let opts = Options {
        index: IndexKind::Exact,
        top_k: 1,
        min_similarity: -1.,
        duplicate_threshold: 0.99,
        ..all()
    };
    let out = run(&docs, &opts);
    let near = &out.tables["semantic_neighbors"];
    assert_eq!(near.len(), 3);
    assert_eq!(near[0]["source_doc_id"], "0");
    assert_eq!(near[0]["target_doc_id"], "1");
    assert_eq!(near[0]["target_rank"], 1);
    assert_eq!(near[0]["source_rank"], 1);
    assert_eq!(near[1]["source_doc_id"], "1");
    assert_eq!(near[1]["target_doc_id"], "2");
    assert!(near[1]["source_rank"].is_null());
    assert_eq!(near[1]["target_rank"], 1);
    assert_eq!(out.tables["semantic_duplicates"], [near[0].clone()]);
    assert_eq!(out.details["neighbors"]["method"], "exact");
}

#[test]
fn independent_neighbor_limits_keep_one_way_edges_in_the_narrower_table() {
    let docs = [
        doc("A", &[1., 0.], &[]),
        doc("B", &[1., 0.1], &[]),
        doc("C", &[1., 0.4], &[]),
    ];
    for (neighbor_limit, duplicate_limit, narrow, wide) in [
        (1, 0, "semantic_neighbors", "semantic_duplicates"),
        (9, 1, "semantic_duplicates", "semantic_neighbors"),
    ] {
        let opts = Options {
            top_k: 2,
            neighbor_limit,
            duplicate_limit,
            min_similarity: -1.,
            duplicate_threshold: -1.,
            ..all()
        };
        assert_eq!(opts.neighbor_k().max(opts.duplicate_k()), 2);
        let out = run(&docs, &opts);
        assert_eq!(out.tables[narrow].len(), 2);
        assert_eq!(out.tables[wide].len(), 3);
        for table in [narrow, wide] {
            let pair = out.tables[table]
                .iter()
                .find(|row| row["source_doc_id"] == "B" && row["target_doc_id"] == "C")
                .unwrap();
            assert_eq!(pair["target_rank"], 1);
            if table == narrow {
                assert!(pair["source_rank"].is_null());
            } else {
                assert_eq!(pair["source_rank"], 2);
            }
        }
    }
}

#[test]
fn shared_graph_matches_standalone_tables_at_tied_cutoffs() {
    // Reverse lexical order. Y, B and A tie at 1, and each scores 0.6
    // against Z and X. Z precedes Y, X follows it, and both select only Y at K=1.
    let docs = [
        doc("Z", &[3., 4.], &[]),
        doc("Y", &[1., 0.], &[]),
        doc("X", &[3., -4.], &[]),
        doc("B", &[1., 0.], &[]),
        doc("A", &[1., 0.], &[]),
    ];
    let edge = |a: &str, b: &str, ra: Option<u8>, rb: Option<u8>, score: f32| {
        serde_json::json!({
            "source_doc_id": a, "target_doc_id": b,
            "source_title": a, "target_title": b,
            "source_rank": ra, "target_rank": rb, "similarity": score,
        })
    };
    let narrow: &[_] = &[
        edge("Z", "Y", Some(1), None, 0.6),
        edge("Y", "B", Some(1), Some(1), 1.),
        edge("Y", "X", None, Some(1), 0.6),
        edge("Y", "A", None, Some(1), 1.),
    ];
    let wide: &[_] = &[
        edge("Y", "B", Some(1), Some(1), 1.),
        edge("Y", "A", Some(2), Some(1), 1.),
        edge("B", "A", Some(2), Some(2), 1.),
    ];
    let strict: &[_] = &[narrow[1].clone(), narrow[3].clone()];
    let cases = [(1, 0.6, narrow), (1, 1., strict), (2, 1., wide)];
    // HNSW searches the entire five-row fixture at either K.
    for index in [IndexKind::Exact, IndexKind::Hnsw] {
        for (neighbor_limit, min_similarity, expected_near) in cases {
            for (duplicate_limit, duplicate_threshold, expected_dup) in cases {
                let options = Options {
                    index,
                    neighbors: true,
                    duplicates: true,
                    top_k: 2,
                    neighbor_limit,
                    duplicate_limit,
                    min_similarity,
                    duplicate_threshold,
                    ..Options::default()
                };
                let shared = run(&docs, &options);
                assert_eq!(
                    shared.details["neighbors"]["k"],
                    neighbor_limit.max(duplicate_limit)
                );
                for (table, neighbors, k, expected) in [
                    ("semantic_neighbors", true, neighbor_limit, expected_near),
                    ("semantic_duplicates", false, duplicate_limit, expected_dup),
                ] {
                    let mut only = options.clone();
                    only.neighbors = neighbors;
                    only.duplicates = !neighbors;
                    let single = run(&docs, &only);
                    assert_eq!(single.details["neighbors"]["k"], k);
                    let case = format!(
                        "{index:?} {table}, neighbors ({neighbor_limit}, {min_similarity}), \
                         duplicates ({duplicate_limit}, {duplicate_threshold})"
                    );
                    assert_eq!(shared.tables[table], single.tables[table], "{case}");
                    assert_eq!(shared.tables[table], expected, "{case}");
                }
            }
        }
    }
}

#[test]
fn hybrid_search_filters_by_cosine_before_taking_the_limit() -> Result<()> {
    let terms = words("专利");
    let docs = [
        doc("A", &[1., 0.], &[]),
        doc("B", &[0., 1.], &terms),
        doc("C", &[1., 0.1], &[]),
    ];
    let search = |search_limit, search_min_similarity| {
        let opts = Options {
            search: true,
            hybrid: true,
            top_k: 2,
            search_limit,
            search_min_similarity,
            ..Default::default()
        };
        analyze(
            &docs,
            &opts,
            Some(Query {
                text: "专利",
                vector: &[1., 0.],
                tokens: &terms,
            }),
            &BTreeMap::new(),
            &|| Ok(()),
            &mut |_, _| {},
        )
    };
    let all = search(7, -1.)?;
    assert_eq!(all.details["search"]["top_k"], 2);
    assert_eq!(all.tables["semantic_search"].len(), 2);
    assert_eq!(all.tables["semantic_search"][0]["doc_id"], "B");
    let capped = search(1, 1.)?;
    assert_eq!(capped.details["search"]["top_k"], 1);
    let rows = &capped.tables["semantic_search"];
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["doc_id"], "A");
    assert_eq!(rows[0]["rank"], 1);
    assert_eq!(rows[0]["similarity"], 1.);
    assert!(rows[0]["score"].as_f64().unwrap() < 1.);
    Ok(())
}

#[test]
fn semantic_search_and_bm25_expose_both_ranks_and_no_match_fallback() {
    let first = words("论文");
    let second = words("专利");
    let none = words("稀土");
    let docs = [doc("A", &[1., 0.], &first), doc("B", &[1., 0.1], &second)];
    let search = |hybrid, tokens: &[String]| {
        let query = Query {
            text: "专利",
            vector: &[1., 0.],
            tokens,
        };
        analyze(
            &docs,
            &Options {
                search: true,
                hybrid,
                ..Options::default()
            },
            Some(query),
            &BTreeMap::new(),
            &|| Ok(()),
            &mut |_, _| {},
        )
        .unwrap()
    };
    let dense = search(false, &second);
    assert_eq!(dense.tables["semantic_search"][0]["doc_id"], "A");
    let hybrid = search(true, &second);
    let hit = &hybrid.tables["semantic_search"][0];
    assert_eq!(hit["doc_id"], "B");
    assert_eq!(hit["semantic_rank"], 2);
    assert_eq!(hit["lexical_rank"], 1);
    assert!((hit["score"].as_f64().unwrap() - 1. / 61. - 1. / 62.).abs() < 1e-10);
    assert!((hit["lexical_score"].as_f64().unwrap() - std::f64::consts::LN_2).abs() < 1e-10);
    assert_eq!(hit["search_method"], "bm25_rrf");
    assert_eq!(hit["score_label"], "排名融合分（RRF）");
    assert!(hit["fallback_reason"].is_null());
    let fallback = search(true, &none);
    assert_eq!(fallback.details["search"]["lexical_matches"], 0);
    let fallback_rows = &fallback.tables["semantic_search"];
    let dense_rows = &dense.tables["semantic_search"];
    assert_eq!(fallback_rows.len(), dense_rows.len());
    for (a, b) in fallback_rows.iter().zip(dense_rows) {
        for key in [
            "doc_id",
            "rank",
            "score",
            "similarity",
            "semantic_rank",
            "lexical_score",
            "lexical_rank",
        ] {
            assert_eq!(a[key], b[key], "{key}");
        }
        assert_eq!(a["search_method"], "cosine");
        assert_eq!(a["score_label"], "余弦相似度");
        assert!(
            a["fallback_reason"]
                .as_str()
                .unwrap()
                .contains("BM25 无命中")
        );
        assert!(b["fallback_reason"].is_null());
        assert!(a["semantic_contribution"].is_null());
    }
    let o = Options {
        search: true,
        ..Options::default()
    };
    for q in [
        None,
        Some(Query {
            text: "Q",
            vector: &[1.],
            tokens: &[],
        }),
        Some(Query {
            text: " ",
            vector: &[1., 0.],
            tokens: &[],
        }),
    ] {
        assert!(analyze(&docs, &o, q, &BTreeMap::new(), &|| Ok(()), &mut |_, _| {}).is_err());
    }
}

#[test]
fn bm25_controls_and_weighted_rrf_preserve_raw_scores_and_explain_the_order() -> Result<()> {
    let first = words("cell");
    let second = words("cell cell storage storage storage storage");
    let docs = [doc("A", &[1., 0.], &first), doc("B", &[0., 1.], &second)];
    let opts = Options {
        search: true,
        hybrid: true,
        ..Options::default()
    };
    let search = |o: Options| {
        analyze(
            &docs,
            &o,
            Some(Query {
                text: "cell",
                vector: &[1., 0.],
                tokens: &first,
            }),
            &BTreeMap::new(),
            &|| Ok(()),
            &mut |_, _| {},
        )
    };
    let baseline = search(opts.clone())?;
    let top = &baseline.tables["semantic_search"][0];
    assert_eq!(top["doc_id"], "A");
    assert_eq!(top["score"], 2. / 61.);
    let audit = &baseline.details["search"];
    assert_eq!(audit["query"], "cell");
    assert_eq!(audit["method"], "bm25_rrf");
    assert_eq!(audit["rrf_constant"], 60);
    let tuned = Options {
        bm25_k1: 2.,
        bm25_b: 0.,
        rrf_constant: 2,
        semantic_weight: 0.25,
        lexical_weight: 1.5,
        ..opts.clone()
    };
    let output = search(tuned.clone())?;
    let top = &output.tables["semantic_search"][0];
    assert_eq!(top["doc_id"], "B");
    assert_eq!(top["lexical_rank"], 1);
    assert_eq!(top["semantic_rank"], 2);
    assert_eq!(top["similarity"], 0.);
    let idf = (3_f64 / 2.5).ln();
    assert!((top["lexical_score"].as_f64().unwrap() - idf * 1.5).abs() < 1e-12);
    assert_eq!(top["semantic_contribution"], 0.25 / 4.);
    assert_eq!(top["lexical_contribution"], 1.5 / 3.);
    assert_eq!(top["score"], 0.25 / 4. + 1.5 / 3.);
    for key in ["rrf_constant", "semantic_weight", "lexical_weight"] {
        assert_eq!(top[key], output.details["search"][key]);
    }
    let presence = search(Options {
        bm25_k1: 0.,
        semantic_weight: 0.,
        rrf_constant: 0,
        ..tuned.clone()
    })?;
    let first_two = &presence.tables["semantic_search"];
    assert_eq!(first_two[0]["doc_id"], "A");
    assert_eq!(first_two[0]["score"], 1.5);
    assert_eq!(first_two[0]["lexical_score"], first_two[1]["lexical_score"]);
    let semantic = search(Options {
        lexical_weight: 0.,
        ..tuned
    })?;
    assert_eq!(semantic.tables["semantic_search"][0]["doc_id"], "A");
    assert_eq!(semantic.tables["semantic_search"][1]["lexical_rank"], 1);
    assert_eq!(
        semantic.tables["semantic_search"][1]["lexical_contribution"],
        0.
    );
    Ok(())
}

#[test]
fn a_shared_candidate_batch_yields_document_specific_keyphrases() {
    let zh = words("数字 治理");
    let en = words("urban planning");
    let docs = [
        doc("A", &[1., 0.], &zh),
        doc("B", &[0., 1.], &en),
        doc("C", &[0., 1.], &zh),
    ];
    let pool = candidates(&docs, 16, &|| Ok(())).unwrap();
    assert_eq!(pool.len(), 6);
    assert!(pool.contains(&"数字治理".to_owned()));
    assert!(pool.contains(&"urban planning".to_owned()));
    let mut phrases: BTreeMap<_, _> = pool
        .into_iter()
        .map(|term| {
            let v = match term.as_str() {
                "数字治理" => vec![1., 0.],
                "治理" | "urban planning" => vec![0., 1.],
                _ => vec![1., 1.],
            };
            (term, v)
        })
        .collect();
    let opts = Options {
        keywords: true,
        keyword_k: 1,
        ..Options::default()
    };
    let rank = |p: &BTreeMap<_, _>| analyze(&docs, &opts, None, p, &|| Ok(()), &mut |_, _| {});
    let out = rank(&phrases).unwrap();
    assert_eq!(out.details["keywords"]["comparisons"], 9);
    let rows = &out.tables["semantic_keywords"];
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["term"], "数字治理");
    assert_eq!(rows[1]["term"], "urban planning");
    assert_eq!(rows[2]["term"], "治理");
    assert_eq!(rows[2]["score"], 1.);
    phrases.remove("治理");
    assert!(rank(&phrases).is_err());
    phrases.insert("治理".to_owned(), vec![1.]);
    assert!(rank(&phrases).is_err());
}

#[test]
fn density_separates_two_groups_leaves_noise_and_scores_class_tfidf() {
    let x = words("稀土 磁体 稀土");
    let y = words("城市 规划 城市");
    let docs = [
        doc("x0", &[1., 0.], &x),
        doc("x1", &[1., 0.02], &x),
        doc("x2", &[1., -0.02], &x),
        doc("y0", &[0., 1.], &y),
        doc("y1", &[0.01, 1.], &y),
        doc("y2", &[-0.01, 1.], &y),
        doc("noise", &[-1., -1.], &[]),
    ];
    let output = run(&docs, &all());
    let topics = &output.tables["semantic_topics"];
    for (i, row) in topics.iter().enumerate() {
        assert_eq!(row["topic_id"], [1, 1, 1, 2, 2, 2, -1][i]);
        assert_eq!(row["representative"], i == 0 || i == 3);
    }
    let words = &output.tables["semantic_topic_terms"];
    assert_eq!(words.len(), 4);
    assert_eq!(words[0]["term"], "稀土");
    assert_eq!(words[0]["tf"], 6);
    assert!((words[0]["score"].as_f64().unwrap() - 6. / 9. * 2.5f64.ln()).abs() < 1e-12);
    assert_eq!(output.details["topics"]["unassigned"], 1);
    let mut options = Options {
        cluster_iterations: 1,
        projection_iterations: 7,
        keyword_k: 2,
        topic_terms: 1,
        ..all()
    };
    let limited = run(&docs, &options);
    assert_eq!(limited.details["clusters"]["iterations"], 1);
    assert_eq!(limited.details["projection"]["epochs"], 7);
    assert_eq!(limited.details["topics"]["terms_per_topic"], 1);
    assert_eq!(limited.tables["semantic_topic_terms"].len(), 2);
    for (row, original) in limited.tables["semantic_topics"].iter().zip(topics) {
        assert_eq!(row["topic_id"], original["topic_id"]);
    }
    options.topic_terms = 0;
    options.projection = Projection::Pca;
    let inherited = run(&docs, &options);
    assert_eq!(inherited.details["topics"]["terms_per_topic"], 2);
    assert_eq!(inherited.tables["semantic_topic_terms"], *words);
    for (i, row) in output.tables["semantic_projection"].iter().enumerate() {
        assert_eq!(row["topic_id"], topics[i]["topic_id"]);
        assert_eq!(
            row["cluster_id"],
            output.tables["semantic_clusters"][i]["cluster_id"]
        );
        assert_eq!(row["method"], "umap");
        assert!(row["x"].is_number() && row["y"].is_number());
    }
}

#[test]
fn identical_rows_do_not_invent_extra_directions_or_topic_splits() {
    let ids: Vec<_> = (0..40).map(|i| i.to_string()).collect();
    let docs: Vec<_> = ids.iter().map(|s| doc(s, &[2., 4.], &[])).collect();
    let out = run(
        &docs,
        &Options {
            index: IndexKind::Hnsw,
            cluster_k: 20,
            ..all()
        },
    );
    assert_eq!(out.details["topics"]["topics"], 1);
    assert_eq!(out.details["clusters"]["groups"], 1);
    assert_eq!(out.details["projection"]["method"], "pca");
    assert!(
        out.tables["semantic_projection"]
            .iter()
            .all(|v| v["x"] == 0. && v["y"] == 0.)
    );
    assert!(out.tables["semantic_topic_terms"].is_empty());
    assert!(
        out.tables["semantic_duplicates"]
            .iter()
            .all(|r| r["similarity"] == 1.)
    );
}

#[test]
fn spherical_clusters_and_pca_align_to_the_input_axes() {
    let docs = [
        doc("x", &[1., 0.], &[]),
        doc("z", &[-4., 0.], &[]),
        doc("y", &[3., 0.], &[]),
    ];
    let result = run(
        &docs,
        &Options {
            projection: Projection::Pca,
            ..all()
        },
    );
    let g = &result.tables["semantic_clusters"];
    assert_eq!(g[0]["cluster_id"], g[2]["cluster_id"]);
    assert_ne!(g[0]["cluster_id"], g[1]["cluster_id"]);
    assert_eq!(g[0]["size"], 2);
    let xy = &result.tables["semantic_projection"];
    assert_eq!(xy[0]["x"], xy[2]["x"]);
    assert!((xy[1]["x"].as_f64().unwrap() + 4. / 3.).abs() < 1e-8);
    assert_eq!(xy[1]["y"], 0.);
    assert!(
        (result.details["projection"]["explained_variance_ratio"][0]
            .as_f64()
            .unwrap()
            - 1.)
            .abs()
            < 1e-8
    );
}

#[test]
fn randomized_hnsw_recall_and_thread_reproducibility() {
    let mut state = 8259u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) as f32 / 8388608. - 1.
    };
    let n = 220;
    let ids: Vec<_> = (0..n).map(|i| i.to_string()).collect();
    let vectors: Vec<Vec<_>> = (0..n).map(|_| (0..16).map(|_| next()).collect()).collect();
    let docs: Vec<_> = ids
        .iter()
        .zip(&vectors)
        .map(|(id, v)| doc(id, v, &[]))
        .collect();
    let opts = Options {
        neighbors: true,
        top_k: 8,
        min_similarity: -1.,
        index: IndexKind::Hnsw,
        ..Options::default()
    };
    let compare = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| run(&docs, &opts))
    };
    let ann = compare(1);
    assert_eq!(ann, compare(4));
    assert_eq!(ann.details["neighbors"]["method"], "hnsw");
    let exact = run(
        &docs,
        &Options {
            index: IndexKind::Exact,
            ..opts
        },
    );
    let pairs = |x: &Output| {
        x.tables["semantic_neighbors"]
            .iter()
            .map(|r| {
                let (a, b) = (
                    r["source_doc_id"].as_str().unwrap().to_owned(),
                    r["target_doc_id"].as_str().unwrap().to_owned(),
                );
                assert_ne!(a, b);
                (a, b)
            })
            .collect::<BTreeSet<_>>()
    };
    let (a, e) = (pairs(&ann), pairs(&exact));
    assert_eq!(a.len(), ann.tables["semantic_neighbors"].len());
    assert!(a.intersection(&e).count() * 100 > e.len() * 95);
}

#[test]
fn cancellation_propagates_and_never_returns_partial_tables() {
    let docs = [
        doc("a", &[1., 2.], &[]),
        doc("b", &[-1., 2.], &[]),
        doc("c", &[1., 0.], &[]),
    ];
    let count = AtomicUsize::new(0);
    let check = || -> Result<()> {
        if count.fetch_add(1, Ordering::Relaxed) > 2 {
            bail!("stop")
        };
        Ok(())
    };
    assert_eq!(
        analyze(
            &docs,
            &all(),
            None,
            &BTreeMap::new(),
            &check,
            &mut |_, _| {}
        )
        .unwrap_err()
        .to_string(),
        "stop"
    );
    assert!(candidates(&docs, 4, &check).is_err());
}
