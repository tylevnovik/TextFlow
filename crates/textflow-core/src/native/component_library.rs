//! Local, append-only workflow components. Instances keep their own nodes
//! so a missing library or an unavailable plugin cannot alter a saved graph.
use super::store;
use crate::{
    engine::Action,
    model::field,
    workflow::{ComponentPackage, ComponentRelease, PublishedComponent},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

const LIMIT: usize = 2 * 1024 * 1024;
fn index(db: &Connection, family: &str) -> Result<Vec<Value>> {
    let mut q = db.prepare(
        "SELECT family,version,sha,title,created,nodes,ports,controls,length(body) FROM versions
         WHERE ?1='' OR family=?1 ORDER BY created DESC,family,version DESC",
    )?;
    let records=q.query_map([family],|row|{
        let release=ComponentRelease{family:row.get(0)?,version:row.get(1)?,fingerprint:row.get(2)?};
        Ok(json!({"release":release,"title":row.get::<_,String>(3)?,"created":row.get::<_,String>(4)?,
            "nodes":row.get::<_,u32>(5)?,"ports":row.get::<_,u32>(6)?,"controls":row.get::<_,u32>(7)?,"bytes":row.get::<_,u32>(8)?}))
    })?;
    Ok(records.collect::<rusqlite::Result<_>>()?)
}

fn load(db: &Connection, release: ComponentRelease) -> Result<PublishedComponent> {
    let (created,bytes):(String,Vec<u8>)=db.query_row(
        "SELECT created,body FROM versions WHERE family=?1 AND version=?2 AND sha=?3 AND length(body)<=?4",
        params![release.family,release.version,release.fingerprint,LIMIT as i64],|r|Ok((r.get(0)?,r.get(1)?))
    ).optional()?.context("本机找不到匹配的组合版本。画布上的节点仍可使用。")?;
    let record = PublishedComponent {
        release,
        created,
        package: serde_json::from_slice(&bytes).context("组合版本无法读取")?,
    };
    record.check()?;
    Ok(record)
}

fn save(db: &mut Connection, p: &Value) -> Result<PublishedComponent> {
    let package: ComponentPackage =
        serde_json::from_value(p["package"].clone()).context("请检查组合内容")?;
    package.check()?;
    let bytes = serde_json::to_vec(&package)?;
    ensure!(bytes.len() <= LIMIT, "组合内容超过 2 MiB，请减少内嵌内容");
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (family, version) = if p["parent"].is_null() {
        (store::id("component"), 1)
    } else {
        let parent: ComponentRelease = serde_json::from_value(p["parent"].clone())?;
        let latest: u32 = tx.query_row(
            "SELECT COALESCE(MAX(version),0) FROM versions WHERE family=?1",
            [&parent.family],
            |r| r.get(0),
        )?;
        ensure!(
            parent.version == latest,
            "组合库已有其他版本，或本机缺少来源。请先核对版本，或另存为独立组合。"
        );
        load(&tx, parent.clone())?;
        (
            parent.family,
            latest.checked_add(1).context("组合版本已达上限")?,
        )
    };
    ensure!(
        package.fragment.revision == version,
        "组合版本不连续，请刷新后重试"
    );
    let release = ComponentRelease {
        family,
        version,
        fingerprint: package.digest()?,
    };
    let created = store::now()?;
    let f = &package.fragment;
    tx.execute("INSERT INTO versions(family,version,sha,title,created,nodes,ports,controls,body) VALUES(?,?,?,?,?,?,?,?,?)",
        params![release.family,version,release.fingerprint,f.title,created,f.nodes.len() as i64,f.sockets.len() as i64,package.controls.len() as i64,bytes])?;
    tx.commit()?;
    Ok(PublishedComponent {
        release,
        created,
        package,
    })
}

pub(super) fn execute(root: &Path, action: Action, p: &Value) -> Result<Value> {
    let mut db = Connection::open(store::child(
        &store::directory(root, "templates")?,
        "components.sqlite",
    )?)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS versions(
        family TEXT NOT NULL, version INTEGER NOT NULL, sha TEXT NOT NULL,
        title TEXT NOT NULL, created TEXT NOT NULL, nodes INTEGER NOT NULL,
        ports INTEGER NOT NULL, controls INTEGER NOT NULL,body BLOB NOT NULL,
        PRIMARY KEY(family,version))",
    )?;
    let mut answer = json!({"project_id":p["project_id"],"context":p["context"]});
    match action {
        Action::ListComponentVersions => {
            answer["versions"] = json!(index(&db, field(p, "family"))?)
        }
        Action::LoadComponentVersion => {
            answer["record"] = json!(load(&db, serde_json::from_value(p["release"].clone())?)?)
        }
        Action::SaveComponentVersion => answer["record"] = json!(save(&mut db, p)?),
        _ => unreachable!(),
    }
    Ok(answer)
}
