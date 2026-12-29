use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::tempdir;
use textflow_compute::{Query, Report, analyze, analyze_with_progress, exchange};

fn request(v: Value) -> Query {
    serde_json::from_value(v).unwrap()
}
fn run(v: Value) -> Report {
    analyze(request(v)).unwrap()
}

#[test]
fn filtered_values_are_final_and_year_can_be_absent() {
    let v = json!({"stage":"filtered","documents":[
        {"doc_id":"z","filtered_tokens":["a","b","a","c"]},
        {"doc_id":"a","filtered_tokens":["c","a"],"year":2021,"title":"title"}
    ],"rules":[{"kind":"stopwords","source":"a"}],"options":{"min_token_length":99,"min_cooccurrence":1}});
    let full = run(v.clone());
    let t = &full.tables;
    assert_eq!(full.batches, ["token_statistics"]);
    assert_eq!(full.token_count, 6);
    assert_eq!(full.enabled_rules, 0);
    assert_eq!(t.frequency_table[0].tf, 3);
    assert_eq!(t.frequency_table[0].df, 2);
    assert_eq!(t.frequency_table[0].ratio, 0.5);
    assert_eq!(t.term_year_table.len(), 2);
    assert_eq!(t.term_document_table.len(), 5);
    assert_eq!(t.term_document_table[0].year, None);
    assert_eq!(t.term_year_table[0].ratio_in_year, 0.5);
    assert_eq!(t.cooccurrence_table[0].cooccurrence_count, 4);
    assert_eq!(t.view("term_document_table", 1).unwrap().1[0]["year"], "");
    assert!(t.view("garbage", 1).is_err());
    for mask in 1..16 {
        let mut q = request(v.clone());
        q.options.frequency = mask & 1 != 0;
        q.options.term_document = mask & 2 != 0;
        q.options.term_year = mask & 4 != 0;
        q.options.cooccurrence = mask & 8 != 0;
        let result = analyze(q).unwrap();
        for (i, key) in textflow_compute::RESULT_KEYS[..4].iter().enumerate() {
            let rows = result.tables.view(key, usize::MAX).unwrap();
            if mask & (1 << i) != 0 {
                assert_eq!(rows, t.view(key, usize::MAX).unwrap());
            } else {
                assert_eq!(rows.0, 0);
            }
        }
    }
}

#[test]
fn conflicts_and_global_threshold_are_auditable() {
    let result = run(json!({"stage":"tokens","documents":[
        {"doc_id":"1","tokens":["CC","ab","CITY","noise","x","12","rare"]},
        {"doc_id":"2","tokens":["Town","x","12","test"]}
    ],"rules":[
        {"kind":"standard_terms","source":"cc","id":"a","target":"bad"},
        {"kind":"synonym_map","source":"cc","target":"City"},
        {"kind":"stopwords","source":"BAD","id":"b"},
        {"kind":"near_synonym_map","source":"Town","target":"CITY","id":"c"},
        {"kind":"exclusion_terms","source":"noise","id":"d"},
        {"kind":"custom_lexicon","source":"x"},
        {"kind":"exclusion_terms","source":"x","enabled":false}
    ],"options":{"min_term_frequency":2,"filter_numeric_tokens":true,"include_tokens":true}}));
    assert_eq!(
        result.batches,
        ["dictionary", "term_totals", "filter", "token_statistics"]
    );
    assert_eq!(result.token_count, 4);
    for row in result.tables.filtered_documents {
        assert_eq!(row.filtered_tokens, ["CITY", "x"])
    }
    let audit = result.tables.audit_table;
    assert_eq!(
        audit
            .iter()
            .map(|a| a.rule_entry_id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "d", "c"]
    );
    assert_eq!(audit[1].position, Some(0));
    assert_eq!(audit[1].target_term.as_deref(), Some("bad"));
    assert_eq!(audit[1].action, "drop");
}

