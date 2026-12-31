//! Walk the archived input slots of a row, never the current draft or corpus.
//! Row offsets have meaning inside one (run, artifact) pair only.
use super::{
    Task,
    concordance::{self, Target},
    store, table_source,
};
use crate::{
    model::{field, rows},
    repository::{self, ProjectSource},
};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::Connection;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    io::{BufReader, Read, Write},
    path::Path,
};
use textflow_compute::{
    Document, RunControl,
    frame::{Frame, Origin},
    result_base, result_key,
};

mod forward;
pub(super) mod panels;
pub(super) mod profile;
mod related;
mod versions;
pub(super) const MAX_LINKS: usize = 400_000;
const MAX_PIN: usize = 96 << 20;
const MAX_ARCHIVE: usize = 256 << 20;
type Ids = BTreeSet<usize>;
type LinkMap = (Vec<String>, Vec<Vec<Origin>>);
#[derive(Serialize, Deserialize)]
pub(super) struct Pinned {
    query: Value,
    steps: Vec<Value>,
    pub(super) rows: Vec<Value>,
    notes: BTreeSet<String>,
}
fn archived<T: DeserializeOwned>(blob: &[u8]) -> Result<T> {
    let mut reader = BufReader::new(GzDecoder::new(blob).take((MAX_ARCHIVE + 1) as u64));
    let out = serde_json::from_reader(&mut reader).context("无法读取原运行中的来源数据")?;
    ensure!(reader.get_ref().limit() > 0, "单张来源表解压超过 256 MiB");
    Ok(out)
}
fn find_run<'a>(m: &'a Value, id: &str) -> Result<&'a Value> {
    rows(&m["run_history"])
        .iter()
        .find(|r| r["run_id"] == id && matches!(field(r, "status"), "completed" | "partial"))
        .context("找不到有可用结果的原运行记录")
}
fn header<'a>(run: &'a Value, key: &str) -> Option<&'a Value> {
    rows(&run["artifacts"])
        .iter()
        .find(|a| a["result_key"] == key && a["kind"] == "table")
}
pub(super) fn data(db: &Connection, run: &Value, key: &str) -> Result<Vec<Value>> {
    let (len, bytes) = table_blob(db, run, key)?;
    let values: Vec<Value> = archived(&bytes)?;
    ensure!(len == values.len(), "归档表「{key}」的行数不符");
    Ok(values)
}
fn links(db: &Connection, run: &Value, a: &Value) -> Result<LinkMap> {
    let bytes:Vec<u8>=db.query_row(
        "SELECT payload_gz FROM workflow_origins WHERE artifact_id=?1 AND run_id=?2 AND length(payload_gz)<=?3",
        rusqlite::params![field(a,"artifact_id"),field(run,"run_id"),MAX_ARCHIVE as i64],|r|r.get(0)
    ).context("该产物的来源索引不可用")?;
    let map: LinkMap = archived(&bytes)?;
    ensure!(a["row_count"] == map.1.len(), "来源索引与归档表行数不符");
    Ok(map)
}

