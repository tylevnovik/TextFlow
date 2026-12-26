//! Write only the affected rows. A preview is never a replacement dictionary.
use super::store::{self, id};
use crate::{
    model::{field, rows},
    repository::{ProjectSource, file},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;

fn refresh(db: &Connection, m: &mut Value, kind: &str) -> Result<()> {
    let index = &mut m["dictionary_set"]["collections"][kind];
    ensure!(index.is_object(), "词典类型不存在");
    let (tables,entries)=db.query_row("SELECT count(*),COALESCE(sum((SELECT count(*) FROM dictionary_entries e WHERE e.table_id=t.table_id)),0)
        FROM dictionary_tables t WHERE t.kind=?1",[kind],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?)))?;
    index["table_count"] = tables.into();
    index["entry_count"] = entries.into();
    Ok(())
}

fn create(db: &Connection, kind: &str, table: &Value) -> Result<String> {
    let key = id(&format!("{kind}-custom"));
    create_table(db, kind, table, &key)?;
    Ok(key)
}
fn create_table(db: &Connection, kind: &str, table: &Value, key: &str) -> Result<()> {
    let name = field(table, "name").trim();
    ensure!(!name.is_empty(), "请填写词表名称");
    db.execute("INSERT INTO dictionary_tables (table_id,kind,name,version,description,source_url,built_in,editable,enabled,tags_json,table_order)
        VALUES (?1,?2,?3,?4,?5,?6,0,1,?7,?8,COALESCE((SELECT MAX(table_order)+1 FROM dictionary_tables WHERE kind=?2),0))",
        params![key,kind,name,table["version"].as_str().unwrap_or("2.0.0"),field(table,"description"),table["source_url"].as_str(),
            table["enabled"]!=false,serde_json::to_string(rows(&table["tags"]))?])?;
    Ok(())
}

fn validate<'a>(kind: &str, entry: &'a Value) -> Result<(&'a str, Option<&'a str>)> {
    let source = field(entry, "source").trim();
    let target = field(entry, "target").trim();
    ensure!(!source.is_empty(), "词条不能为空");
    ensure!(
        entry["target"].is_null() || entry["target"].is_string(),
        "替换目标应为文本"
    );
    match kind {
        "regex_rules" => textflow_compute::validate_pattern(source, target)?,
        "synonym_map" | "near_synonym_map" | "standard_terms" => {
            ensure!(!target.is_empty(), "请填写替换目标")
        }
        _ => (),
    }
    Ok((source, (!target.is_empty()).then_some(target)))
}

fn append(db: &Connection, kind: &str, table: &str, entries: &[Value]) -> Result<()> {
    write_entries(db, kind, table, entries, false)
}
fn write_entries(
    db: &Connection,
    kind: &str,
    table: &str,
    entries: &[Value],
    restore: bool,
) -> Result<()> {
    let start: i64 = db.query_row(
        "SELECT COALESCE(MAX(entry_order)+1,0) FROM dictionary_entries WHERE table_id=?1",
        [table],
        |r| r.get(0),
    )?;
    let mut write=db.prepare_cached("INSERT INTO dictionary_entries (entry_pk,table_id,kind,entry_id,source,target_json,tags_json,enabled,hits,notes,entry_order)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?10)")?;
    for (i, entry) in entries.iter().enumerate() {
        let (source, target) =
            validate(kind, entry).with_context(|| format!("第 {} 条规则", i + 1))?;
        let key = if restore && !field(entry, "id").is_empty() {
            field(entry, "id").to_string()
        } else {
            id("entry")
        };
        write.execute(params![
            format!("{table}::{key}"),
            table,
            kind,
            key,
            source,
            serde_json::to_string(&target)?,
            serde_json::to_string(rows(&entry["tags"]))?,
            entry["enabled"] != false,
            field(entry, "notes"),
            start + i as i64
        ])?;
    }
    Ok(())
}

pub fn edit(db: &Connection, m: &mut Value, p: &Value) -> Result<Value> {
    let kind = field(p, "kind");
    ensure!(
        m["dictionary_set"]["collections"].get(kind).is_some(),
        "词典类型无效"
    );
    let op = field(p, "operation");
    let selected = field(p, "table_id");
    let key = if op == "create" {
        create(db, kind, p)?
    } else {
        let writable:bool=db.query_row("SELECT editable AND NOT built_in FROM dictionary_tables WHERE kind=?1 AND table_id=?2",
            params![kind,selected],|r|r.get(0)).context("词表不存在，请重新打开")?;
        if op == "enable" {
            db.execute(
                "UPDATE dictionary_tables SET enabled=?1 WHERE table_id=?2",
                params![p["enabled"].as_bool().context("启用状态无效")?, selected],
            )?;
            return Ok(json!({"table_id":selected}));
        }
        ensure!(writable, "内置词表只读，请使用项目自定义词表");
        let entries = rows(&p["entries"]);
        let entry_id = field(p, "entry_id");
        match op {
            "remove" | "update" => {
                ensure!(!entry_id.is_empty(), "缺少词条编号");
                let changed = if op == "remove" {
                    db.execute(
                        "DELETE FROM dictionary_entries WHERE table_id=?1 AND entry_id=?2",
                        params![selected, entry_id],
                    )?
                } else {
                    ensure!(entries.len() == 1, "请选择一条规则");
                    let entry = &entries[0];
                    let (source, target) = validate(kind, entry)?;
                    db.execute("UPDATE dictionary_entries SET source=?1,target_json=?2,notes=?3,enabled=?4,hits=0
                        WHERE table_id=?5 AND entry_id=?6",params![source,serde_json::to_string(&target)?,field(entry,"notes"),entry["enabled"]!=false,selected,entry_id])?
                };
                ensure!(changed == 1, "词条编号无效或重复，请重新加载词表");
            }
            "append" => {
                ensure!(!entries.is_empty(), "请填写词条");
                append(db, kind, selected, entries)?;
            }
            _ => bail!("未知词表操作"),
        }
        selected.to_string()
    };
    refresh(db, m, kind)?;
    Ok(json!({"table_id":key}))
}

pub fn import(root: &Path, p: &Value) -> Result<Value> {
    let path = Path::new(field(p, "path"));
    let mut table = file(path)?;
    ensure!(
        table.is_object() && table["entries"].is_array(),
        "请选择单张词表的 JSON 文件"
    );
    let kind = field(p, "kind");
    ensure!(
        table["kind"].as_str().is_none_or(|s| s == kind),
        "词表类型不一致，请先选择对应分类"
    );
    if field(&table, "name").trim().is_empty() {
        table["name"] = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string()
            .into();
    }
    store::mutate(root, field(p, "project_id"), |db, m| {
        let key = create(db, kind, &table)?;
        append(db, kind, &key, rows(&table["entries"]))?;
        refresh(db, m, kind)?;
        Ok(json!({"table_id":key}))
    })
}
pub fn export(source: &ProjectSource, p: &Value) -> Result<Value> {
    let target = Path::new(field(p, "path"));
    let table = source.sheet(field(p, "kind"), field(p, "table_id"))?;
    ensure!(
        target
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json")),
        "请选择 .json 词表文件"
    );
    if p["replace_existing"] == true {
        store::atomic(target, &table)?;
    } else {
        store::save_new(target, &table)?;
    }
    Ok(json!({"path":target}))
}
/// Match the v2 portable template format: built-in tables are deltas, user
/// tables are complete. Rule IDs survive a template round-trip.
pub(super) fn template(dir: &Path, m: &Value) -> Result<Value> {
    let db = store::connect(dir, false)?;
    let mut dictionary = crate::repository::dictionaries(&db)?;
    for key in ["id", "name", "version", "bound_to_project"] {
        dictionary[key] = m["dictionary_set"][key].clone();
    }
    let mut q=db.prepare("SELECT entry_id,source,target_json,tags_json,enabled,notes,hits FROM dictionary_entries
        WHERE table_id=?1 AND (?2 OR enabled=0 OR notes!='' OR hits!=0) ORDER BY entry_order,entry_pk")?;
    for collection in dictionary["collections"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        for sheet in collection["tables"].as_array_mut().unwrap() {
            let mut entries = vec![];
            let mut rows = q.query(params![field(sheet, "id"), sheet["built_in"] != true])?;
            while let Some(r) = rows.next()? {
                let target: Value = serde_json::from_str(&r.get::<_, String>(2)?)?;
                let tags: Value = serde_json::from_str(&r.get::<_, String>(3)?)?;
                entries.push(json!({"id":r.get::<_,Option<String>>(0)?,"source":r.get::<_,String>(1)?,"target":target,
                    "tags":tags,"enabled":r.get::<_,bool>(4)?,"notes":r.get::<_,String>(5)?,"hits":r.get::<_,i64>(6)?}));
            }
            sheet.as_object_mut().unwrap().remove("entry_count");
            sheet["entries"] = Value::Array(entries);
        }
    }
    Ok(dictionary)
}
pub(super) fn apply_template(root: &Path, m: &mut Value, dictionary: &Value) -> Result<()> {
    let mut db = store::connect(root, true)?;
    let tx = db.transaction()?;
    let collections = dictionary["collections"]
        .as_object()
        .context("模板缺少词典配置")?;
    let project_only = m["settings"]["dictionary_baseline"] == "project";
    if project_only {
        // V1 sheets are complete. Clear only the unpublished blank project's
        // seed, including entire categories that had no rules in the source.
        tx.execute_batch(
            "DELETE FROM dictionary_entries;
            DELETE FROM dictionary_tables;
            DELETE FROM dictionary_collections;",
        )?;
        m["dictionary_set"]["collections"] = json!({});
        for key in ["id", "name", "version", "bound_to_project"] {
            if !dictionary[key].is_null() {
                m["dictionary_set"][key] = dictionary[key].clone();
            }
        }
        let set = &m["dictionary_set"];
        tx.execute(
            "UPDATE dictionary_sets SET set_id=?1,name=?2,version=?3,bound_to_project=?4",
            params![
                field(set, "id"),
                field(set, "name"),
                field(set, "version"),
                set["bound_to_project"] != false
            ],
        )?;
    }
    for (order, (kind, collection)) in collections.iter().enumerate() {
        if project_only {
            ensure!(
                collection["tables"].is_array(),
                "模板词表分类 {kind} 缺少数据"
            );
            let name = field(collection, "name");
            let description = field(collection, "description");
            tx.execute("INSERT INTO dictionary_collections(kind,name,description,collection_order) VALUES(?1,?2,?3,?4)",
                params![kind,name,description,order as i64])?;
            m["dictionary_set"]["collections"][kind] =
                json!({"kind":kind,"name":name,"description":description});
        }
        ensure!(
            m["dictionary_set"]["collections"][kind].is_object(),
            "不支持的词表类型 {kind}"
        );
        for table in rows(&collection["tables"]) {
            let key = field(table, "id");
            ensure!(!key.is_empty(), "模板词表缺少标识");
            ensure!(
                !project_only || table["entries"].is_array(),
                "模板词表 {key} 缺少词条"
            );
            let enabled = table["enabled"] != false;
            let matched=tx.execute("UPDATE dictionary_tables SET enabled=?1 WHERE table_id=?2 AND kind=?3 AND built_in=?4",
                params![enabled,key,kind,table["built_in"]==true])?;
            if table["built_in"] == true {
                ensure!(matched == 1, "找不到内置词表 {key}，请检查模板版本");
                for e in rows(&table["entries"]) {
                    let n=tx.execute("UPDATE dictionary_entries SET enabled=coalesce(?1,enabled),notes=coalesce(?2,notes),
                    tags_json=coalesce(?3,tags_json), hits=coalesce(?4,hits)
                    WHERE table_id=?5 AND source=?6 AND target_json=?7",
                    params![e["enabled"].as_bool(),e["notes"].as_str(),e.get("tags").map(Value::to_string),e["hits"].as_i64(),
                        key,field(e,"source"),e["target"].to_string()])?;
                    ensure!(n > 0, "模板内置规则已失效，请确认词典版本");
                }
            } else {
                if matched == 0 {
                    create_table(&tx, kind, table, key)?;
                } else {
                    tx.execute(
                        "UPDATE dictionary_tables SET name=?1, description=?2 WHERE table_id=?3",
                        params![field(table, "name"), field(table, "description"), key],
                    )?;
                }
                write_entries(&tx, kind, key, rows(&table["entries"]), true)?;
            }
        }
        refresh(&tx, m, kind)?;
    }
    tx.commit()?;
    Ok(())
}
/// Review acceptance targets the first editable table, just like the editor.
/// Do not reactivate an intentionally disabled entry unless explicitly requested.
pub(super) fn review_entry(
    db: &Connection,
    m: &mut Value,
    kind: &str,
    entry: &Value,
) -> Result<String> {
    let (source, target) = validate(kind, entry)?;
    let table:String=db.query_row("SELECT table_id FROM dictionary_tables WHERE kind=?1 AND editable AND NOT built_in ORDER BY table_order LIMIT 1",[kind],|r|r.get(0)).context("此类型没有可编辑词表")?;
    let mut query=db.prepare("SELECT entry_id, source, target_json FROM dictionary_entries WHERE table_id=?1 ORDER BY entry_order")?;
    let mut items = query.query([&table])?;
    // Case folding a regex can invert its meaning (e.g. \d and \D).
    let normalize = |s: &str| {
        if kind == "regex_rules" {
            s.to_owned()
        } else {
            s.to_lowercase()
        }
    };
    let normalized = (normalize(source), normalize(target.unwrap_or("")));
    let mut existing = None;
    while let Some(row) = items.next()? {
        if normalize(&row.get::<_, String>(1)?) != normalized.0 {
            continue;
        }
        let previous: Option<String> = serde_json::from_str(&row.get::<_, String>(2)?)?;
        if normalize(previous.as_deref().unwrap_or_default()) == normalized.1 {
            existing = Some(row.get::<_, String>(0)?);
            break;
        }
    }
    drop(items);
    if let Some(key) = existing {
        db.execute(
            "UPDATE dictionary_entries SET source=?1,target_json=?2,enabled=COALESCE(?3,enabled),
          notes=COALESCE(?4,notes),tags_json=COALESCE(?5,tags_json)
          WHERE table_id=?6 AND entry_id=?7",
            params![
                source,
                serde_json::to_string(&target)?,
                entry["enabled"].as_bool(),
                entry["notes"].as_str(),
                entry["tags"]
                    .as_array()
                    .map(serde_json::to_string)
                    .transpose()?,
                table,
                key
            ],
        )?;
    } else {
        append(db, kind, &table, std::slice::from_ref(entry))?;
    }
    refresh(db, m, kind)?;
    Ok(match target {
        Some(t) => format!("{kind}:{source}->{t}"),
        None => format!("{kind}:{source}"),
    })
}
