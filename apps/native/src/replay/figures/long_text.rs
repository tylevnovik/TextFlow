//! Use all 63 articles as one document to exercise the bounded two-column
//! view, a cancelled comparison and pinning after a second inspection.
use super::*;

const ARTICLES: &str = include_str!("../../../../../resources/coach/consumer.csv");

fn assemble(ws: &Workspace) -> Result<Workflow> {
    let mut g = ws.workflow().context("empty graph")?.clone();
    ensure!(g.nodes.is_empty());
    let mut upstream = String::new();
    for (i, (kind, out, input)) in [
        ("corpus_input", "", ""),
        ("clean_text", "corpus", "corpus_in"),
        ("normalize_text", "clean_corpus", "corpus_in"),
        ("tokenize", "normalized_corpus", "corpus_in"),
        ("filter_terms", "token_corpus", "token_corpus_in"),
        (
            "frequency_statistics",
            "filtered_token_corpus",
            "token_corpus_in",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let id = g.add(
            ws.definition(kind).context("missing node")?,
            workflow::Position {
                x: i as f32 * 310.,
                y: 120.,
            },
        );
        if i > 0 {
            g.connect(&upstream, out, &id, input, &ws.port_compatibility)?;
        }
        if kind == "filter_terms" {
            g.node_mut(&id).unwrap().config["min_term_frequency"] = json!(3);
        }
        upstream = id;
    }
    Ok(g)
}

impl Host {
    pub(super) async fn long_document(&self, cx: &mut AsyncApp) -> Result<()> {
        let records = csv::Reader::from_reader(ARTICLES.as_bytes())
            .records()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        ensure!(records.len() == 63 && &records[0][0] == "A01");
        let body = records
            .iter()
            .map(|r| format!("{}  {}", &r[1], &r[2]))
            .collect::<Vec<_>>()
            .join("\n\n");
        ensure!(body.chars().count() > 6500);
        let path = self.output.join("消费者权益保护法-全文核对.txt");
        fs::write(&path, &body)?;
        self.update(cx, |s, w, cx| s.go(Page::Projects, w, cx))?;
        self.ready(cx).await?;
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.enter("name", "长文处理前后核对", cx)?;
        self.submit(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            let p = s.project().context("new project")?;
            ensure!(
                p.name == "长文处理前后核对"
                    && p.table_sources.is_empty()
                    && s.ws.corpus.is_empty()
            );
            let template = p.import_template.clone();
            s.go(Page::Corpus, w, cx);
            s.preview_sources(vec![path], template, w, cx)
        })??;
        self.ready(cx).await?;
        ensure!(
            self.update(cx, |s, _, _| s.import.active
                && s.import.plan(0)["kept"] == 1
                && s.import.confirmation().is_ok())?,
            "expected one document"
        );
        capture::checked_click(self.h, "confirm-import", 0, (14., 12.), cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, w, cx| -> Result<()> {
            ensure!(!s.import.active && s.ws.corpus.len() == 1);
            let g = assemble(&s.ws)?;
            s.graph.load(Some(&g), true);
            s.graph.dirty = true;
            s.go(Page::Workflow, w, cx);
            w.focus(&s.focus, cx);
            Ok(())
        })??;
        self.ready(cx).await?;
        self.key("f5", cx)?;
        self.ready(cx).await?;
        self.update(cx, |s, _, _| -> Result<()> {
            ensure!(
                s.project()
                    .and_then(Project::latest)
                    .is_some_and(|r| r["status"] == "completed"),
                "full text run: {:?}, {:?}",
                s.notice.failure(),
                s.editor.as_ref().map(|e| &e.form.title)
            );
            Ok(())
        })??;
        for (prefix, size) in [
            ("desktop-long", (1280., 800.)),
            ("compact-long", (724., 501.)),
        ] {
            capture::resize(self.h, size, cx).await?;
            self.open_comparison(prefix, cx).await?;
            for phase in ["clean", "filter"] {
                self.enter("phase", phase, cx)?;
                self.frame(&format!("{prefix}-{phase}"), cx).await?;
                self.update(cx, |s, _, _| -> Result<()> {
                    let field = s
                        .editor
                        .as_ref()
                        .context("comparison")?
                        .form
                        .fields
                        .iter()
                        .find(|i| i.key == format!("pair-{phase}"))
                        .context("comparison phase")?;
                    ensure!(
                        field.label.contains("节选") && field.value.contains('…'),
                        "unbounded {phase}"
                    );
                    if phase == "filter" {
                        ensure!(field.label.contains("变化"), "filter did not remove terms");
                    }
                    Ok(())
                })??;
            }
            if prefix == "desktop-long" {
                self.key("escape", cx)?;
                self.ready(cx).await?;
                ensure!(self.update(cx, |s, _, _| s.project().unwrap().table_sources.is_empty())?);
            } else {
                // Jump by removal index first, then late in the original.
                for (phase, by, at) in [("filter", "change", "1000"), ("clean", "before", "7000")] {
                    self.enter("phase", phase, cx)?;
                    self.enter("next", "jump", cx)?;
                    self.enter("by", by, cx)?;
                    self.enter("at", at, cx)?;
                    self.submit(cx).await?;
                    self.frame(&format!("{prefix}-{phase}-late"), cx).await?;
                    ensure!(
                        self.update(cx, |s, _, _| s.editor.as_ref().is_some_and(|e| e
                            .form
                            .fields
                            .iter()
                            .any(|f| f.key == format!("pair-{phase}")
                                && f.label.contains(at)
                                && f.value.contains('…'))))?,
                        "wrong jump {phase} {at}"
                    );
                }
                self.enter("next", "pin", cx)?;
                self.submit(cx).await?;
                ensure!(
                    self.update(cx, |s, _, _| s
                        .project()
                        .unwrap()
                        .table_sources
                        .iter()
                        .any(|v| v["format"] == "evidence" && v["row_count"] == 1))?,
                    "pin was not stored"
                );
            }
        }
        Ok(())
    }
}