struct Walk<'a> {
    workspace: &'a Path,
    source: &'a ProjectSource,
    db: &'a Connection,
    meta: &'a Value,
    pid: &'a str,
    control: &'a RunControl,
    seen: BTreeMap<(String, String), Ids>,
    pending: VecDeque<(String, String, Ids)>,
    size: usize,
    links: usize,
    proof: Pinned,
    cache: Option<concordance::CorpusCache>,
    originals: HashMap<String, HashMap<String, Document>>,
}
impl Walk<'_> {
    fn schedule(&mut self, run: &str, key: &str, mut ids: Ids) -> Result<()> {
        self.links += ids.len();
        ensure!(
            self.links <= MAX_LINKS,
            "回查超过 40 万条来源，请先缩小选集"
        );
        let seen = self.seen.entry((run.into(), key.into())).or_default();
        ids.retain(|i| seen.insert(*i));
        if !ids.is_empty() {
            self.pending.push_back((run.into(), key.into(), ids))
        }
        Ok(())
    }
    fn push(&mut self, row: Value) -> Result<()> {
        self.size += serde_json::to_vec(&row)?.len();
        ensure!(
            self.size <= MAX_PIN && self.proof.rows.len() < 100_000,
            "证据超过 96 MiB 或 10 万条，请缩小选集"
        );
        self.proof.rows.push(row);
        Ok(())
    }
    fn reference(&self, run: &Value, key: &str) -> Result<Frame> {
        let op = run["execution_plan"]["operations"]
            .as_object()
            .and_then(|all| {
                all.values()
                    .map(|v| &v["details"])
                    .find(|d| d["result_key"] == key && d["storage"] == "reference")
            })
            .with_context(|| format!("当次运行未保存「{key}」的来源，不能用当前结果补齐"))?;
        let f = table_source::read(
            self.db,
            self.workspace,
            self.pid,
            field(op, "id"),
            self.control,
        )?;
        ensure!(op["sha256"] == f.audit["sha256"], "来源摘要改变");

        Ok(f)
    }
    fn walk(&mut self) -> Result<()> {
        while let Some((rid, key, ids)) = self.pending.pop_front() {
            self.control.check()?;
            let run = find_run(self.meta, &rid)?;
            if let Some(a) = header(run, &key) {
                let n = field(a, "node_id");
                let op = &run["execution_plan"]["operations"][format!("@{n}")]["details"];
                let mut step = json!({"run_id":rid,"key":key,"node_id":n,"artifact_id":a["artifact_id"],
                    "total":a["row_count"],"exclusions":op["exclusions"]});
                let mut ids = ids;
                if result_base(&key) == "network_plot" && op["vertex_rows"].is_array() {
                    self.proof.notes.insert("仅沿网络的边回查贡献。需要核对组别、顶点大小或坐标时，请在网络图中查看两端的顶点属性。".into());
                }
                if result_base(&key) == "standardized_rows" && op["denominator_scope"] == "group" {
                    let name = field(op, "new_field");
                    step["scale_field"] = name.into();
                    if self.proof.query["mode"] == "scale_scope"
                        && self.proof.query["scope_id"] == a["artifact_id"]
                    {
                        let table = data(self.db, run, &key)?;
                        ids = textflow_compute::frame::scale_contributors(
                            &table,
                            op,
                            &ids,
                            self.control,
                        )?;
                        step["scope_expanded"] = true.into();
                        let by = rows(&op["group_by"])
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join("、");
                        let scope = if by.is_empty() {
                            "全表".into()
                        } else {
                            format!("按 {by} 分组")
                        };
                        self.proof.notes.insert(format!("已展开「{name}」的计算范围（{scope}）。只计入「{}」有有效数值的行。贡献次数指这些行对应的原文命中次数。",field(op,"value_field")));
                    } else {
                        self.proof.notes.insert(format!("「{name}」当前追溯原值。要核对标准化的基准值和除数，请选择查看该列的组内有效记录。"));
                    }
                }
                step["rows"] = json!(ids);
                self.proof.steps.push(step);
                if a["has_origins"] == true {
                    if result_base(&key) == "institution_group_summary" {
                        self.proof.notes.insert("回查的是分组内全部文档，包括缺少机构及未通过单元门槛的文档。每篇在该组内只计一次。".into());
                    }
                    let (keys, map) = links(self.db, run, a)?;
                    let mut inputs = vec![Ids::new(); keys.len()];
                    let mut count = 0;
                    for &i in &ids {
                        for &Origin(slot, j) in map.get(i).context("来源索引行号越界")? {
                            inputs
                                .get_mut(slot as usize)
                                .context("来源索引端口越界")?
                                .insert(j);
                            count += 1;
                            ensure!(count <= MAX_LINKS, "关联行过多，请缩小选集");
                        }
                    }
                    if count == 0 {
                        self.proof
                            .notes
                            .insert(format!("{key} 没有贡献行，空单元不能解释为观测到零值。"));
                    }
                    for (parent, set) in keys.iter().zip(inputs) {
                        self.schedule(&rid, parent, set)?;
                    }
                    continue;
                }
                if op["source"] == "history" && !field(op, "artifact_id").is_empty() {
                    let (prior, parent) = rows(&self.meta["run_history"])
                        .iter()
                        .find_map(|r| {
                            rows(&r["artifacts"])
                                .iter()
                                .find(|old| {
                                    old["artifact_id"] == op["artifact_id"]
                                        && old["kind"] == "table"
                                })
                                .map(|old| (field(r, "run_id"), field(old, "result_key")))
                        })
                        .context("历史表原件不可用")?;
                    ensure!(prior != rid, "历史表不可指向当前运行");
                    let ids = if let Some(mapped) = op["history_rows"].as_array() {
                        ids.into_iter()
                            .map(|i| {
                                mapped
                                    .get(i)
                                    .and_then(Value::as_u64)
                                    .map(|n| n as usize)
                                    .context("选集的原始行号不可用")
                            })
                            .collect::<Result<_>>()?
                    } else {
                        ids
                    };
                    self.schedule(prior, parent, ids)?;
                    continue;
                }
                let table = data(self.db, run, &key)?;
                self.leaf(run, &key, &ids, &table)?;
            } else {
                // A checked reference deliberately has no duplicate payload in
                // history. Use the original host grant and repeat its hash check.
                let f = self.reference(run, &key)?;
                self.proof.steps.push(json!({"run_id":rid,"key":key,"rows":ids,"total":f.rows.len(),"sha256":f.audit["sha256"]}));
                self.leaf(run, &key, &ids, &f.rows)?;
            }
        }
        Ok(())
    }
}
mod leaves;

