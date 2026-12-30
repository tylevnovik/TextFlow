//! Compare immutable, full result tables from one run. UI filtering and CSV
//! export use the same selection implementation and the same in-memory view.
use super::store;
use crate::{
    model::{field, rows, string},
    repository::{self, ProjectSource},
    result_base,
    table::{Changes, Counts, Packed, Selection},
};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufReader, Write},
    sync::{Arc, Weak},
};

pub(crate) struct SavedCounts {
    handle: String,
    project: String,
    run: String,
    keys: [String; 2],
    labels: [String; 2],
    inputs: [Value; 2],
    table: Weak<Packed>,
}

impl SavedCounts {
    pub(crate) fn load(source: &ProjectSource, p: &Value) -> Result<(Self, Value, Arc<Packed>)> {
        let id = field(p, "project_id");
        let run = field(p, "run_id");
        ensure!(
            !run.is_empty() && source.matches(id),
            "请重新选择要对照的运行"
        );
        let keys = [field(p, "left"), field(p, "right")];
        let base = result_base(keys[0]);
        ensure!(
            keys[0] != keys[1] && base == result_base(keys[1]),
            "请选择同一次运行中的两张同类表"
        );
        let mut counts = Counts::new(base)?;
        let project = repository::file(&store::child(source.root(), "project.json")?)?;
        let record = rows(&project["run_history"])
            .iter()
            .find(|r| r["run_id"] == run && r["status"] == "completed")
            .context("没有找到要对照的完整运行")?;
        let mut db = source.db()?;
        let tx = db.transaction()?;
        for (i, key) in keys.iter().copied().enumerate() {
            let artifact = rows(&record["artifacts"])
                .iter()
                .find(|a| a["result_key"] == key && a["kind"] == "table")
                .with_context(|| format!("这次运行没有保存 {key}"))?;
            let (n,bytes):(i64,Vec<u8>)=tx.query_row(
                "SELECT row_count,payload_json_gz FROM artifacts WHERE artifact_id=?1 AND run_id=?2 AND node_id=?3 AND kind='table'",
                [field(artifact,"artifact_id"),run,field(artifact,"node_id")],|r|Ok((r.get(0)?,r.get(1)?))
            ).context("对照表已移除或所属节点不符")?;
            let decoder = BufReader::new(GzDecoder::new(&bytes[..]));
            counts
                .read_reader(i, decoder, usize::try_from(n)?)
                .with_context(|| format!("无法对照 {key}"))?;
        }
        tx.commit()?;
        let (packed, summary) = counts.finish();
        let table = Arc::new(packed);
        let handle = store::id("comparison");
        let meta =
            json!({"handle":handle,"run_id":run,"left":keys[0],"right":keys[1],"summary":summary});
        let graph = super::archived_workflow::read(source.root(), record);
        let inputs = keys.map(|key| {
            let plan = &record["execution_plan"];
            let output = &plan["analysis_outputs"][key];
            let node = rows(&record["artifacts"])
                .iter()
                .find(|a| a["result_key"] == key && a["kind"] == "table")
                .map_or_else(|| field(output, "node_id"), |a| field(a, "node_id"));
            let archived = graph.as_ref().and_then(|g| g.node(node));
            let label = archived.map_or_else(|| field(output, "label"), |n| n.label.as_str());
            json!({"table":key,"node_id":node,"label":label,"algorithm":plan["algorithms"][node],
                "input":plan["count_inputs"][key],"config":archived.map(|n| &n.config)})
        });
        let labels = inputs.each_ref().map(|v| string(&v["label"]));
        Ok((
            Self {
                handle,
                project: id.to_owned(),
                run: run.to_owned(),
                keys: keys.map(str::to_owned),
                labels,
                inputs,
                table: Arc::downgrade(&table),
            },
            meta,
            table,
        ))
    }
    pub(crate) fn export(&self, source: &ProjectSource, p: &Value) -> Result<Value> {
        ensure!(
            source.matches(&self.project)
                && source.matches(field(p, "project_id"))
                && field(p, "handle") == self.handle,
            "请重新打开对照表"
        );
        let table = self.table.upgrade().context("对照表已关闭")?;
        let mut items = Selection::default();
        items.sort = serde_json::from_value(p["sort"].clone())?;
        let scope = p
            .get("scope")
            .cloned()
            .map(serde_json::from_value::<Changes>)
            .transpose()?
            .unwrap_or_default();
        table.select_changes(&mut items, field(p, "query"), None, scope);
        ensure!(!items.visible.is_empty(), "当前筛选没有可导出的行");
        let parent = store::directory(source.root(), "exports")?;
        let output = store::child(&parent, &store::id("对照"))?;
        let name = "计数对照.csv";
        let details = "计数对照说明.json";
        let columns = table.names().collect::<Vec<_>>();
        let (sort_key, order) = items.sort.as_ref().map_or(("", "原顺序"), |(key, desc)| {
            (key.as_str(), if *desc { "降序" } else { "升序" })
        });
        let [left, right] = &self.inputs;
        let basis = |side: &Value, key: &str| string(&side["input"][key]);
        let unit = |side: &Value| {
            [
                &side["input"]["cooccurrence_unit"],
                &side["input"]["count_unit"],
                &side["input"]["unit"],
                &side["config"]["cooccurrence_unit"],
            ]
            .into_iter()
            .find_map(Value::as_str)
            .unwrap_or_default()
            .to_owned()
        };
        let extras = [
            ("left_node_id", string(&left["node_id"])),
            ("right_node_id", string(&right["node_id"])),
            ("left_window", basis(left, "window")),
            ("right_window", basis(right, "window")),
            ("left_count_unit", unit(left)),
            ("right_count_unit", unit(right)),
            ("left_cross_sentence", basis(left, "cross_sentence")),
            ("right_cross_sentence", basis(right, "cross_sentence")),
            ("left_route", basis(left, "route")),
            ("right_route", basis(right, "route")),
            ("left_candidates", basis(left, "candidates")),
            ("right_candidates", basis(right, "candidates")),
            (
                "left_max_terms",
                string(&left["input"]["focus"]["max_terms"]),
            ),
            (
                "right_max_terms",
                string(&right["input"]["focus"]["max_terms"]),
            ),
            ("filter_scope", scope.label().to_owned()),
            ("filter_query", string(&p["query"])),
            ("sort_by", sort_key.to_owned()),
            ("sort_order", order.to_owned()),
        ];
        textflow_files::publish(&output, |stage| {
            serde_json::to_writer_pretty(
                fs::File::create_new(stage.join(details))?,
                &json!({"run_id":self.run,"project_id":self.project,"left":left,"right":right,
                    "scope":scope,"query":field(p,"query"),"sort_by":sort_key,"sort_order":order,
                    "rows":items.visible.len(),"note":"仅双方都有记录时，差值按右表减左表计算。缺失项留空，历史未记录的参数为 null。"}),
            )?;
            let mut file = fs::File::create_new(stage.join(name))?;
            file.write_all(&[0xef, 0xbb, 0xbf])?;
            let mut csv = csv::Writer::from_writer(file);
            csv.write_record(
                [
                    "run_id",
                    "left_table",
                    "right_table",
                    "left_node",
                    "right_node",
                ]
                .into_iter()
                .chain(columns.iter().copied())
                .chain(extras.iter().map(|(key, _)| *key)),
            )?;
            let shared = [
                &self.run,
                &self.keys[0],
                &self.keys[1],
                &self.labels[0],
                &self.labels[1],
            ]
            .map(|s| textflow_files::spreadsheet_text(s));
            let basis = extras
                .each_ref()
                .map(|(_, s)| textflow_files::spreadsheet_text(s));
            let cols: Vec<(&[Value], &[u32])> = columns
                .iter()
                .map(|key| table.column(key).expect("column from table.names()"))
                .collect();
            for i in &items.visible {
                for v in &shared {
                    csv.write_field(v.as_bytes())?;
                }
                for &(vals, codes) in &cols {
                    match &vals[codes[*i] as usize] {
                        Value::String(s) => {
                            csv.write_field(textflow_files::spreadsheet_text(s).as_bytes())?
                        }
                        Value::Number(n) => csv.write_field(n.to_string().as_bytes())?,
                        _ => csv.write_field("")?,
                    }
                }
                csv.write_record(basis.iter().map(|v| v.as_bytes()))?;
            }
            csv.flush()?;
            Ok(())
        })?;
        Ok(
            json!({"export_dir":output,"rows":items.visible.len(),"files":[{"path":output.join(name),"format":"csv"},
                {"path":output.join(details),"format":"json"}]}),
        )
    }
}
