//! End-to-end projection tests. Seed the real request-scoped SQLite cache
//! through the public Runtime interface. The compute call gets no model files,
//! no network access and no references to the fixture runtime.
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::HashMap, io, path::Path};
use textflow_compute::{
    Query, Report, RowCache, RunControl, Snapshot, exchange,
    semantic::{self, Context, Input, Plan, Prediction, Runtime, models::Model},
};

#[test]
fn retired_requests_and_combined_package_locks_require_migration() -> Result<()> {
    let mut request = data();
    request["options"]["semantic"] = json!({"embedding": {}, "backend":"directml"});
    let error = serde_json::from_value::<Query>(request.clone())
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("退役") && error.contains("specialized_gpu"),
        "{error}"
    );
    for backend in ["ort", "rten", "specialized_gpu"] {
        let plan = &mut request["options"]["semantic"];
        plan["backend"] = json!(backend);
        plan["model_versions"] = json!({"ort-directml-x64":"original"});
        let mut q: Query = serde_json::from_value(request.clone())?;
        let error = q.options.bind_models().unwrap_err().to_string();
        assert!(
            error.contains("ort-cpu-x64") && error.contains("model_versions"),
            "{error}"
        );
        assert_eq!(
            q.options.semantic.unwrap().model_versions["ort-directml-x64"],
            "original"
        );
    }
    Ok(())
}

struct Fixture;

impl Runtime for Fixture {
    // Deliberately seed the local RTen entries in this private test database.
    // External runtimes otherwise have a separate cache namespace.
    fn cache_namespace(&self, requested: semantic::Backend) -> Result<String> {
        assert_eq!(requested, semantic::Backend::Rten);
        Ok(requested.cache_namespace())
    }

    fn start(&mut self, model: &Model, _: &semantic::Check<'_>) -> Result<String> {
        assert_eq!(model.dimensions, 512);
        Ok("fixture".into())
    }
    fn predict(&mut self, inputs: &[Input], _: &semantic::Check<'_>) -> Result<Vec<Prediction>> {
        Ok(inputs
            .iter()
            .map(|item| {
                let mut v = vec![0.; 512];
                v[usize::from(item.text.contains("blue"))] = 1.;
                Prediction {
                    values: v,
                    tokens: item.text.chars().count() + 2,
                    ..Default::default()
                }
            })
            .collect())
    }
    fn finish(&mut self) {}
}

#[derive(Default)]
struct Memory(HashMap<String, ([u8; 32], Vec<u8>)>);

impl RowCache for Memory {
    fn load(&mut self, id: &str, key: &[u8; 32]) -> Option<Vec<u8>> {
        self.0
            .get(id)
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }
    fn put(&mut self, id: &str, key: &[u8; 32], row: &[u8]) {
        self.0.insert(id.to_owned(), (*key, row.to_owned()));
    }
}

fn setup(path: &Path) -> Result<RunControl> {
    let file = path.join("fixture.sqlite");
    let docs =
        ["red light", "red storage", "blue cell", "blue solar"].map(|text| semantic::Document {
            id: text,
            title: "",
            text,
            tokens: &[],
            year: None,
            kind: "",
            institution: "",
            discipline: "",
            research_group: "",
        });
    let plan = Plan {
        embedding: Some(Default::default()),
        ..Default::default()
    };
    let seed = semantic::analyze(
        &plan,
        &docs,
        &mut Fixture,
        Context {
            cache: Some(&file),
            refresh: None,
            check: &|| Ok(()),
            progress: &mut |_, _| {},
            tokenize: &|_| vec![],
        },
    )?;
    assert_eq!(seed.details["batches"][0]["inferred"], 4);
    Ok(RunControl::default()
        .with_vector_cache(file)
        .with_model_store(path.join("no-models"), false))
}

