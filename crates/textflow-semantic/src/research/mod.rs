//! Exploratory summaries of a fixed corpus and its metadata. Textual proximity
//! alone cannot establish a citation, an invention or a transfer of knowledge.
mod coverage;
mod history;
mod metric;
pub use metric::Metric;
mod portfolios;
mod trends;

use crate::{Check, Document, Output, Progress, cluster, matrix::Unit};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    pub doc: Document<'a>,
    pub year: Option<i64>,
    pub institution: &'a str,
    pub discipline: &'a str,
    pub kind: &'a str,
    /// Positive ids identify topics or clusters. Preserve explicit noise.
    pub group: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub top_k: usize,
    pub min_similarity: f32,
    pub prior_limit: usize,
    pub cluster_k: usize,
    /// Caller supplied exact overrides. Keys are trimmed, ASCII case folded.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kind_aliases: BTreeMap<String, Kind>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            top_k: 5,
            min_similarity: 0.6,
            prior_limit: 4096,
            cluster_k: 8,
            kind_aliases: BTreeMap::new(),
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        validate_aliases(&self.kind_aliases)?;
        ensure!(
            (1..=128).contains(&self.top_k),
            "科研关联的保留数量须在 1 至 128 之间"
        );
        ensure!(
            (-1.0..=1.0).contains(&self.min_similarity),
            "科研关联的最低相似度须在 -1 至 1 之间"
        );
        ensure!(
            (1..=100_000).contains(&self.prior_limit),
            "前序候选数量须在 1 至 100000 之间"
        );
        ensure!(
            (1..=128).contains(&self.cluster_k),
            "科研分组数量须在 1 至 128 之间"
        );
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Paper,
    Patent,
    Other,
}

fn validate_aliases(map: &BTreeMap<String, Kind>) -> Result<()> {
    ensure!(map.len() <= 256, "文献类型映射最多 256 行");
    for key in map.keys() {
        ensure!(
            !key.is_empty()
                && key.len() <= 512
                && key.trim() == key
                && !key
                    .bytes()
                    .any(|b| b.is_ascii_uppercase() || b.is_ascii_control()),
            "文献类型原值需要去掉首尾空白、英文字母小写且不含控制字符，最多 512 字节"
        );
    }
    Ok(())
}

impl Options {
    pub fn parse_aliases(text: &str) -> Result<BTreeMap<String, Kind>> {
        let mut out = BTreeMap::new();
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            if line.trim().is_empty() {
                continue;
            }
            let Some((key, tag)) = line.rsplit_once('=') else {
                anyhow::bail!("文献类型映射第 {n} 行缺少等号，例如 期刊记录=论文")
            };
            let key = key.trim().to_ascii_lowercase();
            ensure!(!key.is_empty(), "文献类型映射第 {n} 行缺少原值");
            let kind = match tag.trim() {
                "论文" | "paper" => Kind::Paper,
                "专利" | "patent" => Kind::Patent,
                "其他" | "other" => Kind::Other,
                _ => anyhow::bail!("文献类型映射第 {n} 行应选择论文、专利或其他"),
            };
            ensure!(
                out.insert(key, kind).is_none(),
                "文献类型映射第 {n} 行的原值重复"
            );
            ensure!(out.len() <= 256, "文献类型映射最多 256 行");
        }
        validate_aliases(&out)?;
        Ok(out)
    }

    pub fn resolve(&self, value: &str) -> Kind {
        if !self.kind_aliases.is_empty()
            && let Some(&kind) = self.kind_aliases.get(&value.trim().to_ascii_lowercase())
        {
            return kind;
        }
        classify(value)
    }
}

/// Same exact aliases for metadata preflight and study membership.
pub fn classify(kind: &str) -> Kind {
    // Exact aliases only. Substring matching would misclassify e.g. a paper
    // discussing patents. Empty and ambiguous values stay unclassified.
    let trimmed = kind.trim();
    if trimmed.is_empty() {
        return Kind::Other;
    }
    let lowered;
    let key = if trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
        lowered = trimmed.to_ascii_lowercase();
        lowered.as_str()
    } else {
        trimmed
    };
    match key {
        "论文" | "学术论文" | "文献" | "期刊论文" | "会议论文" | "研究论文" | "学位论文"
        | "期刊" | "paper" | "article" | "journal article" | "journal_article"
        | "conference paper" | "review" | "publication" | "literature" | "wos"
        | "web of science" | "scopus" | "cnki" => Kind::Paper,
        "专利" | "发明专利" | "实用新型" | "实用新型专利" | "外观设计" | "外观设计专利"
        | "专利申请" | "发明申请" | "发明授权" | "发明专利申请" | "patent" | "patents"
        | "patent application" | "patent_application" | "granted patent" | "incopat"
        | "inco_pat" | "derwent" => Kind::Patent,
        _ => Kind::Other,
    }
}

struct Data<'s, 'a> {
    records: &'s [Record<'a>],
    options: &'s Options,
    check: &'s Check<'s>,
    metric: Option<Metric>,
    kinds: Vec<Kind>,
    years: Vec<Option<i64>>,
    groups: Vec<Option<i64>>,
    matrix: Vec<Unit<'a>>,
    budget: super::budget::Budget,
}

impl Data<'_, '_> {
    fn needs(&self, m: Metric) -> bool {
        self.metric.is_none_or(|goal| goal == m)
    }
}

struct Summary {
    vector: Vec<f32>,
    exemplar: usize,
    mass: f64,
}

