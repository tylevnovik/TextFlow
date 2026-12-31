//! Reproduce audit tasks C, D, F, G and H using optional local fixtures. Only
//! source row numbers, digests and aggregate measurements belong in Git.
use super::*;
use anyhow::ensure;
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn fixture(name: &str, sha: &str) -> Result<String> {
    let dir = env::var_os("TEXTFLOW_FIELD_MATERIAL").context(
        "Field validation needs TEXTFLOW_FIELD_MATERIAL. See docs/node-audit/acceptance.md.",
    )?;
    ensure!(
        !textflow_models::has_override(),
        "run in a private model library"
    );
    let text = fs::read_to_string(PathBuf::from(dir).join(name))?;
    use std::fmt::Write as _;
    let mut checksum = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        write!(checksum, "{byte:02x}")?;
    }
    ensure!(checksum == sha, "{name} differs from the recorded edition");
    Ok(text)
}

fn install(c: &mut Case, id: &str) -> Result<()> {
    let model = textflow_models::model(id)?;
    let path = PathBuf::from(
        env::var_os("TEXTFLOW_FIELD_MODELS").context("missing TEXTFLOW_FIELD_MODELS")?,
    )
    .join(id);
    c.session.execute(
        InstallModel,
        &json!({"source":"offline","model_id":id,"path":path,
        "fingerprint":model.fingerprint(),"root":c.ws.model_root}),
        |_| {},
    )?;
    Ok(())
}
fn input(c: &mut Case, title: &str, text: &str) -> Result<()> {
    c.session.execute(
        UpdateCorpusDocument,
        &json!({"project_id":c.pid,"document":{"title":title,"raw_text":text}}),
        |_| {},
    )?;
    Ok(())
}
fn words(c: &mut Case) -> Result<String> {
    c.open()?;
    let root = c.node("corpus_input", json!({}));
    let clean = c.node("clean_text", json!({"strip_html":true,"strip_urls":true}));
    let tokenizer = c.node("tokenize", json!({}));
    let filter = c.node("filter_terms", json!({"min_token_length":2}));
    c.edge(&root, "corpus", &clean, "corpus_in")?;
    c.edge(&clean, "clean_corpus", &tokenizer, "corpus_in")?;
    c.edge(&tokenizer, "token_corpus", &filter, "token_corpus_in")?;
    Ok(filter)
}
fn scores(
    c: &mut Case,
    words: &str,
    kind: &str,
    config: Value,
    min: f64,
) -> Result<(String, String)> {
    let classifier = c.node(kind, config);
    let raw = c.node("class_scores", json!({}));
    let decision = c.node("class_decision", json!({"min_confidence":min}));
    c.edge(
        words,
        "filtered_token_corpus",
        &classifier,
        "token_corpus_in",
    )?;
    c.edge(&classifier, kind, &raw, "table_in")?;
    c.wire(&raw, &decision)?;
    Ok((raw, decision))
}
fn artifact(c: &Case, key: &str) -> Result<String> {
    rows(&c.last()["artifacts"])
        .iter()
        .find(|item| item["result_key"] == key && item["kind"] == "table")
        .map(|r| field(r, "artifact_id").to_owned())
        .context("missing archived table")
}
fn finished(c: &Case) -> Result<()> {
    ensure!(
        c.last()["status"] == "completed",
        "field run did not finish: {}",
        c.last()["errors"]
    );
    Ok(())
}

const BGE: &str = "bge-small-zh-v1.5-int8";
const E5: &str = "multilingual-e5-small";

fn hotel(c: &mut Case) -> Result<std::collections::HashMap<String, &'static str>> {
    let text = fixture(
        "Hotel.csv",
        "1d414b9c65caf3a836abdb4efded621968502ad3338e1a9d885ae131c86083f0",
    )?;
    let chosen = [
        1, 3, 6, 7, 10, 13, 14, 15, 18, 20, 21, 23, 5324, 5328, 5329, 5331, 5334, 5341, 5345, 5349,
        5352, 5357, 5359, 5362,
    ];
    let mut labels = std::collections::HashMap::new();
    for (index, row) in csv::Reader::from_reader(text.as_bytes())
        .records()
        .enumerate()
    {
        let n = index + 1;
        if !chosen.contains(&n) {
            continue;
        }
        let row = row?;
        let title = format!("hotel-{n:04}");
        let answer = match &row[0] {
            "1" => "正向",
            "0" => "负向",
            _ => anyhow::bail!("unexpected reference label"),
        };
        input(c, &title, &row[1])?;
        labels.insert(title, answer);
    }
    Ok(labels)
}

