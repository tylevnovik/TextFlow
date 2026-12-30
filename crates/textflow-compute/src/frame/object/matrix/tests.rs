use super::*;
use crate::frame::transform;

fn frame(rows: Value) -> Frame {
    Frame::from_rows(rows.as_array().unwrap().clone()).unwrap()
}
fn run(kind: &str, c: Value, a: &Frame, b: Option<&Frame>) -> Result<Frame> {
    transform(kind, &c, a, b, &RunControl::default())
}
fn dense_params() -> Value {
    json!({"id_field":"doc","unit":"document","vector_format":"vector","vector_field":"v"})
}
fn fit_params() -> Value {
    json!({"groups":2,"document_iterations":30,"start_mode":"richest"})
}
fn eval_params() -> Value {
    json!({"alignment":"same","evaluation_distance":"cosine","silhouette_samples":0})
}
fn signed() -> Frame {
    frame(
        json!([{"doc":"e","v":"[0,0]"},{"doc":"b","v":"[4,0.1]"},{"doc":"d","v":"[-4,0]"},{"doc":"c","v":"[-4,0.1]"},{"doc":"a","v":"[4,0]"}]),
    )
}
#[test]
fn signed_vectors_share_handles_keep_exclusions_and_explain_scores() {
    let m = run("vector_matrix", dense_params(), &signed(), None).unwrap();
    assert_eq!(m.audit["nonzero"], 6);
    assert_eq!(m.audit["zero_rows"], 1);
    assert_eq!(m.origins[0], [Origin(0, 4)]);
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    assert_eq!(g.audit["actual_k"], 2);
    assert_eq!(g.rows[0]["group_id"], g.rows[1]["group_id"]);
    assert_ne!(g.rows[0]["group_id"], g.rows[2]["group_id"]);
    assert!(g.rows[4]["group_id"].is_null());
    let p = run("matrix_projection", Value::Null, &m, None).unwrap();
    assert!(p.rows[4]["x"].is_null());
    assert!(p.rows[0]["x"].as_f64().unwrap() * p.rows[3]["x"].as_f64().unwrap() < 0.);
    let s = run("group_summary", Value::Null, &g, None).unwrap();
    assert_eq!(s.rows[0]["share"], 0.5);
    assert_eq!(s.rows[0]["assigned"], 4);
    assert_eq!(s.rows[0]["total"], 5);
    let q = run("matrix_evaluation", eval_params(), &m, Some(&g)).unwrap();
    assert_eq!(q.rows.len(), 3);
    assert_eq!(q.origins[0].len(), 8);
    assert_eq!(q.origins[1].len(), 4);
    assert_eq!(q.rows[1]["nearest_cluster_id"], q.rows[2]["cluster_id"]);
    assert!(q.rows[0]["silhouette_score"].as_f64().unwrap() > 0.99);
    assert_eq!(q.audit["excluded_count"], 1);
    let mut reversed = signed();
    reversed.rows.reverse();
    let again = run("vector_matrix", dense_params(), &reversed, None).unwrap();
    assert_eq!(again.audit["space_id"], m.audit["space_id"]);
    assert_eq!(
        run("matrix_clusters", fit_params(), &again, None)
            .unwrap()
            .rows,
        g.rows
    );
}
#[test]
fn provided_members_must_align_by_key_unit_and_space() {
    let m = run("vector_matrix", dense_params(), &signed(), None).unwrap();
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    let input = frame(
        json!([{"d":"d","tag":"x"},{"d":"e","tag":null},{"d":"a","tag":"y"},{"d":"c","tag":"x"},{"d":"b","tag":"y"}]),
    );
    let mut cfg = json!({"group_field":"tag","id_field":"d","unit":"document"});
    assert!(run("map_members", cfg.clone(), &input, None).is_err());
    cfg["missing_group"] = json!("exclude");
    let mut ext = run("map_members", cfg, &input, None).unwrap();
    let pair = run("compare_members", Value::Null, &g, Some(&ext)).unwrap();
    assert_eq!(pair.rows[0]["adjusted_rand"], 1.);
    assert_eq!(pair.origins[0][1], Origin(1, 2));
    assert!(run("matrix_evaluation", eval_params(), &m, Some(&ext)).is_err());
    let mut c = eval_params();
    c["alignment"] = json!("compare");
    let q = run("matrix_evaluation", c.clone(), &m, Some(&ext)).unwrap();
    assert_eq!(q.audit["matched_space"], false);
    assert_eq!(q.audit["realigned"], 5);
    assert_eq!(q.rows[1]["cluster_id"], "y");
    assert_eq!(q.rows[1]["nearest_cluster_id"], "x");
    ext.audit["unit"] = json!("sentence");
    assert!(run("matrix_evaluation", c.clone(), &m, Some(&ext)).is_err());
    ext.audit["unit"] = json!("document");
    ext.rows[0]["object_id"] = json!("missing");
    assert!(run("matrix_evaluation", c, &m, Some(&ext)).is_err());
    ext.rows[0]["object_id"] = json!("e");
    assert!(run("compare_members", Value::Null, &g, Some(&ext)).is_err());
}
#[test]
fn term_weights_and_axes_reuse_real_counts_including_duplicate_keys() {
    let input = frame(
        json!([{"d":1,"t":"x","n":4},{"d":1,"t":"x","n":2},{"d":2,"t":"x","n":1},
        {"d":1,"t":"y","n":1},{"d":3,"t":"y","n":1},{"d":4,"t":"y","n":0}]),
    );
    let mut spaces = HashSet::new();
    for axis in ["document", "term"] {
        for weight in ["tfidf", "binary", "sqrt", "tf"] {
            let c = json!({"id_field":"d","term_field":"t","count_field":"n","axis":axis,"weighting":weight});
            let m = run("term_matrix", c, &input, None).unwrap();
            assert!(spaces.insert(m.audit["space_id"].as_str().unwrap().to_owned()));
            assert_eq!(m.origins[0].len(), 3);
            assert_eq!(
                m.audit["dimensions"],
                if axis == "document" { 2 } else { 4 }
            );
            assert_eq!(m.audit["nonzero"], 4);
            let data = handle(&m).unwrap();
            assert!(
                data.vectors
                    .rows
                    .iter()
                    .filter(|x| !x.is_empty())
                    .all(|r| (norm(r) - 1.).abs() < 1e-10)
            );
            if axis == "document" {
                assert_eq!(m.audit["zero_rows"], 1);
                let x = &data.vectors.rows[0];
                let ratio = x[0].1 / x[1].1;
                let target = match weight {
                    "binary" => 1.,
                    "sqrt" => 6f64.sqrt(),
                    _ => 6.,
                };
                assert!((ratio - target).abs() < 1e-10);
            }
        }
    }
}
#[test]
fn strict_vector_shapes_model_units_and_empty_partitions() {
    for bad in [
        json!({"doc":"a","v":"[0,1]"}),
        json!({"doc":"b","v":"[0,1,2]"}),
        json!({"doc":"b","v":"[1,0]","model":"b"}),
        json!({"doc":"b","v":"[1,0]","unit":"term"}),
        json!({"doc":"b","v":"[1,0]","dimensions":4}),
        json!({"doc":"b","v":"[1,null]"}),
        json!({"doc":"b","v":"[]"}),
    ] {
        let f = frame(json!([{"doc":"a","v":"[0,1]","model":"a"},bad]));
        assert!(run("vector_matrix", dense_params(), &f, None).is_err());
    }
    let input = frame(json!([{"id":"a","x":"0","y":0}]));
    let c = json!({"id_field":"id","unit":"record","vector_format":"wide","features":"y,x"});
    let m = run("vector_matrix", c, &input, None).unwrap();
    assert_eq!(m.audit["feature_preview"], json!(["y", "x"]));
    let g = run("matrix_clusters", fit_params(), &m, None).unwrap();
    assert_eq!(g.audit["actual_k"], 0);
    assert!(run("matrix_projection", Value::Null, &m, None).is_err());
    assert!(run("matrix_evaluation", eval_params(), &m, Some(&g)).is_err());
    assert!(run("matrix_clusters", Value::Null, &m, None).is_err());
}

