use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Query, analyze, validate_options};

fn sample() -> Value {
    json!({
        "documents":[{"doc_id":"D1","raw_text":"red red blue"},{"doc_id":"D2","raw_text":"red green blue"}],
        "options":{"include_tokens":true,"preview_stages":true,
            "text_routes":[{
                "name":"strict",
                "steps":{"filter_terms":"filter_2"},
                "options":{"min_term_frequency":3,"include_tokens":true,"preview_stages":true,
                         "term_year":false,"term_document":false,"cooccurrence":false},
                "outputs":[{"local":1,"binding":{"operator":"frequency_statistics","ordinal":2,
                        "node_id":"freq_2","label":"high frequency"}}]
            }]}
    })
}

#[test]
fn filters_read_unmodified_tokens_and_keep_independent_evidence() -> Result<()> {
    let value = sample();
    let result = analyze(serde_json::from_value(value.clone())?)?;
    assert_eq!(result.routes.len(), 2);
    assert_eq!(result.document_count, 2);
    assert_eq!(result.token_count, 9);
    assert_eq!(result.routes[0].tokens, 6);
    assert_eq!(result.routes[1].tokens, 3);
    assert_eq!(result.routes[1].reused, 2);
    assert_eq!(result.routes[1].shared_from, Some(1));
    assert!(result.batches.contains(&"shared_preparation"));
    assert_eq!(result.tables.view("frequency_table", 20)?.0, 3);
    assert_eq!(result.tables.view("frequency_table__2", 20)?.0, 1);
    let mut single = value;
    single["options"] = single["options"]["text_routes"][0]["options"].take();
    let only = analyze(serde_json::from_value(single)?)?;
    for k in ["filtered_documents", "audit_table", "frequency_table"] {
        assert_eq!(
            result.tables.view(&format!("{k}__2"), 20)?,
            only.tables.view(k, 20)?
        );
    }
    assert_eq!(
        result.operations["@filter_2"].samples[0]["filtered_tokens"],
        json!(["red", "red"])
    );
    assert_eq!(result.operations["@freq_2"].details["text_route"], 2);
    Ok(())
}

#[test]
fn routes_with_opposite_dictionary_switches_do_not_share_singletons() -> Result<()> {
    let mut value = sample();
    value["rules"] = json!([{"kind":"custom_lexicon","source":"x"}]);
    value["documents"][0]["raw_text"] = "x red".into();
    let route = &mut value["options"]["text_routes"][0]["options"];
    route["min_term_frequency"] = 1.into();
    route["use_custom_lexicon"] = false.into();
    let report = analyze(serde_json::from_value(value)?)?;
    assert_eq!(report.routes[1].shared_from, None);
    assert!(report.batches.contains(&"shared_normalization"));
    for (key, expected) in [
        ("filtered_documents", json!(["x", "red"])),
        ("filtered_documents__2", json!(["red"])),
    ] {
        assert_eq!(
            report.tables.view(key, 1)?.1[0]["filtered_tokens"],
            expected
        );
    }
    Ok(())
}

#[test]
fn reject_ambiguous_names_and_invalid_projection_sources() -> Result<()> {
    for (path, value) in [
        ("/name", json!(" ")),
        ("/steps", json!({"tokenize":"freq_2"})),
        ("/steps", json!({"save_csv":"bad"})),
        ("/options/include_tokens", json!(false)),
        ("/outputs/0/binding/ordinal", json!(1)),
        ("/outputs/0/binding/ordinal", json!(0)),
        (
            "/outputs/0/binding/operator",
            json!("cooccurrence_analysis"),
        ),
        ("/outputs/0/binding/node_id", json!("filter_2")),
        ("/outputs/0/local", json!(2)),
    ] {
        let mut v = sample();
        *v["options"]["text_routes"][0].pointer_mut(path).unwrap() = value;
        let options = serde_json::from_value::<Query>(v)?.options;
        assert!(
            validate_options(&options).is_err(),
            "{path} unexpectedly accepted"
        );
    }
    let q = || serde_json::from_value::<Query>(sample()).unwrap();
    let mut options = q().options;
    options.text_routes[0].options.text_routes = q().options.text_routes;
    assert!(validate_options(&options).is_err());
    let mut options = q().options;
    let mut second = options.text_routes[0].clone();
    second.steps.clear();
    second.outputs[0].binding.node_id = "new".into();
    options.text_routes.push(second);
    assert!(validate_options(&options).is_err());
    options.text_routes[1].outputs[0].binding.ordinal = 3;
    validate_options(&options)?;
    let mut wrong = q();
    wrong.stage = textflow_compute::Stage::Tokens;
    assert!(analyze(wrong).unwrap_err().to_string().contains("原始文本"));
    Ok(())
}
#[test]
fn the_last_reader_takes_the_original_stream_and_different_tokenizers_stay_separate() -> Result<()>
{
    let mut v = sample();
    v["rules"] = json!([{"kind":"custom_lexicon","source":"x"}]);
    v["documents"][0]["raw_text"] = json!("red red blue x");
    v["options"]["keep_single_char_important_terms"] = json!(false);
    let mut q = serde_json::from_value::<Query>(v)?;
    for ordinal in [3, 4] {
        let mut next = q.options.text_routes[0].clone();
        next.name = format!("route {ordinal}");
        next.steps.clear();
        next.outputs[0].binding.ordinal = ordinal;
        next.outputs[0].binding.node_id = next.name.clone();
        next.options.min_term_frequency = 1;
        next.options.enable_ngrams = ordinal == 3;
        q.options.text_routes.push(next);
    }
    let r = analyze(q)?;
    assert_eq!(
        r.routes.iter().map(|p| p.shared_from).collect::<Vec<_>>(),
        [None, Some(1), None, Some(1)]
    );
    // The first filter discards x, the second keeps only red. The fourth
    // consumes both earlier discarded forms from the unfiltered source.
    assert_eq!(r.routes[0].tokens, 6);
    assert_eq!(r.routes[1].tokens, 3);
    assert_eq!(r.routes[3].tokens, 7);
    assert_eq!(
        r.tables.view("filtered_documents__4", 1)?.1[0]["filtered_tokens"],
        json!(["red", "red", "blue", "x"])
    );
    Ok(())
}
