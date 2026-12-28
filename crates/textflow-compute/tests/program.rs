//! A warm program must reproduce the cold run down to token order and
//! rule IDs. The row cache here is deliberately disabled for every request.
use serde_json::{json, to_value};
use std::sync::Arc;
use textflow_compute::{ProgramCache, Query, RowCache, Rule, analyze, analyze_with_cache};

#[derive(Default)]
struct Session(ProgramCache);
impl RowCache for Session {
    fn programs(&mut self) -> Option<&mut ProgramCache> {
        Some(&mut self.0)
    }
    fn load(&mut self, _: &str, _: &[u8; 32]) -> Option<Vec<u8>> {
        None
    }
    fn put(&mut self, _: &str, _: &[u8; 32], _: &[u8]) {}
}

fn sample() -> Arc<[Rule]> {
    let mut rules = vec![
        json!({"kind":"standard_terms","id":"a","source":"venus","target":"planet"}),
        json!({"kind":"standard_terms","id":"b","source":"Venus","target":"star"}),
        json!({"kind":"stopwords","id":"stop","source":"the"}),
        json!({"kind":"custom_lexicon","id":"cjk","source":"绿色交通"}),
        json!({"kind":"phrase_lexicon","id":"phrase","source":"new york"}),
    ];
    for i in 0..1024 {
        rules.push(json!({"kind":"stopwords","id":format!("test{i}"),"source":format!("omit{i}")}));
    }
    serde_json::from_value(to_value(rules).unwrap()).unwrap()
}
fn check(
    cache: &mut Session,
    rules: &Arc<[Rule]>,
    text: &str,
    options: serde_json::Value,
    hit: bool,
) {
    let query = || Query {
        rules: rules.clone(),
        options: serde_json::from_value(options.clone()).unwrap(),
        documents: vec![
            serde_json::from_value(json!({"doc_id":"sample","raw_text":text})).unwrap(),
        ],
        ..Default::default()
    };
    let expected = analyze(query()).unwrap();
    let result = analyze_with_cache(query(), Some(cache), |_, _| {}).unwrap();
    let reuse = result.reuse.unwrap();
    assert_eq!(reuse.program_reused, hit);
    assert_eq!(reuse.hits, 0);
    assert_eq!(reuse.changed, ["sample"]);
    assert_eq!(expected.input_sha256, result.input_sha256);
    assert_eq!(expected.enabled_rules, result.enabled_rules);
    assert_eq!(expected.stage_previews, result.stage_previews);
    assert_eq!(
        to_value(expected.tables).unwrap(),
        to_value(result.tables).unwrap()
    );
}

#[test]
fn sharing_requires_the_same_program_and_immutable_allocation() {
    let mut cache = Session::default();
    let rules = sample();
    let mut opts = json!({"audit":true,"preview_stages":true,"include_tokens":true});
    check(
        &mut cache,
        &rules,
        "the Venus in new york 绿色交通",
        opts.clone(),
        false,
    );
    check(
        &mut cache,
        &rules,
        "the Venus in New York 绿色交通 新文档",
        opts.clone(),
        true,
    );
    opts["min_term_frequency"] = 2.into();
    check(&mut cache, &rules, "the Venus 绿色交通", opts.clone(), true);
    opts["lowercase_english"] = false.into();
    check(
        &mut cache,
        &rules,
        "the Venus 绿色交通",
        opts.clone(),
        false,
    );
    check(&mut cache, &rules, "the Venus", opts.clone(), false);
    check(&mut cache, &rules, "the Venus omit41", opts.clone(), true);
    let mut copy: Arc<[Rule]> = rules.to_vec().into();
    check(&mut cache, &copy, "the Venus", opts.clone(), false);
    Arc::make_mut(&mut copy)[2].source = "Venus".into();
    check(&mut cache, &copy, "the Venus", opts.clone(), false);
    check(&mut cache, &copy, "the Venus", opts, true);
}

#[test]
fn a_warm_program_can_share_filters_but_never_dictionary_switches() {
    let mut rules = sample().to_vec();
    rules.push(serde_json::from_value(json!({"kind":"custom_lexicon","source":"x"})).unwrap());
    let rules: Arc<[Rule]> = rules.into();
    let mut cache = Session::default();
    for (custom, standard, important, hit) in [
        (true, true, true, false),
        (true, true, false, true),
        (false, true, false, false),
        (false, true, true, true),
        (false, false, true, false),
        (false, false, true, true),
    ] {
        check(
            &mut cache,
            &rules,
            "Venus x",
            json!({"use_custom_lexicon":custom,"apply_standard_terms":standard,
                   "keep_single_char_important_terms":important,"include_tokens":true}),
            hit,
        );
    }
}

#[test]
fn long_candidates_are_verified_against_the_entire_phrase() {
    let start = "long".repeat(60);
    let q: Query = serde_json::from_value(json!({
        "documents":[{"doc_id":"one","raw_text":format!("{start}X {start}B")}],
        "rules":[
            {"kind":"phrase_lexicon","source":format!("{start}A"),"target":"first"},
            {"kind":"phrase_lexicon","source":format!("{start}B"),"target":"second"}
        ],
        "options":{"include_tokens":true, "use_phrase_lexicon":true,"preserve_domain_phrases":true}
    }))
    .unwrap();
    let data = analyze(q).unwrap();
    let tokens = &data.tables.filtered_documents[0].filtered_tokens;
    assert!(tokens.iter().any(|s| s == "second"));
    assert!(tokens.iter().all(|s| s != "first"));
}

#[test]
fn large_phrase_sets_and_dynamic_regexes_are_not_retained() {
    for extra in [
        json!({"kind":"regex_rules","source":"te.t","target":"term"}),
        json!({"kind":"phrase_lexicon","source":"long".repeat(2050)}),
    ] {
        let mut rules = sample().to_vec();
        rules.push(serde_json::from_value(extra).unwrap());
        let rules = rules.into();
        let mut cache = Session::default();
        for _ in 0..2 {
            check(
                &mut cache,
                &rules,
                "test text new york",
                json!({"apply_regex_rules":true}),
                false,
            );
        }
    }
}
