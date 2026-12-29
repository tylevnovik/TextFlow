//! Sealed-resource migration checks. All input projects are created under a
//! disposable workspace with the same resources as Studio.
use anyhow::{Context, Result};
use flate2::{Compression, write::GzEncoder};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use textflow_core::engine::{Action::*, Config, RunControl, Session};
use zip::{ZipWriter, write::SimpleFileOptions};

fn session(root: &Path) -> Result<Session> {
    let workspace = root.join("workspace");
    fs::create_dir_all(workspace.join("projects"))?;
    let mut s = Session::new(Config::for_workspace(workspace)?);
    s.execute(LoadWorkspace, &json!({}), |_| {})?;
    Ok(s)
}

fn save(path: &Path, v: &Value) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, serde_json::to_vec_pretty(v)?)?;
    Ok(())
}

fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn fixture(dir: &Path) -> Result<()> {
    let docs = json!([
        {"id":"row-X","doc_id":"a","raw_text":"开放 数据 治理 数据","title":"甲","year":2021,"extra_metadata":{"tag":"A"}},
        {"doc_id":"b","raw_text":"开放 研究 治理 共享","year":"2022"},
        {"doc_id":"c","raw_text":"公开 数据 共享 下载","year":2023}
    ]);
    let original = json!({
        "id":"before","name":"旧版 语料","schema_version":"1.0.0","description":"test","document_count":3,
        "settings":{"default_language":"zh"},
        "pipeline":{"name":"我的线性流程","cleaning":{"lowercase_english":false},"analysis":{"top_n":15}},
        "dictionary_set":{"id":"mine","sheets":{"stopwords":{"kind":"stopwords","name":"旧停用词","entries":[
            {"id":"stop","source":"公开","target":null,"notes":"来源","enabled":false,"hits":5,"tags":["K"]}
        ]}}},
        "run_history":[{"project_id":"before","run_id":"older","notes":"历史","workflow_snapshot":{"id":"snapshot"}}],
        "results":{"frequency_table":[{"term":"公开","tf":5}],"cluster_label_map":{"0":"示范"}},
        "artifact_records":[{"artifact_id":"artifact-old"}]
    });
    save(&dir.join("metadata/corpus.json"), &docs)?;
    save(&dir.join("project.json"), &original)?;
    let artifacts = dir.join("runs/older/artifacts");
    save(
        &artifacts.join("artifact-old.preview.json"),
        &json!({"artifact_id":"artifact-old","run_id":"older","node_id":"clean","kind":"table"}),
    )?;
    let mut out = GzEncoder::new(Vec::new(), Compression::fast());
    out.write_all(br#"[{"term":"original"}]"#)?;
    fs::write(artifacts.join("artifact-old.json.gz"), out.finish()?)?;
    Ok(())
}

#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_v1_preserves_source_history_and_runs_offline() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let src = temp.path().join("workspace/projects/original.tfproj");
    fixture(&src)?;
    let original = fs::read(src.join("project.json"))?;
    let docs = fs::read(src.join("metadata/corpus.json"))?;
    let mut previous = 0.;
    let reply = s.execute(
        ImportProjectPackage,
        &json!({"path":src.join("project.json"),"migrate":true}),
        |p| {
            assert!(previous <= p.progress);
            previous = p.progress;
        },
    )?;
    let summary = &reply.value;
    let report = &summary["migration"];
    let dest = Path::new(summary["path"].as_str().context("missing project path")?);
    assert_eq!(report["from"], "json-v1");
    assert_eq!(report["documents"], 3);
    assert_eq!(report["runs"], 1);
    assert_eq!(report["dictionary_entries"], 1);
    assert_eq!(report["artifacts"], 1);
    assert_eq!(report["result_tables"], 1);
    assert_eq!(report["relative_report"], "migration.json");
    assert!(report["warnings"].as_array().is_some_and(|w| !w.is_empty()));
    assert_eq!(
        read(Path::new(report["report"].as_str().unwrap()))?["source_id"],
        "before"
    );
    assert_eq!(
        fs::read(dest.join("metadata/migration-source.json"))?,
        original
    );
    let home = reply.workspace.unwrap();
    assert_eq!(home.corpus[0]["id"], "row-X");
    assert_eq!(home.corpus[0]["extra_metadata"]["tag"], "A");
    let p = home.current_project.unwrap();
    assert_ne!(p.id, "before");
    assert_eq!(p.settings["default_language"], "zh");
    assert_eq!(p.run_history[0]["project_id"], p.id);
    assert_eq!(p.run_history[0]["workflow_snapshot"]["id"], "snapshot");
    assert_eq!(p.results["frequency_table"][0]["tf"], 5);
    assert_eq!(p.results["cluster_label_map"]["0"], "示范");
    let graph = p.workflow().unwrap();
    assert_eq!(graph.name, "我的线性流程");
    textflow_core::inspect_workflow(graph).map_err(|e| anyhow::anyhow!("{}", e.message))?;
    let cfg = |kind: &str| {
        &graph
            .nodes
            .iter()
            .find(|n| n.node_type == kind)
            .unwrap()
            .config
    };
    assert_eq!(cfg("clean_text")["lowercase_english"], false);
    assert_eq!(cfg("frequency_statistics")["top_n"], 15);
    assert_eq!(cfg("keyword_extraction")["keyword_method"], "auto");
    let db = Connection::open(dest.join("project.db"))?;
    assert!(db.query_row("SELECT enabled=0 AND hits=5 AND notes='来源' AND tags_json='[\"K\"]' FROM dictionary_entries WHERE entry_id='stop'",[],|r|r.get::<_,bool>(0))?);
    drop(db);
    let payload = s.execute(
        LoadArtifactPayload,
        &json!({"project_id":p.id,"artifact_id":"artifact-old"}),
        |_| {},
    )?;
    assert_eq!(payload.value[0]["term"], "original");
    let rerun = s.execute(
        RunWorkflow,
        &json!({"project_id":p.id,"run_mode":"full","execution_mode":"auto"}),
        |_| {},
    )?;
    let ran = rerun.workspace.unwrap().current_project.unwrap();
    assert_eq!(ran.run_history.len(), 2);
    assert_eq!(ran.latest().unwrap()["processed_document_count"], 3);
    assert_eq!(fs::read(src.join("project.json"))?, original);
    assert_eq!(fs::read(src.join("metadata/corpus.json"))?, docs);
    assert!(!src.join("project.db").exists());
    Ok(())
}

