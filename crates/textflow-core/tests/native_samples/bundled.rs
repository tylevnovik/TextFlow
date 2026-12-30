use super::*;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};
use textflow_core::model::Workspace;

pub const PAPERS: &str = "project-open-papers-01";
pub const MIXED: &str = "project-open-mixed-03";

pub struct Sample {
    pub id: &'static str,
    slug: &'static str,
    // Paper and patent counts, respectively, before sampling.
    profiles: [usize; 2],
    pub sampled: usize,
    // After stopwords and length filtering, all remaining terms in these
    // titles occur only once in the sampled corpus. The minimum frequency is 2.
    pub empty_ids: &'static [&'static str],
    pub algorithm: &'static str,
}

pub const SAMPLES: [Sample; 3] = [
    Sample {
        id: PAPERS,
        slug: "sample-01-open-papers",
        profiles: [240, 0],
        sampled: 180,
        empty_ids: &[],
        algorithm: "nmf",
    },
    Sample {
        id: "project-open-patents-02",
        slug: "sample-02-open-patents",
        profiles: [0, 240],
        sampled: 180,
        empty_ids: &["NTRS-19780005931"],
        algorithm: "lda",
    },
    Sample {
        id: MIXED,
        slug: "sample-03-open-mixed",
        profiles: [180, 180],
        sampled: 260,
        empty_ids: &["NTRS-19740005323", "NTRS-19780005931"],
        algorithm: "nmf",
    },
];

fn profile(row: &Value) -> Result<usize> {
    match field(row, "source_profile") {
        "ntrs-paper" => Ok(0),
        "ntrs-patent" => Ok(1),
        name => anyhow::bail!("Unexpected source profile {name}"),
    }
}

impl Sample {
    pub fn check_coverage(&self, report: &textflow_compute::Report, corpus: &[Value]) {
        assert_eq!(report.options.min_term_frequency, 2);
        assert_eq!(report.document_count, self.sampled);
        assert_eq!(report.preparation.input_documents, self.sampled);
        assert_eq!(report.preparation.empty_documents, self.empty_ids.len());
        let tables = &report.tables;
        let source_ids: BTreeSet<_> = corpus.iter().map(|row| field(row, "doc_id")).collect();
        let mut sampled = BTreeSet::new();
        let mut empty = BTreeSet::new();
        let mut modeled = BTreeSet::new();
        for row in &tables.filtered_documents {
            let id = row.doc_id.as_ref();
            assert!(source_ids.contains(id), "Unknown sampled ID {id}");
            assert!(sampled.insert(id), "Duplicate sampled ID {id}");
            if row.filtered_tokens.is_empty() {
                empty.insert(id);
            } else {
                modeled.insert(id);
            }
        }
        assert_eq!(sampled.len(), self.sampled);
        assert_eq!(empty.into_iter().collect::<Vec<_>>(), self.empty_ids);
        assert_eq!(modeled.len(), self.sampled - self.empty_ids.len());

        // A zero-token row remains visible in the filtered corpus. Check that
        // the analytical tables cover exactly the other documents.
        let topics = &tables.extra["document_topic_table"];
        assert_eq!(topics.len(), modeled.len());
        assert_eq!(tables.clustering_result.len(), modeled.len());
        assert_eq!(
            topics
                .iter()
                .map(|r| field(r, "doc_id"))
                .collect::<BTreeSet<_>>(),
            modeled
        );
        assert_eq!(
            tables
                .clustering_result
                .iter()
                .map(|r| r.doc_id.as_ref())
                .collect::<BTreeSet<_>>(),
            modeled
        );
        assert_eq!(
            tables
                .term_document_table
                .iter()
                .map(|r| r.doc_id.as_ref())
                .collect::<BTreeSet<_>>(),
            modeled
        );
        assert_eq!(
            tables
                .keyword_result
                .iter()
                .filter_map(|r| r.doc_id.as_deref())
                .collect::<BTreeSet<_>>(),
            modeled
        );
    }

