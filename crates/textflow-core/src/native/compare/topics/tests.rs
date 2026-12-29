use super::*;
use crate::{
    model::{field, rows},
    result_key,
};
use flate2::{Compression, write::GzEncoder};
use rusqlite::params;
use std::io::Write;

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE artifacts(artifact_id TEXT PRIMARY KEY,run_id TEXT,node_id TEXT,kind TEXT,row_count INTEGER,payload_json_gz BLOB)").unwrap();
    db
}

fn run(id: &str) -> Value {
    json!({"run_id":id,"status":"completed","artifacts":[],"node_runs":[],
           "comparison_snapshot":{"version":2}, "execution_plan":{"analysis_outputs":{}}})
}

fn save(db: &Connection, run: &mut Value, node: &str, ordinal: usize, terms: Value, docs: Value) {
    let id = field(run, "run_id").to_owned();
    run["node_runs"].as_array_mut().unwrap().push(json!({"node_id":node,"node_type":"topic_modeling",
        "status":"completed","label":format!("项目 {node}"),"text_route":1,"output_ports":["topic_term_table","document_topic_table"]}));
    for (base, data) in [("topic_term_table", terms), ("document_topic_table", docs)] {
        let key = result_key(base, ordinal);
        let archive = format!("{id}-{key}");
        let count = rows(&data).len();
        let mut gzip = GzEncoder::new(vec![], Compression::fast());
        gzip.write_all(&serde_json::to_vec(&data).unwrap()).unwrap();
        db.execute(
            "INSERT INTO artifacts VALUES(?,?,?,'table',?,?)",
            params![archive, id, node, count as i64, gzip.finish().unwrap()],
        )
        .unwrap();
        run["artifacts"].as_array_mut().unwrap().push(
            json!({"artifact_id":archive,"result_key":key,"node_id":node,
            "row_count":count,"kind":"table","run_id":id}),
        );
        run["execution_plan"]["analysis_outputs"][&key] =
            json!({"base":base,"node_id":node,"ordinal":ordinal});
    }
}

fn term(id: usize, label: &str, word: &str, rank: usize) -> Value {
    json!({"topic_id":id,"topic_label":label,"term":word,"rank":rank})
}

fn locked(id: usize, label: &str, word: &str) -> Value {
    let mut value = term(id, label, word, 1);
    value["label_locked"] = true.into();
    value
}

#[test]
fn historical_terms_are_ranked_by_topic_and_only_the_same_node_crosses_a_branch_reorder() {
    let db = db();
    let (mut a, mut b) = (run("a"), run("b"));
    save(
        &db,
        &mut a,
        "removed",
        1,
        json!([term(0, "甲", "车", 1)]),
        json!([]),
    );
    save(
        &db,
        &mut a,
        "shared",
        2,
        json!([
            term(0, "甲", "车", 2),
            term(1, "乙", "桥", 1),
            term(0, "甲", "路", 1)
        ]),
        json!([
            {"topic_id":0,"year":2020},{"topic_id":0,"year":2020},{"topic_id":1,"year":2021},
            {"topic_id":1,"year":2020},{"topic_id":0,"year":null}
        ]),
    );
    save(
        &db,
        &mut b,
        "shared",
        1,
        json!([
            term(0, "新乙", "桥", 1),
            term(1, "新甲", "车", 1),
            term(1, "新甲", "树", 2),
            term(2, "丙", "灯", 1)
        ]),
        json!([
            {"topic_id":1,"year":2020},{"topic_id":0,"year":2021},{"topic_id":1,"year":2021},
            {"topic_id":1,"year":2022}
        ]),
    );
    save(
        &db,
        &mut b,
        "added",
        2,
        json!([term(0, "甲", "车", 1)]),
        json!([]),
    );
    let results = compare(Some(&db), &a, &b);
    assert_eq!(results.len(), 3);
    for result in &results[..2] {
        assert_eq!(result["available"], false);
        assert!(result["pairs"].is_null());
        assert!(result.to_string().contains("本轮未运行"));
    }
    let diff = &results[2];
    assert_eq!(diff["node_id"], "shared");
    assert_eq!(diff["matched"], 2);
    assert_eq!(diff["left"]["terms_key"], "topic_term_table__2");
    assert_eq!(diff["right"]["terms_key"], "topic_term_table");
    let pair = &diff["pairs"][0];
    assert_eq!(pair["left"]["terms"], json!(["路", "车"]));
    assert_eq!(pair["right"]["topic_label"], "新甲");
    assert_eq!(pair["basis"], "jaccard");
    assert_eq!(pair["similarity"], 1. / 3.);
    assert_eq!(pair["left"]["undated"], 1);
    assert_eq!(
        pair["years"],
        json!([
            {"year":2020,"left":2,"right":1,"delta":-1,"left_total":3,"right_total":1},
            {"year":2021,"left":0,"right":1,"delta":1,"left_total":1,"right_total":2},
            {"year":2022,"left":null,"right":1,"delta":null,"left_total":null,"right_total":1}
        ])
    );
    assert_eq!(diff["pairs"][1]["right"]["topic_label"], "新乙");
    assert_eq!(diff["pairs"][2]["basis"], "unmatched");
    assert!(diff["pairs"][2]["left"].is_null());
    assert!(diff["pairs"][2]["similarity"].is_null());
}

