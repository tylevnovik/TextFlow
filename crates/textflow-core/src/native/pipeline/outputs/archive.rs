//! Rebuild files solely from immutable artifacts. The active result_tables
//! are only used for the original "copy current outputs + missing workbook" path.
use super::*;
use crate::table::{MIN_ROWS, Packed};
use flate2::read::GzDecoder;
use std::io::BufReader;
use textflow_compute::exchange;
use textflow_files::{ArchiveTable, Sheet};

enum Rows {
    Packed(Packed),
    Dynamic(Vec<Value>),
}
struct Stored {
    key: String,
    label: String,
    rows: Rows,
}
enum TableSource {
    Snapshot,
    CurrentWorkbook,
}
impl Stored {
    fn with_run_label(mut self, run: &Value, source: TableSource) -> Self {
        let base = textflow_compute::result_base(&self.key);
        let keyword = matches!(base, "keyword_result" | "semantic_keywords");
        // The missing-workbook path historically uses the raw keys for other branches.
        if !keyword && matches!(source, TableSource::CurrentWorkbook) {
            return self;
        }
        let metadata = &run["execution_plan"]["analysis_outputs"][self.key.as_str()];
        if let Some(number) = metadata["ordinal"].as_u64().filter(|n| *n > 1) {
            let title = exchange::table_label(base);
            let label = field(metadata, "label");
            self.label = if keyword && exchange::is_default_branch_label(base, label, number) {
                format!("{title} · {number}")
            } else {
                format!("{title} · {number} {label}")
            };
        }
        self
    }
}
impl ArchiveTable for Stored {
    fn sheet(&self) -> Result<Sheet<'_>> {
        match &self.rows {
            Rows::Dynamic(v) => Sheet::json(&self.key, &self.label, v),
            Rows::Packed(rows) => {
                let sheet = rows.sheet(&self.key, &self.label)?;
                // Ranking charts only need ten rows if the entire order
                // can be verified. Unsorted historical data gets a full scan.
                let metric = match textflow_compute::result_base(&self.key) {
                    "cooccurrence_table" => "cooccurrence_count",
                    "frequency_table" => "tf",
                    _ => return Ok(sheet),
                };
                if let Some((values, codes)) = rows.column(metric)
                    && let Some(numbers) =
                        values.iter().map(Value::as_u64).collect::<Option<Vec<_>>>()
                    && codes.is_sorted_by(|a, b| numbers[*a as usize] >= numbers[*b as usize])
                {
                    return Ok(sheet.with_chart_rows(0..rows.len().min(10)));
                }
                Ok(sheet)
            }
        }
    }
}
#[cfg(test)]
fn decode(key: &str, expected: i64, compressed: Vec<u8>) -> Result<Stored> {
    decode_checked(key, expected, compressed, &RunControl::default())
}
struct CheckedReader<'a, R>(R, &'a RunControl);
impl<R: std::io::Read> std::io::Read for CheckedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1.check().map_err(std::io::Error::other)?;
        self.0.read(buf)
    }
}
fn decode_checked(
    key: &str,
    expected: i64,
    compressed: Vec<u8>,
    control: &RunControl,
) -> Result<Stored> {
    let label = exchange::table_label(key);
    ensure!(expected >= 0, "结果表「{label}」行数无效");
    let reader = || CheckedReader(GzDecoder::new(compressed.as_slice()), control);
    let rows = if expected as usize >= MIN_ROWS
        && let Some(packed) = Packed::from_reader(reader(), expected as usize)
            .with_context(|| format!("无法解压「{label}」"))?
    {
        Rows::Packed(packed)
    } else {
        let source = BufReader::with_capacity(128 << 10, reader());
        Rows::Dynamic(
            serde_json::from_reader(source).with_context(|| format!("无法解压「{label}」"))?,
        )
    };
    if let Rows::Dynamic(data) = &rows {
        ensure!(
            data.len() as i64 == expected,
            "结果表「{label}」行数与索引不符"
        );
    }
    Ok(Stored {
        key: key.to_string(),
        label: label.to_string(),
        rows,
    })
}