#[test]
fn fixed_study_follows_explicit_metadata_ids_and_keeps_origins() {
    let m = run("vector_matrix", dense_params(), &signed(), None).unwrap();
    let meta = frame(json!([
        {"no":"d","yr":2020,"grp":2,"ty":"P","org":"Y"},
        {"no":"b","yr":2017,"grp":1,"ty":"A","org":"X"},
        {"no":"c","yr":2018,"grp":1,"ty":"P","org":"X"},
        {"no":"e","yr":2015,"grp":1,"ty":"A","org":"Y"},
        {"no":"a","yr":2010,"grp":2,"ty":"A","org":"Y"}
    ]));
    let mut c = json!({"study_metric":"research_transfer","id_field":"no","match_policy":"exact",
        "kind_field":"ty","kind_aliases":"A=论文\nP=专利","year_field":"yr","research_group_field":"grp","min_similarity":-1.0,"prior_limit":10,"top_k":2});
    let study = |cfg: &Value, t: &Frame| run("matrix_study", cfg.clone(), &m, Some(t));
    let pairs = study(&c, &meta).unwrap();
    assert_eq!(pairs.rows.len(), 4);
    assert_eq!(pairs.audit["exclusions"]["zero_vector"], 1);
    for (row, origins) in pairs.rows.iter().zip(&pairs.origins) {
        assert_eq!(origins.len(), 4);
        for (j, key) in ["source_doc_id", "target_doc_id"].iter().enumerate() {
            let Origin(0, i) = origins[j * 2] else {
                panic!()
            };
            let Origin(1, k) = origins[j * 2 + 1] else {
                panic!()
            };
            assert_eq!(m.rows[i]["object_id"], row[key]);
            assert_eq!(meta.rows[k]["no"], row[key]);
        }
    }
    c["min_similarity"] = json!(1.);
    let empty = study(&c, &meta).unwrap();
    assert!(empty.rows.is_empty());
    assert!(empty.columns.contains(&"similarity".to_string()));
    assert!(
        empty.audit["empty_reason"]
            .as_str()
            .unwrap()
            .contains("相似度")
    );
    c["study_metric"] = json!("research_gaps");
    c["research_group_field"] = json!("");
    assert!(study(&c, &meta).is_err());
    c["study_metric"] = json!("research_institutions");
    c["institution_field"] = json!("org");
    c["kind_field"] = json!("missing");
    c["year_field"] = json!("absent");
    let orgs = study(&c, &meta).unwrap();
    // The two Y vectors are antipodal. A zero centre is no observation.
    assert!(orgs.rows.is_empty());
    assert!(
        orgs.audit["empty_reason"]
            .as_str()
            .unwrap()
            .contains("重心为零")
    );
    assert_eq!(orgs.audit["origin_scope"], "representatives");
    let mut altered = meta;
    altered.rows[0]["org"] = json!("X");
    let orgs = study(&c, &altered).unwrap();
    assert_eq!(orgs.rows.len(), 1);
    assert_eq!(orgs.origins[0].len(), 4);
    altered.rows[0]["no"] = json!("xx");
    assert!(study(&c, &altered).is_err());
    c["match_policy"] = json!("intersection");
    let reduced = study(&c, &altered).unwrap();
    assert_eq!(
        reduced.audit["exclusions"],
        json!({"missing_metadata":1,"metadata_only":1,"zero_vector":1})
    );
    altered.rows[0]["no"] = json!("a");
    assert!(
        study(&c, &altered)
            .unwrap_err()
            .to_string()
            .contains("重复")
    );
}

