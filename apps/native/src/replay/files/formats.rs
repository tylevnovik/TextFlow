//! Repackage the same published source inside this isolated replay only.
//! The reader and the guide must agree before and after changing boundaries.
use super::*;
use crate::coach::Subject;

const ARTICLES: &str = include_str!("../../../../../resources/coach/consumer.csv");

fn material(root: &Path) -> Result<String> {
    let mut input = csv::Reader::from_reader(ARTICLES.as_bytes());
    let records = input
        .deserialize::<std::collections::BTreeMap<String, String>>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(records.len() == 63 && records[0]["id"] == "A01");
    let texts = records
        .iter()
        .map(|r| r["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    ensure!(texts.lines().count() == records.len());
    fs::write(root.join("法条.csv"), ARTICLES)?;
    fs::write(root.join("法条.txt"), texts)?;
    fs::write(
        root.join("法条.json"),
        serde_json::to_vec_pretty(&json!({"法律":{"条文":records}}))?,
    )?;
    let mut lines = Vec::new();
    for r in &records {
        serde_json::to_writer(&mut lines, r)?;
        lines.push(b'\n');
    }
    fs::write(root.join("法条.jsonl"), lines)?;
    Ok(records[0]["text"].clone())
}

impl Host {
    pub(super) async fn format_comparison(
        &self,
        root: &Path,
        prefix: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.key("ctrl-n", cx)?;
        self.ready(cx).await?;
        self.file_input("form-input-name", "按条查阅消费者权益保护法", cx)
            .await?;
        self.file_click("form-submit", cx).await?;
        let first = material(root)?;
        for format in ["csv", "txt", "json", "jsonl"] {
            let path = root.join(format!("法条.{format}"));
            self.drop_reading_notes(&path, cx)?;
            let name = format!("{prefix}format-{format}");
            let split = matches!(format, "txt" | "json");
            self.check_format(&name, format, if split { 1 } else { 63 }, &first, cx)
                .await?;
            if split {
                self.file_click("source-options", cx).await?;
                self.frame(&format!("{name}-options"), cx).await?;
                if format == "txt" {
                    self.manual_pick(
                        "text_unit",
                        |id, _| id == "line",
                        Some(&format!("{name}-choices")),
                        cx,
                    )
                    .await?;
                } else {
                    self.file_input("form-input-json_path", "法律.条文", cx)
                        .await?;
                }
                self.frame(&format!("{name}-selection"), cx).await?;
                self.submit(cx).await?;
                self.check_format(&format!("{name}-split"), format, 63, &first, cx)
                    .await?;
            }
            self.file_click("back-corpus", cx).await?;
            ensure!(
                self.update(cx, |s, _, _| s.ws.corpus.is_empty()
                    && !s.import.active
                    && s.editor.is_none())?,
                "preview changed corpus"
            );
        }
        Ok(())
    }
    async fn check_format(
        &self,
        name: &str,
        kind: &str,
        n: usize,
        first: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.frame(name, cx).await?;
        let before = self.update(cx, |s, _, _| s.import.preview.clone())?;
        let sample = &before["samples"][0];
        ensure!(
            sample["count"] == n,
            "{name} expected {n}, got {} ({})",
            sample["count"],
            sample["error"]
        );
        if n == 63 {
            let record = &sample["examples"][0]["source"];
            let key = if kind == "txt" { "raw_text" } else { "text" };
            ensure!(
                record[key] == first,
                "{name} first record changed {record:?}"
            );
            if kind != "txt" {
                ensure!(record["id"] == "A01" && record["title"] == "第一条");
            }
        }
        capture::checked_click(self.h, "coach-open", 0, (32., 32.), cx)?;
        self.ready(cx).await?;
        self.frame(&format!("{name}-orb"), cx).await?;
        if !self.update(cx, |s, _, _| s.orb_touring())? {
            self.coach_card_button("orb-tour", cx)?;
        }
        let mut step = 1;
        let mut seen = false;
        loop {
            let (_, _, total, subject, text) = self.intro_at("import", step, cx).await?;
            if subject == Subject::Region("import-reading") {
                self.frame(&format!("{name}-help"), cx).await?;
                let clues: &[&str] = match (kind, n) {
                    ("txt", 1) => &["整个文件", "1 条"],
                    ("txt", _) => &["非空行", "63 条"],
                    ("json", 1) => &["最外层", "1 条", "法律", "63 条"],
                    ("json", _) => &["条文", "63 条"],
                    ("jsonl", _) => &["非空行", "63 条"],
                    _ => &["表头", "63 条"],
                };
                ensure!(
                    clues.iter().all(|c| text.contains(c)),
                    "{name} missing applied reader: {text}"
                );
                seen = true;
            }
            if subject == Subject::Region("import-fields") {
                self.frame(&format!("{name}-body"), cx).await?;
                ensure!(
                    text.contains("元数据") && text.contains("正文"),
                    "{name} missing body explanation: {text}"
                );
            }
            self.coach_card_button("tour-next", cx)?;
            if step == total {
                break;
            }
            step += 1;
        }
        self.ready(cx).await?;
        self.coach_card_button("coach-hide", cx)?;
        self.ready(cx).await?;
        ensure!(
            seen && self.update(cx, |s, _, _| s.import.active
                && s.import.preview == before
                && s.ws.corpus.is_empty())?,
            "{name} preview was modified by tour"
        );
        Ok(())
    }
}
