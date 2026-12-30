//! Compare every archived evidence field, including approximate alignments,
//! field order, duplicate occurrences, context and the original text.
use super::*;

#[test]
#[ignore = "exhaustive replay of each single-term trace on the sealed paper sample"]
fn batch_evidence_matches_individual_concordances_on_every_term() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    let recipe = textflow_core::workflow::RECIPES
        .iter()
        .find(|r| r.key == "correlations")
        .unwrap();
    (c.g, _) = Workflow::default().insert_recipe(&c.ws, recipe, Default::default())?;
    c.run()?;
    let count = c.stored("frequency_table")?.len();
    let run = c.last()["run_id"].clone();
    let mut p = json!({"project_id":c.pid,"run_id":run,"result_key":"heatmap_plot","index":1});
    let proof = c.session.execute(TraceEvidence, &p, |_| {})?.value;
    p["sha256"] = proof["sha256"].clone();
    let pinned = c.session.execute(PinEvidence, &p, |_| {})?.value;
    c.open()?;
    c.g = Workflow::default();
    let root = c.node("table_input", json!({"artifact_id":pinned["source"]["id"]}));
    let sink = c.node("save_csv", json!({}));
    c.wire(&root, &sink)?;
    c.run()?;
    let all = c.stored("source_rows")?;
    assert_eq!(proof["row_count"], all.len());
    let mut seen = 0;
    for i in 0..count {
        let mut offset = 0;
        loop {
            let args = json!({"project_id":c.pid,"run_id":run,"result_key":"frequency_table",
                "index":i, "offset":offset,"limit":50});
            let individual = c.session.execute(TraceEvidence, &args, |_| {})?.value;
            let page = rows(&individual["rows"]);
            assert!(!page.is_empty(), "term {i}");
            for row in page {
                assert_eq!(&all[seen], row, "term {i}, evidence row {seen}");
                seen += 1;
            }
            offset += page.len();
            if individual["row_count"] == offset {
                break;
            }
        }
    }
    assert_eq!(seen, all.len());
    eprintln!(
        "Verified {seen} complete contribution rows for {count} terms, including reopened pinned evidence"
    );
    Ok(())
}
