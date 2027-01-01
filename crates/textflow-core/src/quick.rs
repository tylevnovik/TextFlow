//! Read one consistent SQLite snapshot on the worker. Retain typed output here
//! until the project changes, sending only small previews to the UI.
use crate::{
    materialize::{backing, document_heap, rule_heap},
    model::{Progress, field, rows},
    repository::ProjectSource,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, Transaction};
use serde_json::{Value, json};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
use textflow_compute::{
    AnalysisEvent, Document, KeywordMethod, Options, Query, RESULT_KEYS, Report, Rule, Stage,
    exchange,
};

impl crate::model::Workspace {
    pub(crate) fn rule_count(
        &self,
        selection: &std::collections::HashSet<String>,
        regex: bool,
    ) -> u64 {
        let Some(project) = self.current_project.as_ref() else {
            return 0;
        };
        project
            .dictionary_set
            .collections
            .iter()
            .filter(|(kind, _)| regex || kind.as_str() != "regex_rules")
            .flat_map(|(kind, c)| {
                c.tables.iter().filter(move |t| {
                    t.enabled
                        && (selection.is_empty()
                            || selection.contains(&kind.to_lowercase())
                            || selection.contains(&t.id.to_lowercase()))
                })
            })
            .fold(0u64, |a, t| a.saturating_add(t.entry_count as u64))
    }
    pub fn quick_forecast(
        &self,
        mut input: crate::resources::InputSize,
        dictionary: bool,
        options: &Value,
    ) -> Result<crate::resources::Forecast> {
        let options: Options = serde_json::from_value(options.clone())?;
        if dictionary {
            input.rules = self.rule_count(&Default::default(), options.uses_regex_rules());
        }
        Ok(crate::resources::Forecast::new(
            input,
            &options,
            crate::thread_limit(),
        ))
    }
}

fn documents(
    tx: &Transaction<'_>,
    selection: &Value,
    options: &Options,
    control: Option<&textflow_compute::RunControl>,
) -> Result<Vec<Document>> {
    let ids = rows(selection);
    ensure!(
        !ids.is_empty() && ids.iter().all(Value::is_string),
        "请先选择要统计的文档"
    );
    // json_each avoids SQLite's parameter limit and preserves the user's current sort.
    let with_keywords = (options.keywords || options.institution_keywords)
        && matches!(
            options.keyword_method,
            KeywordMethod::Yake | KeywordMethod::Auto
        );
    let with_fields = (options.keywords || options.institution_keywords)
        && options.keyword_method != KeywordMethod::Tfidf;
    let mut stmt = tx.prepare(
        "SELECT d.doc_id,d.title,d.year,d.source,d.raw_text,d.institution,CASE WHEN ?2 THEN d.keyword_field END,
            CASE WHEN ?3 THEN json_object(
                '_title_origin',json_extract(d.extra_metadata_json,'$._title_origin'),
                '_source_file_name',json_extract(d.extra_metadata_json,'$._source_file_name'),
                '_title_field',json_extract(d.extra_metadata_json,'$._title_field'),
                '_keyword_field',json_extract(d.extra_metadata_json,'$._keyword_field'),
                '_body_fields',json_extract(d.extra_metadata_json,'$._body_fields'),
                '_body_delimiter',json_extract(d.extra_metadata_json,'$._body_delimiter'),
                '_body_breaks',json_extract(d.extra_metadata_json,'$._body_breaks')
            ) END
        FROM json_each(?1) selection JOIN corpus_documents d ON d.doc_id=selection.value
        ORDER BY selection.key",
    )?;
    let budget = control
        .map(|c| c.memory_budget())
        .transpose()?
        .unwrap_or_default();
    let mut input_bytes = 0u64;
    let mut docs = Vec::new();
    for row in stmt.query_map(
        rusqlite::params![selection.to_string(), with_keywords, with_fields],
        |r| {
            Ok((
                Document {
                    doc_id: r.get(0)?,
                    title: r.get(1)?,
                    year: r.get(2)?,
                    source: r.get(3)?,
                    raw_text: r.get::<_, Option<String>>(4)?.map(Into::into),
                    institution: r.get(5)?,
                    metadata: r
                        .get::<_, Option<String>>(6)?
                        .map_or(Value::Null, |value| json!({"keyword_field":value})),
                    ..Default::default()
                },
                r.get::<_, Option<String>>(7)?,
            ))
        },
    )? {
        let (mut doc, extra) = row?;
        if let Some(extra) = extra {
            doc.metadata["extra_metadata"] = serde_json::from_str(&extra)?;
        }
        if let Some(c) = control
            && docs.len().is_multiple_of(256)
        {
            c.check()?;
        }
        input_bytes = input_bytes.saturating_add(document_heap(&doc));
        let bytes =
            input_bytes.saturating_add(backing::<Document>(docs.len(), docs.capacity(), false));
        crate::resources::check_read(budget, bytes, "载入所选语料")?;
        docs.push(doc);
    }
    ensure!(docs.len() == ids.len(), "语料已更改，请刷新后再统计");
    Ok(docs)
}