#[test]
fn credited_institution_totals_and_distinct_support_use_separate_denominators() -> Result<()> {
    let input = frame(
        json!([{"id":"01","g":"A"},{"id":"02","g":"A"},{"id":"03","g":"B"},{"id":"04","g":"B"}]),
    );
    let members = run(
        "map_members",
        json!({"id_field":"id","group_field":"g","unit":"document"}),
        &input,
        None,
    )?;
    let meta = frame(json!([
        {"id":"02","name":"Y","y":2019},
        {"id":"01","name":"X;X1;Y","y":2019},
        {"id":"03","name":"X","y":2019},
        {"id":"04","name":"X","y":2020}
    ]));
    let mut c = json!({"counting":"fractional","id_field":"id","institution_field":"name","match_policy":"exact",
        "year_field":"y","time_scope":"year","missing_policy":"reject","delimiters":";","aliases":"X1=X"});
    let by = |c: &Value, t: &Frame| run("group_institutions", c.clone(), &members, Some(t));
    let out = by(&c, &meta)?;
    assert_eq!(out.audit["model_fits"], 0);
    assert_eq!(out.audit["eligible"], 4);
    assert_eq!(out.audit["realigned"], 2);
    assert_eq!(out.audit["credits"], 4.);
    assert_eq!(out.rows.len(), 4);
    let a = &out.rows[0];
    assert_eq!(a["institution"], "X");
    assert_eq!(a["group_id"], "A");
    assert_eq!(a["document_count"], 1);
    assert_eq!(a["credited_documents"], 0.5);
    assert_eq!(a["group_coverage"], 0.5);
    assert_eq!(a["group_documents"], 2);
    assert_eq!(a["institution_credit"], 1.5);
    assert_eq!(a["institution_share"], 1. / 3.);
    assert_eq!(out.origins[0], [Origin(0, 0), Origin(1, 1)]);
    assert_eq!(out.rows[2]["institution_share"], 1., "independent year");
    assert_eq!(out.rows[3]["document_count"], 2);
    assert_eq!(out.rows[3]["group_coverage"], 1.);
    assert_eq!(out.rows[3]["credited_documents"], 1.5);
    for (mode, sum) in [
        ("whole", 4.),
        ("full", 5.),
        ("fractional", 4.),
        ("first", 4.),
    ] {
        c["counting"] = mode.into();
        assert_eq!(by(&c, &meta)?.audit["credits"], sum);
    }
    let mut bad = Frame::from_rows(meta.rows.clone())?;
    bad.rows[0]["id"] = "04".into();
    assert!(by(&c, &bad).is_err());
    bad.rows[0]["id"] = "2".into();
    assert!(by(&c, &bad).is_err());
    c["match_policy"] = "intersection".into();
    bad.rows[1]["name"] = json!(null);
    bad.rows[2]["y"] = json!("invalid");
    assert!(by(&c, &bad).is_err());
    c["missing_policy"] = "exclude".into();
    let out = by(&c, &bad)?;
    assert_eq!(out.audit["eligible"], 1);
    assert_eq!(out.audit["unused_metadata"], 1);
    for k in ["missing_key", "missing_institution", "missing_year"] {
        assert_eq!(out.audit["exclusions"][k], 1);
    }
    let mut wrong = members;
    wrong.audit["unit"] = "term".into();
    assert!(run("group_institutions", c, &wrong, Some(&meta)).is_err());
    Ok(())
}