#[test]
#[ignore = "needs the documented hotel corpus and TEXTFLOW_TEST_WASM"]
fn review_plugin_imports_the_original_377_terms_without_a_corpus() -> Result<()> {
    let mut c = Case::new()?;
    hotel(&mut c)?;
    let words = words(&mut c)?;
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&words, "filtered_token_corpus", &freq, "token_corpus_in")?;
    super::plugin::verify_export(c, &freq, 377)
}

#[test]
#[ignore = "requires the two embedding models, Chinese sentiment model and documented hotel corpus"]
fn checked_reviews_use_two_spaces_two_methods_and_independent_answers() -> Result<()> {
    let mut c = Case::new()?;
    let labels = hotel(&mut c)?;
    for id in [BGE, E5, "chinese-sentiment-bert"] {
        install(&mut c, id)?;
    }
    let words = words(&mut c)?;
    let mut truth = "doc_id,truth\n".to_string();
    assert_eq!(c.ws.corpus.len(), 24);
    for doc in c.ws.corpus.iter() {
        let label = labels[field(doc, "title")];
        truth.push_str(&format!("{},{label}\n", field(doc, "doc_id")));
    }
    let answers = c.node("table_input", json!({"table_text":truth}));
    let (raw, decision) = scores(
        &mut c,
        &words,
        "semantic_sentiment",
        json!({"min_confidence":0.0,"input_source":"original"}),
        0.,
    )?;
    let cells = c.node("class_evaluation", json!({"independent_truth":true}));
    let curve = c.node(
        "class_curve",
        json!({"independent_truth":true,"positive_label":"正向"}),
    );
    for (source, out, target) in [
        (&decision, "class_decisions", &cells),
        (&raw, "class_scores", &curve),
    ] {
        c.edge(source, out, target, "left_table_in")?;
        c.edge(&answers, "source_rows", target, "right_table_in")?;
    }
    let freq = c.node("frequency_statistics", json!({}));
    c.edge(&words, "filtered_token_corpus", &freq, "token_corpus_in")?;
    let embed = c.node(
        "semantic_embedding",
        json!({"model":BGE,"unit":"document","source":"original","export_vectors":true}),
    );
    c.edge(&words, "filtered_token_corpus", &embed, "token_corpus_in")?;
    let matrix = c.node("vector_matrix", json!({"order_field":"document_order"}));
    c.edge(&embed, "semantic_embedding", &matrix, "table_in")?;
    let mut methods = Vec::new();
    for rule in ["spherical_kmeans", "cosine_kmedoids"] {
        let groups = c.node(
            "matrix_clusters",
            json!({"cluster_method":rule,"groups":3,"document_iterations":30}),
        );
        c.wire(&matrix, &groups)?;
        let score = c.node("matrix_evaluation", json!({"evaluation_distance":"cosine"}));
        let restart = c.node("matrix_stability", json!({"stability_runs":2}));
        for node in [&score, &restart] {
            c.edge(&matrix, "vector_space", node, "left_table_in")?;
            c.edge(&groups, "matrix_members", node, "right_table_in")?;
        }
        methods.push((rule, groups, score, restart));
    }
    let compare = c.node("compare_members", json!({}));
    c.edge(&methods[0].1, "matrix_members", &compare, "left_table_in")?;
    c.edge(&methods[1].1, "matrix_members", &compare, "right_table_in")?;
    // The table branch has two explicit document paths in this run. The
    // assignment and decision retain their space and model input digests.
    let rename = c.node(
        "select_columns",
        json!({"columns":"object_id=doc_id,group_id,space_id"}),
    );
    c.wire(&methods[0].1, &rename)?;
    let versions = c.node("select_columns", json!({"columns":"doc_id,input_digest"}));
    c.wire(&embed, &versions)?;
    let keyed = c.node(
        "join_results",
        json!({"join_keys_text":"doc_id","join_type":"inner"}),
    );
    c.edge(&versions, "selected_rows", &keyed, "left_table_in")?;
    c.edge(&rename, "selected_rows", &keyed, "right_table_in")?;
    let join = c.node(
        "join_results",
        json!({"join_keys_text":"doc_id,input_digest","join_type":"inner"}),
    );
    c.edge(&decision, "class_decisions", &join, "left_table_in")?;
    c.edge(&keyed, "joined_table", &join, "right_table_in")?;
    let stats = c.node(
        "aggregate_rows",
        json!({"group_by":"group_id,decision","aggregation":"count","new_field":"mentions"}),
    );
    c.wire(&join, &stats)?;
    let mut spaces = Vec::new();
    for id in [BGE, E5] {
        c.g.node_mut(&embed).unwrap().config["model"] = id.into();
        c.run()?;
        finished(&c)?;
        c.open()?;
        let vectors = c.stored("vector_space")?;
        assert_eq!(vectors.len(), 24);
        let width = &vectors[0]["dimensions"];
        let space = vectors[0]["space_id"].clone();
        assert_eq!(*width, textflow_models::model(id)?.dimensions);
        for (method, member, metric, trial) in &methods {
            let members = c.stored(&owning_key(&c, member, "matrix_members"))?;
            assert_eq!(members.len(), 24);
            assert!(members.iter().all(|row| row["space_id"] == space));
            let quality = c.stored(&owning_key(&c, metric, "matrix_metrics"))?;
            assert_eq!(quality[0]["evaluation_dimensions"], *width);
            assert_eq!(quality[0]["cluster_size"], 24);
            let trials = c.stored(&owning_key(&c, trial, "partition_trials"))?;
            assert_eq!(trials.len(), 2);
            eprintln!(
                "reviews model={id} method={method} silhouette={} restart ARI={} / {}",
                quality[0]["silhouette_score"], trials[0]["ari"], trials[1]["ari"]
            );
        }
        let combined = c.stored(&owning_key(&c, &join, "joined_table"))?;
        assert_eq!(combined.len(), 24);
        assert!(
            combined
                .iter()
                .all(|r| r["space_id"] == space && !field(r, "input_digest").is_empty())
        );
        let stats = c.stored("grouped_rows")?;
        assert_eq!(
            stats
                .iter()
                .map(|r| r["mentions"].as_u64().unwrap())
                .sum::<u64>(),
            24
        );
        let trace = json!({"project_id":c.pid,"run_id":c.last()["run_id"],"result_key":"grouped_rows","index":0});
        let evidence = c.session.execute(TraceEvidence, &trace, |_| {})?.value;
        assert_eq!(evidence["documents"], stats[0]["mentions"]);
        eprintln!(
            "reviews model={id} grouped cells={} identified documents in first cell={}",
            stats.len(),
            evidence["documents"]
        );
        let metrics = c.stored("classification_cells")?;
        assert_eq!(metrics[0]["evaluated"], 24);
        let curve = c.stored("classification_curve")?;
        assert_eq!(curve[0]["positives"], 12);
        assert_eq!(curve[0]["negatives"], 12);
        let decisions = c.stored("class_decisions")?;
        assert_eq!(c.stored("frequency_table")?.len(), 377);
        let positive = decisions.iter().filter(|r| r["decision"] == "正向").count();
        let correct = decisions
            .iter()
            .filter(|r| r["decision"] == labels[field(r, "title")])
            .count();
        assert!((metrics[0]["accuracy"].as_f64().unwrap() - correct as f64 / 24.).abs() < 1e-6);
        eprintln!(
            "reviews {id}: between rules={} terms={} positive={positive} correct={correct} roc={} ap={}",
            c.stored("group_agreement")?[0]["adjusted_rand"],
            c.stored("frequency_table")?.len(),
            curve[0]["roc_auc"],
            curve[0]["average_precision"]
        );
        spaces.push((space, artifact(&c, "matrix_members")?));
    }
    assert_ne!(spaces[0].0, spaces[1].0);
    // Compare groupings across models solely by object IDs. Neither model
    // is present in this last graph and neither needs to be executed again.
    c.g = Workflow::default();
    let aligned = c.node("compare_members", json!({}));
    for ((_, key), side) in spaces.iter().zip(["left_table_in", "right_table_in"]) {
        let root = c.node("table_input", json!({"artifact_id":key}));
        let group = c.node(
            "map_members",
            json!({"id_field":"object_id","group_field":"group_id","unit":"document"}),
        );
        c.wire(&root, &group)?;
        c.edge(&group, "provided_members", &aligned, side)?;
    }
    c.run()?;
    finished(&c)?;
    let alignment = c.stored("group_agreement")?;
    assert_eq!(alignment[0]["objects"], 24);
    eprintln!(
        "reviews cross-model grouping ARI={}",
        alignment[0]["adjusted_rand"]
    );
    Ok(())
}