fn rules(
    tx: &Connection,
    regex: bool,
    control: &textflow_compute::RunControl,
) -> Result<Vec<Rule>> {
    selected_rules(tx, regex, &std::collections::HashSet::new(), control)
}

/// Drive lookups from the small table catalog, then stream enabled rows
/// through the (table_id, entry_order) index. The global join used to scan
/// disabled tables and build a second, sorted copy of all dictionary entries.
pub(crate) fn selected_rules(
    tx: &Connection,
    regex: bool,
    selection: &std::collections::HashSet<String>,
    control: &textflow_compute::RunControl,
) -> Result<Vec<Rule>> {
    indexed_rules(
        tx,
        regex,
        |group, table| {
            selection.is_empty()
                || selection.contains(&group.to_lowercase())
                || selection.contains(&table.to_lowercase())
        },
        control,
        |_, _, _| Ok(()),
    )
}

/// Report each completed table after any tie-break retry so recorded
/// ranges always refer to the final ordered snapshot.
pub(crate) fn indexed_rules(
    tx: &Connection,
    regex: bool,
    include: impl Fn(&str, &str) -> bool,
    control: &textflow_compute::RunControl,
    mut record: impl FnMut(&str, &str, std::ops::Range<usize>) -> Result<()>,
) -> Result<Vec<Rule>> {
    let budget = control.memory_budget()?;
    let mut payload = 0u64;
    let mut meta=tx.prepare("SELECT t.kind,t.table_id FROM dictionary_collections c JOIN dictionary_tables t USING(kind)
        WHERE t.enabled=1 AND (?1 OR t.kind!='regex_rules')
        ORDER BY c.collection_order,t.table_order,t.table_id")?;
    let mut tables = meta.query([regex])?;
    // The v2 index is (table_id, entry_order). Including the tie breaker
    // forces SQLite to construct a transient B-tree even on ordered tables.
    // Retry just that table if a legacy import contains equal positions.
    const COLUMNS: &str = "SELECT entry_id,source,target_json,entry_order FROM dictionary_entries WHERE table_id=?1 AND kind=?2 AND enabled=1 ORDER BY entry_order";
    let mut query = tx.prepare(COLUMNS)?;
    let mut sorted = tx.prepare(&format!("{COLUMNS},entry_pk"))?;
    let mut values = Vec::new();
    'table: while let Some(row) = tables.next()? {
        let group = row.get_ref(0)?.as_str()?;
        let table = row.get_ref(1)?.as_str()?;
        if !include(group, table) {
            continue;
        }
        let kind = serde_json::from_value(Value::String(group.into()))?;
        let base = values.len();
        let base_bytes = payload;
        let mut previous = None;
        for (stmt, retry) in [(&mut query, false), (&mut sorted, true)] {
            let mut items = stmt.query([table, group])?;
            loop {
                let Some(item) = items.next()? else {
                    if values.len() > base {
                        record(group, table, base..values.len())?;
                    }
                    continue 'table;
                };
                if !retry {
                    let order = item.get::<_, i64>(3)?;
                    if previous == Some(order) {
                        values.truncate(base);
                        payload = base_bytes;
                        break;
                    }
                    previous = Some(order);
                }
                if values.len().is_multiple_of(256) {
                    control.check()?;
                }
                let target = item.get_ref(2)?.as_str()?;
                let rule = Rule {
                    kind,
                    id: item.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    source: item.get(1)?,
                    target: if target == "null" {
                        None
                    } else {
                        serde_json::from_str(target).context("词条目标不是文本")?
                    },
                    enabled: true,
                };
                payload = payload.saturating_add(rule_heap(&rule));
                let bytes =
                    payload.saturating_add(backing::<Rule>(values.len(), values.capacity(), true));
                crate::resources::check_read(budget, bytes, "载入启用词表")?;
                values.push(rule);
            }
        }
    }
    Ok(values)
}

