use super::*;

fn close(value: &Value, expected: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() < 1e-12,
        "{value} != {expected}"
    );
}

fn paper(id: u32, body: &str, present: &[&str], other: &[&str]) -> String {
    json!({"paper_id":id,"document":[body],"extractive_keyphrases":present,"abstractive_keyphrases":other}).to_string()
}

#[test]
fn compatibility_and_script_boundaries() {
    assert_eq!(
        normalize(" ＡＩ–２０１９ / Café,  数据  科 学! "),
        "ai 2019 café 数据科学"
    );
    assert_eq!(normalize("机器—学习 Ｒust-2 数据"), "机器学习 rust 2 数据");
    assert_eq!(normalize("ﬁeld\tStudies"), "field studies");
    assert!(normalize("!!!").is_empty());
}

#[test]
fn csl_input_excludes_labels_and_deduplicates_per_document() -> Result<()> {
    let records = load_corpus(
        "zh",
        "to keywords\t研究数据 科学与ＡＩ-２。\t数据科学_数据 科学_ai 2_未提及__！\r\nto keywords\t另一篇\t数据科学",
    )?;
    let docs: Vec<_> = records.iter().map(|r| &r.input).collect();
    assert_eq!(
        json!(docs),
        json!([
            {"doc_id":"csl-1","raw_text":"研究数据 科学与ＡＩ-２。"},
            {"doc_id":"csl-2","raw_text":"另一篇"}
        ])
    );
    assert_eq!(
        records[0].all,
        labels(["数据科学", "ai 2", "未提及"].into_iter())
    );
    assert_eq!(records[0].present, labels(["数据科学", "ai 2"].into_iter()));
    assert_eq!(records[1].all, labels(["数据科学"].into_iter()));
    assert!(records[1].present.is_empty());
    Ok(())
}

#[test]
fn inspec_restores_brackets_and_excludes_metadata() -> Result<()> {
    let mut record = json!({"paper_id":"007",
        "document":["-LRB-","A","-RRB-","-LSB-","B","-RSB-","-LCB-","C","-RCB-","x-LRB-y"],
        "extractive_keyphrases":["a","Ａ"],"abstractive_keyphrases":["A","b","hidden"],
        "doc_bio_tags":["B"],"other_metadata":{"text":["private"]},"keyword_field":"secret"});
    let records = load_corpus("en", &record.to_string())?;
    let input = json!(records[0].input);
    assert_eq!(
        input,
        json!({"doc_id":"inspec-007","raw_text":"( A ) [ B ] { C } x-LRB-y"})
    );
    record["extractive_keyphrases"] = json!(["c"]);
    record["abstractive_keyphrases"] = json!([]);
    assert_eq!(
        json!(load_corpus("en", &record.to_string())?[0].input),
        input
    );
    assert_eq!(records[0].all, labels(["a", "b", "hidden"].into_iter()));
    assert_eq!(records[0].present, labels(["a"].into_iter()));
    Ok(())
}

#[test]
fn fixed_cutoffs_deduplicate_matches_and_macro_average() -> Result<()> {
    let records = load_corpus(
        "en",
        &[
            paper(
                1,
                "Graph learning",
                &["graph learning"],
                &["abstract", "data mining"],
            ),
            paper(2, "only", &["only"], &[]),
            paper(3, "span", &[], &["bridge"]),
        ]
        .join("\n"),
    )?;
    let rows = [
        json!({"scope":"project","keyword":"only","rank":1,"score":1}),
        json!({"doc_id":"inspec-1","keyword":"Graph-Learning","rank":1,"score":1}),
        json!({"doc_id":"inspec-3","keyword":"bridge","rank":1,"score":1}),
        json!({"doc_id":"inspec-1","keyword":"graph learning","rank":2,"score":0.8}),
        json!({"doc_id":"inspec-1","keyword":"abstract","rank":3,"score":0.7}),
        json!({"doc_id":"inspec-1","keyword":"data mining","rank":4,"score":0.6}),
    ];
    let (scores, _) = measure(&rows, &records, 3)?;
    assert_eq!(scores["docs"], 3);
    assert_eq!(scores["eligible"], 2);
    close(&scores["meanReturned"], 4. / 3.);
    close(&scores["coverage"], 2. / 3.);
    close(&scores["hitRate"], 2. / 3.);
    close(&scores["precision"], 1. / 3.);
    close(&scores["recall"], (2. / 3. + 1.) / 3.);
    close(&scores["f1"], (4. / 6. + 2. / 4.) / 3.);
    close(&scores["presentF1"], 0.25);
    close(&scores["lexicalOverlap"], 1. / 3.);
    assert!(scores["meanMaxCosine"].is_null());
    Ok(())
}

