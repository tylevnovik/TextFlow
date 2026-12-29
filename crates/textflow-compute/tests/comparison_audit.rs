//! Synthetic reproductions of a changed analysis window, a zero term count
//! and an absent group. Check the emitted artifacts, not just a formatter.
use anyhow::Result;
use serde_json::{Value, json};
use std::fs;
use textflow_compute::{Report, analyze, exchange};
use textflow_files::Formats;

fn run(input: &Value) -> Result<Report> {
    analyze(serde_json::from_value(input.clone())?)
}

#[test]
fn html_and_json_use_the_same_effective_settings() -> Result<()> {
    let docs = [(2021,3),(2024,5),(2025,5),(2026,1)].map(|(year,n)|json!({
        "doc_id":year.to_string(),"year":year,"title":"Sentinel",
        "metadata":{"keyword_field":"Hydrology"},"raw_text":format!("{}battery","solar ".repeat(n))
    }));
    let mut request = json!({"stage":"raw","documents":docs,"options":{
        "cluster_k":2,"document_clusters":true,"cluster_evaluation":true,
        "technology":{"indicator_current_year":2026},
        "keywords":true,"keyword_method":"yake","include_tokens":true
    }});
    let tmp = tempfile::tempdir()?;
    for (variant, recent, baseline, distance, metric, range, expected) in [
        (
            "changed",
            1,
            2,
            "manhattan",
            "曼哈顿距离",
            "2024–2025",
            (1, 10, 0.1818, 0.2),
        ),
        (
            "default",
            3,
            5,
            "euclidean",
            "欧氏距离",
            "2019–2023",
            (11, 3, 3., 6.1111),
        ),
    ] {
        request["options"]["tuning"] = json!({
            "recent_years":recent, "baseline_years":baseline, "evaluation_distance":distance,
            "project_scoring":"maximum","yake_include_title":false,"yake_include_keywords":false
        });
        let report = run(&request)?;
        let folder = tmp.path().join(variant);
        exchange::export_with(
            &report,
            &folder,
            Formats {
                html: true,
                ..Default::default()
            },
        )?;
        let html = fs::read_to_string(folder.join("report.html"))?;
        let json: Value = serde_json::from_slice(&fs::read(folder.join("report.json"))?)?;
        let row = report.tables.extra["technology_indicator_table"]
            .iter()
            .find(|row| row["term"] == "solar")
            .unwrap();
        assert_eq!(row["recent_tf"], expected.0);
        assert_eq!(row["baseline_tf"], expected.1);
        assert_eq!(row["growth_rate"], expected.2);
        assert_eq!(row["annualized_ratio"], expected.3);
        let window = &json["operations"]["technology_indicators"]["details"];
        assert_eq!(window["recent_start"], 2027 - recent);
        assert_eq!(window["baseline_start"], 2027 - recent - baseline);
        assert_eq!(window["baseline_end"], 2026 - recent);
        assert_eq!(
            json["operations"]["cluster_evaluation"]["details"]["metric"],
            distance
        );
        for phrase in [
            metric,
            range,
            &format!("近期 {recent} 年"),
            &format!("对照 {baseline} 年"),
            "近期总词次 + 1",
            "年均次数比",
            "最大值",
            "来源为过滤词项",
        ] {
            assert!(html.contains(phrase), "{variant} did not record {phrase}");
        }
        assert!(!html.contains("近三年和此前五年"));
        assert!(!html.contains("另使用标题"));
        if variant == "changed" {
            assert!(!html.contains("欧氏距离"));
        }
    }
    Ok(())
}

fn groups() -> Value {
    json!({"stage":"raw","documents":[
        {"doc_id":"D1","institution":"A","raw_text":"solar storage"},
        {"doc_id":"D2","institution":"B","raw_text":"battery battery solar storage"}],
        "options":{
            "group_compare":{"baseline_group":"A","comparison_groups":["B"]},
            "keyness":{"baseline_group":"A","comparison_group":"B"}
        }
    })
}

fn row<'a>(report: &'a Report, table: &str, term: &str) -> &'a Value {
    report.tables.extra[table]
        .iter()
        .find(|r| r["term"] == term && (r["comparison_group"] == "B" || r["group_value"] == "B"))
        .unwrap()
}

