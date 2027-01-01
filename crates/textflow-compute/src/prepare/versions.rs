//! Replay only preparation for an explicitly selected document. No analysis,
//! semantic models, result routers, plugins or output writers are entered.
use super::*;
use crate::{DocumentOutput, Query, RunControl, Tables};
use std::{collections::BTreeMap, sync::Mutex};

/// The normal executor uses (), so neither text copies nor trace allocations
/// occur on the preparation path used by the CLI or Studio.
pub(super) trait Capture {
    fn clean(&mut self, _text: &str) {}
    fn normalized(&mut self, _text: &str) {}
    fn segmented(&mut self, _tokens: &[String]) {}
    fn tokens(&mut self, _tokens: &[String]) {}
}
impl Capture for () {}

#[derive(Debug, Default)]
pub struct DocumentVersions {
    pub text: String,
    pub clean: Option<String>,
    pub normalized: Option<String>,
    /// Before length checks, additional n-grams and sorting.
    pub segmented: Vec<String>,
    pub tokens: Vec<String>,
    pub applied: Vec<String>,
    pub filtered: Option<Vec<String>>,
    /// Zero-based positions in applied, even for repeated words.
    pub removed: Vec<(usize, &'static str)>,
    pub rules: Vec<Audit>,
    pub corpus_size: usize,
    pub global_filter: bool,
    pub original_audit: bool,
    pub ordered: bool,
    pub min_before: usize,
    pub ngrams: bool,
}
impl Capture for DocumentVersions {
    fn clean(&mut self, text: &str) {
        self.clean = Some(text.into());
    }
    fn normalized(&mut self, text: &str) {
        self.normalized = Some(text.into());
    }
    fn segmented(&mut self, tokens: &[String]) {
        self.segmented = tokens.to_vec();
    }
    fn tokens(&mut self, tokens: &[String]) {
        self.tokens = tokens.to_vec();
    }
}
impl DocumentVersions {
    pub fn final_text(&self) -> &str {
        self.normalized
            .as_deref()
            .or(self.clean.as_deref())
            .unwrap_or(&self.text)
    }
}

/// Select the same input stream, including metadata overrides, sampled order,
/// merges and partitions. Release its auxiliary tables before tokenization.
fn scope(documents: &mut Vec<Document>, o: &Options, control: &RunControl) -> Result<()> {
    let mut tables = Tables::default();
    let mut log = BTreeMap::new();
    if let Some(graph) = &o.corpus_graph {
        ensure!(o.corpus_stages.is_empty(), "请使用一种语料处理计划");
        graph.run(documents, &mut tables, &mut log, false, control)?;
    } else if !o.corpus_stages.is_empty() {
        crate::corpus::apply(&o.corpus_stages, documents, &mut tables, &mut log, false)?;
    }
    control.check()
}

pub fn inspect_document(
    mut query: Query,
    route: usize,
    id: &str,
    control: &RunControl,
) -> Result<DocumentVersions> {
    let control = control.clone().guard_memory();
    control.check_memory_now()?;
    ensure!(route > 0, "请指定实际的处理分支");
    let mut more = std::mem::take(&mut query.options.text_routes);
    if route > 1 {
        ensure!(route - 2 < more.len(), "原运行没有这条处理分支");
        query.options = more.swap_remove(route - 2).options;
    }
    drop(more);
    let cjk = crate::validate(&query)?;
    let Query {
        stage,
        mut options,
        rules,
        mut documents,
    } = query;
    let o = &mut options;
    scope(&mut documents, o, &control)?;
    let at = documents
        .iter()
        .position(|row| row.doc_id == id)
        .context("这篇文档不在所选处理分支中")?;
    let text = documents[at]
        .raw_text
        .as_deref()
        .context("处理请求没有保存正文")?;
    ensure!(
        text.len() <= 4 << 20,
        "单篇正文超过 4 MiB，请查看当次归档原文和词序"
    );
    let mut trace = DocumentVersions {
        text: text.to_owned(),
        corpus_size: documents.len(),
        original_audit: o.audit,
        ordered: o.keep_original_order,
        min_before: o.min_token_length_before_filter,
        ngrams: o.enable_ngrams,
        ..Default::default()
    };
    o.preview_stages = false;
    // Generate rule explanations now. The caller checks the actual final
    // text or token stream against the archived result before showing them.
    o.audit = true;
    if let Some(end) = o.document_output.filter(|v| *v != DocumentOutput::Focus) {
        if end != DocumentOutput::Corpus {
            trace.clean = Some(clean(trace.text.clone(), o));
        }
        if end == DocumentOutput::Normalized {
            let normalizer = Program::compile(Stage::Raw, o, &rules, false)?;
            let mut doc = Prepared {
                id: id.into(),
                ..Default::default()
            };
            trace.normalized = Some(normalizer.normalize(trace.final_text().into(), &mut doc)?);
            trace.rules = doc.audit;
        }
        control.check()?;
        return Ok(trace);
    }
    ensure!(stage == Stage::Raw, "该分支没有从原文生成词序");
    trace.global_filter =
        o.min_term_frequency > 1 || o.min_document_frequency > 1 || o.filter_by_pos;
    if !trace.global_filter {
        let row = documents.swap_remove(at);
        documents = vec![row];
    }
    let program = Program::compile(stage, o, &rules, cjk)?;
    let mut prepared = vec![];
    let mut chosen = 0;
    for (i, doc) in documents.into_iter().enumerate() {
        control.check()?;
        let row = if doc.doc_id == id {
            chosen = i;
            let row = program.prepare_captured((i, doc), &mut trace, None)?;
            ensure!(
                row.tokens.len() <= 200_000
                    && trace.segmented.len() <= 200_000
                    && trace.tokens.len() <= 200_000,
                "单篇词项超过 20 万，请查看归档词序"
            );
            trace.applied = row.tokens.clone();
            row
        } else {
            let mut row = program.prepare((i, doc), None)?;
            row.audit = vec![];
            row
        };
        prepared.push(row);
    }
    let mut before = program.before_filter(prepared);
    control.check_memory_now()?;
    let removed = Mutex::new(Vec::new());
    before.filter_observed(o, |doc, pos, reason| {
        if doc == id {
            removed.lock().unwrap().push((pos, reason));
        }
    });
    control.check()?;
    let row = before.docs.swap_remove(chosen);
    trace.removed = removed.into_inner().unwrap();
    trace.filtered = Some(row.tokens);
    trace.rules = row.audit;
    Ok(trace)
}
#[cfg(test)]
mod tests;
