use super::*;
use textflow_core::workflow::{Component, RECIPES};

struct Path {
    selection: String,
    overlay: String,
    normalize: String,
    tokenize: String,
    apply: String,
    frequency: String,
}
fn append(c: &mut Case, target: &str) -> Result<Path> {
    let recipe = RECIPES.iter().find(|r| r.key == "rules").unwrap();
    let (graph, Component { nodes, .. }) = c.g.insert_recipe(&c.ws, recipe, Default::default())?;
    c.g = graph;
    let id = |kind: &str| {
        nodes
            .iter()
            .find(|id| c.g.node(id).unwrap().node_type == kind)
            .unwrap()
            .clone()
    };
    let p = Path {
        selection: id("select_dictionary_tables"),
        overlay: id("overlay_dictionary_rules"),
        normalize: id("normalize_text"),
        tokenize: id("tokenize"),
        apply: id("apply_dictionary_rules"),
        frequency: id("frequency_statistics"),
    };
    c.g.node_mut(&p.overlay).unwrap().config["overlay_rows_text"] =
        format!("standard_terms|laser|{target}").into();
    Ok(p)
}
fn check_rows(c: &Case, path: &Path, expected: &str, excluded: &str) -> Result<(u64, Vec<Value>)> {
    let key = field(&c.record(&path.frequency)["binding"]["outputs"][0], "key");
    let values = c.stored(key)?;
    let term = |t: &str| values.iter().find(|r| r["term"] == t);
    let count = term(expected).with_context(|| format!("未找到 {expected}，表 {key}"))?["tf"]
        .as_u64()
        .unwrap();
    assert!(term("laser").is_none() && term(excluded).is_none());
    assert!(count > 0);
    let binding = &c.record(&path.tokenize)["binding"];
    assert!(
        rows(&binding["inputs"])
            .iter()
            .any(|v| v["source"] == path.overlay && v["port"] == "dictionary_set_in")
    );
    Ok((count, values))
}
fn query(c: &Case) -> Result<textflow_compute::Query> {
    let path =
        c.ws.active_summary()
            .unwrap()
            .path
            .join("runs")
            .join(field(c.last(), "run_id"))
            .join("request.json.gz");
    textflow_compute::exchange::load(&path)
}
#[test]
fn dictionary_branches_replay_independently_and_local_runs_have_only_the_requested_rules()
-> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = Workflow::default();
    let left = append(&mut c, "lasera")?;
    let right = append(&mut c, "laserb")?;
    assert_eq!(
        c.g.nodes
            .iter()
            .filter(|n| n.node_type == "dictionary_input")
            .count(),
        1
    );
    assert_eq!(c.g.components().len(), 2);
    c.ws.inspect_workflow(&c.g)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    c.run()?;
    let (a, _) = check_rows(&c, &left, "lasera", "laserb")?;
    let (b, untouched) = check_rows(&c, &right, "laserb", "lasera")?;
    assert_eq!(a, b);
    let q = query(&c)?;
    assert!(q.options.dictionary_spans.is_some());
    assert_eq!(q.options.text_routes.len(), 1);
    assert_ne!(
        q.options.dictionary_spans,
        q.options.text_routes[0].options.dictionary_spans
    );
    let size = q.rules.len();
    let digest = |case: &Case, p: &Path| {
        field(
            &case.record(&p.tokenize)["binding"]["settings"],
            "本路径词表 SHA-256",
        )
        .to_owned()
    };
    let unchanged = digest(&c, &right);
    assert!(!unchanged.is_empty());
    assert_ne!(digest(&c, &left), unchanged);
    let replay = textflow_compute::analyze(q)?;
    for key in ["frequency_table", "frequency_table__2"] {
        assert_eq!(replay.tables.view(key, 100_000)?.1, c.stored(key)?);
    }
    let first_run = field(c.last(), "run_id").to_owned();
    // One more rule in the first branch shifts the stored offsets of the other.
    c.g.node_mut(&left.overlay).unwrap().config["overlay_rows_text"] =
        "standard_terms|laser|laserc\nstopwords|optical|".into();
    c.run()?;
    check_rows(&c, &left, "laserc", "laserb")?;
    assert_eq!(check_rows(&c, &right, "laserb", "laserc")?.1, untouched);
    let route = c.record(&right.frequency)["binding"]["route"]
        .as_u64()
        .unwrap() as usize;
    let summary = &c.last()["execution_plan"]["text_routes"][route - 1];
    assert_eq!(summary["reused"], summary["documents"], "{summary}");
    assert_eq!(summary["documents"], 240);
    assert_eq!(c.record(&right.tokenize)["cache_hit"], true);
    assert_eq!(c.record(&left.tokenize)["cache_hit"], false);
    assert_eq!(c.record(&right.frequency)["reuse_source"], first_run);
    assert!(c.record(&left.frequency)["reuse_source"].is_null());
    assert_eq!(query(&c)?.rules.len(), size + 1);
    assert_eq!(digest(&c, &right), unchanged);
    assert_ne!(digest(&c, &left), unchanged);
    c.open()?;
    assert_eq!(check_rows(&c, &right, "laserb", "laserc")?.1, untouched);
    let previous = c.replay_request(&first_run)?;
    assert_eq!(
        previous.view("frequency_table", 100_000)?.1,
        replay.tables.view("frequency_table", 100_000)?.1
    );
    let target = json!({"node_id":right.frequency,"port_id":"frequency_table"});
    let args = json!({"project_id":c.pid,"execution_mode":"rust","run_mode":"incremental","targets":[target]});
    c.ws = c
        .session
        .execute(RunWorkflow, &args, |_| {})?
        .workspace
        .unwrap();
    assert_eq!(c.stored("frequency_table")?, untouched);
    let local = query(&c)?;
    assert_eq!(local.rules.len(), size - 1);
    assert!(local.options.dictionary_spans.is_none());
    assert!(
        local
            .rules
            .iter()
            .all(|r| r.target.as_deref() != Some("laserc"))
    );
    eprintln!(
        "laser tf {a} in each branch, {size} rules shared, single path {} rows, {} documents",
        untouched.len(),
        local.documents.len()
    );
    Ok(())
}