fn data() -> Value {
    json!({
        "documents":[
            {"doc_id":"A","raw_text":"red light","year":2010,"institution":"Lab A","metadata":{"extra_metadata":{"type":"paper","subject":["X","Z"]}}},
            {"doc_id":"B","raw_text":"red storage","year":2015,"institution":"Lab B","metadata":{"extra_metadata":{"type":"patent","subject":["X"]}}},
            {"doc_id":"C","raw_text":"blue cell","year":2014,"institution":"Lab C","metadata":{"extra_metadata":{"type":"paper","subject":["Y"]}}},
            {"doc_id":"D","raw_text":"blue solar","year":2015,"institution":"Lab D","metadata":{"extra_metadata":{"type":"patent","subject":["Y"]}}}
        ],
        "options":{"include_tokens":true,"preview_stages":true}
    })
}
fn semantic_plan() -> Value {
    json!({"embedding":{"export_vectors":false},"analysis":{"projection":"pca","clusters":true,"cluster_k":2},
    "research":{"kind_field":"type","discipline_field":"extra_metadata.subject"}})
}
fn run(request: &Value, cache: &mut Memory, control: &RunControl) -> Result<Report> {
    let mut q: Query = serde_json::from_value(request.clone())?;
    q.options.bind_models()?;
    fn count_semantic(o: &textflow_compute::Options) -> usize {
        usize::from(o.semantic.is_some())
            + o.analysis_passes
                .iter()
                .map(|p| count_semantic(&p.options))
                .sum::<usize>()
            + o.text_routes
                .iter()
                .map(|p| count_semantic(&p.options))
                .sum::<usize>()
    }
    let expected = count_semantic(&q.options);
    let observer = std::thread::current().id();
    let mut events = Vec::new();
    let r =
        Snapshot::capture(q, io::sink())?.analyze_cancellable(Some(cache), control, |p, msg| {
            assert_eq!(std::thread::current().id(), observer);
            events.push((p, msg));
        })?;
    assert!(
        events.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress reversed: {events:?}"
    );
    assert_eq!(
        events.iter().filter(|(_, m)| *m == "语义分析完成").count(),
        expected,
        "silent projection: {events:?}"
    );
    if expected > 0 {
        let threads = textflow_kernels::runtime::threads();
        for (key, stage) in &r.operations {
            if stage.details["batches"].is_array() || stage.details["shared_with"].is_string() {
                assert_eq!(
                    stage.details["threads"], threads,
                    "missing inference thread limit on {key}"
                );
            }
        }
    }
    Ok(r)
}

#[test]
fn project_current_metadata_over_cached_vectors_and_prepared_rows() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut cache = Memory::default();
    let mut v = data();
    let plain = run(&v, &mut cache, &control)?;
    assert_eq!(plain.reuse.unwrap().misses, 4);
    v["options"]["semantic"] = semantic_plan();
    let first = run(&v, &mut cache, &control)?;
    let details = &first.operations["semantic_embedding"].details;
    assert_eq!(details["batches"][0]["cache_hits"], 4);
    assert_eq!(details["research"]["disciplines"]["labels"], 3);
    assert_eq!(first.tables.view("research_transfer", 10)?.0, 2);
    assert_eq!(
        first.reuse.unwrap().hits,
        4,
        "adding neural projections should not invalidate prepared tokens"
    );
    v["documents"][0]["metadata"]["extra_metadata"]["type"] = "unknown".into();
    v["documents"][2]["institution"] = "Lab D".into();
    v["documents"][2]["year"] = 2016.into();
    v["documents"].as_array_mut().unwrap().reverse();
    let next = run(&v, &mut cache, &control)?;
    assert_eq!(next.reuse.unwrap().hits, 4);
    assert_eq!(next.tables.view("research_transfer", 10)?.0, 0);
    assert_eq!(
        next.tables.view("semantic_embedding", 10)?.1[0]["doc_id"],
        "D"
    );
    let details = &next.operations["semantic_embedding"].details;
    assert_eq!(details["research"]["institutions"]["labels"], 3);
    assert_eq!(details["research"]["papers"], 1);
    assert_ne!(first.input_sha256, next.input_sha256);
    Ok(())
}