#[test]
fn raw_text_rules_ngrams_and_phrase_protection() {
    let result = run(json!({"documents":[{"doc_id":"1",
    "raw_text":"<i>ＤＡＴＡ</i> science, s77 s89 https://example.com phrase_marker_0"}],
    "options":{"include_tokens":true,"enable_ngrams":true,"first_match":true},
    "rules":[
        {"kind":"phrase_lexicon","source":"Data science"},
        {"kind":"phrase_lexicon","source":"data","target":"short"},
        {"kind":"regex_rules","source":r"s\d+","target":"code","id":"digits"},
        {"kind":"regex_rules","source":"code","target":"alt"}
    ]}));
    let doc = &result.tables.filtered_documents[0];
    assert_eq!(doc.phrase_hits, ["Data_science"]);
    assert_eq!(
        doc.filtered_tokens,
        [
            "Data_science",
            "code",
            "code",
            "phrase_marker_0",
            "Data_science_code",
            "code_code",
            "code_phrase_marker_0"
        ]
    );
    let a = &result.tables.audit_table[0];
    assert_eq!(a.occurrences, 2);
    assert_eq!(a.rule_entry_id, "digits");
    assert_eq!(result.tables.audit_table.len(), 2);
    let phrase = &result.tables.audit_table[1];
    assert_eq!(phrase.action, "protect");
    assert_eq!(phrase.position, Some(0));
    assert_eq!(phrase.source_term, "data science");
    assert_eq!(phrase.target_term.as_deref(), Some("Data_science"));
}

#[test]
fn parallel_preparation_is_ordered_and_repeatable() {
    let v = json!({"documents":(0..32).map(|i|json!({"doc_id":format!("d{i}"),"raw_text":format!("value {i} alpha beta alpha")})).collect::<Vec<_>>(),
        "options":{"include_tokens":true,"normalize_numbers":true},"rules":[]});
    let mut progress = Vec::new();
    let a = analyze_with_progress(request(v.clone()), |frac, _| progress.push(frac)).unwrap();
    assert!(progress.windows(2).all(|pair| pair[0] < pair[1]));
    let b = run(v.clone());
    assert_eq!(a.input_sha256, b.input_sha256);
    assert_eq!(
        serde_json::to_value(&a.tables).unwrap(),
        serde_json::to_value(&b.tables).unwrap()
    );
    assert_eq!(a.tables.filtered_documents[10].doc_id.as_ref(), "d10");
    let mut changed = request(v);
    changed.documents[1].year = Some(2001);
    assert_ne!(a.input_sha256, analyze(changed).unwrap().input_sha256);
}

#[test]
fn invalid_input_and_unsupported_regex_are_explicit() {
    for query in [
        json!({"documents":[{"doc_id":"a","raw_text":"one"},{"doc_id":"a","raw_text":"two"}]}),
        json!({"stage":"filtered","documents":[{"doc_id":"a","tokens":["hi"]}]}),
        json!({"documents":[],"options":{"cooccurrence_window":129}}),
        json!({"documents":[],"options":{"enable_ngrams":true,"ngram_max":7}}),
        json!({"documents":[],"rules":[{"kind":"regex_rules","source":"(?<=x"}]}),
        json!({"documents":[],"rules":[{"kind":"regex_rules","source":"(x)","target":r"\2"}]}),
    ] {
        assert!(analyze(request(query)).is_err())
    }
    assert!(
        serde_json::from_value::<Query>(json!({"documents":[],"options":{"max_term":5}})).is_err()
    );
    assert_eq!(run(json!({"documents":[]})).token_count, 0);
}

