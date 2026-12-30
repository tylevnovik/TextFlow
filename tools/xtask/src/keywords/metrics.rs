//! Scoring deliberately does not call the analysis engine.
use super::MAX_SAFE;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};
use unicode_normalization::UnicodeNormalization;

type Labels = HashSet<String>;
type Scores = Vec<(String, f64)>;

// The input is the only serializable part of each annotation record.
#[derive(Serialize)]
pub(super) struct Document {
    pub doc_id: String,
    pub raw_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filtered_tokens: Option<Vec<String>>,
}

pub(super) struct Record {
    pub input: Document,
    pub all: Labels,
    pub present: Labels,
}

fn normalize(term: &str) -> String {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
    static START_HAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Script=Han}").unwrap());
    static END_HAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Script=Han}$").unwrap());
    let text = term.nfkc().collect::<String>().to_lowercase();
    let mut normalized = String::new();
    for word in WORD.find_iter(&text).map(|m| m.as_str()) {
        if !normalized.is_empty() && !(END_HAN.is_match(&normalized) && START_HAN.is_match(word)) {
            normalized.push(' ');
        }
        normalized.push_str(word);
    }
    normalized
}

fn labels<'a>(terms: impl Iterator<Item = &'a str>) -> Labels {
    terms.map(normalize).filter(|s| !s.is_empty()).collect()
}

#[derive(Deserialize)]
struct Paper {
    paper_id: Value,
    document: Vec<String>,
    extractive_keyphrases: Vec<String>,
    abstractive_keyphrases: Vec<String>,
}