    pub fn check_inputs(&self, ws: &Workspace) -> Result<BTreeMap<String, Value>> {
        let project = ws.current_project.as_ref().context("Missing project")?;
        assert_eq!(project.id, self.id);
        let sample = &project.settings["sample_project"];
        assert_eq!(sample["slug"], self.slug);
        assert_eq!(sample["data_revision"], 9);
        assert_eq!(
            project.active_workflow_id,
            format!("workflow-{}", self.slug)
        );
        let mut files = [0_usize; 2];
        for source in &project.source_files {
            files[profile(source)?] += source["row_count"]
                .as_u64()
                .context("Missing source count")? as usize;
        }
        assert_eq!(files, self.profiles);

        let mut profiles = [0_usize; 2];
        let mut records = BTreeMap::new();
        for doc in ws.corpus.iter() {
            let id = field(doc, "doc_id");
            let number = id.strip_prefix("NTRS-").context("Missing NTRS ID")?;
            ensure!(
                number.len() == 11 && number.bytes().all(|c| c.is_ascii_digit()),
                "Invalid ID {id}"
            );
            let source = &doc["extra_metadata"];
            assert_eq!(source["ntrs_id"], number);
            assert_eq!(
                source["source_url"],
                format!("https://ntrs.nasa.gov/citations/{number}")
            );
            assert_eq!(source["distribution"], "PUBLIC");
            assert_eq!(source["copyright"], "GOV_PUBLIC_USE_PERMITTED");
            assert_eq!(doc["id"], id);
            assert!(!field(doc, "title").trim().is_empty(), "{id}");
            assert_eq!(doc["raw_text"], doc["title"], "{id} must analyze the title");
            assert!(!field(doc, "institution").trim().is_empty(), "{id}");
            assert_eq!(source["_body_fields"], json!(["title"]));
            assert_eq!(source["_title_field"], "title");
            let year = doc["year"].as_i64().context("Missing publication year")?;
            assert!((1973..=2004).contains(&year), "{id}");
            assert!(
                field(source, "publication_date").starts_with(&format!("{year}-")),
                "{id}"
            );
            let kind = profile(doc)?;
            profiles[kind] += 1;
            let file = project
                .source_files
                .iter()
                .find(|f| f["name"] == source["_source_file_name"])
                .with_context(|| format!("Missing source file for {id}"))?;
            assert_eq!(file["source_profile"], doc["source_profile"]);
            assert_eq!(source["_source_row_index"], profiles[kind], "{id}");
            assert_eq!(
                source["sti_type"],
                ["Conference Paper", "Other - Patent"][kind],
                "{id}"
            );
            if kind == 1 {
                let patent = field(source, "patent_number")
                    .strip_prefix("US")
                    .context("Missing US patent number")?;
                assert!(
                    !patent.is_empty() && patent.bytes().all(|c| c.is_ascii_digit()),
                    "{id}"
                );
            }
            // File-specific import bookkeeping can differ between the three
            // projects. The public record itself must be identical.
            let record = json!([
                doc["title"],
                doc["institution"],
                source["publication_date"],
                source["sti_type"],
                source["patent_number"],
                source["source_url"]
            ]);
            ensure!(
                records.insert(id.to_owned(), record).is_none(),
                "Duplicate {id}"
            );
        }
        assert_eq!(profiles, self.profiles);
        Ok(records)
    }
}

#[test]
#[ignore = "Uses the installed blank project template"]
fn existing_revision_eight_workspace_is_not_reseeded_or_revalidated() -> Result<()> {
    let (temp, mut session) = sandbox()?;
    let root = temp.path().join("workspace");
    fs::create_dir_all(root.join("projects"))?;
    let created = session
        .execute(
            CreateProject,
            &json!({"name":"旧版示例副本","empty":true}),
            |_| {},
        )?
        .workspace
        .unwrap();
    let summary = &created.recent_projects[0];
    let id = &summary.id;
    session.execute(
        UpdateCorpusDocument,
        &json!({"project_id":id, "document":{"title":"已编辑的标题","raw_text":"保留我的修改"}}),
        |_| {},
    )?;
    drop(session);
    // Represent the old sample markers in this isolated workspace, without
    // shipping the retired collection or constructing a new seed from it.
    let index = root.join("projects/workspace.json");
    let manifest = summary.path.join("project.json");
    let mut workspace: Value = serde_json::from_slice(&fs::read(&index)?)?;
    workspace["bootstrap_completed"] = json!(true);
    workspace["builtin_samples_revision"] = json!(8);
    let mut project: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    project["settings"]["sample_project"] =
        json!({"order":1,"slug":"sample-01-wos-paper-keyword-topic","data_revision":8});
    let workspace = serde_json::to_vec(&workspace)?;
    let project = serde_json::to_vec(&project)?;
    fs::write(&index, &workspace)?;
    fs::write(&manifest, &project)?;
    let db = rusqlite::Connection::open(summary.path.join("project.db"))?;
    let updated = db.execute(
        "UPDATE corpus_documents SET doc_id='DEMO-W-00001', id='DEMO-W-00001', source_profile='wos'",
        [],
    )?;
    assert_eq!(updated, 1);
    drop(db);

    let mut reopened = Session::new(Config::for_workspace(root)?);
    let restored = reopened
        .execute(LoadWorkspace, &json!({}), |_| {})?
        .workspace
        .unwrap();
    assert!(restored.index_warnings.is_empty());
    assert_eq!(restored.recent_projects.len(), 1);
    assert_eq!(&restored.current_project.unwrap().id, id);
    assert_eq!(restored.corpus.len(), 1);
    assert_eq!(restored.corpus[0]["doc_id"], "DEMO-W-00001");
    assert_eq!(restored.corpus[0]["title"], "已编辑的标题");
    assert_eq!(restored.corpus[0]["raw_text"], "保留我的修改");
    assert_eq!(fs::read(index)?, workspace);
    assert_eq!(fs::read(manifest)?, project);
    Ok(())
}