#[test]
fn distinct_routes_share_preparation_but_publish_their_own_projections() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    let mut other = semantic_plan();
    other["analysis"]["projection"] = "umap".into();
    v["options"]["text_routes"] = json!([{
        "name":"语义分支","steps":{"filter_terms":"filter2"},
        "options":{"include_tokens":true,"preview_stages":true,"semantic":other,"min_token_length":7},
        "outputs":[
        {"local":1,"binding":{"node_id":"projection2","operator":"semantic_projection","ordinal":1,"label":"单独分支"}},
        {"local":1,"binding":{"node_id":"embed2","operator":"semantic_embedding","ordinal":1,"label":"文本向量"}},
        {"local":1,"binding":{"node_id":"research2","operator":"semantic_research","ordinal":1,"label":"研究"}}
        ]
    }]);
    let report = run(&v, &mut Memory::default(), &control)?;
    assert_eq!(report.tables.view("semantic_projection", 10)?.0, 4);
    assert_eq!(
        report.operations["@embed2"].details["batches"][0]["cache_hits"],
        4
    );
    assert_eq!(
        report.operations["@projection2"].details["shared_with"],
        "@embed2"
    );
    assert_eq!(
        report.operations["@research2"].details["shared_with"],
        "@embed2"
    );
    assert_eq!(report.tables.view("research_transfer", 10)?.0, 2);
    assert_eq!(report.routes[1].shared_from, Some(1));
    assert!(report.routes[0].tokens > report.routes[1].tokens);
    Ok(())
}

#[test]
fn repeated_projection_keeps_independent_tables_and_its_method_audit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    v["options"]["semantic"] = semantic_plan();
    v["options"]["analysis_passes"] = json!([{
        "options":{"include_tokens":true,"preview_stages":true,
            "semantic":{"embedding":{"export_vectors":false},"analysis":{"projection":"umap"}}},
        "bindings":[{"node_id":"map2","operator":"semantic_projection","ordinal":2,"label":"第二张地图"}]
    }]);
    let result = run(&v, &mut Memory::default(), &control)?;
    assert_eq!(
        result.tables.view("semantic_projection", 10)?.1[0]["method"],
        "pca"
    );
    assert_eq!(
        result.tables.view("semantic_projection__2", 10)?.1[0]["method"],
        "umap"
    );
    let sheets = exchange::sheets(&result.tables)?;
    let second = sheets
        .iter()
        .find(|s| s.key == "semantic_projection__2")
        .unwrap();
    assert_eq!(second.count, 4);
    assert!(second.label.contains("第二张地图"));
    assert_eq!(second.row(0)?["method"], "umap");
    let details = &result.operations["@map2"].details;
    assert_eq!(
        details["analysis"]["projection"]["method"], "umap",
        "secondary pass audit: {details}"
    );
    Ok(())
}

