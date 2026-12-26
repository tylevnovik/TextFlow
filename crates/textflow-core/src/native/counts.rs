//! Compare immutable, full result tables from one run. UI filtering and CSV
//! export use the same selection implementation and the same in-memory view.
use super::store;
use crate::{
    model::{field, rows},
    repository::{self, ProjectSource},
    result_base,
    table::{Changes, Counts, Packed, Selection},
};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    sync::{Arc, Weak},
};

pub(crate) struct SavedCounts {
    handle: String,
    project: String,
    run: String,
    keys: [String; 2],
    labels: [String; 2],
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
            let mut plain = vec![];
            GzDecoder::new(&bytes[..]).read_to_end(&mut plain)?;
            counts
                .read(i, &plain, usize::try_from(n)?)
                .with_context(|| format!("无法对照 {key}"))?;
        }
        tx.commit()?;
        let (packed, summary) = counts.finish();
        let table = Arc::new(packed);
        let handle = store::id("comparison");
        let meta =
            json!({"handle":handle,"run_id":run,"left":keys[0],"right":keys[1],"summary":summary});
        let labels = keys
            .map(|k| field(&record["execution_plan"]["analysis_outputs"][k], "label").to_owned());
        Ok((
            Self {
                handle,
                project: id.to_owned(),
                run: run.to_owned(),
                keys: keys.map(str::to_owned),
                labels,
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
        let columns = table.names().collect::<Vec<_>>();
        textflow_files::publish(&output, |stage| {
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
                .chain(columns.iter().copied()),
            )?;
            let shared = [
                &self.run,
                &self.keys[0],
                &self.keys[1],
                &self.labels[0],
                &self.labels[1],
            ]
            .map(|s| textflow_files::spreadsheet_text(s));
            for i in &items.visible {
                for v in &shared {
                    csv.write_field(v.as_bytes())?;
                }
                for key in &columns {
                    match table.cell(*i, key) {
                        Value::String(s) => {
                            csv.write_field(textflow_files::spreadsheet_text(s).as_bytes())?
                        }
                        Value::Number(n) => csv.write_field(n.to_string().as_bytes())?,
                        _ => csv.write_field("")?,
                    }
                }
                csv.write_record(None::<&[u8]>)?;
            }
            csv.flush()?;
            Ok(())
        })?;
        Ok(
            json!({"export_dir":output,"rows":items.visible.len(),"files":[{"path":output.join(name),"format":"csv"}]}),
        )
    }
}