pub(crate) struct QuickResult {
    project_id: String,
    report: Report,
    originals: [u8; 32],
}

// The quick report does not retain a second copy of the raw corpus. Make a
// later lookup fail closed if any of the selected originals have changed.
fn source_stamp(docs: &[Document]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for d in docs {
        let provenance = d.metadata.get("extra_metadata").map(Value::to_string);
        for s in [
            Some(d.doc_id.as_str()),
            d.title.as_deref(),
            d.source.as_deref(),
            d.raw_text.as_deref(),
            d.metadata["keyword_field"].as_str(),
            provenance.as_deref(),
        ] {
            let len = s.map_or(u64::MAX, |s| s.len() as u64);
            hash.update(len.to_le_bytes());
            if let Some(s) = s {
                hash.update(s.as_bytes());
            }
        }
        hash.update([d.year.is_some() as u8]);
        hash.update(d.year.unwrap_or_default().to_le_bytes());
    }
    hash.finalize().into()
}

impl QuickResult {
    pub fn run(
        src: &ProjectSource,
        input: &Value,
        control: &textflow_compute::RunControl,
        mut emit: impl FnMut(Progress),
    ) -> Result<Self> {
        let id = field(input, "project_id");
        ensure!(src.matches(id), "当前项目已经切换，请重新选择语料");
        let options: textflow_compute::Options = serde_json::from_value(input["options"].clone())?;
        let progress = |progress: f32, message: &str| Progress {
            progress,
            message: message.to_owned(),
            detail: None,
        };
        control.start();
        let control = &control.clone().guard_memory();
        emit(progress(0.01, "读取所选文档和启用的词表"));
        control.check()?;
        let (documents, rules) = {
            let mut db = src.db()?;
            let tx = db.transaction()?;
            let docs = documents(&tx, &input["doc_ids"], &options, Some(control))?;
            let rules = if input["include_dictionary"] == true {
                rules(&tx, options.uses_regex_rules(), control)?
            } else {
                Vec::new()
            };
            (docs, rules)
        };
        let originals = source_stamp(&documents);
        let query = Query {
            stage: Stage::Raw,
            documents,
            rules: rules.into(),
            options,
        };
        let report = textflow_compute::analyze_monitored(query, control, |event| match event {
            AnalysisEvent::Admission(gate) => emit(Progress::admission(0.10, gate)),
            AnalysisEvent::Progress(step, message) => emit(progress(0.12 + step * 0.88, message)),
        })?;
        control.publish()?;
        Ok(Self {
            project_id: id.to_owned(),
            report,
            originals,
        })
    }

    pub(crate) fn concordance(
        &self,
        src: &ProjectSource,
        p: &Value,
        target: crate::concordance::Target,
    ) -> Result<crate::concordance::Concordance> {
        self.check(p)?;
        ensure!(src.matches(&self.project_id), "当前项目已切换，请重新统计");
        let table = &self.report.tables.filtered_documents;
        let selection = json!(table.iter().map(|d| &d.doc_id).collect::<Vec<_>>());
        let mut db = src.db()?;
        let original = documents(&db.transaction()?, &selection, &self.report.options, None)?;
        ensure!(
            source_stamp(&original) == self.originals,
            "所选原文或顺序已变化，请重新快速统计"
        );
        crate::concordance::collect(
            target,
            None,
            original,
            &crate::concordance::Basis::quick(&self.report, p),
            crate::concordance::prefixes::quick(&self.report, field(p, "result_key"))?,
        )
    }