#[test]
fn a_route_can_relabel_inner_passes_and_omit_shared_embedding_ancestors() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    let mut other = semantic_plan();
    other["analysis"]["projection"] = "umap".into();
    v["options"]["text_routes"] = json!([{
        "name":"重排地图","steps":{"filter_terms":"filter2"},
        "options":{"include_tokens":true,"preview_stages":true,"semantic":semantic_plan(),
          "analysis_passes":[{
            "options":{"include_tokens":true,"preview_stages":true,"semantic":other},
            "bindings":[
                {"node_id":"inner_map","operator":"semantic_projection","ordinal":2,"label":"局部地图"},
                {"node_id":"inner_groups","operator":"semantic_clusters","ordinal":2,"label":"局部聚类"}
            ]
          }]
        },
        "outputs":[
          {"local":2,"binding":{"node_id":"groups2","operator":"semantic_clusters","ordinal":2,"label":"聚类二"}},
          {"local":2,"binding":{"node_id":"map2","operator":"semantic_projection","ordinal":2,"label":"地图二"}},
          {"local":1,"binding":{"node_id":"map1","operator":"semantic_projection","ordinal":1,"label":"地图一"}},
          {"local":1,"binding":{"node_id":"groups1","operator":"semantic_clusters","ordinal":1,"label":"聚类一"}}
        ]
    }]);
    let report = run(&v, &mut Memory::default(), &control)?;
    for (owner, alias, method, table) in [
        ("@map1", "@groups1", "pca", "semantic_projection"),
        ("@map2", "@groups2", "umap", "semantic_projection__2"),
    ] {
        let details = &report.operations[owner].details;
        assert_eq!(details["analysis"]["projection"]["method"], method);
        assert_eq!(details["batches"][0]["cache_hits"], 4);
        assert_eq!(report.operations[alias].details["shared_with"], owner);
        assert_eq!(report.operations[alias].duration_ms, 0.);
        assert_eq!(report.tables.view(table, 4)?.1[0]["method"], method);
    }
    assert_eq!(report.operations["@map2"].details["analysis_pass"], 2);
    Ok(())
}

#[test]
fn a_cached_late_projection_can_be_stopped_from_the_callers_progress_callback() -> Result<()> {
    let temp = tempfile::tempdir()?;
    setup(temp.path())?;
    let control = RunControl::watched()
        .with_vector_cache(temp.path().join("fixture.sqlite"))
        .with_model_store(temp.path().join("no-models"), false);
    let mut v = data();
    v["options"]["analysis_passes"] = json!([{
        "options":{"include_tokens":true,"preview_stages":true},
        "bindings":[{"node_id":"count","operator":"frequency_statistics","ordinal":2,"label":"词频"}]
    },{
        "options":{"include_tokens":true,"preview_stages":true,"semantic":semantic_plan()},
        "bindings":[{"node_id":"map","operator":"semantic_projection","ordinal":1,"label":"地图"}]
    }]);
    let report = run(&v, &mut Memory::default(), &control)?;
    assert_eq!(report.operations["@map"].details["analysis_pass"], 3);

    check_cancellation(v, &control)
}

fn check_cancellation(request: Value, control: &RunControl) -> Result<()> {
    control.start();
    let observer = std::thread::current().id();
    let mut q: Query = serde_json::from_value(request)?;
    q.options.bind_models()?;
    let result = Snapshot::capture(q, io::sink())?.analyze_cancellable(None, control, |_, msg| {
        assert_eq!(observer, std::thread::current().id());
        if msg == "检查模型和向量缓存" {
            assert!(control.request_stop());
        }
    });
    assert!(control.is_stopping());
    assert!(result.unwrap_err().is::<textflow_compute::Stopped>());
    Ok(())
}

#[test]
fn a_wide_route_fanout_reserves_progress_for_the_final_table_operator() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    v["options"]["text_routes"] = Value::Array((1..=4).map(|n|json!({
        "name":format!("第{n}分支"),"steps":{},
        "options":{"include_tokens":true,"preview_stages":true,"semantic":semantic_plan()},
        "outputs":[{"local":1,"binding":{"node_id":format!("map{n}"),"operator":"semantic_projection","ordinal":n,"label":"地图"}}]
    })).collect());
    v["options"]["table_steps"] = json!([{
        "inputs":{"table_in":"semantic_projection__4"},
        "action":{"step":"conditional_router","config":{"source_kind":"table_field","field":"method","operator":"eq","values_text":"pca"}}
    }]);
    let report = run(&v, &mut Memory::default(), &control)?;
    assert_eq!(report.routes.len(), 5);
    assert_eq!(report.tables.view("matched_table", 10)?.0, 4);
    Ok(())
}

