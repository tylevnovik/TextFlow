//! Capture-only pressure input. Each batch keeps the same 63 article texts
//! and titles. Only the document identifiers distinguish batches.
use super::*;
use std::fmt::Write as _;
use textflow_core::ingest::DedupMode;

const ARTICLES: &str = include_str!("../../../../../resources/coach/consumer.csv");
const ARTICLES_PER_BATCH: usize = 63;
// One pass yields roughly 1,750 term-document pairs before dictionary
// filtering. Leave room for the starter workflow's normal stopword rules.
const BATCHES: usize = 14;
const DOCUMENTS: usize = ARTICLES_PER_BATCH * BATCHES;
const PROJECT: &str = "仅供回放 · 大表压力测试";

fn volume_csv() -> Result<String> {
    let mut csv = String::from("doc_id,title,abstract,year,source\n");
    for batch in 1..=BATCHES {
        // The supplied CSV stores one complete article per line. Preserve
        // each original CSV record, including any escaped punctuation.
        for row in ARTICLES.lines().skip(1) {
            writeln!(csv, "VOL-{batch:02}-{row},2013,消费者权益保护法")?;
        }
    }
    Ok(csv)
}

impl Host {
    pub(super) async fn volume_project(&self, cx: &mut AsyncApp) -> Result<()> {
        let path = self.output.join("回放压力测试-重复批次.csv");
        fs::write(&path, volume_csv()?)?;
        self.update(cx, |s, w, cx| s.go(Page::Projects, w, cx))?;
        self.ready(cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", PROJECT, cx)?;
        self.enter(
            "description",
            "重复导入同版法条，验证大表加载、检索、排序与历史回读。",
            cx,
        )?;
        self.select_starter(cx).await?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let project = s.project().context("missing stress project")?;
            ensure!(
                project.name == PROJECT && s.ws.corpus.is_empty() && project.run_history.is_empty(),
                "pressure input requires a fresh project"
            );
            let template = project.import_template.clone();
            s.go(Page::Corpus, w, cx);
            s.preview_sources(vec![path], template, w, cx)
        })??;
        self.frame("large-import-by-text", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.preview["samples"][0]["count"] == DOCUMENTS
                && s.import.mode() == DedupMode::Text
                && s.import.plan(0)["kept"] == ARTICLES_PER_BATCH
                && s.import.plan(0)["duplicate_text"]
                    == DOCUMENTS - ARTICLES_PER_BATCH
                && s.ws.corpus.is_empty())?,
            "body deduplication must retain one copy of each article"
        );
        // Select the middle segment in the standard import preview. Do
        // not bypass deduplication or insert rows into the database.
        capture::checked_click(self.h, "import-dedupe", 0, (14., 12.), cx)?;
        self.frame("large-import-by-id", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.mode() == DedupMode::Id
                && s.import.plan(0)["kept"] == DOCUMENTS
                && s.import.plan(0)["renamed"] == 0
                && s.import.confirmation().is_ok()
                && s.ws.corpus.is_empty())?,
            "diagnostic document IDs must retain every batch without renaming"
        );
        capture::checked_click(self.h, "confirm-import", 0, (14., 12.), cx)?;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| !s.import.active
                && s.ws.corpus.len() == DOCUMENTS
                && s.ws
                    .corpus
                    .iter()
                    .all(|d| field(d, "doc_id").starts_with("VOL-"))
                && s.project()
                    .is_some_and(|p| p.name == PROJECT && p.source_files.len() == 1))?,
            "the confirmed import did not retain all {DOCUMENTS} diagnostic documents"
        );
        self.dismiss_receipt(cx)
    }
}