pub(super) fn write(
    src: &ProjectSource,
    run: &Value,
    stage: &Path,
    formats: Formats,
    include_audit: bool,
    task: &mut Task<'_>,
) -> Result<Vec<PathBuf>> {
    let control = task.control;
    let mut db = src.db()?;
    let tx = db.transaction()?;
    let mut get=tx.prepare("SELECT payload_json_gz,row_count FROM artifacts WHERE artifact_id=?1 AND run_id=?2 AND kind='table'")?;
    let run_id = field(run, "run_id");
    let selected = rows(&run["artifacts"])
        .iter()
        .filter(|a| a["kind"] == "table" && a["row_count"] != 0)
        .filter(|a| {
            include_audit
                || !matches!(
                    textflow_compute::result_base(field(a, "result_key")),
                    "audit_table" | "metadata_audit_table" | "filtered_documents"
                )
        })
        .collect::<Vec<_>>();
    let n = selected.len();
    let tables = selected.into_iter().enumerate().map(|(i, a)| {
        let key = field(a, "result_key");
        task.step(
            0.04 + 0.80 * (i as f32 / n as f32),
            format!(
                "重建表格  {} / {n}  ·  {}",
                i + 1,
                exchange::table_label(key)
            ),
        )?;
        ensure!(
            !key.is_empty() && a["run_id"] == run_id,
            "历史产物缺少名称或所属运行不一致"
        );
        let (blob, count): (Vec<u8>, i64) = get
            .query_row([field(a, "artifact_id"), run_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .with_context(|| format!("在该次运行中找不到「{}」", exchange::table_label(key)))?;
        ensure!(
            a["row_count"] == count,
            "「{}」的记录数已变更",
            exchange::table_label(key)
        );
        Ok(decode_checked(key, count, blob, control)?.with_run_label(run, TableSource::Snapshot))
    });
    let title = format!("{} · 历史结果", field(run, "workflow_name"));
    let mut summary = vec![
        ("运行时间", field(run, "started_at").into()),
        ("处理文档", run["processed_document_count"].to_string()),
    ];
    let plan = &run["execution_plan"];
    if !field(plan, "engine").is_empty() {
        summary.push(("引擎", field(plan, "engine").into()))
    }
    let mut notes = vec![format!(
        "依据运行 {run_id} 的数据表重新排版，没有重新计算。"
    )];
    if !include_audit {
        notes.push("未包含规则命中、元数据修改和过滤后的逐篇词项。".into())
    }
    if !field(plan, "input_sha256").is_empty() {
        notes.push(format!(
            "输入与参数摘要 SHA-256 为 {}。",
            field(plan, "input_sha256")
        ))
    }
    if let Some(operations) = plan["operations"].as_object() {
        notes.extend(exchange::lexical_notes(
            operations
                .values()
                .map(|op| (field(op, "method"), &op["details"])),
        ));
        notes.extend(exchange::semantic_notes(
            operations
                .iter()
                .map(|(key, op)| (key.as_str(), &op["details"])),
        ));
    }
    let report = textflow_files::Report {
        title: &title,
        summary,
        notes,
        sheets: vec![],
    };
    let mut output = report.archive(stage, formats, 320)?;
    add_tables(&mut output, tables, control)?;
    task.step(0.86, "整理历史结果与输出文件")?;
    runtime::install(|| {
        output.finish_scheduled(&|| control.check(), &|| {
            Ok(control.memory_budget()?.usable_bytes)
        })
    })
}

fn add_tables(
    archive: &mut textflow_files::ArchiveWriter<'_>,
    tables: impl Iterator<Item = Result<Stored>>,
    control: &RunControl,
) -> Result<()> {
    let check = || control.check();
    for table in tables {
        let table = table?;
        control.check()?;
        let mut sheet = table.sheet()?;
        sheet.set_checkpoint(&check);
        runtime::install(|| archive.add(sheet))?;
        control.check()?;
    }
    Ok(())
}

pub(super) fn current_workbook(
    src: &ProjectSource,
    run: &Value,
    stage: &Path,
    task: &mut Task<'_>,
) -> Result<()> {
    let control = task.control;
    let db = src.db()?;
    let mut query=db.prepare("SELECT result_key,row_count,payload_json_gz FROM result_tables WHERE result_key NOT IN ('report_files','cluster_label_map') AND row_count>0 ORDER BY rowid")?;
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))?;
    let tables = rows.map(|row| {
        let (key, n, blob) = row?;
        task.step(
            0.62,
            format!("生成工作簿  ·  {}", exchange::table_label(&key)),
        )?;
        Ok(decode_checked(&key, n, blob, control)?
            .with_run_label(run, TableSource::CurrentWorkbook))
    });
    let report = textflow_files::Report {
        title: "工作簿",
        summary: vec![],
        notes: vec![],
        sheets: vec![],
    };
    let mut output = report.archive(
        stage,
        Formats {
            xlsx: true,
            ..Default::default()
        },
        320,
    )?;
    add_tables(&mut output, tables, control)?;
    task.step(0.86, "整理工作簿")?;
    output.finish_checked(&|| control.check())?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn compressed(values: &[Value]) -> Result<Vec<u8>> {
        let mut writer = GzEncoder::new(vec![], Compression::fast());
        serde_json::to_writer(&mut writer, values)?;
        writer.flush()?;
        Ok(writer.finish()?)
    }

    #[test]
    fn keyword_sheets_restore_branch_names_in_both_exports() -> Result<()> {
        let run = json!({"execution_plan":{"analysis_outputs":{
            "semantic_keywords":{"ordinal":1, "label":"主分支"},
            "semantic_keywords__2":{"ordinal":2, "label":"语义关键词"},
            "semantic_keywords__3":{"ordinal":3, "label":"多样化"},
            "semantic_keywords__4":{"ordinal":4, "label":"语义关键词 · 4"},
            "keyword_result__2":{"ordinal":2, "label":"材料术语"},
            "keyword_result__3":{"ordinal":3, "label":"  "},
            "keyword_result__5":{"ordinal":5, "label":"关键词提取 · 5"},
            "keyword_result__6":{"ordinal":6, "label":"材料术语 · 6"},
            "frequency_table__2":{"ordinal":2, "label":"高频词"}
        }}});
        let bytes = compressed(&[json!({"term":"材料"})])?;
        for (key, expected) in [
            ("semantic_keywords", "语义关键词"),
            ("semantic_keywords__2", "语义关键词 · 2"),
            ("semantic_keywords__3", "语义关键词 · 3 多样化"),
            ("semantic_keywords__4", "语义关键词 · 4"),
            ("keyword_result__2", "关键词 · 2 材料术语"),
            ("keyword_result__3", "关键词 · 3"),
            ("keyword_result__4", "keyword_result__4"),
            ("keyword_result__5", "关键词 · 5"),
            ("keyword_result__6", "关键词 · 6 材料术语 · 6"),
        ] {
            for source in [TableSource::Snapshot, TableSource::CurrentWorkbook] {
                let table = decode(key, 1, bytes.clone())?.with_run_label(&run, source);
                assert_eq!(table.sheet()?.label, expected);
            }
        }
        for (source, expected) in [
            (TableSource::Snapshot, "词频 · 2 高频词"),
            (TableSource::CurrentWorkbook, "frequency_table__2"),
        ] {
            let table =
                decode("frequency_table__2", 1, bytes.clone())?.with_run_label(&run, source);
            assert_eq!(table.sheet()?.label, expected);
        }
        Ok(())
    }

    #[test]
    fn packed_archive_matches_generic_export_and_does_not_hide_late_high_scores() -> Result<()> {
        let mut data = (0..MIN_ROWS + 2)
            .map(|i| json!({"term":format!("概念 {i}"),"tf":i%3}))
            .collect::<Vec<_>>();
        let last = data.last_mut().unwrap();
        *last = json!({"term":"尾部最高","tf":999_999});
        let n = data.len() as i64;
        let bytes = compressed(&data)?;
        assert!(decode("frequency_table", n - 1, bytes.clone()).is_err());
        let packed = decode("frequency_table", n, bytes)?;
        assert!(matches!(packed.rows, Rows::Packed(_)));
        let plain = Stored {
            key: packed.key.clone(),
            label: packed.label.clone(),
            rows: Rows::Dynamic(data),
        };
        assert_eq!(packed.sheet()?.digest()?, plain.sheet()?.digest()?);
        let tmp = tempfile::tempdir()?;
        let render = |dir: &str, source: Stored| -> Result<(String, String, Vec<u8>)> {
            let target = tmp.path().join(dir);
            fs::create_dir(&target)?;
            let report = textflow_files::Report {
                title: "历史",
                notes: vec![],
                summary: vec![],
                sheets: vec![],
            };
            runtime::install(|| {
                report.write_archive(
                    &target,
                    Formats {
                        html: true,
                        csv: true,
                        xlsx: true,
                        png: false,
                    },
                    96,
                    [Ok(source)],
                )
            })?;
            let csv = fs::read_to_string(target.join("frequency_table.csv"))?;
            let html = fs::read_to_string(target.join("report.html"))?;
            let mut book = zip::ZipArchive::new(fs::File::open(target.join("tables.xlsx"))?)?;
            let mut xml = vec![];
            std::io::Read::read_to_end(&mut book.by_name("xl/worksheets/sheet1.xml")?, &mut xml)?;
            Ok((csv, html, xml))
        };
        let fast = render("indexed", packed)?;
        let fallback = render("general", plain)?;
        assert!(fast.0.ends_with("尾部最高,999999\n") || fast.0.ends_with("尾部最高,999999\r\n"));
        assert!(fast.1.contains("尾部最高"));
        assert_eq!(fast.1, fallback.1);
        assert!(fast.0 == fallback.0 && fast.2 == fallback.2);
        Ok(())
    }
    #[test]
    fn irregular_history_still_preserves_late_columns_and_arrays() -> Result<()> {
        let mut v = vec![json!({"word":"原文"}); MIN_ROWS];
        v.last_mut().unwrap()["extra"] = json!(["A", 2]);
        let stored = decode("custom_table", MIN_ROWS as i64, compressed(&v)?)?;
        assert!(matches!(stored.rows, Rows::Dynamic(_)));
        assert_eq!(stored.sheet()?.fields, ["word", "extra"]);
        assert_eq!(*stored.sheet()?.row(MIN_ROWS - 1)?, v[MIN_ROWS - 1]);
        Ok(())
    }
}