#[test]
fn parallel_statistics_report_each_branch_on_the_callers_thread() -> Result<()> {
    let docs = (0..256)
        .map(|id| json!({"doc_id":format!("doc_{id}"),"filtered_tokens":vec!["signal";64]}))
        .collect::<Vec<_>>();
    let options = json!({"term_document":false,"term_year":false,"cooccurrence":false});
    let mut v = json!({"stage":"filtered","documents":docs,"options":options});
    v["options"]["analysis_passes"] = json!([{
        "options":options,
        "bindings":[{"node_id":"count","operator":"frequency_statistics","ordinal":2,"label":"词频"}]
    }]);
    let observer = std::thread::current().id();
    let mut scans = 0;
    let shared =
        textflow_compute::analyze_with_progress(serde_json::from_value(v.clone())?, |_, msg| {
            assert_eq!(observer, std::thread::current().id());
            scans += usize::from(msg == "统计词频、文档、年份和共现");
        })?;
    assert_eq!(scans, 1);
    assert!(shared.batches.contains(&"shared_operators"));
    assert!(!shared.batches.contains(&"parallel_analysis"));
    assert_eq!(
        shared.tables.view("frequency_table", 10)?,
        shared.tables.view("frequency_table__2", 10)?
    );
    v["options"]["analysis_passes"][0]["options"]["tuning"] = json!({"frequency_min_tf":2});
    let mut counts = Vec::new();
    let query: Query = serde_json::from_value(v.clone())?;
    let report = textflow_compute::analyze_with_progress(query, |p, msg| {
        assert_eq!(observer, std::thread::current().id());
        if msg == "统计词频、文档、年份和共现" {
            counts.push(p);
        }
    })?;
    assert_eq!(counts.len(), 2);
    assert!(counts[0] < counts[1]);
    assert_eq!(
        report.batches.contains(&"parallel_analysis"),
        textflow_kernels::runtime::threads() > 1
    );
    let nested = textflow_kernels::runtime::install(|| {
        textflow_compute::analyze(serde_json::from_value(v)?)
    })?;
    assert!(!nested.batches.contains(&"parallel_analysis"));
    assert_eq!(
        report.tables.view("frequency_table__2", 10)?,
        nested.tables.view("frequency_table__2", 10)?
    );
    Ok(())
}

#[test]
fn local_first_output_can_come_from_a_hidden_inner_pass() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    v["options"]["text_routes"] = json!([{
        "name":"仅发布下游","steps":{},
        "options":{"include_tokens":true,"preview_stages":true,
            "analysis_passes":[{
                "options":{"include_tokens":true,"preview_stages":true,"semantic":semantic_plan()},
                "bindings":[
                    {"node_id":"inner_owner","operator":"semantic_embedding","ordinal":1,"label":"内部向量"},
                    {"node_id":"inner_map","operator":"semantic_projection","ordinal":1,"label":"内部地图"},
                    {"node_id":"inner_groups","operator":"semantic_clusters","ordinal":1,"label":"内部聚类"}
                ]
            }]
        },
        "outputs":[
            {"local":1,"binding":{"node_id":"external_map","operator":"semantic_projection","ordinal":1,"label":"外部地图"}},
            {"local":1,"binding":{"node_id":"external_groups","operator":"semantic_clusters","ordinal":1,"label":"外部聚类"}}
        ]
    }]);
    let report = run(&v, &mut Memory::default(), &control)?;
    let owner = &report.operations["@external_map"].details;
    assert_eq!(owner["analysis_pass"], 2);
    assert_eq!(owner["semantic_operator"], "semantic_projection");
    assert_eq!(owner["analysis_options"]["projection"], "pca");
    assert_eq!(
        report.operations["@external_groups"].details["semantic_operator"],
        "semantic_clusters"
    );
    assert_eq!(owner["batches"][0]["cache_hits"], 4);
    assert_eq!(owner["analysis"]["projection"]["method"], "pca");
    assert_eq!(
        report.operations["@external_groups"].details["shared_with"],
        "@external_map"
    );
    assert!(!report.operations.contains_key("@inner_owner"));
    assert_eq!(report.tables.view("semantic_projection", 10)?.0, 4);
    Ok(())
}