#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_early_v2_token_topic_branch_preserves_ports_and_executes_independently() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let dir = temp.path().join("early.tfproj");
    let old = json!({
        "id":"v2","name":"词项直连机构主题","schema_version":"2.0.0","document_count":2,
        "active_workflow_id":"early","workflow_definitions":[{
            "workflow_id":"early","name":"早期机构主题","nodes":[
                {"node_id":"a","node_type":"corpus_input","label":"语料输入","inputs":[],
                 "outputs":[{"port_id":"corpus","port_type":"CorpusTable","label":"语料"}]},
                {"node_id":"b","node_type":"tokenize","label":"切词",
                 "inputs":[{"port_id":"corpus_in","port_type":"NormalizedCorpus","label":"语料"}],
                 "outputs":[{"port_id":"token_corpus","port_type":"TokenCorpus","label":"词项"}]},
                {"node_id":"c","node_type":"institution_topic_analysis","label":"机构主题分析",
                 "inputs":[{"port_id":"token_corpus_in","port_type":"FilteredTokenCorpus","label":"分析词项"}],
                 "outputs":[{"port_id":"institution_topic_table","port_type":"InstitutionTopicTable","label":"机构主题表"}],
                 "config":{"topic_model_k":2}}
            ],
            "edges":[
                {"edge_id":"ab","from_node":"a","from_port":"corpus","to_node":"b","to_port":"corpus_in"},
                {"edge_id":"bc","from_node":"b","from_port":"token_corpus","to_node":"c","to_port":"token_corpus_in"}
            ]
        }]
    });
    save(&dir.join("project.json"), &old)?;
    let original = fs::read(dir.join("project.json"))?;
    save(
        &dir.join("metadata/corpus.json"),
        &json!([
            {"doc_id":"a","raw_text":"rail train","institution":"North","year":2024},
            {"doc_id":"b","raw_text":"lake water","institution":"South","year":2025}
        ]),
    )?;
    let imported = s.execute(
        ImportProjectPackage,
        &json!({"path":dir,"migrate":true}),
        |_| {},
    )?;
    assert_eq!(imported.value["migration"]["from"], "json-v2");
    let warnings = imported.value["migration"]["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("token_corpus_in"))
    );
    assert!(
        !warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("运行前需调整"))
    );
    let project = imported.workspace.unwrap().current_project.unwrap();
    let rerun = s.execute(
        RunWorkflow,
        &json!({"project_id":project.id,"run_mode":"full","execution_mode":"auto"}),
        |_| {},
    )?;
    let ran = rerun.workspace.unwrap().current_project.unwrap();
    let saved = serde_json::to_value(ran.workflow().unwrap())?;
    assert_eq!(saved["edges"], old["workflow_definitions"][0]["edges"]);
    assert_eq!(
        saved["nodes"][2]["inputs"],
        old["workflow_definitions"][0]["nodes"][2]["inputs"]
    );
    assert_eq!(saved["nodes"].as_array().unwrap().len(), 3);
    let plan = &ran.latest().unwrap()["execution_plan"];
    let op = &plan["operations"]["institution_topic_analysis"];
    assert_eq!(op["details"]["input_port"], "token_corpus_in");
    assert_eq!(op["details"]["algorithm"], "nmf");
    assert_eq!(op["output_count"], 2);
    assert!(
        plan["report_notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("旧版词项输入"))
    );
    assert_eq!(fs::read(dir.join("project.json"))?, original);
    assert!(!dir.join("project.db").exists());
    Ok(())
}

