//! Focus is a branch over an already prepared token corpus. Only count
//! operators connected to this output see its tokens.
use crate::{Options, StageRun, Tables, prepare::Prepared};
use anyhow::{Result, ensure};
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeMap, time::Instant};
use textflow_kernels::{Request, shared_statistics};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Focus {
    pub from: Candidates,
    pub term_source: String,
    pub term_field: String,
    pub max_terms: usize,
    pub selected_only: bool,
    pub project_keywords_only: bool,
    pub on_empty: String,
    pub consumers: Vec<Projection>,
}
impl Default for Focus {
    fn default() -> Self {
        Self {
            from: Candidates::Keywords,
            term_source: "auto".into(),
            term_field: "auto".into(),
            max_terms: 80,
            selected_only: true,
            project_keywords_only: true,
            on_empty: "pass_through".into(),
            consumers: Vec::new(),
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Candidates {
    Keywords,
    FeatureTerms,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    FrequencyStatistics,
    TermDocumentAnalysis,
    TermYearAnalysis,
    CooccurrenceAnalysis,
}
impl Focus {
    pub(crate) fn validate(&self, o: &Options) -> Result<()> {
        let (source, field, label) = match self.from {
            Candidates::Keywords => {
                ensure!(o.keywords, "聚焦词项需要关键词表");
                ("keywords", "keyword", "关键词表")
            }
            Candidates::FeatureTerms => {
                ensure!(o.feature_terms, "聚焦词项需要特征词表");
                ("feature_terms", "term", "特征词表")
            }
        };
        ensure!(
            matches!(self.term_source.as_str(), "" | "auto") || self.term_source == source,
            "聚焦词项的来源和输入表不匹配，请选择「自动识别」或「{label}」，或更改上游连线"
        );
        ensure!(
            self.term_field == "auto" || self.term_field.is_empty() || self.term_field == field,
            "聚焦词项的字段和输入表不匹配，请选择 {field}"
        );
        ensure!(
            matches!(self.on_empty.as_str(), "pass_through" | "empty"),
            "聚焦词项的空值处理方式无效"
        );
        let mut seen = HashSet::new();
        for &projection in &self.consumers {
            ensure!(seen.insert(projection), "聚焦分支存在重复的统计步骤");
            let enabled = match projection {
                Projection::FrequencyStatistics => o.frequency,
                Projection::TermDocumentAnalysis => o.term_document,
                Projection::TermYearAnalysis => o.term_year,
                Projection::CooccurrenceAnalysis => o.cooccurrence,
            };
            ensure!(enabled, "聚焦分支连接的统计步骤未启用");
        }
        Ok(())
    }
    pub(crate) fn split(&self, raw: &mut Request) -> Request {
        use Projection::*;
        let mut focused = Request::default();
        for k in &self.consumers {
            match k {
                FrequencyStatistics => focused.frequency = std::mem::take(&mut raw.frequency),
                TermDocumentAnalysis => focused.by_document = std::mem::take(&mut raw.by_document),
                TermYearAnalysis => focused.by_year = std::mem::take(&mut raw.by_year),
                CooccurrenceAnalysis => focused.cooccurrence = raw.cooccurrence.take(),
            }
        }
        focused
    }
}

fn signature(term: &str) -> String {
    term.chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}
fn parts(term: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(signature(term))
        .chain(
            term.split(|c: char| c.is_whitespace() || "_;/,，、-".contains(c))
                .filter(|s| s.chars().nth(1).is_some())
                .map(str::to_lowercase),
        )
        .filter(|p| !p.is_empty())
}

pub(crate) struct Output {
    pub rows: textflow_kernels::Tables<std::sync::Arc<str>>,
    pub total: usize,
}

/// One shared definition for the live projection and its later reconstruction
/// from archived keyword or feature candidates.
pub struct FocusVocabulary {
    allowed: HashSet<String>,
    pass: bool,
}
impl FocusVocabulary {
    pub fn retains(&self, word: &str) -> bool {
        self.pass || parts(word).any(|part| self.allowed.contains(&part))
    }
}

impl Focus {
    pub fn vocabulary<'a>(
        &self,
        terms: impl IntoIterator<Item = &'a str>,
    ) -> (Vec<&'a str>, FocusVocabulary) {
        let mut selected = Vec::new();
        let mut seen = HashSet::new();
        let mut allowed = HashSet::new();
        for name in terms {
            if !name.trim().is_empty() && seen.insert(signature(name)) {
                selected.push(name);
                allowed.extend(parts(name));
                if self.max_terms > 0 && selected.len() == self.max_terms {
                    break;
                }
            }
        }
        let pass = allowed.is_empty() && self.on_empty == "pass_through";
        (selected, FocusVocabulary { allowed, pass })
    }
    pub fn candidates<'a>(&self, t: &'a Tables) -> (usize, Vec<&'a str>, FocusVocabulary) {
        match self.from {
            Candidates::Keywords => {
                let (terms, dict) = self.vocabulary(
                    t.keyword_result
                        .iter()
                        .filter(|v| !self.project_keywords_only || v.scope == "project")
                        .map(|v| v.keyword.as_ref()),
                );
                (t.keyword_result.len(), terms, dict)
            }
            Candidates::FeatureTerms => {
                let (terms, dict) = self.vocabulary(
                    t.selected_feature_terms
                        .iter()
                        .filter(|v| !self.selected_only || v.selected)
                        .map(|v| v.term.as_str()),
                );
                (t.selected_feature_terms.len(), terms, dict)
            }
        }
    }

    pub(crate) fn run(
        &self,
        docs: &[Prepared],
        t: &mut Tables,
        req: Request,
        ops: &mut BTreeMap<String, StageRun>,
        options: &Options,
        labels: &crate::contrast::Labels,
    ) -> Output {
        let start = Instant::now();
        let (count, selected, vocabulary) = self.candidates(t);
        let mut cache = HashMap::new();
        let mut before = 0usize;
        let mut after = 0usize;
        let focus = docs
            .iter()
            .map(|d| {
                before += d.tokens.len();
                let terms = d
                    .tokens
                    .iter()
                    .map(String::as_str)
                    .filter(|&word| {
                        *cache
                            .entry(word)
                            .or_insert_with(|| vocabulary.retains(word))
                    })
                    .collect::<Vec<_>>();
                after += terms.len();
                terms
            })
            .collect::<Vec<_>>();
        t.extra.insert("focus_term_summary",vec![json!({"candidate_row_count":count,"selected_term_count":selected.len(),
            "document_count":docs.len(),"tokens_before":before,"tokens_after":after,"token_retention_ratio":(after as f64*1e6/before.max(1) as f64).round_ties_even()*1e-6,
            "max_terms":self.max_terms,"term_source":self.term_source,"term_field":self.term_field,"on_empty":self.on_empty,
            "selected_terms_preview":selected[..selected.len().min(8)].join(" / ")})]);
        if options.document_output == Some(crate::DocumentOutput::Focus) {
            let rows = docs.iter().zip(&focus).map(|(doc, words)|
                json!({"doc_id":doc.id,"title":doc.title,"filtered_tokens":words})).collect();
            t.extra.insert("focused_documents", rows);
        }
        let mut stage = StageRun::elapsed(start, "词项变体匹配 · 独立分支", docs.len(), docs.len());
        if options.preview_stages {
            stage.samples=docs.iter().zip(&focus).take(5).map(|(doc,tokens)|json!({"doc_id":doc.id,"title":doc.title,"filtered_tokens":&tokens[..tokens.len().min(50)]})).collect();
        }
        ops.insert("focus_terms".into(), stage);
        labels.run(docs, Some(&focus), options, t, ops);
        let start = Instant::now();
        let rows =
            if !req.frequency && !req.by_document && !req.by_year && req.cooccurrence.is_none() {
                Default::default()
            } else {
                shared_statistics(
                    docs.iter()
                        .zip(focus)
                        .map(|(d, words)| (d.id.as_ref(), d.year, words)),
                    req,
                )
            };
        ops.insert(
            "focused_statistics".into(),
            StageRun::elapsed(
                start,
                "聚焦词项计数",
                after,
                rows.0.len() + rows.1.len() + rows.2.len() + rows.3.len(),
            ),
        );
        Output { rows, total: after }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_terms_and_joined_variants() {
        assert_eq!(signature("New__York"), signature("NEW York"));
        let p = parts("人工_智能,AI").collect::<Vec<_>>();
        assert!(p.contains(&"智能".to_string()));
        assert!(!p.contains(&"人".to_string()));
        assert!(p.contains(&"ai".to_string()));
    }
}