#[test]
fn ambiguous_rules_and_mismatched_explicit_paths_are_not_guessed() -> Result<()> {
    let mut c = Case::new()?;
    let left = append(&mut c, "lasera")?;
    let right = append(&mut c, "laserb")?;
    let original = c.g.clone();
    c.g.edges
        .retain(|e| !(e.to_node == left.normalize && e.to_port == "dictionary_set_in"));
    c.edge(
        &right.overlay,
        "dictionary_set",
        &left.normalize,
        "dictionary_set_in",
    )?;
    let error =
        c.ws.inspect_workflow(&c.g)
            .err()
            .context("应拒绝同一条路径使用冲突词表")?;
    assert!(error.message.contains("不同词表"), "{error:?}");
    c.g = original;
    let root =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "corpus_input")
            .unwrap()
            .node_id
            .clone();
    let extra = c.node("tokenize", json!({}));
    c.edge(&root, "corpus", &extra, "corpus_in")?;
    let issue =
        c.ws.inspect_workflow(&c.g)
            .err()
            .context("有多个候选，必须先选择")?;
    assert!(issue.message.contains("词表路径"), "{issue:?}");
    c.edge(&left.overlay, "dictionary_set", &extra, "dictionary_set_in")?;
    c.ws.inspect_workflow(&c.g)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    for id in [&left.selection, &right.selection, &left.apply, &right.apply] {
        assert!(c.g.node(id).is_some());
    }
    Ok(())
}

