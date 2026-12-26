use super::{checked_name, store};
use crate::{
    model::{field, rows},
    repository::{dictionaries, file},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use textflow_compute::RunControl;

pub(super) fn import(
    dir: &Path,
    db: &Connection,
    old: &Value,
    warnings: &mut Vec<String>,
    control: &RunControl,
) -> Result<bool> {
    let set = &old["dictionary_set"];
    ensure!(set.is_null() || set.is_object(), "旧词典集格式无效");
    for key in ["sheets", "collections"] {
        ensure!(
            set[key].is_null() || set[key].is_object(),
            "旧词典集 {key} 格式无效"
        );
    }
    let mut kinds = db
        .prepare("SELECT kind FROM dictionary_collections ORDER BY collection_order")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for key in ["sheets", "collections"] {
        if let Some(list) = set[key].as_object() {
            for kind in list.keys() {
                if !kinds.contains(kind) {
                    kinds.push(kind.clone());
                    warnings.push(format!("保留自定义词表分类 {kind}，需检查工作流是否支持。"));
                }
            }
        }
    }
    db.execute("UPDATE dictionary_sets SET set_id=COALESCE(?1,set_id),name=COALESCE(?2,name),version=COALESCE(?3,version),bound_to_project=COALESCE(?4,bound_to_project)",
        params![set["id"].as_str(),set["name"].as_str(),set["version"].as_str(),set["bound_to_project"].as_bool()])?;
    let flat =
        set["sheets"].is_object() && set["collections"].as_object().is_none_or(|c| c.is_empty());
    if flat {
        // V1 sheets are complete lists. Adding today's built-ins would silently
        // activate thousands of extra rules that were absent in the source.
        db.execute_batch(
            "DELETE FROM dictionary_entries; DELETE FROM dictionary_tables WHERE built_in=1;",
        )?;
        warnings.push("已按旧版单表内容恢复词典，未加入新版内置规则。".into());
    } else if set["collections"].is_object() {
        warnings.push("旧词典采用增量存储，未随项目保存的内置规则使用当前版本词库。".into());
    } else {
        warnings.push("旧清单中没有词表配置，使用当前内置词库并读取可用的项目词表文件。".into());
    }
    let mut seen = HashSet::new();
    for (order, kind) in kinds.iter().enumerate() {
        control.check()?;
        let declared = &set["collections"][kind];
        let name = declared["path"]
            .as_str()
            .map_or_else(|| format!("dictionaries/{kind}.json"), str::to_owned);
        let relative = checked_name(&name.replace('\\', "/"))?;
        ensure!(
            relative.starts_with("dictionaries"),
            "旧词典路径必须位于 dictionaries 目录"
        );
        let path = dir.join(relative);
        let loaded;
        let collection = if path.try_exists()? {
            loaded = file(&path)?;
            &loaded
        } else if declared.is_object() {
            declared
        } else {
            &set["sheets"][kind]
        };
        if collection.is_null() {
            continue;
        }
        ensure!(
            collection.is_object() && collection["kind"].as_str().is_none_or(|k| k == kind),
            "旧词表 {kind} 类型不一致"
        );
        db.execute("INSERT INTO dictionary_collections(kind,name,description,collection_order) VALUES (?1,COALESCE(?2,?1),COALESCE(?3,''),?4)
            ON CONFLICT(kind) DO UPDATE SET name=COALESCE(?2,name),description=COALESCE(?3,description)",
            params![kind,collection["name"].as_str(),collection["description"].as_str(),order as i64])?;
        let tables = if collection["entries"].is_array() {
            std::slice::from_ref(collection)
        } else {
            collection["tables"]
                .as_array()
                .with_context(|| format!("缺少词典数据 {name}"))?
                .as_slice()
        };
        for (i, table) in tables.iter().enumerate() {
            let key = if !field(table, "id").is_empty() && !flat {
                field(table, "id").to_owned()
            } else if i == 0 {
                format!("{kind}-project-custom")
            } else {
                format!("{kind}-imported-{i}")
            };
            ensure!(seen.insert(key.clone()), "词典编号重复 {key}");
            import_table(db, kind, &key, table, control)?;
        }
    }
    Ok(flat)
}

fn import_table(
    db: &Connection,
    kind: &str,
    id: &str,
    table: &Value,
    control: &RunControl,
) -> Result<()> {
    let existing = db
        .query_row(
            "SELECT kind,built_in FROM dictionary_tables WHERE table_id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    ensure!(
        existing.as_ref().is_none_or(|(k, _)| k == kind),
        "词表 {id} 所属分类冲突"
    );
    let builtin = table["built_in"]
        .as_bool()
        .unwrap_or_else(|| existing.is_some_and(|(_, b)| b));
    let entries = table["entries"]
        .as_array()
        .with_context(|| format!("词表 {id} 缺少词条数组"))?;
    db.execute("INSERT INTO dictionary_tables(table_id,kind,name,version,description,source_url,built_in,editable,enabled,tags_json,table_order)
        VALUES (?1,?2,COALESCE(?3,?1),COALESCE(?4,'2.0.0'),COALESCE(?5,''),?6,?7,?8,COALESCE(?9,1),COALESCE(?10,'[]'),
            (SELECT COALESCE(max(table_order)+1,0) FROM dictionary_tables WHERE kind=?2))
        ON CONFLICT(table_id) DO UPDATE SET name=COALESCE(?3,name),version=COALESCE(?4,version),description=COALESCE(?5,description),
            source_url=COALESCE(?6,source_url),built_in=?7,editable=?8,enabled=COALESCE(?9,enabled),tags_json=COALESCE(?10,tags_json)",
        params![id,kind,table["name"].as_str(),table["version"].as_str(),table["description"].as_str(),
            table["source_url"].as_str(),builtin,table["editable"].as_bool().unwrap_or(!builtin),table["enabled"].as_bool(),
            table["tags"].as_array().map(|_|table["tags"].to_string())])?;
    if entries.is_empty() {
        return Ok(());
    }

    // Old built-ins contain only overrides keyed by source and target.
    let mut baseline = HashMap::new();
    if builtin {
        let mut stmt = db.prepare(
            "SELECT source,target_json,entry_pk FROM dictionary_entries WHERE table_id=?1",
        )?;
        let mut list = stmt.query([id])?;
        while let Some(row) = list.next()? {
            let source: String = row.get(0)?;
            let target: Option<String> = serde_json::from_str(&row.get::<_, String>(1)?)?;
            baseline.insert(
                (
                    source.trim().to_lowercase(),
                    target.unwrap_or_default().trim().to_lowercase(),
                ),
                row.get::<_, String>(2)?,
            );
        }
    }
    let start: i64 = db.query_row(
        "SELECT COALESCE(MAX(entry_order)+1,0) FROM dictionary_entries WHERE table_id=?1",
        [id],
        |r| r.get(0),
    )?;
    let mut insert=db.prepare("INSERT INTO dictionary_entries(entry_pk,table_id,kind,entry_id,source,target_json,tags_json,enabled,hits,notes,entry_order)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")?;
    let mut update=db.prepare("UPDATE dictionary_entries SET enabled=COALESCE(?1,enabled),hits=COALESCE(?2,hits),notes=COALESCE(?3,notes),
        tags_json=COALESCE(?4,tags_json),entry_id=COALESCE(?5,entry_id) WHERE entry_pk=?6")?;
    for (index, entry) in entries.iter().enumerate() {
        control.check()?;
        let source = field(entry, "source");
        ensure!(
            !source.trim().is_empty() && (entry["target"].is_null() || entry["target"].is_string()),
            "词表 {id} 的第 {} 条规则格式无效",
            index + 1
        );
        let tags = entry["tags"].as_array().map(|_| entry["tags"].to_string());
        let entry_id = entry["id"].as_str().filter(|s| !s.is_empty());
        if builtin
            && let Some(pk) = baseline.get(&(
                source.trim().to_lowercase(),
                field(entry, "target").trim().to_lowercase(),
            ))
        {
            update.execute(params![
                entry["enabled"].as_bool(),
                entry["hits"].as_i64(),
                entry["notes"].as_str(),
                tags,
                entry_id,
                pk
            ])?;
            continue;
        }
        let key = entry_id.map_or_else(|| store::id("entry"), str::to_owned);
        insert.execute(params![
            format!("{id}::{key}"),
            id,
            kind,
            key,
            source,
            entry["target"].to_string(),
            tags.as_deref().unwrap_or("[]"),
            entry["enabled"] != false,
            entry["hits"].as_i64().unwrap_or(0),
            field(entry, "notes"),
            start + index as i64
        ])?;
    }
    Ok(())
}

pub(super) fn index(db: &Connection, m: &mut Value) -> Result<usize> {
    let mut meta=db.query_row("SELECT set_id,name,version,bound_to_project FROM dictionary_sets",[],|r|{
        Ok(json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,"version":r.get::<_,String>(2)?,"bound_to_project":r.get::<_,bool>(3)?,
            "storage":"project.db","table":"dictionary_tables","collections":{}}))
    })?;
    let mut all = dictionaries(db)?;
    let mut total = 0;
    for (kind, collection) in all["collections"].as_object_mut().context("缺少词典分类")? {
        let tables = collection
            .as_object_mut()
            .and_then(|all| all.remove("tables"))
            .context("词典分类缺少词表")?;
        let n = rows(&tables)
            .iter()
            .map(|t| t["entry_count"].as_u64().unwrap_or(0) as usize)
            .sum::<usize>();
        collection["entry_count"] = n.into();
        collection["table_count"] = rows(&tables).len().into();
        total += n;
        meta["collections"][kind] = collection.take();
    }
    m["dictionary_set"] = meta;
    Ok(total)
}