    fn table_keys(&self) -> impl Iterator<Item = &str> {
        let tables = &self.report.tables;
        RESULT_KEYS
            .into_iter()
            .chain(tables.extra.keys().copied())
            .chain(tables.instances.keys().map(String::as_str))
    }
    pub fn preview(&self) -> Result<Value> {
        let mut meta = exchange::summarize(&self.report);
        if !self.report.stage_previews.is_empty() {
            meta["stage_previews"] = json!(self.report.stage_previews);
        }
        for (op, run) in &self.report.operations {
            meta["operations"][op] = json!({"method":run.method, "details":run.details});
        }
        if let Some(run) = self.report.operations.get("keyword_extraction")
            && !run.samples.is_empty()
        {
            meta["keyword_sources"] = json!(run.samples);
        }
        meta["project_keyword_count"] = self.project_keyword_count().into();
        for (op, label) in [
            ("keyword_extraction", "keyword_label"),
            ("similarity_analysis", "similarity_label"),
        ] {
            if let Some(run) = self.report.operations.get(op) {
                meta[label] = json!(run.method);
            }
        }
        meta["result_counts"] = json!({});
        meta["results"] = json!({});
        for key in self.table_keys() {
            let (count, rows) = self.report.tables.view(key, 50)?;
            meta["result_counts"][key] = count.into();
            meta["results"][key] = Value::Array(rows);
        }
        Ok(meta)
    }
    fn project_keyword_count(&self) -> u64 {
        self.report
            .tables
            .keyword_result
            .iter()
            .filter(|r| r.scope == "project")
            .count() as u64
    }
    fn check(&self, p: &Value) -> Result<()> {
        ensure!(
            self.project_id == field(p, "project_id")
                && self.report.input_sha256 == field(p, "input_sha256"),
            "统计数据已过期，请重新统计"
        );
        Ok(())
    }
    pub fn packed(&self, p: &Value) -> Result<Option<crate::table::Packed>> {
        self.check(p)?;
        let key = field(p, "key");
        if !self.table_keys().any(|k| k == key) {
            return Ok(None);
        }
        let sheets = exchange::sheets(&self.report.tables)?;
        let Some(sheet) = sheets
            .iter()
            .find(|s| s.key == key && s.count >= crate::table::MIN_ROWS)
        else {
            return Ok(None);
        };
        let mut buf = Vec::new();
        sheet.write_json(&mut buf)?;
        Ok(crate::table::Packed::decode(&buf, sheet.count))
    }
    pub fn load(&self, p: &Value) -> Result<Value> {
        self.check(p)?;
        let key = field(p, "key");
        let (_, rows) = self.report.tables.view(key, usize::MAX)?;
        let mut value = json!({"key":key});
        value["rows"] = Value::Array(rows);
        Ok(value)
    }
    pub fn export(
        &self,
        src: &ProjectSource,
        p: &Value,
        control: &textflow_compute::RunControl,
        emit: &mut dyn FnMut(Progress),
    ) -> Result<Value> {
        self.check(p)?;
        ensure!(src.matches(&self.project_id), "当前项目已经切换");
        if let Some(view) = p.get("current_chart") {
            return crate::native::current_chart::quick(src, &self.report, view, control, emit);
        }
        // Pre-selection callers requested the full lossless package. A new
        // request must supply both fields, so a typo cannot broaden its scope.
        let legacy = p.get("formats").is_none()
            && p.get("scope").is_none()
            && p.get("current_table").is_none();
        let (scope_name, formats) = if legacy {
            ("full", vec!["csv", "xlsx", "html", "png", "json"])
        } else {
            (field(p, "scope"), crate::export::parse_formats(p, true)?)
        };
        let scope = crate::export::quick_scope(scope_name, field(p, "current_table"))?;
        if let crate::export::QuickScope::Current(key) = scope {
            crate::export::check_current_chart(&formats, key)?;
        }
        let control = &control.clone().guard_memory();
        control.start();
        emit(Progress {
            progress: 0.05,
            message: "按所选范围导出快速统计".into(),
            detail: None,
        });
        control.check()?;
        let mut counts = json!({});
        for key in self.table_keys() {
            counts[key] = self.report.tables.view(key, 0)?.0.into();
        }
        let tables = crate::export::quick_tables(&counts, self.project_keyword_count(), scope);
        ensure!(
            legacy || !tables.is_empty(),
            "所选范围没有记录，请选择其他表或范围"
        );
        let subset =
            crate::export::RowSelection::read(p, &formats, &tables.iter().collect::<Vec<_>>())?;
        let root = src.root();
        let parent = root.join("exports");
        if !parent.exists() {
            fs::create_dir(&parent)?;
        }
        ensure!(
            parent.canonicalize()?.parent() == Some(&root.canonicalize()?),
            "项目导出目录不在项目内"
        );
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let out = parent.join(format!(
            "快速统计-{stamp}-{}",
            &self.report.input_sha256[..8]
        ));
        let manifest = root.join("project.json");
        let title = if formats.contains(&"html") && manifest.is_file() {
            let project = crate::repository::file(&manifest)?;
            ensure!(src.matches(field(&project, "id")), "当前项目已经切换");
            format!("{} · 快速统计", field(&project, "name"))
        } else {
            "快速统计".to_owned()
        };
        let files = exchange::export_rows(
            &self.report,
            &out,
            exchange::ExportSelection {
                title: &title,
                scope,
                formats: crate::export::formats(&formats),
                json: formats.contains(&"json"),
            },
            subset.as_ref().map(|s|s.rows.as_slice()),
            control,
        )?
        .into_iter()
        .map(|file| json!({"path":file.path,"format":file.path.extension().and_then(|e|e.to_str()),"chart_table":file.chart_table}))
        .collect::<Vec<_>>();
        let mut tables = crate::export::delivered(&tables, &files)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        if let (Some(s), [t]) = (&subset, tables.as_mut_slice()) {
            t.rows = s.rows.len() as u64;
        }
        let missing = formats
            .into_iter()
            .filter(|fmt| !files.iter().any(|f| f["format"] == *fmt))
            .collect::<Vec<_>>();
        Ok(
            json!({"export_dir":out,"files":files,"missing_formats":missing,"tables":tables,"quick_scope":scope_name,"row_selection":subset.as_ref().map(|s|s.receipt())}),
        )
    }
}

