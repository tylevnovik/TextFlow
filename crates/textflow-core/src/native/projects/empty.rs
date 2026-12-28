//! A genuinely empty project keeps the v2 file format and dictionary category
//! labels but never expands the large preset database, even temporarily.
use super::*;
use rusqlite::{Connection, OpenFlags, params};

pub(super) fn prepare(m: &mut Value) -> Result<()> {
    // A single empty, selected graph round-trips through the existing editor,
    // project save checks, templates and the v2 importer.
    m["active_workflow_id"] = "wf-default".into();
    m["workflow_definitions"] = json!([{
        "workflow_id":"wf-default", "name":"空白工作流", "version":"2.0.0",
        "graph_mode":"dag", "source":"user", "meta":{},
        "nodes":[], "edges":[], "groups":[], "viewport":{"x":0,"y":0,"zoom":1}
    }]);
    // Template round-trips must treat the project's own sheets as complete,
    // including when every category is deliberately empty.
    ensure!(m["settings"].is_object(), "模板缺少项目设置");
    m["settings"]["dictionary_baseline"] = "project".into();
    m["dictionary_set"]["name"] = "项目词表".into();
    m["results"]["keys"] = json!({});
    m["artifact_records"] = json!({
        "storage":"project.db", "table":"artifacts",
        "current_run_artifact_count":0, "artifact_count":0
    });
    m["incremental_state"] = json!({});
    for key in [
        "source_files",
        "corpus_resources",
        "corpus_views",
        "ingestion_specs",
        "run_history",
        "review_tasks",
        "experiment_specs",
        "shared_resource_refs",
    ] {
        m[key] = json!([]);
    }
    Ok(())
}

pub(super) fn database(dir: &Path, m: &mut Value) -> Result<()> {
    let path = child(dir, "project.db")?;
    File::create_new(&path)?;
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
    )?;
    let tx = db.transaction()?;
    tx.execute_batch(include_str!("empty.sql"))?;
    let set = &mut m["dictionary_set"];
    tx.execute(
        "INSERT INTO dictionary_sets(set_id,name,version,bound_to_project) VALUES(?1,?2,?3,?4)",
        params![
            field(set, "id"),
            field(set, "name"),
            field(set, "version"),
            set["bound_to_project"] != false
        ],
    )?;
    let categories = set["collections"]
        .as_object_mut()
        .context("模板缺少词表分类")?;
    ensure!(!categories.is_empty(), "模板缺少词表分类");
    for (order, (kind, category)) in categories.iter_mut().enumerate() {
        ensure!(category["kind"] == *kind, "模板词表分类不一致");
        category["table_count"] = 0.into();
        category["entry_count"] = 0.into();
        tx.execute(
            "INSERT INTO dictionary_collections(kind,name,description,collection_order) VALUES(?1,?2,?3,?4)",
            params![kind,field(category,"name"),field(category,"description"),order as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_database_needs_only_category_labels_and_no_preset_database() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut m = json!({
            "settings":{}, "workflow_definitions":[{"nodes":[{"node_id":"old"}]}],
            "results":{"keys":{"old":{}}}, "run_history":[{"run_id":"old"}],
            "dictionary_set":{"id":"dict","version":"2.0.0","bound_to_project":true,
                "collections":{"stopwords":{"kind":"stopwords","name":"停用词",
                "description":"规则","table_count":3,"entry_count":2092}}}
        });
        prepare(&mut m)?;
        database(tmp.path(), &mut m)?;
        let db = store::connect(tmp.path(), true)?;
        let tables = crate::repository::dictionaries(&db)?;
        assert_eq!(tables["collections"]["stopwords"]["name"], "停用词");
        assert_eq!(tables["collections"]["stopwords"]["tables"], json!([]));
        let index = &m["dictionary_set"]["collections"]["stopwords"];
        assert_eq!(index["table_count"], 0);
        assert_eq!(index["entry_count"], 0);
        assert_eq!(m["workflow_definitions"][0]["nodes"], json!([]));
        assert_eq!(m["results"]["keys"], json!({}));
        assert_eq!(m["run_history"], json!([]));
        assert!(database(tmp.path(), &mut m).is_err());
        Ok(())
    }
}