#[test]
fn absent_terms_and_absent_groups_roundtrip_to_csv_without_fabricated_effects() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut request = groups();
    for absent in [false, true] {
        if absent {
            request["documents"].as_array_mut().unwrap().remove(0);
        }
        let report = run(&request)?;
        let folder = tmp
            .path()
            .join(if absent { "missing" } else { "one-sided" });
        exchange::export_with(
            &report,
            &folder,
            Formats {
                html: true,
                csv: true,
                ..Default::default()
            },
        )?;
        let html = fs::read_to_string(folder.join("report.html"))?;
        let reason = if absent {
            "无基准数据"
        } else {
            "仅比较组出现"
        };
        assert!(html.contains(reason) && !html.contains("500000001"));
        for (table, ratio) in [
            ("group_compare_table", "ratio_vs_baseline"),
            ("keyness_table", "relative_ratio"),
        ] {
            let r = row(&report, table, "battery");
            assert!(r[ratio].is_null() && r.get("smoothed_ratio").is_none());
            assert_eq!(r["comparison_per_10000"], 5000.);
            if absent {
                assert_eq!(r["ratio_status"], "baseline_missing");
                for key in [
                    "llr",
                    "p_value",
                    "adjusted_p_value",
                    "baseline_term_count",
                    "baseline_per_10000",
                    "difference_per_10000",
                ] {
                    assert!(r[key].is_null(), "{r}");
                }
            } else {
                assert_eq!(r["ratio_status"], "comparison_only");
                assert_eq!(r["baseline_term_count"], 0);
                assert_eq!(r["baseline_total_terms"], 2);
                assert_eq!(r["baseline_per_10000"], 0.);
                assert_eq!(r["difference_per_10000"], 5000.);
                if table == "keyness_table" {
                    assert_eq!(r["comparison_term_count"], 2);
                    assert_eq!(r["comparison_total_terms"], 4);
                    assert_eq!(r["test_count"], 3);
                    assert!(r["llr"].is_number() && r["p_value"].is_number());
                    assert!(r["test_note"].as_str().unwrap().contains("需谨慎"));
                }
                assert_eq!(row(&report, table, "solar")[ratio], 0.5);
            }
            let mut csv = csv::Reader::from_path(folder.join(format!("{table}.csv")))?;
            let columns = csv.headers()?.clone();
            let at = |name: &str| columns.iter().position(|v| v == name).unwrap();
            let battery = csv
                .records()
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .find(|r| &r[at("term")] == "battery")
                .unwrap();
            assert_eq!(&battery[at(ratio)], "");
            assert!(battery[at("comparison_reason")].contains(reason));
            assert_eq!(
                &battery[at("ratio_status")],
                r["ratio_status"].as_str().unwrap()
            );
        }
    }
    Ok(())
}

#[test]
fn optional_smoothing_only_changes_its_own_column_and_never_invents_an_empty_baseline() -> Result<()>
{
    let mut request = groups();
    let reference = run(&request)?;
    let observed = row(&reference, "keyness_table", "battery");
    for (mode, expected) in [("jeffreys", 3.), ("laplace", 2.)] {
        for stage in ["keyness", "group_compare"] {
            request["options"][stage]["smoothing"] = mode.into();
        }
        let report = run(&request)?;
        for table in ["keyness_table", "group_compare_table"] {
            let r = row(&report, table, "battery");
            assert_eq!(r["smoothed_ratio"], expected);
            assert_eq!(r["ratio_status"], "comparison_only");
        }
        let result = row(&report, "keyness_table", "battery");
        for key in [
            "llr",
            "relative_ratio",
            "p_value",
            "adjusted_p_value",
            "difference_per_10000",
        ] {
            assert_eq!(observed[key], result[key], "{key}");
        }
        let notes = exchange::analysis_report(&report, "结果")?.notes.join(" ");
        assert!(notes.contains("总数 + 2α"));
    }
    request["documents"][0]["raw_text"] = "".into();
    let report = run(&request)?;
    let result = row(&report, "keyness_table", "battery");
    assert_eq!(result["ratio_status"], "baseline_empty");
    assert!(result["smoothed_ratio"].is_null());
    assert_eq!(result["baseline_total_documents"], 1);
    Ok(())
}