#[test]
fn neighbors_retain_both_origins_and_distinguish_direction_and_reciprocity() -> Result<()> {
    // Three coincident vectors in reverse order exercise both tie directions,
    // a zero and an antipodal vector guard the full support of cosine.
    let v = frame(json!([
        {"doc":"d","v":"[-1,0]"},{"doc":"c","v":"[1,0]"},{"doc":"a","v":"[1,0]"},
        {"doc":"b","v":"[1,0]"},{"doc":"e","v":"[0,0]"}
    ]));
    let m = run("vector_matrix", dense_params(), &v, None)?;
    let pairs = |mode: &str, k: usize, min: f64, key: &str| {
        run(
            "matrix_neighbors",
            json!({"neighbor_mode":mode,"neighbors":k,"min_cosine":min,"query_object":key}),
            &m,
            None,
        )
    };
    let edges = pairs("outgoing", 1, 0., "")?;
    assert_eq!(edges.audit["eligible"], 4);
    assert_eq!(edges.audit["comparisons"], 6);
    assert_eq!(edges.audit["excluded_count"], 1);
    assert_eq!(edges.audit["unlinked_queries"], 1);
    assert_eq!(edges.audit["not_selected"], 3);
    assert_eq!(edges.rows.len(), 3);
    for (i, (a, b, r)) in [("a", "b", Some(1)), ("b", "a", Some(1)), ("c", "a", None)]
        .iter()
        .enumerate()
    {
        assert_eq!(edges.rows[i]["source"], *a);
        assert_eq!(edges.rows[i]["target"], *b);
        assert_eq!(edges.rows[i]["reverse_rank"], json!(r));
        assert_eq!(edges.rows[i]["neighbor_rank"], 1);
        assert_eq!(edges.rows[i]["space_id"], m.audit["space_id"]);
    }
    let mutual = pairs("mutual", 1, 1., "")?;
    assert_eq!(mutual.rows.len(), 1);
    assert_eq!(mutual.origins[0], [Origin(0, 0), Origin(0, 1)]);
    let both = pairs("union", 1, 1., "")?;
    assert_eq!(both.rows.len(), 2);
    assert_eq!(both.rows[1]["direction"], "undirected");
    assert!(both.rows[1]["neighbor_rank"].is_null());
    assert_eq!(both.rows[1]["reverse_rank"], 1);
    assert_eq!(both.origins[1], [Origin(0, 0), Origin(0, 2)]);
    let single = pairs("single", 6, -1., "d")?;
    assert_eq!(single.rows.len(), 3);
    assert_eq!(single.audit["comparisons"], 3);
    assert!(
        single
            .rows
            .iter()
            .all(|r| r["similarity"] == -1. && r["reverse_rank"].is_null())
    );
    assert_eq!(single.rows[2]["neighbor_rank"], 3);
    assert!(pairs("single", 1, 0., "e").is_err());
    assert!(pairs("single", 1, 0., "missing").is_err());
    assert!(pairs("outgoing", 0, 0., "").is_err());
    assert!(pairs("bad", 1, 0., "").is_err());
    assert!(pairs("union", 1, 1.1, "").is_err());
    let empty = pairs("single", 2, 0., "d")?;
    assert!(empty.rows.is_empty());
    assert!(empty.columns.iter().any(|v| v == "similarity"));
    Ok(())
}