#[test]
#[ignore = "requires MiniLM XNLI and the documented public survey excerpts"]
fn checked_survey_separates_predictions_abstentions_and_review() -> Result<()> {
    let text = fixture(
        "go-h1.html",
        "5b0889fd49ecbb5069af796c70d151822639fa010aa80b1ce87ef59c435dcc6d",
    )?;
    let mut c = Case::new()?;
    install(&mut c, "minilm-xnli")?;
    for (index, block) in text.split("<blockquote>").skip(4).take(9).enumerate() {
        let quote = block
            .split_once("<span")
            .context("missing attribution")?
            .0
            .trim()
            .strip_prefix("<p>")
            .context("unexpected source markup")?
            .replace("&ldquo;", "“")
            .replace("&rdquo;", "”")
            .replace("&hellip;", "…")
            .replace("&quot;", "\"")
            .replace("&rsquo;", "’")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        ensure!(
            !quote.contains(['<', '>', '&']),
            "unhandled markup in block {}",
            index + 4
        );
        input(&mut c, &format!("survey-{:02}", index + 4), &quote)?;
    }
    let tokens = words(&mut c)?;
    assert_eq!(c.ws.corpus.len(), 9);
    let classes = [
        "performance and deployment",
        "learning resources",
        "language ecosystem",
    ];
    let (_, decide) = scores(
        &mut c,
        &tokens,
        "semantic_zero_shot",
        json!({"labels":classes.join(","),"min_confidence":0.6,"input_source":"original"}),
        0.6,
    )?;
    let group = c.node(
        "aggregate_rows",
        json!({"group_by":"decision","aggregation":"count","new_field":"answers"}),
    );
    c.wire(&decide, &group)?;
    c.run()?;
    finished(&c)?;
    let predictions = c.stored("class_decisions")?;
    assert_eq!(predictions.len(), 9);
    let highest = classes.map(|label| {
        predictions
            .iter()
            .filter(|r| r["model_label"] == label)
            .count()
    });
    let pending = predictions.iter().filter(|r| r["pending"] == true).count();
    let counts = c.stored("grouped_rows")?;
    assert_eq!(
        counts
            .iter()
            .map(|r| r["answers"].as_u64().unwrap())
            .sum::<u64>(),
        9
    );
    eprintln!(
        "survey winning labels={highest:?} pending={pending} groups={}",
        counts.len()
    );
    assert_eq!(highest, [5, 4, 0]);
    assert_eq!(pending, 8);
    assert!(
        counts
            .iter()
            .any(|r| r["decision"] == "待确认" && r["answers"] == 8)
    );
    assert!(
        predictions
            .iter()
            .all(|r| r["decision"] == r["original_decision"])
    );
    let sample = predictions
        .iter()
        .find(|r| r["pending"] == true)
        .context("missing abstention")?;
    let history = artifact(&c, "semantic_zero_shot")?;
    let target = json!({"run_id":c.last()["run_id"],"result_key":"semantic_zero_shot","doc_id":sample["doc_id"]});
    let queue = c.session.execute(
        CreateReviewTask,
        &json!({"project_id":c.pid,
        "task":{"selection":"pending","target_ref":target,"review_type":"semantic_zero_shot"}}),
        |_| {},
    )?;
    assert_eq!(queue.value["added"], pending);
    let tasks = queue
        .workspace
        .unwrap()
        .current_project
        .unwrap()
        .review_tasks;
    let task = tasks
        .iter()
        .find(|t| t["target_ref"] == target)
        .context("missing task")?;
    // A simulated review tests the snapshot join only. It is not ground truth.
    c.session.execute(
        ResolveReviewTask,
        &json!({"project_id":c.pid,"review_id":task["review_id"],
        "resolution":{"decision":"resolve","human_label":sample["model_label"],
        "reason":"验证复核快照，测试操作无独立标注效力"}}),
        |_| {},
    )?;
    c.open()?;
    let versions = textflow_core::views::review_choices(c.ws.current_project.as_ref().unwrap(), "");
    assert_eq!(versions.len(), 2);
    c.g = Workflow::default();
    let root = c.node("table_input", json!({"artifact_id":history}));
    let scores = c.node("class_scores", json!({}));
    let changed = c.node("class_decision", json!({"min_confidence":0.0}));
    let review = c.node(
        "apply_review",
        json!({"review_set":versions[1].0,"review_policy":"keep"}),
    );
    for (from, to) in [(&root, &scores), (&scores, &changed), (&changed, &review)] {
        c.wire(from, to)?;
    }
    c.run()?;
    finished(&c)?;
    c.open()?;
    let retained = c.stored("reviewed_decisions")?;
    assert_eq!(retained.len(), 9);
    assert_eq!(
        retained
            .iter()
            .filter(|r| r["review_id"] == task["review_id"])
            .count(),
        1
    );
    for row in retained {
        let before = predictions
            .iter()
            .find(|p| p["doc_id"] == row["doc_id"])
            .context("unmatched doc_id")?;
        assert_eq!(row["score_id"], before["score_id"]);
        assert_eq!(row["original_decision"], before["original_decision"]);
        assert_eq!(row["decision"], before["model_label"]);
        assert_eq!(row["pending"], false);
        if row["review_id"] == task["review_id"] {
            assert_eq!(row["doc_id"], sample["doc_id"]);
            assert_eq!(row["human_label"], sample["model_label"]);
            assert_eq!(row["original_pending"], true);
        }
    }
    Ok(())
}
