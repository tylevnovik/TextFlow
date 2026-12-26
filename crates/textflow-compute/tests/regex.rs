//! Expected texts and counts come from CPython 3.12 re.subn(" " + target + " ")
//! followed by TextFlow's whitespace collapse. No Python runtime in this test.
use anyhow::Result;
use serde_json::{Value, json};
use textflow_compute::{Query, analyze, validate_pattern};

fn request(text: &str, rules: Value) -> Query {
    serde_json::from_value(json!({
        "documents":[{"doc_id":"D1", "raw_text":text}],
        "rules":rules,
        "options":{"preview_stages":true, "language_mode":"en", "audit":true,
            "lowercase_english":false, "normalize_whitespace":false,
            "strip_urls":false, "strip_html":false, "full_half_width_normalize":false,
            "normalize_punctuation":false}
    }))
    .unwrap()
}

#[test]
fn python_replacements_and_audit() {
    let cases = [
        (
            r#"(?<=编号)(\d+)(?=号)"#,
            r#"ID_\1"#,
            "编号123号 编号7号 其他32号",
            "编号 ID_123 号 编号 ID_7 号 其他32号",
            2,
        ),
        (
            r#"(?<!pre)fix(?!ing)"#,
            r#"target"#,
            "fix prefix fixing suffix",
            "target prefix fixing suf target",
            2,
        ),
        (
            r#"(?P<first>[A-Z]+)-(?P<number>\d+)"#,
            r#"\g<number>:\g<first>:\g<0>"#,
            "AB-12 CN-44",
            "12:AB:AB-12 44:CN:CN-44",
            2,
        ),
        (
            r#"\b(\w+)\s+\1\b"#,
            r#"\1"#,
            "one one two TWO 三 三",
            "one two TWO 三",
            2,
        ),
        (
            r#"(?P<word>[a-z]+)\s+(?P=word)"#,
            r#"\g<word>"#,
            "one one two two",
            "one two",
            2,
        ),
        (
            r#"(?i)(?P<word>[a-z]+)\s+\1"#,
            r#"\g<word>"#,
            "one ONE TWO two",
            "one TWO",
            2,
        ),
        (
            r#"([ab])(?:,(\d+))?"#,
            r#"\2\1$1\\1"#,
            "a b,12",
            "a$1\\1 12b$1\\1",
            2,
        ),
        (
            r#"(?=(\w{2}))"#,
            r#"\1"#,
            "北京大学",
            "北京 北 京大 京 大学 大学",
            3,
        ),
        (
            r#"(x)?(y)"#,
            r#"<\1-\g<2>>\n\t\101\\"#,
            "xy y",
            "<x-y> A\\ <-y> A\\",
            2,
        ),
        (r#"x*"#, r#"z"#, "abxd", "z a z b z z d z", 5),
        (r#".*?"#, r#"<X>"#, "ab", "<X> <X> <X> <X> <X>", 5),
        (r#"(?=a)|a"#, r#"X"#, "aa", "X X X X", 4),
        (r#"^|\b|$"#, r#"!"#, "abc xyz", "! abc ! ! xyz !", 4),
        (
            r#"(?<=,)\w+(?=,|$)"#,
            r#"F"#,
            "pre,b,c,d",
            "pre, F , F , F",
            3,
        ),
        (r#"(ab)(?P<end>\d+)\1"#, r#"\g<end>"#, "ab42ab", "42", 1),
        (
            r#"(a)?(?(1)b|c)"#,
            r#"MATCH"#,
            "ab c ax bc",
            "MATCH MATCH ax b MATCH",
            3,
        ),
        (r#"(\w+)(?=.)"#, r#"\g<1>"#, "ab cd", "ab c d", 2),
        (r#"\A(\w+)\Z"#, r#"\g<0>"#, "text", "text", 1),
        (r#"\w+$"#, r#"done"#, "text\n", "done", 1),
        (
            r#"(?<=中文)(?P<num>\d{2})(?P=num)"#,
            r#"\g<num>"#,
            "中文7575 中文1717",
            "中文 75 中文 17",
            2,
        ),
        (
            r#"(?<!\d)(\d{4})(\d{4})(?!\d)"#,
            r#"\1-\2"#,
            "12345678 xxx12341234 32112345678",
            "1234-5678 xxx 1234-1234 32112345678",
            2,
        ),
    ];
    let mut errors = Vec::new();
    for (source, target, input, expected, occurrences) in cases {
        let q = request(
            input,
            json!([{"id":"rx","kind":"regex_rules","source":source,"target":target}]),
        );
        match analyze(q) {
            Ok(report) => {
                let text = &report.stage_previews[0]["normalized_text"];
                let audit = &report.tables.audit_table;
                if text != expected || audit.len() != 1 || audit[0].occurrences != occurrences {
                    errors.push(format!(
                        "{source:?} expected {expected:?} ({occurrences}), got {text} {audit:?}"
                    ));
                } else {
                    assert_eq!(audit[0].source_term, source);
                    assert_eq!(audit[0].target_term.as_deref(), Some(target));
                    assert_eq!(audit[0].rule_entry_id, "rx");
                }
            }
            Err(e) => errors.push(format!("{source:?} failed: {e:#}")),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn matching_is_ordered_first_match_stops_after_all_occurrences() -> Result<()> {
    let make = || {
        request(
            "item1 item2 item3",
            json!([
                {"id":"unused","kind":"regex_rules","source":"(?<=test)[0-9]","target":"skip"},
                {"id":"item","kind":"regex_rules","source":r"(?<=item)(\d)","target":r"id\1"},
                {"id":"id","kind":"regex_rules","source":r"id(?=\d)","target":"code"}
            ]),
        )
    };
    let mut q = make();
    q.options.first_match = true;
    let first = analyze(q)?;
    assert_eq!(
        first.stage_previews[0]["normalized_text"],
        "item id1 item id2 item id3"
    );
    assert_eq!(first.tables.audit_table.len(), 1);
    assert_eq!(first.tables.audit_table[0].occurrences, 3);
    let all = analyze(make())?;
    assert_eq!(
        all.stage_previews[0]["normalized_text"],
        "item code 1 item code 2 item code 3"
    );
    assert_eq!(all.tables.audit_table.len(), 2);
    assert_eq!(all.tables.audit_table[1].rule_entry_id, "id");
    let mut q = make();
    q.options.audit = false;
    let silent = analyze(q)?;
    assert_eq!(silent.stage_previews, all.stage_previews);
    assert!(silent.tables.audit_table.is_empty());
    Ok(())
}

#[test]
fn invalid_pattern_suggests_an_available_fix() {
    let error = validate_pattern("(?R)", "x").unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("(?R)") && message.contains("检查模式语法"));
    assert!(message.contains("不支持递归"), "{message}");
}

#[test]
fn reject_bad_patterns_and_templates_before_any_match() {
    for (source, target) in [
        ("(", "bad"),
        ("(?R)", "x"),
        ("(?P<a>x)(?P>a)", "x"),
        (r"\K", "x"),
        ("(?<=a+)b", "x"),
        (r"(x)\2", "x"),
        ("x", r"\1"),
        ("x", r"\g<bad>"),
        ("x", r"\g<>"),
        ("x", r"\g<-1>"),
        ("x", r"\g<0"),
        ("x", r"\x22"),
        ("x", r"\400"),
        ("x", "\\"),
    ] {
        assert!(
            validate_pattern(source, target).is_err(),
            "{source:?}, {target:?}"
        );
    }
    assert!(validate_pattern(&"a".repeat(65537), "one").is_err());
}

#[test]
fn regex_literals_anchors_and_equivalent_escapes_remain_distinct() -> Result<()> {
    let q = request(
        "a1b",
        json!([
            {"kind":"regex_rules","source":r"\d","target":""},
            {"kind":"regex_rules","source":r"\D","target":""}
        ]),
    );
    let report = analyze(q)?;
    assert_eq!(report.stage_previews[0]["normalized_text"], "");
    assert_eq!(report.tables.audit_table.len(), 2);
    for (source, input, want) in [
        (r"\B", "", ""),
        (r"\Z", "ABC\n", "ABC Q"),
        (r"(?a)\w+", "北abc南", "北 Q 南"),
        (r"[\b]", "a\u{8}b", "a Q b"),
        (r"\101\077", "A?", "Q"),
        (r"[$]\$", "$$", "Q"),
    ] {
        let q = request(
            input,
            json!([{"kind":"regex_rules","source":source,"target":"Q"}]),
        );
        let report = analyze(q)?;
        assert_eq!(
            report.stage_previews[0]["normalized_text"], want,
            "{source}"
        );
    }
    Ok(())
}

#[test]
fn excessive_backtracking_reports_the_document_instead_of_skipping_a_match() {
    let q = request(
        &format!("{}dc", "ab".repeat(25)),
        json!([{"kind":"regex_rules","source":r"(?i)(a|b|ab)*(?>c)","target":"Q"}]),
    );
    let err = analyze(q).expect_err("VM budget should be respected");
    let text = format!("{err:#}");
    assert!(text.contains("backtrack") && text.contains("D1"), "{text}");
}

#[test]
fn a_large_capture_expansion_is_an_error() {
    let q = request(
        &"a".repeat(8192),
        json!([
            {"kind":"regex_rules","source":r"(a+)","target":r"\1".repeat(1025)}
        ]),
    );
    let err = analyze(q).expect_err("oversized result must fail");
    let text = format!("{err:#}");
    assert!(text.contains("8 MiB") && text.contains("D1"), "{text}");
}