#[test]
fn neighbors_agree_with_full_order_for_every_signed_query() -> Result<()> {
    let rows = (0..83)
        .map(|i| {
            let v = (0..16)
                .map(|j| ((i + 2) * (j + 3) * 7 % 23) as f64 - 10.)
                .collect::<Vec<_>>();
            json!({"doc":format!("v{i:02}"),"v":v})
        })
        .collect::<Vec<_>>();
    let matrix = run("vector_matrix", dense_params(), &frame(json!(rows)), None)?;
    let points = matrix
        .rows
        .iter()
        .map(|r| serde_json::from_str::<Vec<f64>>(r["vector"].as_str().unwrap()).unwrap())
        .collect::<Vec<_>>();
    let cfg = json!({"neighbor_mode":"outgoing","neighbors":13,"min_cosine":-1.});
    let nearest = run("matrix_neighbors", cfg, &matrix, None)?;
    assert_eq!(nearest.rows.len(), 83 * 13);
    let mut ranks = vec![vec![None; 83]; 83];
    for (i, v) in points.iter().enumerate() {
        let mut expected = points
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(j, w)| {
                (
                    j,
                    v.iter()
                        .zip(w)
                        .map(|(a, b)| a * b)
                        .sum::<f64>()
                        .clamp(-1., 1.),
                )
            })
            .collect::<Vec<_>>();
        expected.sort_by(|(a, x), (b, y)| y.partial_cmp(x).unwrap().then(a.cmp(b)));
        for (rank, &(j, sim)) in expected.iter().take(13).enumerate() {
            ranks[i][j] = Some(rank + 1);
            let h = &nearest.rows[13 * i + rank];
            assert_eq!(h["source"], matrix.rows[i]["object_id"]);
            assert_eq!(h["target"], matrix.rows[j]["object_id"]);
            assert!((h["similarity"].as_f64().unwrap() - sim).abs() < 1e-12);
            assert_eq!(nearest.origins[13 * i + rank], [Origin(0, i), Origin(0, j)]);
        }
    }
    for (r, p) in nearest.rows.iter().zip(&nearest.origins) {
        assert_eq!(r["reverse_rank"], json!(ranks[p[1].1][p[0].1]));
    }
    Ok(())
}