fn inspec(line: &str) -> Result<Record> {
    let paper: Paper = serde_json::from_str(line)?;
    let id = match paper.paper_id {
        Value::String(id) if !id.trim().is_empty() => id,
        value => value
            .as_i64()
            .filter(|n| n.unsigned_abs() <= MAX_SAFE)
            .context("missing Inspec paper id")?
            .to_string(),
    };
    // Restore PTB brackets so their literal tags never become candidates.
    let raw_text = paper
        .document
        .iter()
        .map(|word| match word.as_str() {
            "-LRB-" => "(",
            "-RRB-" => ")",
            "-LSB-" => "[",
            "-RSB-" => "]",
            "-LCB-" => "{",
            "-RCB-" => "}",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" ");
    let present = labels(paper.extractive_keyphrases.iter().map(String::as_str));
    let mut all = labels(paper.abstractive_keyphrases.iter().map(String::as_str));
    all.extend(present.iter().cloned());
    Ok(Record {
        input: Document {
            doc_id: format!("inspec-{id}"),
            raw_text,
            filtered_tokens: None,
        },
        all,
        present,
    })
}

fn csl(line: &str, index: usize) -> Result<Record> {
    let mut parts = line.split('\t');
    let (Some("to keywords"), Some(body), Some(tags), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        anyhow::bail!("unexpected CSL record");
    };
    let all = labels(tags.split('_'));
    let normalized = normalize(body);
    let present = all
        .iter()
        .filter(|s| normalized.contains(s.as_str()))
        .cloned()
        .collect();
    Ok(Record {
        input: Document {
            doc_id: format!("csl-{index}"),
            raw_text: body.into(),
            filtered_tokens: None,
        },
        all,
        present,
    })
}

pub(super) fn load_corpus(language: &str, data: &str) -> Result<Vec<Record>> {
    let mut seen = HashSet::new();
    let mut records = vec![];
    for (i, line) in data.trim_end().lines().enumerate() {
        let record = match language {
            "zh" => csl(line, i + 1),
            "en" => inspec(line),
            _ => anyhow::bail!("expected zh or en"),
        }
        .with_context(|| format!("{language} record {}", i + 1))?;
        ensure!(
            !record.input.raw_text.is_empty()
                && !record.all.is_empty()
                && seen.insert(record.input.doc_id.clone()),
            "invalid document or reference"
        );
        records.push(record);
    }
    ensure!(!records.is_empty(), "empty corpus");
    Ok(records)
}

fn units(term: &str) -> HashSet<&str> {
    // Each Han character counts once, as does each non-Han alphanumeric word.
    static UNIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\p{Script=Han}|[[\p{L}\p{N}]--\p{Script=Han}]+").unwrap());
    UNIT.find_iter(term).map(|m| m.as_str()).collect()
}

fn measure(rows: &[Value], records: &[Record], k: usize) -> Result<(Value, Scores)> {
    ensure!(
        !records.is_empty() && k > 0,
        "expected references and a positive rank cutoff"
    );
    let mut predictions: HashMap<_, Vec<&Value>> = records
        .iter()
        .map(|r| (r.input.doc_id.as_str(), Vec::new()))
        .collect();
    for row in rows {
        if row["scope"] == "project" {
            continue;
        }
        let list = row["doc_id"]
            .as_str()
            .and_then(|id| predictions.get_mut(id))
            .context("unmatched document")?;
        ensure!(
            row["rank"] == list.len() + 1 && row["score"].as_f64().is_some_and(f64::is_finite),
            "rank gap or nonfinite score"
        );
        list.push(row);
    }
    let mut scores = Vec::with_capacity(records.len());
    let (mut eligible, mut hits, mut predicted, mut covered, mut pairs, mut steps) =
        (0usize, 0, 0, 0, 0usize, 0usize);
    let (mut precision, mut recall, mut present_f1, mut overlap, mut redundancy) =
        (0., 0., 0., 0., 0.);
    for r in records {
        let id = &r.input.doc_id;
        let list = &predictions[id.as_str()];
        let top = &list[..list.len().min(k)];
        let keys = top
            .iter()
            .map(|row| {
                let term = row["keyword"]
                    .as_str()
                    .or_else(|| row["term"].as_str())
                    .context("missing keyword")?;
                Ok(normalize(term))
            })
            .collect::<Result<Vec<_>>>()?;
        let selected: HashSet<_> = keys.iter().filter(|key| !key.is_empty()).collect();
        let count =
            |gold: &Labels| selected.iter().filter(|term| gold.contains(**term)).count() as f64;
        let n = count(&r.all);
        scores.push((id.clone(), 2. * n / (k + r.all.len()) as f64));
        precision += n / k as f64;
        recall += n / r.all.len() as f64;
        hits += usize::from(n > 0.);
        predicted += keys.len();
        covered += usize::from(!top.is_empty());
        if !r.present.is_empty() {
            eligible += 1;
            present_f1 += 2. * count(&r.present) / (k + r.present.len()) as f64;
        }
        let sets = keys.iter().map(|key| units(key)).collect::<Vec<_>>();
        for i in 1..sets.len() {
            for previous in &sets[..i] {
                let common = previous.intersection(&sets[i]).count();
                overlap += common as f64 / (previous.len() + sets[i].len() - common).max(1) as f64;
                pairs += 1;
            }
            if let Some(similarity) = top[i]["max_similarity"].as_f64() {
                redundancy += similarity;
                steps += 1;
            }
        }
    }
    let docs = records.len() as f64;
    let mean = |sum: f64, count: usize| {
        if count > 0 {
            Some(sum / count as f64)
        } else {
            None
        }
    };
    let result = json!({
        "docs": records.len(), "eligible": eligible, "meanReturned": predicted as f64 / docs, "coverage": covered as f64 / docs,
        "hitRate": hits as f64 / docs, "precision": precision / docs, "recall": recall / docs,
        "f1": scores.iter().map(|(_, score)| score).sum::<f64>() / docs,
        "presentF1": mean(present_f1, eligible),
        "lexicalOverlap": mean(overlap, pairs),
        "meanMaxCosine": mean(redundancy, steps)
    });
    Ok((result, scores))
}

// Descriptive 95% interval assuming independent documents. Pair by id before
// averaging differences and never treat the two methods as independent samples.
fn paired_f1(current: &Scores, baseline: &Scores) -> Result<Value> {
    ensure!(
        !current.is_empty() && current.len() == baseline.len(),
        "mismatched samples"
    );
    let base: HashMap<_, _> = baseline.iter().map(|(id, value)| (id, *value)).collect();
    let diffs = current
        .iter()
        .map(|(id, value)| Ok(value - base.get(id).context("mismatched documents")?))
        .collect::<Result<Vec<_>>>()?;
    let n = diffs.len() as f64;
    let delta = diffs.iter().sum::<f64>() / n;
    ensure!(delta.is_finite(), "invalid document scores");
    let interval = (diffs.len() > 1).then(|| {
        let ss = diffs.iter().map(|x| (x - delta).powi(2)).sum::<f64>();
        let width = 1.96 * (ss / (n * (n - 1.))).sqrt();
        [delta - width, delta + width]
    });
    Ok(json!({
        "delta": delta, "normal95":interval,
        "improved": diffs.iter().filter(|&&d| d > 0.).count(),
        "worsened": diffs.iter().filter(|&&d| d < 0.).count()
    }))
}

#[derive(Default)]
pub(super) struct Baseline(Option<Scores>);

impl Baseline {
    pub fn quality(&mut self, rows: &[Value], records: &[Record]) -> Result<Value> {
        let (at5, _) = measure(rows, records, 5)?;
        let (at10, scores) = measure(rows, records, 10)?;
        let mut result = json!({"at5":at5, "at10":at10});
        match &self.0 {
            Some(reference) => result["pairedAt10"] = paired_f1(&scores, reference)?,
            None => self.0 = Some(scores),
        }
        Ok(result)
    }
}

pub(super) fn median(mut samples: Vec<f64>) -> Result<f64> {
    ensure!(
        !samples.is_empty() && samples.iter().all(|x| x.is_finite()),
        "expected finite timing samples"
    );
    samples.sort_by(f64::total_cmp);
    let i = samples.len() / 2;
    Ok(if samples.len().is_multiple_of(2) {
        (samples[i - 1] + samples[i]) * 0.5
    } else {
        samples[i]
    })
}

#[cfg(test)]
#[path = "metrics_tests.rs"]
mod tests;