/// Each document has unit mass split equally over its distinct labels.
/// Reject a truly cancelled direction rather than inventing a central document.
fn summarize(data: &Data<'_, '_>, members: &[(usize, f64)]) -> Result<Option<Summary>> {
    if members.is_empty() {
        return Ok(None);
    }
    let mut vector = vec![0.; data.matrix[0].row.len()];
    let mut mass = 0.;
    for (i, &(id, weight)) in members.iter().enumerate() {
        if i % 512 == 0 {
            (data.check)()?;
        }
        for (x, v) in vector.iter_mut().zip(data.matrix[id].iter()) {
            *x += v * weight;
        }
        mass += weight;
    }
    let norm = vector.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm <= 1e-12 * mass {
        return Ok(None);
    }
    let vector: Vec<_> = vector.into_iter().map(|x| (x / norm) as f32).collect();
    let mean = Unit::new(&vector, "分组中心")?;
    let mut exemplar = members[0].0;
    let mut best = f32::NEG_INFINITY;
    for (i, &(id, _)) in members.iter().enumerate() {
        if i % 512 == 0 {
            (data.check)()?;
        }
        let s = mean.similarity(data.matrix[id]);
        if s > best {
            exemplar = id;
            best = s;
        }
    }
    Ok(Some(Summary {
        vector,
        exemplar,
        mass,
    }))
}

fn emit(output: &mut Output, key: &str, rows: Vec<Value>) {
    output.tables.insert(format!("research_{key}"), rows);
}

/// Use dated observations only for chronological comparisons. All retained
/// document links point from strictly earlier records towards later records.
pub fn analyze(
    records: &[Record<'_>],
    options: &Options,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<Output> {
    selected(records, options, None, check, progress)
}

fn selected(
    records: &[Record<'_>],
    options: &Options,
    metric: Option<Metric>,
    check: &Check<'_>,
    progress: &mut Progress<'_>,
) -> Result<Output> {
    check()?;
    options.validate()?;
    progress(0., "检查文献年份、类型和语义向量");
    let budget = super::budget::Budget::new()?;
    let mut ids = HashSet::with_capacity(records.len());
    let dim = records.first().map_or(0, |r| r.doc.vector.len());
    let mut years = Vec::with_capacity(records.len());
    let mut kinds = Vec::with_capacity(records.len());
    for (i, r) in records.iter().enumerate() {
        if i % 256 == 0 {
            check()?;
        }
        let d = r.doc;
        ensure!(
            !d.id.trim().is_empty() && ids.insert(d.id),
            "第 {} 行文档编号缺失或重复",
            i + 1
        );
        ensure!(d.vector.len() == dim, "文档 {} 的向量维数与语料不同", d.id);
        years.push(r.year.filter(|&y| (1..=9999).contains(&y)));
        kinds.push(options.resolve(r.kind));
    }
    drop(ids);
    let matrix: Vec<Unit<'_>> = if records.len() >= 1024 && rayon::current_num_threads() > 1 {
        records
            .par_iter()
            .map(|r| Unit::new(r.doc.vector, r.doc.id))
            .collect::<Result<_>>()?
    } else {
        records
            .iter()
            .map(|r| Unit::new(r.doc.vector, r.doc.id))
            .collect::<Result<_>>()?
    };
    let supplied = metric.is_some() || records.iter().any(|r| r.group.is_some());
    let mut group_audit = json!({"method":"supplied","positive_ids_only":true});
    let groups: Vec<_> = if supplied {
        records.iter().map(|r| r.group.filter(|&g| g > 0)).collect()
    } else {
        progress(0.04, "为科研指标划分语义组");
        let partition = cluster::fit(
            &matrix,
            options.cluster_k,
            cluster::DEFAULT_ITERATIONS,
            check,
        )?;
        group_audit = partition.audit();
        partition
            .labels()
            .into_iter()
            .map(|g| Some(g as i64))
            .collect()
    };
    let mut result = Output {
        details: json!({
            "scope":"exploratory","documents":records.len(),"dimensions":dim,
            "valid_years":years.iter().flatten().count(),
            "first_year":years.iter().flatten().min(),
            "last_year":years.iter().flatten().max(),
            "papers":kinds.iter().filter(|&&v| v==Kind::Paper).count(),
            "patents":kinds.iter().filter(|&&v| v==Kind::Patent).count(),
            "unclassified":kinds.iter().filter(|&&v|v==Kind::Other).count(),
            "grouping":group_audit,"ungrouped":groups.iter().filter(|v|v.is_none()).count(),
            "options":options,
            "interpretation":"文档相似和主题覆盖差异只提供待复核的线索，不能据此判定引用、首创或知识转移。",
        }),
        ..Output::default()
    };
    let data = Data {
        records,
        options,
        check,
        kinds,
        metric,
        years,
        groups,
        matrix,
        budget,
    };
    if metric.is_none_or(Metric::history) {
        history::measure(&data, &mut result, progress)?;
    }
    if data.needs(Metric::Disciplines) {
        progress(0.62, "估计学科距离和研究方向多样性");
        portfolios::measure(&data, &mut result, true)?;
    }
    if data.needs(Metric::Institutions) {
        progress(0.72, "对照机构的语义重心和主题构成");
        portfolios::measure(&data, &mut result, false)?;
    }
    if data.needs(Metric::Gaps) {
        trends::gap(&data, &mut result)?;
    }
    if data.needs(Metric::Emerging) || data.needs(Metric::Drift) {
        progress(0.83, "核对年度语义变化和主题覆盖");
        trends::measure(&data, &mut result)?;
    }
    check()?;
    coverage::explain(&data, &mut result);
    result.details["memory"] = data.budget.audit();
    progress(1., "科研探索指标已计算");
    Ok(result)
}