#[test]
fn each_medoid_is_the_actual_minimum_total_loss_object_and_restarts_are_separate() -> Result<()> {
    let input = frame(json!([
        {"doc":"a","v":[4,0]}, {"doc":"b","v":[5,1]}, {"doc":"c","v":[3,-1]},
        {"doc":"d","v":[-4,0]}, {"doc":"e","v":[-6,-1]}, {"doc":"f","v":[-4,2]}, {"doc":"g","v":[0,0]}
    ]));
    let matrix = run("vector_matrix", dense_params(), &input, None)?;
    let mut settings = fit_params();
    settings["cluster_method"] = "cosine_kmedoids".into();
    let members = run("matrix_clusters", settings.clone(), &matrix, None)?;
    assert_eq!(members.audit["algorithm"], "cosine_kmedoids");
    assert_eq!(members.audit["actual_k"], 2);
    assert_eq!(members.audit["excluded_count"], 1);
    let coords = matrix
        .rows
        .iter()
        .map(|r| serde_json::from_str::<Vec<f64>>(r["vector"].as_str().unwrap()).unwrap())
        .collect::<Vec<_>>();
    let distance = |i: usize, j: usize| {
        1. - coords[i]
            .iter()
            .zip(&coords[j])
            .map(|(a, b)| a * b)
            .sum::<f64>()
            .clamp(-1., 1.)
    };
    for (i, row) in members.rows.iter().enumerate() {
        assert!(row["distance_to_centroid"].is_null());
        if row["group_id"].is_null() {
            assert!(row["medoid_id"].is_null() && row["distance_to_medoid"].is_null());
            continue;
        }
        let group = members
            .rows
            .iter()
            .enumerate()
            .filter_map(|(j, m)| (m["group_id"] == row["group_id"]).then_some(j))
            .collect::<Vec<_>>();
        assert_eq!(group.len(), 3);
        let loss = |j: usize| group.iter().map(|&u| distance(j, u)).sum::<f64>();
        let &best = group
            .iter()
            .min_by(|&&a, &&b| loss(a).total_cmp(&loss(b)))
            .unwrap();
        assert_eq!(row["medoid_id"], members.rows[best]["object_id"]);
        assert!((row["distance_to_medoid"].as_f64().unwrap() - distance(i, best)).abs() < 1e-12);
    }
    let summary = run("group_summary", json!({}), &members, None)?;
    for row in &summary.rows {
        assert_eq!(row["distance_basis"], "distance_to_medoid");
        assert!(matches!(row["closest_object"].as_str(), Some("a" | "d")));
    }
    let regular = run("matrix_evaluation", eval_params(), &matrix, Some(&members))?;
    assert!(regular.audit.get("stability_runs").is_none());
    let restarts = json!({"evaluation_seed":42,"stability_runs":3});
    let tested = run(
        "matrix_stability",
        restarts.clone(),
        &matrix,
        Some(&members),
    )?;
    assert_eq!(tested.rows.len(), 3);
    assert_eq!(tested.audit["stability_runs"], 3);
    for (i, row) in tested.rows.iter().enumerate() {
        assert_eq!(row["objects"], 6);
        assert_eq!(row["algorithm"], "cosine_kmedoids");
        assert_eq!(row["seed"], 42 + i);
        assert_eq!(tested.origins[i].len(), 12);
        settings["start_mode"] = "seed".into();
        settings["seed"] = (42 + i).into();
        let second = run("matrix_clusters", settings.clone(), &matrix, None)?;
        let pair = run("compare_members", json!({}), &members, Some(&second))?;
        let independent = pair.rows[0]["adjusted_rand"].as_f64().unwrap();
        assert!((independent - row["ari"].as_f64().unwrap()).abs() <= 1e-6);
    }
    let mut invalid = Frame::from_rows(members.rows.clone())?;
    invalid.audit = members.audit.clone();
    invalid.audit["space_id"] = "same_width_wrong_space".into();
    assert!(
        run(
            "matrix_stability",
            restarts.clone(),
            &matrix,
            Some(&invalid)
        )
        .is_err()
    );
    assert!(
        run(
            "matrix_stability",
            json!({"evaluation_seed":u32::MAX,"stability_runs":2}),
            &matrix,
            Some(&members)
        )
        .is_err()
    );
    let mut trivial = fit_params();
    trivial["groups"] = 1.into();
    let single = run("matrix_clusters", trivial, &matrix, None)?;
    assert!(run("matrix_stability", restarts, &matrix, Some(&single)).is_err());
    settings["cluster_method"] = "arbitrary".into();
    assert!(run("matrix_clusters", settings, &matrix, None).is_err());
    Ok(())
}