#[test]
fn document_incidence_and_corrected_significance_are_independent_filters() -> Result<()> {
    let mut q = groups();
    q["options"]["keyness"]["count_unit"] = "document".into();
    let r = run(&q)?;
    let battery = row(&r, "keyness_table", "battery");
    assert_eq!(battery["comparison_document_count"], 1);
    assert_eq!(battery["comparison_term_count"], 2);
    assert_eq!(battery["comparison_per_10000"], 10000.);
    assert_eq!(battery["test_count"], 1);
    let constant = row(&r, "keyness_table", "solar");
    assert_eq!(constant["relative_ratio"], 1.);
    assert!(constant["p_value"].is_null());
    q["options"]["keyness"]["min_documents"] = 2.into();
    assert_eq!(run(&q)?.tables.extra["keyness_table"].len(), 2);

    let mut q = groups();
    q["documents"][0]["raw_text"] = format!("{}common", "alpha ".repeat(30)).into();
    q["documents"][1]["raw_text"] = format!("{}common", "battery ".repeat(30)).into();
    q["options"]["keyness"]["p_adjustment"] = "bonferroni".into();
    let all = run(&q)?;
    let original = row(&all, "keyness_table", "battery");
    assert_eq!(original["test_count"], 3);
    assert_eq!(
        original["adjusted_p_value"],
        3. * original["p_value"].as_f64().unwrap()
    );
    let one_side = row(&all, "keyness_table", "alpha");
    assert_eq!(one_side["ratio_status"], "baseline_only");
    assert_eq!(one_side["relative_ratio"], 0.);
    assert!(one_side["difference_per_10000"].as_f64().unwrap() < 0.);
    for (key, value) in [("min_rate_difference", 100.), ("significance_level", 0.05)] {
        let mut filtered = q.clone();
        filtered["options"]["keyness"][key] = value.into();
        let report = run(&filtered)?;
        assert_eq!(report.tables.extra["keyness_table"].len(), 2);
        assert_eq!(
            row(&report, "keyness_table", "battery")["adjusted_p_value"],
            original["adjusted_p_value"]
        );
        assert_eq!(
            report.operations["keyness_analysis"].details["test_count"],
            3
        );
    }
    Ok(())
}

#[test]
fn empty_or_inconsistent_selections_are_explained_and_old_snapshots_stay_unknown() -> Result<()> {
    let mut q = groups();
    for (base, target, explanation) in [
        ("", "B", "未指定基准组"),
        ("A", "", "未指定比较组"),
        ("A", "C", "找不到分组"),
        ("A", "A", "比较组与基准组相同"),
    ] {
        q["options"]["keyness"]["baseline_group"] = base.into();
        q["options"]["keyness"]["comparison_group"] = target.into();
        let r = run(&q)?;
        let d = &r.operations["keyness_analysis"].details;
        assert!(
            exchange::method_note("keyness_analysis", d)
                .unwrap()
                .contains(explanation)
        );
        assert!(
            r.tables.extra["keyness_table"]
                .iter()
                .all(|v| v["llr"].is_null())
        );
    }
    let old = json!({"current_year":2026});
    let note = exchange::method_note("technology_indicators", &old).unwrap();
    assert!(note.contains("未记录") && !note.contains("三年"));
    let note = exchange::method_note("cluster_evaluation", &json!({})).unwrap();
    assert!(note.contains("未记录") && !note.contains("欧氏"));
    let note =
        exchange::method_note("keyword_extraction", &json!({"keyword_method":"yake"})).unwrap();
    assert!(note.contains("未记录") && !note.contains("标题"));
    Ok(())
}

#[test]
fn rejects_unrecognized_or_out_of_range_parameters() {
    for (key, value) in [
        ("count_unit", json!("paragraph")),
        ("smoothing", json!("silent")),
        ("min_documents", json!(0)),
        ("p_adjustment", json!("unknown")),
        ("significance_level", json!(1.1)),
        ("min_rate_difference", json!(10001)),
    ] {
        let mut q = groups();
        q["options"]["keyness"][key] = value;
        assert!(run(&q).is_err(), "{key}");
    }
}

#[test]
fn sibling_comparisons_keep_separate_settings_and_labels() -> Result<()> {
    let mut q = groups();
    let mut second = q["options"].clone();
    second["keyness"]["count_unit"] = "document".into();
    second["keyness"]["smoothing"] = "laplace".into();
    q["options"]["analysis_passes"] = json!([{"options":second,
        "bindings":[{"operator":"keyness_analysis","node_id":"per-doc","ordinal":2,"label":"按覆盖篇数复核"}]
    }]);
    let r = run(&q)?;
    let first = row(&r, "keyness_table", "battery");
    assert_eq!(first["comparison_per_10000"], 5000.);
    let values = serde_json::to_value(&r.tables)?;
    let second = values["keyness_table__2"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["term"] == "battery")
        .unwrap();
    assert_eq!(second["comparison_per_10000"], 10000.);
    assert_eq!(second["smoothed_ratio"], 2.);
    let notes = exchange::analysis_report(&r, "结果")?.notes;
    let branch = notes.iter().find(|s| s.contains("按覆盖篇数复核")).unwrap();
    assert!(branch.contains("输出 2") && branch.contains("文档有无") && branch.contains("Laplace"));
    Ok(())
}