#[cfg(test)]
mod export_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn selection_order_enabled_entries_and_expired_exports() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().join("projects/test.tfproj");
        fs::create_dir_all(&root).unwrap();
        let db = Connection::open(root.join("project.db")).unwrap();
        db.execute_batch("CREATE TABLE corpus_documents(doc_id TEXT PRIMARY KEY,title TEXT,year INTEGER,source TEXT,raw_text TEXT,institution TEXT);
            INSERT INTO corpus_documents VALUES ('A','A',2020,NULL,'the red river','甲'), ('B','B',NULL,NULL,'the red road','乙'), ('C','C',2021,NULL,'the lake',NULL);
            ALTER TABLE corpus_documents ADD COLUMN keyword_field TEXT;
            ALTER TABLE corpus_documents ADD COLUMN extra_metadata_json TEXT DEFAULT '{}';
            UPDATE corpus_documents SET keyword_field='hydrology' WHERE doc_id='A';
            CREATE TABLE dictionary_collections(kind TEXT,collection_order INTEGER);
            CREATE TABLE dictionary_tables(table_id TEXT, kind TEXT,enabled INTEGER,table_order INTEGER);
            CREATE TABLE dictionary_entries(kind TEXT,table_id TEXT,entry_id TEXT,source TEXT,target_json TEXT,enabled INTEGER,entry_order INTEGER,entry_pk TEXT);
            INSERT INTO dictionary_collections VALUES ('stopwords',1);
            INSERT INTO dictionary_tables VALUES ('a','stopwords',1,1),('b','stopwords',0,2);
            INSERT INTO dictionary_entries VALUES ('stopwords','a','s','the','null',1,1,'s'), ('stopwords','a',NULL,'red','null',0,2,'t'), ('stopwords','b','u','road','null',1,1,'u');").unwrap();
        drop(db);
        let src = ProjectSource::resolve(
            workspace.path(),
            &json!({"current_project_id":"p","recent_projects":[{"id":"p","path":root}]}),
        )
        .unwrap()
        .unwrap();
        let mut payload = json!({"project_id":"p","doc_ids":["B","A"],"options":{"include_tokens":true,"similarity":true,"institution_keywords":true},"include_dictionary":true});
        let mut admissions = vec![];
        let result = QuickResult::run(&src, &payload, &Default::default(), |p| {
            if let Some(v) = p.detail.and_then(|d| d.get("resources").cloned()) {
                admissions.push(v);
            }
        })
        .unwrap();
        assert_eq!(
            admissions,
            vec![json!(result.report.resources.as_ref().unwrap())]
        );
        let preview = result.preview().unwrap();
        assert_eq!(preview["document_count"], 2);
        assert_eq!(preview["enabled_rules"], 1);
        assert_eq!(preview["preparation"]["stopwords"], 2);
        assert!(preview.get("stage_previews").is_none());
        let mut trial = payload.clone();
        trial["options"]["preview_stages"] = true.into();
        let sample = QuickResult::run(&src, &trial, &Default::default(), |_| {})
            .unwrap()
            .preview()
            .unwrap();
        assert_eq!(sample["stage_previews"][0]["raw_text"], "the red road");
        assert_eq!(
            sample["stage_previews"][0]["filtered_tokens"],
            json!(["red", "road"])
        );
        assert_eq!(sample["stage_previews"][0]["preparation"]["stopwords"], 1);
        let mut custom = payload.clone();
        custom["options"]["keyword_method"] = json!("yake");
        custom["options"]["keywords"] = json!(true);
        custom["options"]["similarity_method"] = json!("dice");
        let methods = QuickResult::run(&src, &custom, &Default::default(), |_| {})
            .unwrap()
            .preview()
            .unwrap();
        assert_eq!(methods["keyword_label"], "YAKE");
        assert!(
            methods["similarity_label"]
                .as_str()
                .unwrap()
                .contains("Dice")
        );
        assert_eq!(
            methods["results"]["similarity_table"][0]["similarity_method"],
            "dice"
        );
        assert!(
            methods["results"]["keyword_result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| field(row, "keyword").contains("hydrology"))
        );
        assert_eq!(preview["token_count"], 4);
        assert_eq!(preview["results"]["filtered_documents"][0]["doc_id"], "B");
        assert_eq!(preview["result_counts"]["audit_table"], 2);
        assert_eq!(
            preview["results"]["similarity_table"][0]["institution_a"],
            "乙"
        );
        assert_eq!(
            preview["result_counts"]["institution_keyword_cooccurrence"],
            4
        );
        assert!(!root.join("exports").exists());
        payload["key"] = json!("frequency_table");
        assert!(result.load(&payload).is_err());
        assert!(
            result
                .export(&src, &payload, &Default::default(), &mut |_| {})
                .is_err()
        );
        payload["input_sha256"] = preview["input_sha256"].clone();
        assert_eq!(result.load(&payload).unwrap()["rows"][0]["term"], "red");
        let term =
            crate::concordance::Target::for_row("frequency_table", &json!({"term":"red"})).unwrap();
        let matches = result.concordance(&src, &payload, term.clone()).unwrap();
        assert_eq!(matches.documents.len(), 2);
        assert_eq!(matches.occurrences, 2);
        assert_eq!(matches.documents[0].tokens, ["red", "river"]);
        assert_eq!(matches.documents[0].original, "the red river");
        Connection::open(root.join("project.db"))
            .unwrap()
            .execute(
                "UPDATE corpus_documents SET raw_text='edited' WHERE doc_id='B'",
                [],
            )
            .unwrap();
        assert!(result.concordance(&src, &payload, term).is_err());
        let control = textflow_compute::RunControl::watched();
        let stopped = result
            .export(&src, &payload, &control, &mut |_| {
                assert!(control.request_stop());
            })
            .unwrap_err();
        assert!(stopped.is::<textflow_compute::Stopped>());
        assert!(!root.join("exports").exists());
        let invalid = textflow_compute::RunControl::watched().with_memory_reserve_mib(Some(0));
        let error = result
            .export(&src, &payload, &invalid, &mut |_| {})
            .unwrap_err();
        assert!(error.to_string().contains("预留"));
        assert!(!root.join("exports").exists());
        let control = textflow_compute::RunControl::watched();
        let files = result
            .export(&src, &payload, &control, &mut |_| {})
            .unwrap();
        assert!(!control.request_stop());
        assert!(
            std::path::Path::new(field(&files, "export_dir"))
                .join("report.json")
                .is_file()
        );
        payload["doc_ids"] = json!(["missing"]);
        assert!(QuickResult::run(&src, &payload, &Default::default(), |_| {}).is_err());
        fs::write(
            root.join("project.json"),
            br#"{"id":"p","name":"test","run_history":[]}"#,
        )
        .unwrap();
        let total = &preview["result_counts"]["frequency_table"];
        payload["current_chart"] = json!({"key":"frequency_table","title":"高频词","query":"red","sort":null,"sort_label":"原顺序",
            "visible":1,"loaded":total,"total":total,"selected":0,"selection":"red",
            "plot":{"kind":"bars","vertical":false,"metric":"词频","bars":[{"name":"red","quantity":"2","value":2,"index":0}]}});
        let image = result
            .export(&src, &payload, &Default::default(), &mut |_| {})
            .unwrap();
        assert_eq!(image["chart_export"], true);
        let meta: Value =
            serde_json::from_slice(&fs::read(field(&image["files"][2], "path")).unwrap()).unwrap();
        assert_eq!(meta["source"]["quick"], true);
        assert_eq!(meta["source"]["input_sha256"], preview["input_sha256"]);
        assert!(image["run_id"].is_null());
        payload["input_sha256"] = "stale".into();
        assert!(
            result
                .export(&src, &payload, &Default::default(), &mut |_| {})
                .is_err()
        );
    }
}
#[cfg(test)]
mod index_tests {
    use super::*;
    #[test]
    fn retain_dictionary_order_for_equal_positions() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("
          CREATE TABLE dictionary_collections(kind TEXT,collection_order INTEGER);
          CREATE TABLE dictionary_tables(kind TEXT,table_id TEXT,enabled INTEGER,table_order INTEGER);
          CREATE TABLE dictionary_entries(entry_pk TEXT,entry_id TEXT,source TEXT,target_json TEXT,entry_order INTEGER,table_id TEXT,kind TEXT,enabled INTEGER);
          CREATE INDEX idx_dictionary_entries_table ON dictionary_entries(table_id,entry_order);
          INSERT INTO dictionary_collections VALUES('stopwords',1);
          INSERT INTO dictionary_tables VALUES('stopwords','one',1,1),('stopwords','two',1,2),('stopwords','three',1,3);
          INSERT INTO dictionary_entries VALUES
            ('b','b','second','null',2,'one','stopwords',1),
            ('a','a','first','null',1,'one','stopwords',1),
            ('c','c','ordered','null',1,'two','stopwords',1),
            ('e','e','tie2','null',2,'two','stopwords',1),
            ('d','d','tie1','null',2,'two','stopwords',1),
            ('f','f','after','null',2,'three','stopwords',1);")?;
        let ordered = rules(&db, false, &Default::default())?;
        assert_eq!(
            ordered.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c", "d", "e", "f"]
        );
        let blocked =
            textflow_compute::RunControl::default().with_memory_reserve_mib(Some(1 << 32));
        if blocked.memory_budget()?.memory.is_some() {
            let err = rules(&db, false, &blocked).unwrap_err();
            assert!(
                err.to_string().contains("载入启用词表的内存预算不足"),
                "{err}"
            );
        }
        let stopped = textflow_compute::RunControl::watched();
        stopped.start();
        assert!(stopped.request_stop());
        assert!(
            rules(&db, false, &stopped)
                .unwrap_err()
                .is::<textflow_compute::Stopped>()
        );
        Ok(())
    }
}