#[test]
fn matrix_order_is_explicit_in_both_encodings_and_does_not_change_neighbor_ties() -> Result<()> {
    let mut input = frame(json!([
        {"doc":"c","v":[1,0],"position":3},{"doc":"a","v":[1,0],"position":"9"},
        {"doc":"b","v":[1,0],"position":6}
    ]));
    let mut settings = dense_params();
    settings["order_field"] = "position".into();
    let build = |t: &Frame| run("vector_matrix", settings.clone(), t, None);
    let matrix = build(&input)?;
    assert_eq!(matrix.rows[0]["object_id"], "c");
    assert_eq!(matrix.rows[2]["object_id"], "a");
    assert_eq!(matrix.origins[2], [Origin(0, 1)]);
    let links = run(
        "matrix_neighbors",
        json!({"neighbor_mode":"mutual","neighbors":1,"min_cosine":0.01}),
        &matrix,
        None,
    )?;
    assert_eq!(links.rows.len(), 1);
    assert_eq!(links.rows[0]["source"], "a");
    assert_eq!(links.rows[0]["target"], "b");
    assert_eq!(links.origins[0], [Origin(0, 2), Origin(0, 1)]);
    input.rows.reverse();
    assert_eq!(build(&input)?.rows, matrix.rows);
    for value in [json!(3), json!(-1), json!("bad"), json!(0.1), Value::Null] {
        input.rows[0]["position"] = value;
        assert!(build(&input).is_err());
    }
    let mut sparse = frame(json!([
        {"doc":"a","term":"x","count":2,"position":8},
        {"doc":"a","term":"y","count":1,"position":8},
        {"doc":"c","term":"z","count":1,"position":2}
    ]));
    let params = json!({"id_field":"doc","term_field":"term","count_field":"count","weighting":"tf","axis":"document","order_field":"position"});
    let table = run("term_matrix", params.clone(), &sparse, None)?;
    assert_eq!(table.rows[0]["object_id"], "c");
    assert_eq!(table.origins[1], [Origin(0, 0), Origin(0, 1)]);
    sparse.rows[0]["position"] = json!(7);
    assert!(run("term_matrix", params, &sparse, None).is_err());
    Ok(())
}
