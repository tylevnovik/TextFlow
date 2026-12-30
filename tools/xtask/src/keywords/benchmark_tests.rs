use super::*;

#[test]
fn compact_fingerprints_preserve_order_numbers_and_selection_fields() -> Result<()> {
    let table = json!([{"b":[1.0,-0.0,0.000001,1e-7,1e21],"a":"汉字"}]);
    assert_eq!(
        table_hash(&table)?,
        digest(r#"[{"b":[1,0,0.000001,1e-7,1e+21],"a":"汉字"}]"#)
    );
    let mut selection = [
        json!({"doc_id":"a","term":"t","rank":1,"score":1.0,"max_similarity":0,"mmr_score":0.5}),
        json!({"doc_id":"a","term":"u","rank":2,"score":0.8,"max_similarity":0.2,"mmr_score":0.3}),
    ];
    let (rows, first) = semantic_hashes(&selection, Some(0.5))?;
    assert_eq!(rows, digest(r#"[["a","t",1,1],["a","u",2,0.8]]"#));
    assert_eq!(first, digest(r#"[["a","t",1]]"#));
    selection[1]["mmr_score"] = json!(0.31);
    assert!(semantic_hashes(&selection, Some(0.5)).is_err());
    Ok(())
}

#[test]
fn cache_and_model_must_match_the_experiment() -> Result<()> {
    let cold = [json!({"model":"e5","engine":"rten/1","inferred":2,"cache_hits":0})];
    let mut warm = [json!({"model":"e5","engine":null,"inferred":0,"cache_hits":2})];
    assert_eq!(check_cache(&cold, "e5", true)?, (2, 0));
    assert_eq!(check_cache(&warm, "e5", false)?, (0, 2));
    assert!(check_cache(&warm, "e5", true).is_err());
    assert!(check_cache(&cold, "e5", false).is_err());
    assert!(check_cache(&cold, "other", true).is_err());
    warm[0]["cache_warning"] = json!("paused");
    assert!(check_cache(&warm, "e5", false).is_err());
    Ok(())
}

#[test]
fn rechecks_pair_ranking_and_set_scores() -> Result<()> {
    let mut records = load_corpus("zh", "to keywords\ta b\ta\nto keywords\ta c\ta")?;
    records[0].input.filtered_tokens = Some(vec!["a b".into(), "a".into()]);
    records[1].input.filtered_tokens = Some(vec!["a".into(), "c".into()]);
    let mut pair =
        json!({"doc_id_a":"csl-1","doc_id_b":"csl-2","similarity_method":"dice","similarity":0.5});
    check_pairs("dice", &records, &[pair.clone()])?;
    pair["similarity_method"] = json!("jaccard");
    assert!(check_pairs("jaccard", &records, &[pair.clone()]).is_err());
    pair["similarity"] = json!(0.333333);
    check_pairs("jaccard", &records, &[pair])?;
    let cosine = |score| json!({"similarity_method":"cosine","similarity":score});
    assert!(check_pairs("cosine", &records, &[cosine(0.3), cosine(0.4)]).is_err());
    Ok(())
}

#[test]
fn rejects_unpinned_corpus_without_running_compute() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let out = temp.path().join("report.json");
    let args = Args {
        exe: std::env::current_exe()?,
        data: temp.path().into(),
        out: out.clone(),
        scratch: temp.path().into(),
        model_dir: None,
        mode: "lexical".into(),
        language: "zh".into(),
        model: "multilingual-e5-small".into(),
        threads: 2,
        repeats: 1,
        limit: 3,
        candidates: 16,
        min_length: 1,
    };
    fs::write(temp.path().join("csl.tsv"), "to keywords\tinvalid\tcorpus")?;
    assert!(
        run(args)
            .unwrap_err()
            .to_string()
            .contains("verify benchmark source bytes")
    );
    assert!(!out.exists());
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}
