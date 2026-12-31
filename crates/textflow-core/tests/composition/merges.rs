use super::*;
use std::collections::BTreeMap;

#[test]
fn ntrs_merge_records_the_actual_winning_wire_after_reordering_and_reopen() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-mixed-03".into();
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let mut inputs = vec![];
    for (k, v) in [
        ("source_profile", "ntrs-paper"),
        ("source_profile", "ntrs-patent"),
        ("year", "1991"),
    ] {
        let filter = c.node(
            "filter_by_metadata",
            json!({"field":k,"operator":"eq","values_text":v}),
        );
        c.edge(&root, "corpus", &filter, "corpus_in")?;
        inputs.push(filter);
    }
    let merge = c.node("merge_corpora", json!({"strategy":"dedupe"}));
    let fields = c.node(
        "document_metadata",
        json!({"fields_text":"source_profile,year,title"}),
    );
    let tokens = c.node("tokenize", json!({}));
    let compare=c.node("group_compare",json!({"group_field":"source_profile","baseline_group":"ntrs-paper","comparison_groups_text":"ntrs-patent","count_unit":"document"}));
    for source in &inputs {
        c.edge(source, "filtered_corpus", &merge, "corpus_in")?;
    }
    c.edge(&merge, "corpus", &fields, "corpus_in")?;
    c.edge(&merge, "corpus", &tokens, "corpus_in")?;
    c.edge(&tokens, "token_corpus", &compare, "token_corpus_in")?;
    let mut initial = vec![];
    let mut first = json!({});
    for reversed in [false, true] {
        if reversed {
            let edge =
                c.g.edges
                    .iter()
                    .position(|e| e.from_node == inputs[2] && e.to_node == merge)
                    .unwrap();
            let wire = c.g.edges.remove(edge);
            let at = c.g.edges.iter().position(|e| e.to_node == merge).unwrap();
            c.g.edges.insert(at, wire);
        }
        c.run()?;
        c.open()?;
        assert_eq!(c.last()["status"], "completed", "{}", c.last()["errors"]);
        let docs = c.stored("document_fields")?;
        assert_eq!(docs.len(), 360);
        let ids = docs
            .iter()
            .map(|r| (field(r, "doc_id"), r))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(ids.len(), 360);
        assert_eq!(docs.iter().take(21).all(|r| r["year"] == 1991), reversed);
        assert_eq!(
            docs.iter()
                .filter(|r| r["source_profile"] == "ntrs-paper")
                .count(),
            180
        );
        let table = c.stored("group_compare_table")?;
        assert!(!table.is_empty());
        assert!(
            table
                .iter()
                .all(|r| r["baseline_total_documents"] == 180 && r["group_total_documents"] == 180),
            "{}",
            table[0]
        );
        let changes = &c.record(&merge)["document_changes"];
        assert_eq!(changes["row_count"], 21, "{}", c.record(&merge));
        let key = changes["key"].clone();
        let arg = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":key,"indices":(0..21).collect::<Vec<_>>(),"limit":50});
        let proof = c.session.execute(TraceEvidence, &arg, |_| {})?.value;
        assert_eq!(proof["documents"], 21);
        let mut paper = 0;
        for row in rows(&proof["rows"]) {
            let doc = ids[field(row, "doc_id")];
            assert_eq!(doc["year"], 1991);
            assert_eq!(row["retained_doc_id"], doc["doc_id"]);
            let source = if doc["source_profile"] == "ntrs-paper" {
                paper += 1;
                0
            } else {
                1
            };
            if reversed {
                assert_eq!(row["retained_input_order"], 1);
                assert_eq!(row["retained_input"], inputs[2]);
                assert_eq!(row["removed_input_order"], source + 2);
                assert_eq!(row["removed_input"], inputs[source]);
            } else {
                assert_eq!(row["retained_input_order"], source + 1);
                assert_eq!(row["retained_input"], inputs[source]);
                assert_eq!(row["removed_input_order"], 3);
                assert_eq!(row["removed_input"], inputs[2]);
            }
        }
        assert_eq!(paper, 15);
        let q = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"mode":"downstream","doc_id":proof["rows"][0]["doc_id"]});
        let steps = c.session.execute(TraceEvidence, &q, |_| {})?.value;
        let step = rows(&steps["steps"])
            .iter()
            .find(|s| s["key"] == key)
            .unwrap();
        assert!(
            field(step, "reason").contains("保留第") && field(step, "reason").contains("排除第"),
            "{step}"
        );
        assert_eq!(table.len(), 1830);
        let laser = |tag: &str| {
            table
                .iter()
                .find(|r| r["term"] == "laser" && r["group_value"] == tag)
                .unwrap()
        };
        assert_eq!(laser("ntrs-paper")["document_count"], 119);
        assert_eq!(laser("ntrs-patent")["document_count"], 36);
        eprintln!(
            "1991 first={reversed}, laser per 180 papers and 180 patents: {} / {}",
            laser("ntrs-paper")["document_count"],
            laser("ntrs-patent")["document_count"]
        );
        if reversed {
            assert_eq!(initial, table);
        } else {
            first = arg;
            first["sha256"] = proof["sha256"].clone();
            initial = table;
        }
    }
    // A strict append cannot silently convert to deduplication. The other
    // route is still entitled to publish its 21 documents independently.
    let separate = c.node(
        "document_metadata",
        json!({"fields_text":"source_profile,year"}),
    );
    c.edge(&inputs[2], "filtered_corpus", &separate, "corpus_in")?;
    let html = c.node("save_html_report", json!({}));
    c.edge(&compare, "group_metric_table", &html, "report_in")?;
    c.edge(&separate, "document_fields", &html, "report_in")?;
    c.g.node_mut(&merge).unwrap().config["strategy"] = "append".into();
    c.run()?;
    c.open()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&merge)["status"], "failed");
    assert!(field(c.record(&merge), "error_message").contains("去重追加"));
    assert_eq!(c.record(&fields)["status"], "blocked");
    assert_eq!(c.record(&compare)["status"], "blocked");
    assert_eq!(c.record(&html)["status"], "awaiting_confirmation");
    assert_eq!(c.record(&separate)["status"], "completed");
    let pr = c.ws.current_project.as_ref().unwrap();
    assert!(!pr.result_counts.contains_key("group_compare_table"));
    let kept = rows(&c.last()["artifacts"])
        .iter()
        .find(|a| a["node_id"] == separate)
        .unwrap();
    let records = c.stored(field(kept, "result_key"))?;
    assert_eq!(records.len(), 21);
    assert!(records.iter().all(|r| r["year"] == 1991));
    let saved = c.session.execute(TraceEvidence, &first, |_| {})?.value;
    assert_eq!(saved["sha256"], first["sha256"]);
    c.session.execute(PinEvidence, &first, |_| {})?;
    Ok(())
}