pub(super) fn trace(
    workspace: &Path,
    source: &ProjectSource,
    p: &Value,
    save: bool,
    mut task: Task<'_>,
) -> Result<Value> {
    let rid = field(p, "run_id");
    let pid = field(p, "project_id");
    task.step(0.04, "核对运行与产物")?;
    let meta = repository::file(&store::child(source.root(), "project.json")?)?;
    let db = source.db()?;
    let run = find_run(&meta, rid)?;
    if p["mode"] == "downstream" {
        ensure!(!save, "请在具体结果表中选择要固定的记录");
        return forward::trace(source, &db, run, p, task);
    }
    let key = field(p, "result_key");
    let a = header(run, key).context("原运行未保存这张表，请从运行记录选择表格产物")?;
    ensure!(
        p["artifact_id"].is_null() || a["artifact_id"] == p["artifact_id"],
        "产物编号和来源范围不符"
    );
    let mode = p["mode"].as_str().unwrap_or("evidence");
    ensure!(
        matches!(
            mode,
            "evidence"
                | "selected"
                | "losses"
                | "upstream"
                | "scale_scope"
                | "vertex_rows"
                | "versions"
        ) || (!save && mode == "related"),
        "回查方式无效"
    );
    let (start, ids) = if mode == "losses" {
        leaves::losses(&db, run, key)?
    } else {
        let set = if p["indices"].is_array() {
            serde_json::from_value::<Ids>(p["indices"].clone())?
        } else {
            Ids::from([usize::try_from(
                p["index"].as_u64().context("请先选择一条记录")?,
            )?])
        };
        ensure!(
            !set.is_empty()
                && set.len() <= 10000
                && set
                    .last()
                    .is_some_and(|&i| (i as u64) < a["row_count"].as_u64().unwrap_or(0)),
            "选集超出原表或 1 万行上限"
        );
        (key.to_owned(), set)
    };
    if mode == "related" {
        task.step(0.15, "按共同输入行关联图表")?;
        return related::trace(&db, run, p, ids, task.control);
    }
    let mut query = json!({"run_id":rid,"result_key":key,"artifact_id":a["artifact_id"],"mode":mode,"indices":ids});
    if mode == "scale_scope" {
        ensure!(
            !field(p, "scope_id").is_empty(),
            "请先选择要核对的标准化结果"
        );
        query["scope_id"] = p["scope_id"].clone();
    }
    let mut walk = Walk {
        workspace,
        source,
        db: &db,
        meta: &meta,
        pid,
        control: task.control,
        seen: BTreeMap::new(),
        pending: VecDeque::new(),
        size: 0,
        links: 0,
        cache: None,
        originals: HashMap::new(),
        proof: Pinned {
            query,
            steps: vec![],
            rows: vec![],
            notes: BTreeSet::new(),
        },
    };
    task.step(0.15, "读取当次输入，定位贡献记录")?;
    let op = &run["execution_plan"]["operations"][format!("@{}", field(a, "node_id"))]["details"];
    let vertices = result_base(key) == "network_plot" && op["vertex_rows"].is_array();
    let raw_selection = matches!(mode, "selected" | "upstream" | "vertex_rows");
    let mut trusted = true;
    let mut review = None;
    if mode == "versions" {
        ensure!(
            ids.len() == 1 && p["artifact_id"] == a["artifact_id"],
            "请先选择一篇文档和当次产物"
        );
        review = Some(versions::inspect(
            &mut walk,
            run,
            a,
            *ids.first().unwrap(),
            &p["jump"],
            &mut task,
        )?);
    } else if raw_selection {
        let (base, subset) = if mode == "vertex_rows" {
            ensure!(vertices, "此图没有单独接入顶点属性表");
            let input = op["input_tables"][1]
                .as_str()
                .context("缺少顶点属性表的来源")?;
            let mut selected = Ids::new();
            for i in ids {
                let pair = serde_json::from_value::<[usize; 2]>(op["vertex_rows"][i].clone())
                    .context("顶点来源编号无效")?;
                selected.extend(pair);
            }
            walk.proof
                .notes
                .insert("只显示选中边的两端对应的原属性行。同一顶点只列一次。".into());
            (input.to_owned(), selected)
        } else if mode == "upstream" {
            ensure!(a["has_origins"] == true, "这张表没有保存直接上游行号");
            let (keys, map) = links(&db, run, a)?;
            ensure!(
                keys.len() == 1 || vertices && keys.len() == 2,
                "有多个输入，请到需要的上游表固定选集"
            );
            let mut subset = Ids::new();
            for i in ids {
                for &Origin(slot, j) in map.get(i).context("行号超出来源范围")? {
                    ensure!(slot == 0, "来源端口错误");
                    subset.insert(j);
                }
            }
            (keys[0].clone(), subset)
        } else {
            (start, ids)
        };
        trusted = forward::native_source(run, &base);
        let mut original = if header(run, &base).is_some() {
            data(&db, run, &base)?
        } else {
            walk.reference(run, &base)?.rows
        };
        walk.proof
            .steps
            .push(json!({"run_id":rid,"key":base,"rows":subset,"total":original.len()}));
        for i in subset {
            walk.push(original.get_mut(i).context("选集记录不在原表中")?.take())?;
        }
    } else {
        walk.schedule(rid, &start, ids)?;
        walk.walk()?;
        ensure!(
            mode != "scale_scope" || walk.proof.steps.iter().any(|s| s["scope_expanded"] == true),
            "所选标准化结果不在本次记录的来源中"
        );
    }
    let proof = walk.proof;
    task.step(0.78, "核对选集与可固定的证据")?;
    let bytes = serde_json::to_vec(&proof)?;
    ensure!(bytes.len() <= MAX_PIN, "证据内容超过 96 MiB，请缩小选集");
    let sha = table_source::sha(&bytes);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
    for part in bytes.chunks(128 << 10) {
        task.control.check()?;
        gzip.write_all(part)?;
    }
    let snapshot = gzip.finish()?;
    let n = proof.rows.len();
    let names: BTreeSet<_> = proof
        .rows
        .iter()
        .filter(|_| trusted)
        .filter_map(|r| {
            r.get("doc_id").and_then(Value::as_str).map(|id| {
                (
                    if raw_selection {
                        rid
                    } else {
                        field(r, "run_id")
                    },
                    id,
                )
            })
        })
        .collect();
    let occurrences = proof
        .rows
        .iter()
        .filter(|_| !raw_selection)
        .filter_map(|r| r["contribution"].as_u64())
        .try_fold(0u64, u64::checked_add)
        .context("贡献总数超过可表示范围")?;
    if !save {
        if let Some(review) = review {
            ensure!(
                p["sha256"].is_null() || p["sha256"] == sha,
                "对照内容有变化，请重新选择文档核实"
            );
            return Ok(
                json!({"project_id":pid,"query":proof.query,"review":review,"row_count":n,
                "sha256":sha,"snapshot_bytes":snapshot.len()}),
            );
        }
        let offset = p["offset"]
            .as_u64()
            .unwrap_or(0)
            .min(n.saturating_sub(1) as u64) as usize;
        let limit = p["limit"].as_u64().unwrap_or(5).clamp(1, 50) as usize;
        let mut steps = proof.steps;
        for step in &mut steps {
            let indices = rows(&step["rows"]);
            let first: Vec<_> = indices
                .iter()
                .take(6)
                .filter_map(|v| v.as_u64().map(|n| n + 1))
                .collect();
            *step = json!({"run_id":step["run_id"],"key":step["key"],"artifact_id":step["artifact_id"],
                "total":step["total"],"selected":indices.len(),"examples":first,"exclusions":step["exclusions"],
                "scale_field":step["scale_field"],"scope_expanded":step["scope_expanded"]});
        }
        return Ok(
            json!({"project_id":pid,"query":proof.query,"steps":steps,"notes":proof.notes,
            "has_origins":a["has_origins"],"single_input":rows(&op["input_tables"]).len()==1,"has_vertices":vertices,"rows":&proof.rows[offset..n.min(offset+limit)],"row_count":n,
            "offset":offset,"documents":names.len(),"occurrences":occurrences,"sha256":sha,"snapshot_bytes":snapshot.len()}),
        );
    }
    ensure!(n > 0, "没有可固定的记录");
    ensure!(
        p["sha256"] == sha,
        "内容或选择范围已变化，请重新查看后再固定"
    );
    let frame = Frame::from_rows(proof.rows)?;
    let id = store::id("table-src");
    let title = if mode == "versions" {
        "处理前后"
    } else if mode == "vertex_rows" {
        "顶点属性"
    } else if raw_selection {
        "选集"
    } else if mode == "scale_scope" {
        "组内有效记录的证据"
    } else {
        "证据"
    };
    let mut info = json!({"id":id,"filename":format!("{title} · {key} · {} 行",n),"format":"evidence","storage":"snapshot",
        "columns":frame.columns,"row_count":n,"sha256":sha,"source_bytes":bytes.len(),"snapshot_bytes":snapshot.len(),
        "created_at":store::now()?,"origin_run":rid,"origin_key":key,"origin_artifact":a["artifact_id"],"mode":mode});
    if raw_selection
        && let Some(base) = proof.steps.first().and_then(|s| s["key"].as_str())
        && let Some(original) = header(run, base)
    {
        let mut measures = textflow_files::metrics::archived(original);
        measures.retain(|k, _| frame.columns.contains(k));
        if !measures.is_empty() {
            info["metric_codes"] = json!(measures);
        }
    }
    task.commit("核对证据版本", "将原运行的记录固定到项目")?;
    store::mutate(source.root(), pid, |db, m| {
        if let Some(existing) = rows(&m["table_sources"])
            .iter()
            .find(|entry| entry["format"] == "evidence" && entry["sha256"] == sha)
        {
            return Ok(json!({"project_id":pid,"source":existing,"existing":true}));
        }
        table_source::record(db, m, &info, Some(&snapshot))?;
        Ok(json!({"project_id":pid,"source":info}))
    })
}

fn table_blob(db: &Connection, run: &Value, key: &str) -> Result<(usize, Vec<u8>)> {
    let a = header(run, key).with_context(|| format!("原运行缺少表「{key}」"))?;
    let (len,bytes):(i64,Vec<u8>)=db.query_row(
        "SELECT row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1 AND run_id=?2 AND kind='table' AND length(payload_json_gz)<=?3",
        rusqlite::params![field(a,"artifact_id"),field(run,"run_id"),MAX_ARCHIVE as i64],|r|Ok((r.get(0)?,r.get(1)?))
    ).with_context(||format!("无法读取原运行中「{key}」的快照"))?;
    ensure!(
        a["row_count"] == len && len >= 0,
        "归档表「{key}」的行数与原运行不符"
    );
    Ok((usize::try_from(len)?, bytes))
}