#[test]
fn double_locks_precede_overlap_but_single_locks_can_match_legacy_topics() {
    let db = db();
    let (mut a, mut b) = (run("a"), run("b"));
    save(
        &db,
        &mut a,
        "x",
        1,
        json!([
            locked(0, "固定", "甲"),
            locked(1, "A", "乙"),
            locked(2, "改名", "丙")
        ]),
        json!([]),
    );
    save(
        &db,
        &mut b,
        "x",
        1,
        json!([
            term(0, "别的", "甲", 1),
            locked(1, "固定", "丁"),
            locked(2, "B", "乙"),
            term(3, "原名", "丙", 1)
        ]),
        json!([]),
    );
    let results = compare(Some(&db), &a, &b);
    let pairs = &results[0]["pairs"];
    assert_eq!(pairs[0]["basis"], "locked");
    assert_eq!(pairs[0]["similarity"], 0.);
    assert_eq!(pairs[0]["right"]["topic_id"], 1);
    assert_eq!(pairs[1]["basis"], "unmatched");
    assert_eq!(pairs[2]["basis"], "jaccard");
    assert_eq!(pairs[2]["similarity"], 1.);
    assert_eq!(pairs[2]["right"]["topic_id"], 3);
    assert_eq!(pairs[4]["right"]["topic_label"], "B");
}

#[test]
fn global_optimum_can_override_the_largest_overlap() {
    let db = db();
    let (mut a, mut b) = (run("a"), run("b"));
    save(
        &db,
        &mut a,
        "x",
        1,
        json!([
            term(0, "1", "甲", 1),
            term(0, "1", "乙", 2),
            term(0, "1", "丙", 3),
            term(1, "2", "甲", 1)
        ]),
        json!([]),
    );
    save(
        &db,
        &mut b,
        "x",
        1,
        json!([
            term(0, "3", "甲", 1),
            term(0, "3", "乙", 2),
            term(1, "4", "丙", 1)
        ]),
        json!([]),
    );
    let results = compare(Some(&db), &a, &b);
    let pairs = &results[0]["pairs"];
    // The greedy 2/3 would leave topic 2 unmatched. 1/3 + 1/2 wins.
    assert_eq!(pairs[0]["right"]["topic_label"], "4");
    assert_eq!(pairs[1]["right"]["topic_label"], "3");
}