#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_complete_dictionary_survives_settings_and_project_template() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let dir = temp.path().join("exact.tfproj");
    save(&dir.join("metadata/corpus.json"), &json!([]))?;
    save(
        &dir.join("project.json"),
        &json!({
            "name":"完整旧词典","id":"legacy","schema_version":"1.0.0",
            "dictionary_set":{"id":"original-dict","sheets":{
                "stopwords":{"name":"我的停用词","entries":[{"id":"old","source":"只此一条","enabled":false}]},
                "regex_rules":{"name":"旧正则","entries":[
                    {"id":"digit","source":r"\d","target":"X"},
                    {"id":"non-digit","source":r"\D","target":"X"}
                ]}
            }}
        }),
    )?;
    let check = |workspace: &textflow_core::model::Workspace| -> Result<()> {
        let p = workspace
            .current_project
            .as_ref()
            .context("No active project")?;
        assert_eq!(p.settings["dictionary_baseline"], "project");
        let tables = p
            .dictionary_set
            .collections
            .values()
            .flat_map(|c| c.tables.iter());
        assert!(tables.clone().all(|t| !t.built_in));
        assert_eq!(tables.map(|t| t.entry_count).sum::<usize>(), 3);
        let path = &workspace
            .recent_projects
            .iter()
            .find(|item| item.id == p.id)
            .unwrap()
            .path;
        let db = Connection::open(path.join("project.db"))?;
        let mut entries =
            db.prepare("SELECT entry_id,source,enabled FROM dictionary_entries ORDER BY entry_id")?;
        let rows = entries
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(
            rows,
            [
                ("digit".into(), r"\d".into(), true),
                ("non-digit".into(), r"\D".into(), true),
                ("old".into(), "只此一条".into(), false)
            ]
        );
        Ok(())
    };
    let migrated = s.execute(
        ImportProjectPackage,
        &json!({"path":dir,"migrate":true}),
        |_| {},
    )?;
    check(migrated.workspace.as_deref().unwrap())?;
    let id = &migrated.value["id"];
    let saved = s.execute(
        SaveProject,
        &json!({"id":id,"settings":{"default_language":"en"}}),
        |_| {},
    )?;
    check(saved.workspace.as_deref().unwrap())?;
    // Both patterns intentionally share a target. A case-folded review lookup
    // would overwrite the first rule with a second copy of the other pattern.
    let task = s
        .execute(
            CreateReviewTask,
            &json!({"project_id":id,"task":{
                "review_type":"dictionary_patch","payload":{"dictionary_kind":"regex_rules",
                    "entries":[{"source":r"\D","target":"X","notes":"只改非数字"}]}
            }}),
            |_| {},
        )?
        .value;
    let reviewed = s.execute(
        ApplyReviewResolution,
        &json!({"project_id":id,"review_id":task["task"]["review_id"],
        "resolution":{"decision":"resolve"}}),
        |_| {},
    )?;
    check(reviewed.workspace.as_deref().unwrap())?;
    let template = s
        .execute(
            SaveProjectTemplate,
            &json!({"project_id":id,"name":"旧版完整词典"}),
            |_| {},
        )?
        .value;
    let reused = s
        .execute(
            CreateProjectFromTemplate,
            &json!({"template_id":template["id"],"name":"模板重建"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    check(&reused)?;
    let db = Connection::open(reused.recent_projects[0].path.join("project.db"))?;
    assert_eq!(
        db.query_row(
            "SELECT entry_id FROM dictionary_entries WHERE notes='只改非数字'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "non-digit"
    );
    drop(db);
    assert_eq!(
        reused.current_project.unwrap().settings["default_language"],
        "en"
    );

    let normal = s.execute(CreateProject, &json!({"name":"普通词典"}), |_| {})?;
    let normal_template = s
        .execute(
            SaveProjectTemplate,
            &json!({"project_id":normal.value["id"],"name":"普通模板"}),
            |_| {},
        )?
        .value;
    let control = s
        .execute(
            CreateProjectFromTemplate,
            &json!({"template_id":normal_template["id"],"name":"普通模板重建"}),
            |_| {},
        )?
        .workspace
        .unwrap();
    assert!(
        control.current_project.unwrap().dictionary_set.collections["stopwords"]
            .tables
            .iter()
            .any(|t| t.built_in && t.entry_count > 0)
    );
    Ok(())
}

#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_hybrid_and_repeat_without_replacing_anything() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let dir = temp.path().join("hybrid.tfproj");
    let old = json!({"id":"v2","name":"混合存储","schema_version":"2.0.0","document_count":1,
        "dictionary_set":{"collections":{"stopwords":{"path":"dictionaries/stopwords.json"}}},
        "results":{"frequency_table":[{"term":"旧版","tf":8}]}});
    save(&dir.join("project.json"), &old)?;
    save(
        &dir.join("dictionaries/stopwords.json"),
        &json!({"kind":"stopwords","tables":[
            {"id":"builtin-stopwords-zh","built_in":true,"entries":[{"source":"、","target":null,"enabled":false,"hits":4}]},
            {"id":"old-dict","name":"旧表","entries":[{"source":"新增","id":"added","notes":"保留"}]}
        ]}),
    )?;
    let db = Connection::open(dir.join("project.db"))?;
    db.execute_batch("CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO schema_meta VALUES ('schema_version','2026-05-v1');
        CREATE TABLE corpus_documents(doc_id TEXT PRIMARY KEY,id TEXT,source_profile TEXT,language TEXT,title TEXT,raw_text TEXT,year INTEGER,
            source TEXT,author TEXT,institution TEXT,country_or_region TEXT,category_or_tag TEXT,keyword_field TEXT,extra_metadata_json TEXT,status TEXT,raw_hash TEXT);
        INSERT INTO corpus_documents VALUES ('one','doc1','generic','zh','标题','旧版',2020,NULL,NULL,NULL,NULL,NULL,NULL,'{}','ready',NULL);
        CREATE TABLE artifacts(artifact_id TEXT PRIMARY KEY,run_id TEXT,node_id TEXT,kind TEXT,row_count INTEGER,preview_json TEXT,payload_json_gz BLOB,created_at TEXT);")?;
    drop(db);
    let original = fs::read(dir.join("project.db"))?;
    let first = s.execute(
        ImportProjectPackage,
        &json!({"path":dir,"migrate":true}),
        |_| {},
    )?;
    let copied = Path::new(first.value["path"].as_str().unwrap());
    assert_eq!(first.value["migration"]["from"], "sqlite-hybrid");
    assert_eq!(first.workspace.unwrap().corpus[0]["doc_id"], "one");
    let db = Connection::open(copied.join("project.db"))?;
    assert_eq!(db.query_row("SELECT count(*) FROM dictionary_entries WHERE table_id='builtin-stopwords-zh' AND source='、' AND hits=4 AND enabled=0",[],|r|r.get::<_,i64>(0))?,1);
    assert_eq!(
        db.query_row(
            "SELECT notes FROM dictionary_entries WHERE entry_id='added'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "保留"
    );
    drop(db);
    let previous = fs::read(copied.join("migration.json"))?;
    // Earlier SQLite projects omitted the two summary fields. The second
    // migration must reconstruct them without repairing the original in place.
    let mut before = read(&copied.join("project.json"))?;
    before.as_object_mut().unwrap().remove("document_count");
    before.as_object_mut().unwrap().remove("run_count");
    save(&copied.join("project.json"), &before)?;
    let next = s.execute(
        ImportProjectPackage,
        &json!({"path":copied,"migrate":true}),
        |_| {},
    )?;
    assert_eq!(next.value["migration"]["from"], "sqlite-v2");
    assert_eq!(next.value["document_count"], 1);
    assert_eq!(next.value["run_count"], 0);
    let next_dir = Path::new(next.value["path"].as_str().unwrap());
    assert_ne!(next.value["id"], first.value["id"]);
    assert_eq!(fs::read(next_dir.join("migration.json"))?, previous);
    assert_ne!(next.value["migration"]["relative_report"], "migration.json");
    assert_eq!(
        read(&next_dir.join("project.json"))?["workflow_definitions"],
        before["workflow_definitions"]
    );
    assert_eq!(read(&copied.join("project.json"))?, before);
    assert_eq!(fs::read(dir.join("project.db"))?, original);
    Ok(())
}

// Merely opening a JSON project in the Python engine creates *all* current
// tables while moving only the corpus. A later partial save may fill just
// one of the other two sections. Its ZIP exporter preserves this state.
#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_precreated_tables_selects_each_payload_independently() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let blank = s
        .execute(CreateProject, &json!({"name":"数据库模板"}), |_| {})?
        .workspace
        .unwrap();
    let schema = &blank.recent_projects[0].path;
    for (has_dictionary, has_result) in [(true, false), (false, false), (false, true), (true, true)]
    {
        let label = format!("opened-{has_dictionary}-{has_result}");
        let dir = temp.path().join(&label);
        fs::create_dir(&dir)?;
        let source = dir.join("project.db");
        fs::copy(schema.join("project.db"), &source)?;
        let db = Connection::open(&source)?;
        db.execute_batch("INSERT INTO corpus_documents(doc_id,id,source_profile,title,raw_text,extra_metadata_json,status)
            VALUES('twice','one','generic','旧项目','语料','{}','ready');
            DELETE FROM result_tables;")?;
        if has_dictionary {
            db.execute("UPDATE dictionary_sets SET set_id='sqlite-set'", [])?;
        } else {
            db.execute_batch(
                "DELETE FROM dictionary_entries; DELETE FROM dictionary_tables;
                DELETE FROM dictionary_collections; DELETE FROM dictionary_sets;",
            )?;
        }
        if has_result {
            let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
            gz.write_all(br#"[{"term":"sqlite","tf":9}]"#)?;
            db.execute("INSERT INTO result_tables(result_key,row_count,preview_json,payload_json_gz,updated_at)
                VALUES('frequency_table',1,'[{\"term\":\"sqlite\",\"tf\":9}]',?1,'then')",[gz.finish()?])?;
        }
        drop(db);
        let original = fs::read(&source)?;
        let mut manifest = json!({
            "id":"opened","name":label,"schema_version":"2.0.0","document_count":1,
            "dictionary_set":{"id":"old-set","sheets":{"stopwords":{"kind":"stopwords","entries":[
                {"source":"保留旧词条","id":"old-rule","enabled":false,"hits":7}
            ]}}},
            "results":{"frequency_table":[{"term":"inline","tf":5}]}
        });
        if !has_dictionary && has_result {
            // Older v2 editors stored built-in overrides and custom tables
            // separately from the manifest and from the SQLite results.
            manifest["dictionary_set"] = json!({"id":"old-set","collections":{
                "stopwords":{"path":"dictionaries/stopwords.json"}
            }});
            save(
                &dir.join("dictionaries/stopwords.json"),
                &json!({"kind":"stopwords","tables":[
                    {"id":"builtin-stopwords-zh","built_in":true,"entries":[{"source":"、","target":null,"enabled":false,"hits":4}]},
                    {"id":"custom-v2","entries":[{"source":"保留旧词条","id":"old-rule","enabled":false,"hits":7}]}
                ]}),
            )?;
        }
        save(&dir.join("project.json"), &manifest)?;
        let input = if !has_dictionary && !has_result {
            let archive = temp.path().join("opened.tfproj");
            let mut zip = ZipWriter::new(fs::File::create_new(&archive)?);
            for file in ["project.json", "project.db"] {
                zip.start_file(format!("old.tfproj/{file}"), SimpleFileOptions::default())?;
                zip.write_all(&fs::read(dir.join(file))?)?;
            }
            zip.finish()?;
            archive
        } else {
            dir.clone()
        };
        let reply = s
            .execute(ImportProjectPackage, &json!({"path":input}), |_| {})
            .with_context(|| label.clone())?;
        assert_eq!(fs::read(&source)?, original);
        assert_eq!(read(&dir.join("project.json"))?, manifest);
        let home = reply.workspace.unwrap();
        assert_eq!(home.corpus[0]["doc_id"], "twice");
        let p = home.current_project.unwrap();
        assert_eq!(
            p.results["frequency_table"][0]["term"],
            if has_result { "sqlite" } else { "inline" },
            "{label}"
        );
        let data = s
            .execute(
                LoadResult,
                &json!({"project_id":p.id,"key":"frequency_table"}),
                |_| {},
            )?
            .value;
        assert_eq!(
            data["rows"][0]["tf"],
            if has_result { 9 } else { 5 },
            "{label}"
        );
        let migrated =
            Connection::open(Path::new(reply.value["path"].as_str().unwrap()).join("project.db"))?;
        let set: String =
            migrated.query_row("SELECT set_id FROM dictionary_sets", [], |r| r.get(0))?;
        assert_eq!(
            set,
            if has_dictionary {
                "sqlite-set"
            } else {
                "old-set"
            },
            "{label}"
        );
        if !has_dictionary {
            if has_result {
                assert!(migrated.query_row("SELECT count(*)=1 FROM dictionary_entries WHERE table_id='builtin-stopwords-zh' AND source='、' AND hits=4 AND enabled=0",[],|r|r.get::<_,bool>(0))?);
            } else {
                assert_eq!(reply.value["migration"]["dictionary_entries"], 1);
            }
            assert!(migrated.query_row(
                "SELECT enabled=0 AND hits=7 FROM dictionary_entries WHERE entry_id='old-rule'",
                [],
                |r| r.get::<_, bool>(0)
            )?);
        } else if !has_result {
            // A storage pointer contains no payload. Report a dangling
            // reference without inventing rows or rejecting a usable corpus.
            manifest["results"] = json!({"storage":"project.db","table":"result_tables","keys":{
                "frequency_table":{"row_count":1,"preview_rows":1}
            }});
            save(&dir.join("project.json"), &manifest)?;
            let broken = s.execute(
                ImportProjectPackage,
                &json!({"path":dir,"migrate":true}),
                |_| {},
            )?;
            assert!(
                broken.value["migration"]["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|message| message.as_str().unwrap().contains("数据库结果表为空"))
            );
            let restored = broken.workspace.unwrap();
            assert_eq!(restored.corpus.len(), 1);
            let counts = restored.current_project.unwrap().result_counts;
            assert!(!counts.contains_key("storage") && !counts.contains_key("keys"));
            assert_eq!(fs::read(&source)?, original);
        }
    }
    Ok(())
}

#[test]
#[ignore = "Runs migration with the bundled native template"]
fn migrate_package_and_abort_without_exposing_staged_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut s = session(temp.path())?;
    let dir = temp.path().join("legacy.tfproj");
    fixture(&dir)?;
    let projects = temp.path().join("workspace/projects");
    let request = json!({"path":dir,"migrate":true});
    for at in [0.35, 0.97] {
        let watch = RunControl::watched();
        let reply = s.execute_watched(ImportProjectPackage, &request, watch.clone(), |p| {
            if p.progress >= at && watch.is_running() {
                assert!(watch.request_stop());
            }
        })?;
        assert_eq!(reply.value["stopped"], true);
        assert_eq!(fs::read_dir(&projects)?.count(), 0);
    }
    let package = temp.path().join("legacy-archive.tfproj");
    let mut z = ZipWriter::new(fs::File::create_new(&package)?);
    for name in ["project.json", "metadata/corpus.json"] {
        z.start_file(format!("old.tfproj/{name}"), SimpleFileOptions::default())?;
        z.write_all(&fs::read(dir.join(name))?)?;
    }
    z.finish()?;
    let imported = s.execute(ImportProjectPackage, &json!({"path":package}), |_| {})?;
    assert_eq!(imported.value["migration"]["from"], "json-v1");
    let state = fs::read(projects.join("workspace.json"))?;
    let count = fs::read_dir(&projects)?.count();
    let mut old = read(&dir.join("project.json"))?;
    old["schema_version"] = "99.0.0".into();
    save(&dir.join("project.json"), &old)?;
    assert!(
        s.execute(ImportProjectPackage, &request, |_| {})
            .is_err_and(|e| format!("{e:#}").contains("未知版本"))
    );
    old["schema_version"] = "1.0.0".into();
    old["dictionary_set"]["collections"] = json!({"stopwords":{"path":"../outside.json"}});
    save(&dir.join("project.json"), &old)?;
    assert!(
        s.execute(ImportProjectPackage, &request, |_| {})
            .is_err_and(|e| format!("{e:#}").contains("路径无效"))
    );
    save(
        &dir.join("metadata/corpus.json"),
        &json!([{"doc_id":"a","raw_text":"1"},{"doc_id":"a","raw_text":"2"}]),
    )?;
    assert!(
        s.execute(ImportProjectPackage, &request, |_| {})
            .is_err_and(|e| format!("{e:#}").contains("重复文档编号"))
    );
    fs::write(dir.join("project.db-wal"), "pending edits")?;
    assert!(
        s.execute(ImportProjectPackage, &request, |_| {})
            .is_err_and(|e| format!("{e:#}").contains("未合并的数据库日志"))
    );
    assert_eq!(fs::read(projects.join("workspace.json"))?, state);
    assert_eq!(fs::read_dir(&projects)?.count(), count);
    Ok(())
}