#[test]
fn no_extractive_labels_and_no_predictions() -> Result<()> {
    let records = load_corpus("zh", "to keywords\t理论研究\t控制系统")?;
    assert_eq!(
        measure(&[], &records, 5)?.0,
        json!({
            "docs":1,"eligible":0,"meanReturned":0.0,"coverage":0.0,"hitRate":0.0,"precision":0.0,
            "recall":0.0,"f1":0.0,"presentF1":null,"lexicalOverlap":null,"meanMaxCosine":null
        })
    );
    Ok(())
}

#[test]
fn coverage_includes_misses_and_hits_require_whole_phrase() -> Result<()> {
    let records = load_corpus(
        "en",
        &[
            paper(1, "Neural networks", &["neural networks"], &[]),
            paper(2, "Models", &["models"], &[]),
        ]
        .join("\n"),
    )?;
    let rows = [
        json!({"doc_id":"inspec-1","term":"networks","rank":1,"score":1}),
        json!({"doc_id":"inspec-1","term":"neural network","rank":2,"score":0.9}),
        json!({"doc_id":"inspec-2","term":"MODELS","rank":1,"score":0.8}),
    ];
    let (scores, _) = measure(&rows, &records, 5)?;
    close(&scores["coverage"], 1.);
    close(&scores["hitRate"], 0.5);
    close(&scores["precision"], 1. / 10.);
    close(&scores["f1"], 1. / 6.);
    close(&scores["presentF1"], 1. / 6.);
    Ok(())
}

#[test]
fn pooled_overlap_excludes_first_cosines() -> Result<()> {
    let records = load_corpus("zh", "to keywords\t数据\t数据\nto keywords\tgraph\tgraph")?;
    let rows = [
        ("csl-1",1,"数据 data data",0.), ("csl-1",2,"数DATA",0.75), ("csl-1",3,"数据 AI",-0.5),
        ("csl-1",4,"ignored",1.), ("csl-2",1,"Graph-NET",0.), ("csl-2",2,"net graph graph",0.125)
    ].map(|(id,rank,term,sim)| json!({"doc_id":id,"rank":rank,"term":term,"max_similarity":sim,"score":0.5}));
    let (scores, _) = measure(&rows, &records, 3)?;
    close(&scores["lexicalOverlap"], (2. / 3. + 0.5 + 0.25 + 1.) / 4.);
    close(&scores["meanMaxCosine"], (0.75 - 0.5 + 0.125) / 3.);
    let (one, _) = measure(&rows, &records, 1)?;
    assert!(one["lexicalOverlap"].is_null() && one["meanMaxCosine"].is_null());
    Ok(())
}

#[test]
fn invalid_corpora_and_ranked_rows_are_rejected() -> Result<()> {
    let record = paper(1, "word", &["word"], &[]);
    assert!(load_corpus("en", &format!("{record}\n{record}")).is_err());
    assert!(load_corpus("en", &paper(1, "word", &[], &["?!"])).is_err());
    assert!(load_corpus("en", &record.replace("\"paper_id\":1", "\"paper_id\":null")).is_err());
    assert!(load_corpus("zh", "to keywords\t正文\t标签\t额外列").is_err());
    let records = load_corpus("en", &record)?;
    let row = json!({"doc_id":"inspec-1","term":"word","rank":1,"score":1});
    for (field, value) in [
        ("doc_id", json!("unknown")),
        ("rank", json!(2)),
        ("score", json!(f64::NAN)),
        ("score", json!(f64::INFINITY)),
    ] {
        let mut invalid = row.clone();
        invalid[field] = value;
        assert!(measure(&[invalid], &records, 5).is_err());
    }
    assert!(measure(&[row.clone(), row], &records, 5).is_err());
    assert!(measure(&[], &[], 5).is_err());
    assert!(measure(&[], &records, 0).is_err());
    Ok(())
}

#[test]
fn medians_and_document_level_paired_intervals() -> Result<()> {
    assert_eq!(median(vec![4., 1., 3., 2.])?, 2.5);
    assert_eq!(median(vec![1., 90., 6.])?, 6.);
    assert!(median(vec![f64::INFINITY]).is_err());
    let base = vec![("a".into(), 0.5), ("b".into(), 0.25)];
    let changed = vec![("b".into(), 0.75), ("a".into(), 0.)];
    assert_eq!(
        paired_f1(&changed, &base)?,
        json!({"delta":0.0,"normal95":[-0.98,0.98],"improved":1,"worsened":1})
    );
    assert!(paired_f1(&base, &vec![("c".into(), 0.), ("b".into(), 0.)]).is_err());
    Ok(())
}