#[test]
fn missing_document_metadata_never_breaks_alignment_or_fabricates_years() {
    let db = db();
    let (mut a, mut b) = (run("a"), run("b"));
    let words = json!([term(0, "地铁", "轨道", 1)]);
    save(
        &db,
        &mut a,
        "x",
        1,
        words.clone(),
        json!([{"topic_id":0,"year":2021}]),
    );
    save(&db, &mut b, "x", 1, words, json!([{"topic_id":0}]));
    let result = compare(Some(&db), &a, &b);
    assert_eq!(result[0]["right"]["undated"], 1);
    assert!(field(&result[0]["right"], "year_status").contains("未记录年份"));
    b["artifacts"][1]["artifact_id"] = a["artifacts"][1]["artifact_id"].clone();
    let result = compare(Some(&db), &a, &b);
    assert_eq!(result[0]["matched"], 1);
    assert!(result[0]["pairs"][0]["right"]["document_count"].is_null());
    assert!(result[0]["pairs"][0]["years"][0]["delta"].is_null());
    assert!(field(&result[0]["right"], "year_status").contains("资料不足"));
    b["artifacts"][0]["row_count"] = 2.into();
    let result = compare(Some(&db), &a, &b);
    assert_eq!(result[0]["available"], false);
    assert!(result[0]["pairs"].is_null());
}

#[test]
fn invalid_rank_identity_lock_or_archive_is_not_an_empty_topic_list() {
    let db = db();
    let mut a = run("a");
    save(
        &db,
        &mut a,
        "x",
        1,
        json!([term(0, "X", "甲", 1)]),
        json!([]),
    );
    for (i, terms) in [
        json!([term(0, "X", "甲", 2)]),
        json!([term(0, "X", "甲", 1), term(0, "X", "乙", 1)]),
        json!([term(0, "X", "甲", 1), term(0, "Y", "乙", 2)]),
        json!([locked(0, "X", "甲"), locked(1, "X", "乙")]),
        json!((0..33).map(|i| term(i, "X", "甲", 1)).collect::<Vec<_>>()),
        json!([]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut b = run(&format!("b{i}"));
        save(&db, &mut b, "x", 1, terms, json!([]));
        let result = compare(Some(&db), &a, &b);
        assert_eq!(result[0]["available"], false);
        assert!(result[0]["pairs"].is_null());
    }
    let mut b = a.clone();
    b["execution_plan"]["analysis_outputs"]["topic_term_table"]["node_id"] = "unrelated".into();
    assert!(
        compare(Some(&db), &a, &b)
            .iter()
            .all(|v| v["available"] == false)
    );
    b = a.clone();
    b["artifacts"]
        .as_array_mut()
        .unwrap()
        .push(a["artifacts"][0].clone());
    assert_eq!(compare(Some(&db), &a, &b)[0]["available"], false);
    b = a.clone();
    b["status"] = "failed".into();
    assert_eq!(compare(Some(&db), &a, &b)[0]["available"], false);
    b = a.clone();
    b["execution_plan"]["analysis_outputs"]["topic_term_table"]["route"] = 2.into();
    assert_eq!(compare(Some(&db), &a, &b)[0]["available"], false);
    b = a.clone();
    b["execution_plan"]["analysis_outputs"]["document_topic_table"]["ordinal"] = 2.into();
    let diff = compare(Some(&db), &a, &b);
    assert_eq!(diff[0]["available"], true);
    assert!(diff[0]["right"]["document_count"].is_null());
    assert!(compare(None, &run("a"), &run("b")).is_empty());
}

#[test]
fn legacy_trace_does_not_invent_identity_and_document_duplicates_do_not_inflate_years() {
    let db = db();
    let mut old = run("old");
    old["execution_plan"]["operations"]["topic_modeling"] = json!({"output_count":2});
    let unknown = compare(None, &old, &run("none"));
    assert_eq!(unknown[0]["available"], false);
    assert!(field(&unknown[0]["left"], "status").contains("身份"));
    let (mut a, mut b) = (run("a"), run("b"));
    let words = json!([term(0, "地铁", "轨道", 1)]);
    save(
        &db,
        &mut a,
        "x",
        1,
        words.clone(),
        json!([{"topic_id":0,"year":2021,"doc_id":"a"}]),
    );
    save(
        &db,
        &mut b,
        "x",
        1,
        words,
        json!([
            {"topic_id":0,"year":2021,"doc_id":"a"},{"topic_id":0,"year":2021,"doc_id":"a"}
        ]),
    );
    let output = compare(Some(&db), &a, &b);
    assert_eq!(output[0]["matched"], 1);
    assert!(output[0]["pairs"][0]["years"][0]["right"].is_null());
    assert!(output[0]["pairs"][0]["years"][0]["delta"].is_null());
}