#[test]
fn cli_reads_utf8_and_refuses_to_overwrite() {
    let dir = tempdir().unwrap();
    let p = dir.path().join("测试.CSV");
    fs::write(
        &p,
        "\u{feff}编号,标题,正文,年份\r\n1,=demo,\"Alpha, beta\nalpha\",2022\r\n",
    )
    .unwrap();
    let input = exchange::load(&p).unwrap();
    assert_eq!(
        input.documents[0].raw_text.as_deref(),
        Some("=demo\n\nAlpha, beta\nalpha")
    );
    let dest = dir.path().join("结果");
    let cli = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_textflow-compute"));
        cmd.arg("--input").arg(&p).arg("--export").arg(&dest);
        cmd.output().unwrap()
    };
    let r = cli();
    assert!(r.status.success());
    let summary: Value = serde_json::from_slice(&r.stdout).unwrap();
    assert_eq!(summary["document_count"], 1);
    let data = fs::read_to_string(dest.join("term_document_table.csv")).unwrap();
    assert!(data.starts_with('\u{feff}'));
    assert!(data.contains("'=demo"));
    let original = fs::read(dest.join("report.json")).unwrap();
    let report: Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(report["tables"]["term_document_table"][0]["title"], "=demo");
    assert!(!cli().status.success());
    assert_eq!(original, fs::read(dest.join("report.json")).unwrap());
    let tsv = dir.path().join("one.tsv");
    fs::write(&tsv, "id\ttext\tyear\nz\t\tbad\n").unwrap();
    assert!(exchange::load(&tsv).is_err());
    fs::write(&tsv, "id\ttext\tyear\nz\ttext\t2019\n").unwrap();
    assert_eq!(exchange::load(&tsv).unwrap().documents[0].year, Some(2019));
}
#[test]
fn short_rules_cannot_hit_generated_markers_or_override_a_longer_phrase() {
    let result = run(json!({"documents":[
        {"doc_id":"a","raw_text":"Rare Earth rare earth marker 0 earth ABCDE B.DE ÉTÉ"}
    ],"rules":[
        {"kind":"phrase_lexicon","source":"rare earth","target":"mineral"},
        {"kind":"phrase_lexicon","source":"marker","target":"mark"},
        {"kind":"phrase_lexicon","source":"0","target":"zero"},
        {"kind":"phrase_lexicon","source":"earth","target":"world"},
        {"kind":"phrase_lexicon","source":"ab","target":"short"},
        {"kind":"phrase_lexicon","source":"bcde","target":"long"},
        {"kind":"phrase_lexicon","source":"bcde","target":"second"},
        {"kind":"phrase_lexicon","source":"B.DE","target":"dot"},
        {"kind":"phrase_lexicon","source":"été","target":"summer"}
    ],"options":{"min_token_length":1, "normalize_punctuation":false,"include_tokens":true,"phrase_matching":"substring"}}));
    let t = &result.tables.filtered_documents[0];
    assert_eq!(
        t.filtered_tokens,
        [
            "mineral", "mineral", "mark", "zero", "world", "a", "long", "dot", "summer"
        ]
    );
    assert_eq!(
        t.phrase_hits,
        ["mineral", "mark", "world", "long", "dot", "summer", "zero"]
    );
}
#[test]
fn cpu_backend_requires_an_explicit_embedding_and_valid_name() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_textflow-compute"))
            .args(args)
            .output()
            .unwrap()
    };
    for (args, expected) in [
        (&["--backend", "specialized"][..], "--embed"),
        (&["--backend", "unlisted"], "有效的推理引擎"),
        (
            &["--backend", "rten", "--backend", "specialized_q8"],
            "重复指定",
        ),
    ] {
        let result = run(args);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
    }
    let help = run(&["--help"]);
    assert!(help.status.success());
    let usage = String::from_utf8_lossy(&help.stdout);
    for backend in ["rten_parallel", "specialized", "specialized_q8"] {
        assert!(usage.contains(backend));
    }
}

#[test]
fn explicit_thread_limit_overrides_environment_preserving_tables() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("request.json");
    fs::write(&input,json!({"documents":(0..24).map(|i|json!({"doc_id":i.to_string(),"raw_text":"alpha Beta gamma gamma"})).collect::<Vec<_>>()}).to_string()).unwrap();
    let run = |threads: &str| {
        Command::new(env!("CARGO_BIN_EXE_textflow-compute"))
            .env("TEXTFLOW_THREADS", "6")
            .arg("--input")
            .arg(&input)
            .args(["--threads", threads])
            .output()
            .unwrap()
    };
    let parsed = |s: &str| serde_json::from_slice::<Value>(&run(s).stdout).unwrap();
    let single = parsed("1");
    let many = parsed("6");
    assert_eq!(single["parallelism"], 1);
    assert_eq!(single["tables"], many["tables"]);
    assert_eq!(single["input_sha256"], many["input_sha256"]);
    for v in ["0", "33", "nan", "-1"] {
        assert!(!run(v).status.success())
    }
}