#[test]
fn selected_tables_driven_by_wires_fail_locally_without_leaking_a_sibling() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = Workflow::default();
    let left = append(&mut c, "lasera")?;
    let right = append(&mut c, "laserb")?;
    for component in c.g.components() {
        c.g.ungroup(&component.id)?;
    }
    c.g.node_mut(&left.selection).unwrap().config["selected_table_ids_text"] =
        "standard_terms".into();
    c.g.node_mut(&right.selection).unwrap().config["selected_table_ids_text"] = "stopwords".into();
    c.run()?;
    let (before, unchanged) = check_rows(&c, &right, "laserb", "lasera")?;
    let (_, with_stops) = check_rows(&c, &left, "lasera", "laserb")?;
    assert_ne!(with_stops, unchanged);
    let q = query(&c)?;
    let original = q.rules.len();
    let check = |q: &textflow_compute::Query, c: &Case, p: &Path, kind: &str| {
        let index = c.record(&p.frequency)["binding"]["route"].as_u64().unwrap();
        let opts = if index == 1 {
            &q.options
        } else {
            &q.options.text_routes[index as usize - 2].options
        };
        let rules: Vec<_> = opts
            .dictionary_spans
            .as_ref()
            .unwrap()
            .iter()
            .flat_map(|s| q.rules[s.clone()].iter())
            .collect();
        assert!(rules.len() > 1, "{kind}");
        assert!(
            rules[..rules.len() - 1]
                .iter()
                .all(|r| r.kind.name() == kind)
        );
        assert_eq!(rules.last().unwrap().source, "laser");
        rules.len()
    };
    let terms = check(&q, &c, &left, "standard_terms");
    let stops = check(&q, &c, &right, "stopwords");
    assert_eq!(terms + stops, original);
    // Unchanged node parameters, same project rules. Only the wires change.
    for edge in &mut c.g.edges {
        if edge.from_node == left.selection {
            edge.from_node = right.selection.clone();
        } else if edge.from_node == right.selection {
            edge.from_node = left.selection.clone();
        }
    }
    c.run()?;
    let swapped = query(&c)?;
    assert_eq!(check(&swapped, &c, &left, "stopwords"), stops);
    assert_eq!(check(&swapped, &c, &right, "standard_terms"), terms);
    assert_eq!(check_rows(&c, &left, "lasera", "laserb")?.0, before);
    let (_, expected) = check_rows(&c, &right, "laserb", "lasera")?;
    c.g.node_mut(&left.overlay).unwrap().config["overlay_rows_text"] = "malformed".into();
    let inspection =
        c.ws.inspect_workflow(&c.g)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert!(
        inspection
            .independent
            .iter()
            .any(|s| s.contains("临时规则"))
    );
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&left.overlay)["status"], "failed");
    assert_eq!(c.record(&right.frequency)["status"], "completed");
    assert_eq!(c.stored("frequency_table")?, expected);
    assert_eq!(query(&c)?.rules.len(), terms);
    eprintln!(
        "selected rules with one local mapping per route {terms} and {stops}, union {original}, surviving rows {}",
        expected.len()
    );
    Ok(())
}

#[test]
fn stale_table_ids_and_inactive_regular_expressions_are_scoped_to_their_consumers() -> Result<()> {
    let mut c = Case::new()?;
    c.pid = "project-open-papers-01".into();
    c.open()?;
    c.g = Workflow::default();
    let left = append(&mut c, "lasera")?;
    let right = append(&mut c, "laserb")?;
    let root =
        c.g.nodes
            .iter()
            .find(|n| n.node_type == "dictionary_input")
            .unwrap()
            .node_id
            .clone();
    c.g.node_mut(&root).unwrap().config["apply_regex_rules"] = true.into();
    for p in [&left, &right] {
        c.g.node_mut(&p.selection).unwrap().config["selected_table_ids_text"] =
            "standard_terms".into();
    }
    c.g.node_mut(&left.overlay).unwrap().config["overlay_rows_text"] =
        "standard_terms|laser|lasera\nregex_rules|[|no".into();
    c.g.node_mut(&left.normalize).unwrap().config["apply_regex_rules"] = false.into();
    c.g.node_mut(&right.normalize).unwrap().config["apply_regex_rules"] = true.into();
    let check =
        c.ws.inspect_workflow(&c.g)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert!(check.independent.is_empty(), "{:?}", check.independent);
    c.run()?;
    check_rows(&c, &left, "lasera", "laserb")?;
    let (_, expected) = check_rows(&c, &right, "laserb", "lasera")?;
    assert!(query(&c)?.rules.iter().all(|r| r.source != "["));
    c.g.node_mut(&left.normalize).unwrap().config["apply_regex_rules"] = true.into();
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&left.overlay)["status"], "failed");
    assert_eq!(c.stored("frequency_table")?, expected);
    c.g.node_mut(&left.normalize).unwrap().config["apply_regex_rules"] = false.into();
    c.g.node_mut(&left.selection).unwrap().config["selected_table_ids_text"] =
        "moved-sheet, standard_terms".into();
    let check =
        c.ws.inspect_workflow(&c.g)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    assert!(
        check.independent.iter().any(|s| s.contains("moved-sheet")),
        "{:?}",
        check.independent
    );
    c.run()?;
    assert_eq!(c.last()["status"], "partial");
    assert_eq!(c.record(&left.selection)["status"], "failed");
    assert_eq!(c.stored("frequency_table")?, expected);
    let unused = c.node("select_dictionary_tables", json!({}));
    c.edge(&root, "dictionary_set", &unused, "dictionary_set_in")?;
    let error =
        c.ws.inspect_workflow(&c.g)
            .err()
            .context("未连接的词表不应默默丢弃")?;
    assert!(error.message.contains("没有用于任何路径"), "{error:?}");
    Ok(())
}
