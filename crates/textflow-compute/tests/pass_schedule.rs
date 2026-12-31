//! Multi-route cache ownership and cancellation through the same public
//! Snapshot entry point as the Studio pipeline.
use anyhow::Result;
use serde_json::json;
use std::io;
use textflow_compute::{BranchCache, Query, RunControl, Snapshot, Stopped};

fn request(limit: usize) -> Result<Snapshot> {
    let similarity = |n| {
        json!({
            "frequency":false,"term_document":false,"term_year":false,"cooccurrence":false,
            "include_tokens":true,"similarity":true,"similarity_top_k":n,"min_similarity":0.
        })
    };
    let binding = |id, ordinal| {
        json!({
            "node_id":id,"label":id,"ordinal":ordinal,"operator":"similarity_analysis"
        })
    };
    let mut options = similarity(1);
    options["analysis_passes"] = json!([{
        "options":similarity(limit), "bindings":[binding("local",2)]
    }]);
    let query: Query = serde_json::from_value(json!({
        "documents":[{"doc_id":"a","raw_text":"red moon"},{"doc_id":"b","raw_text":"blue moon"},
            {"doc_id":"c","raw_text":"green moon"}],
        "options":{"include_tokens":true,"frequency":true,"term_document":false,"term_year":false,
            "cooccurrence":false,"text_routes":[{
                "name":"routed","options":options,"steps":{},"outputs":[
                    {"local":1,"binding":binding("first",1)},
                    {"local":2,"binding":binding("next",2)}
                ]
            }]}
    }))?;
    Snapshot::capture(query, io::sink())
}

#[test]
fn a_route_rebinds_cached_audit_and_keeps_only_active_matrix_work() -> Result<()> {
    let cache = BranchCache::default();
    let run = |n, id, read| {
        let control = RunControl::default().with_branch_cache(&cache, id, read);
        request(n)?.analyze_cancellable(None, &control, |_, _| {})
    };
    let first = run(2, "first-run", false)?;
    assert_eq!(first.operations["shared_tfidf__2"].details["readers"], 2);
    let again = run(2, "warm", true)?;
    assert_eq!(
        serde_json::to_vec(&first.tables)?,
        serde_json::to_vec(&again.tables)?
    );
    assert_eq!(again.checkpoints["@first"], "first-run");
    assert_eq!(again.checkpoints["@next"], "first-run");
    assert!(!again.checkpoints.contains_key("@local"));
    assert!(!again.operations.contains_key("shared_tfidf__2"));
    let other = run(3, "changed", true)?;
    assert_eq!(other.checkpoints["@first"], "first-run");
    assert!(!other.checkpoints.contains_key("@next"));
    assert_eq!(other.tables.view("similarity_table__2", 0)?.0, 3);
    assert_eq!(other.operations["@next"].details["text_route"], 2);
    assert_eq!(other.operations["@next"].details["analysis_pass"], 2);
    assert_eq!(other.operations["@first"].duration_ms, 0.);
    assert!(!other.operations.contains_key("shared_tfidf__2"));
    Ok(())
}

#[test]
fn stop_during_a_cached_route_preserves_its_source_and_a_later_replay() -> Result<()> {
    let cache = BranchCache::default();
    let seed = RunControl::default().with_branch_cache(&cache, "seed", false);
    let expected = request(2)?.analyze_cancellable(None, &seed, |_, _| {})?;
    let control = RunControl::watched().with_branch_cache(&cache, "stopped", true);
    control.start();
    // The first route ends before 0.5. Stop in the analysis portion of
    // the second one without depending on a translated progress message.
    let cancelled = request(2)?.analyze_cancellable(None, &control, |fraction, _| {
        if fraction >= 0.77 && control.is_running() {
            assert!(control.request_stop());
        }
    });
    assert!(control.is_stopping());
    assert!(cancelled.is_err_and(|error| error.is::<Stopped>()));
    let replay = RunControl::default().with_branch_cache(&cache, "replay", true);
    let actual = request(2)?.analyze_cancellable(None, &replay, |_, _| {})?;
    assert_eq!(actual.checkpoints["@next"], "seed");
    assert_eq!(
        serde_json::to_vec(&actual.tables)?,
        serde_json::to_vec(&expected.tables)?
    );
    Ok(())
}