// Occupy every pool worker, with independent, pre-seeded SQLite caches. A
// worker that queues semantic work into its own pool and blocks receiving
// progress here would prevent the queued work from ever starting.
fn probe_nested_semantics() -> Result<()> {
    use textflow_kernels::runtime;
    let threads = runtime::threads();
    assert_eq!(threads, runtime::limit());
    let ready = std::sync::Barrier::new(threads);
    let test = || {
        rayon::broadcast(|_| -> Result<()> {
            assert_eq!(runtime::on_worker_thread(), threads > 1);
            let dir = tempfile::tempdir()?;
            let control = setup(dir.path())?;
            let mut v = data();
            v["options"]["semantic"] = semantic_plan();
            ready.wait();
            let report = run(&v, &mut Memory::default(), &control)?;
            assert_eq!(report.tables.view("semantic_projection", 10)?.0, 4);
            for op in [
                "semantic_embedding",
                "semantic_clusters",
                "semantic_projection",
                "semantic_research",
            ] {
                assert_eq!(report.operations[op].details["threads"], threads);
            }
            let cancel = RunControl::watched()
                .with_vector_cache(dir.path().join("fixture.sqlite"))
                .with_model_store(dir.path().join("no-models"), false);
            check_cancellation(v, &cancel)
        })
        .into_iter()
        .collect::<Result<()>>()
    };
    if threads == 1 {
        // Serial TextFlow has no pool, so call it from a foreign pool.
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()?
            .install(test)
    } else {
        runtime::install(test)
    }
}

#[test]
fn saturated_semantic_workers_complete_and_can_cancel() -> Result<()> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    const CHILD: &str = "TEXTFLOW_NESTED_SEMANTIC_TEST";
    if std::env::var_os(CHILD).is_some() {
        probe_nested_semantics()?;
        println!("nested probe complete");
        return Ok(());
    }
    // A regression must fail the test instead of wedging the test harness.
    for threads in ["1", "2"] {
        let scratch = tempfile::tempdir()?;
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "saturated_semantic_workers_complete_and_can_cancel",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("TEXTFLOW_THREADS", threads)
            .env("TMP", scratch.path())
            .env("TEMP", scratch.path())
            .env("TMPDIR", scratch.path())
            .stdout(Stdio::piped())
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(12);
        while child.try_wait()?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("nested semantic calls blocked with {threads} workers");
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let output = child.wait_with_output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("nested probe complete"),
            "workers={threads}: {stdout}"
        );
    }
    Ok(())
}

#[test]
fn non_adjacent_classic_and_semantic_passes_publish_in_request_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let control = setup(temp.path())?;
    let mut v = data();
    let sem = semantic_plan();
    v["options"]["frequency"] = true.into();
    v["options"]["keywords"] = false.into();
    v["options"]["analysis_passes"] = json!([
        {
            "options": {
                "include_tokens": true,
                "preview_stages": true,
                "frequency": false,
                "keywords": true,
                "keyword_method": "yake"
            },
            "bindings": [
                {"node_id": "kw_mid", "operator": "keyword_extraction", "ordinal": 1, "label": "关键词"}
            ]
        },
        {
            "options": {
                "include_tokens": true,
                "preview_stages": true,
                "frequency": false,
                "keywords": false,
                "semantic": sem
            },
            "bindings": [
                {"node_id": "sem_last", "operator": "semantic_projection", "ordinal": 1, "label": "语义地图"}
            ]
        }
    ]);
    let report = run(&v, &mut Memory::default(), &control)?;
    assert_eq!(report.tables.view("semantic_projection", 10)?.0, 4);
    assert!(report.tables.view("keyword_result", 10)?.0 > 0);
    assert!(report.operations.contains_key("@kw_mid"));
    assert!(report.operations.contains_key("@sem_last"));
    assert!(report.batches.contains(&"shared_token_stream"));
    Ok(())
}
