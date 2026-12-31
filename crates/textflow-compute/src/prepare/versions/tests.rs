use super::*;
fn restored(q: &Query) -> Result<Query> {
    Ok(serde_json::from_slice(&serde_json::to_vec(q)?)?)
}
fn query() -> Query {
    let doc = |id: &str, text: &str| Document {
        doc_id: id.into(),
        raw_text: Some(text.to_owned()),
        ..Default::default()
    };
    Query {
        stage: Stage::Raw,
        documents: vec![
            doc("a", "<p>Forest PIPE pipe X pipe Remove 456 Single</p>"),
            doc("b", "new forest 456"),
        ],
        rules: vec![
            Rule {
                kind: Kind::Stopwords,
                id: "stop".into(),
                source: "remove".into(),
                target: None,
                enabled: true,
            },
            Rule {
                kind: Kind::SynonymMap,
                id: "alias".into(),
                source: "forest".into(),
                target: Some("tree".into()),
                enabled: true,
            },
        ]
        .into(),
        options: Options {
            include_tokens: true,
            filter_numeric_tokens: true,
            min_document_frequency: 2,
            audit: false,
            ..Default::default()
        },
    }
}
#[test]
fn observed_filtering_uses_the_entire_original_scope_and_preserves_multiplicity() -> Result<()> {
    let q = query();
    let result = crate::analyze(restored(&q)?)?;
    let trace = inspect_document(q, 1, "a", &RunControl::default())?;
    assert!(trace.global_filter && !trace.original_audit);
    assert!(trace.text.contains("<p>"));
    assert!(!trace.clean.as_ref().unwrap().contains("<p>"));
    assert!(trace.normalized.as_ref().unwrap().contains("forest"));
    assert_eq!(
        trace.tokens,
        [
            "forest", "pipe", "pipe", "x", "pipe", "remove", "456", "single"
        ]
    );
    assert_eq!(
        trace.applied,
        ["tree", "pipe", "pipe", "x", "pipe", "456", "single"]
    );
    assert!(trace.rules.iter().any(|r| r.rule_entry_id == "alias"));
    assert!(trace.rules.iter().any(|r| r.rule_entry_id == "stop"));
    assert_eq!(
        trace.removed,
        [
            (1, "min_df"),
            (2, "min_df"),
            (3, "min_length"),
            (4, "min_df"),
            (5, "numeric"),
            (6, "min_df")
        ]
    );
    let filtered = trace.filtered.unwrap();
    assert_eq!(filtered, ["tree"]);
    assert_eq!(
        result.tables.filtered_documents[0].filtered_tokens,
        filtered
    );
    Ok(())
}
#[test]
fn route_selects_real_options_and_stops_at_the_recorded_stage() -> Result<()> {
    let mut q = query();
    let mut o = q.options.clone();
    o.min_document_frequency = 1;
    o.apply_stopwords = false;
    q.options.text_routes.push(crate::TextRoute {
        options: o,
        steps: Default::default(),
        outputs: vec![],
        name: "second".into(),
    });
    let control = RunControl::default();
    assert!(inspect_document(restored(&q)?, 3, "a", &control).is_err());
    let t = inspect_document(restored(&q)?, 2, "a", &control)?;
    assert!(!t.global_filter);
    assert!(t.filtered.unwrap().iter().any(|s| s == "remove"));
    q.stage = Stage::Filtered;
    q.options.text_routes.clear();
    q.options.include_tokens = false;
    q.options.frequency = false;
    q.options.term_document = false;
    q.options.term_year = false;
    q.options.cooccurrence = false;
    for d in &mut q.documents {
        d.filtered_tokens = Some(vec![]);
    }
    for end in [DocumentOutput::Clean, DocumentOutput::Normalized] {
        q.options.document_output = Some(end);
        let trace = inspect_document(restored(&q)?, 1, "a", &control)?;
        let full = crate::analyze(restored(&q)?)?;
        assert_eq!(
            trace.final_text(),
            full.tables.extra["text_documents"][0]["text"]
        );
        assert_eq!(
            trace.normalized.is_some(),
            end == DocumentOutput::Normalized
        );
        assert!(trace.tokens.is_empty() && trace.filtered.is_none());
    }
    Ok(())
}
