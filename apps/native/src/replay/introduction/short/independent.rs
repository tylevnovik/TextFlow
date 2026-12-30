//! Transfer check. A different public source, different column names,
//! different text and a different question. No assistant session is started.
use super::*;

const QUERY: &str = "乘客";

impl Host {
    async fn independent_frame(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        if let Some(movie) = &self.movie {
            self.ready(cx).await?;
            self.coach_collapsed(cx)?;
            return movie.take(self, &format!("independent-{name}"), 5300, cx);
        }
        for (prefix, size) in [("compact-", SMALL), ("", DESKTOP)] {
            capture::resize(self.h, size, cx).await?;
            self.frame(&format!("{prefix}independent-{name}"), cx)
                .await?;
            self.coach_collapsed(cx)?;
            ensure!(
                self.update(cx, |s, _, _| !s.coach.lesson()
                    && !s.orb_touring()
                    && !s.prefs.short_lessons.contains(s.pid())
                    && !s.prefs.lessons.contains_key(s.pid())
                    && s.short_current_target().is_none())?,
                "{name} unexpectedly started a guided session"
            );
        }
        Ok(())
    }

    pub(super) async fn fresh_transit_project(
        &self,
        previous: &str,
        previous_file: &Path,
        previous_csv: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let recent = self.update(cx, |s, _, _| s.ws.recent_projects.len())?;
        capture::checked_click(self.h, "quick-actions", 0, (12., 12.), cx)?;
        self.independent_frame("01-corpus", cx).await?;
        self.key("ctrl-n", cx)?;
        self.independent_frame("02-project", cx).await?;
        capture::checked_click(self.h, "form-input-name", 0, (20., 13.), cx)?;
        self.type_value("轨道交通规定中的乘客", cx).await?;
        self.independent_frame("03-name", cx).await?;
        self.submit(cx).await?;
        self.independent_frame("04-empty", cx).await?;
        let project = self.update(cx, |s, _, _| s.pid().to_owned())?;
        ensure!(
            project != previous
                && self.update(cx, |s, _, _| blank_project(s)
                    && s.page == Page::Corpus
                    && s.ws.recent_projects.len() == recent + 1)?
        );
        let path = crate::files::examples()
            .context("public data folder")?
            .join("transport.csv");
        let original = fs::read(&path)?;
        let mut csv = csv::Reader::from_reader(original.as_slice());
        ensure!(
            csv.headers()?
                .iter()
                .eq(["编号", "标题", "摘要", "年份", "机构"])
        );
        let source = csv.records().collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(source.len() == 18);
        self.drop_reading_notes(&path, cx)?;
        self.independent_frame("05-preview", cx).await?;
        capture::checked_click(self.h, "mapping", 0, (16., 12.), cx)?;
        self.independent_frame("06-fields", cx).await?;
        capture::checked_click(self.h, "form-input-body", 0, (15., 12.), cx)?;
        self.type_value("摘要", cx).await?;
        self.independent_frame("07-body", cx).await?;
        self.submit(cx).await?;
        self.independent_frame("08-check", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.ws.corpus.is_empty()
                && s.import.preview["samples"][0]["count"] == 18
                && s.import.preview["samples"][0]["examples"][0]["mapped"]["raw_text"]
                    == source[0].get(2).unwrap())?,
            "the preview did not respond to a new column selection"
        );
        let initial = self.update(cx, |s, _, _| s.import.template["text_build"].clone())?;
        ensure!(
            self.update(cx, |s, _, _| s
                .import_suggestion()
                .is_some_and(|draft| draft["text_build"] == initial))?,
            "missing metadata-only suggestion"
        );
        capture::checked_click(self.h, "import-suggest", 0, (12., 12.), cx)?;
        self.independent_frame("08b-metadata", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.template["text_build"] == initial
                && s.import_suggestion().is_none()
                && s.import.active
                && s.ws.corpus.is_empty())?
        );
        capture::checked_click(self.h, "confirm-import", 0, (12., 12.), cx)?;
        self.independent_frame("09-imported", cx).await?;
        let documents = self.update(cx, |s, _, _| s.ws.clone())?;
        ensure!(documents.corpus.len() == source.len());
        for (doc, row) in documents.corpus.iter().zip(&source) {
            ensure!(
                field(doc, "title") == &row[1]
                    && field(doc, "raw_text") == &row[2]
                    && field(doc, "institution") == &row[4]
                    && doc["year"] == row[3].parse::<u64>()?,
                "lost metadata or counted titles for {}",
                &row[0]
            );
        }
        let tf = source
            .iter()
            .map(|r| r[2].matches(QUERY).count())
            .sum::<usize>();
        let df = source.iter().filter(|r| r[2].contains(QUERY)).count();
        ensure!((tf, df) == (9, 6));
        capture::checked_click(self.h, "quick", 0, (12., 12.), cx)?;
        self.independent_frame("10-options", cx).await?;
        self.submit(cx).await?;
        self.independent_frame("11-table", cx).await?;
        self.key("ctrl-f", cx)?;
        self.frequency_query(QUERY, cx).await?;
        self.independent_frame("12-matches", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.selected().is_some_and(|r| r["term"]
                == QUERY
                && r["tf"] == tf
                && r["df"] == df
                && r["documents_in_scope"] == 18))?,
            "the search row disagrees with counts from the new source"
        );
        self.key("ctrl-e", cx)?;
        self.independent_frame("13-evidence", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.analysis.evidence.as_ref().is_some_and(
                |v| {
                    let data = &v.data;
                    data.run_id.is_none()
                        && data.target.term == QUERY
                        && data.occurrences == tf
                        && data.documents.len() == df
                        && data.documents.iter().all(|d| {
                            source.iter().any(|r| {
                                d.original == r[2]
                                    && d.title == r[1]
                                    && d.positions.len() == r[2].matches(QUERY).count()
                            })
                        })
                }
            ))?,
            "term context did not match the raw data"
        );
        self.key("enter", cx)?;
        self.independent_frame("14-original", cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                .form
                .fields
                .iter()
                .any(|f| f.label == "正文" && f.value == source[2][2])))?
        );
        self.key("escape", cx)?;
        self.ready(cx).await?;
        self.key("escape", cx)?;
        self.independent_frame("15-return", cx).await?;
        capture::checked_click(self.h, "quick-actions", 1, (12., 12.), cx)?;
        self.independent_frame("16-export", cx).await?;
        self.submit(cx).await?;
        self.independent_frame("17-receipt", cx).await?;
        self.check_independent_export(&project, QUERY, tf, df, cx)?;
        ensure!(fs::read(&path)? == original && fs::read_to_string(previous_file)? == previous_csv);
        Ok(())
    }

    pub(super) fn check_independent_export(
        &self,
        project: &str,
        term: &str,
        tf: usize,
        df: usize,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let export = self
            .update(cx, |s, _, _| s.export.clone())?
            .context("no export receipt")?;
        ensure!(
            export["quick_scope"] == "current"
                && rows(&export["files"]).len() == 1
                && export["tables"][0]["key"] == "frequency_table"
        );
        let table = Path::new(field(&export, "export_dir")).join("frequency_table.csv");
        let mut data = csv::Reader::from_path(&table)?;
        ensure!(data.headers()?.iter().take(3).eq(["term", "tf", "df"]));
        let records = data.records().collect::<std::result::Result<Vec<_>, _>>()?;
        let matches = records.iter().filter(|r| &r[0] == term).collect::<Vec<_>>();
        ensure!(
            matches.len() == 1
                && matches[0][1].parse::<usize>()? == tf
                && matches[0][2].parse::<usize>()? == df
                && records.len() > 1
                && export["tables"][0]["rows"] == records.len()
                && self.update(cx, |s, _, _| s.pid() == project
                    && s.project().is_some_and(|p| p.run_history.is_empty())
                    && s.analysis.quick.as_ref().is_some_and(
                        |m| m["result_counts"]["frequency_table"] == records.len()
                    ))?
        );
        fs::copy(&table, self.output.join("independent-frequency.csv"))?;
        Ok(())
    }
}
