//! Annual changes compare actual observations, without creating artificial
//! vectors for missing years or treating an unavailable baseline as zero.
use super::{Data, Kind, Summary, emit, summarize};
use crate::{Output, cosine};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Default)]
struct Mix {
    papers: Vec<(usize, f64)>,
    patents: Vec<(usize, f64)>,
}

pub(super) fn gap(data: &Data<'_, '_>, out: &mut Output) -> Result<()> {
    let mut counts = BTreeMap::<i64, Mix>::new();
    let (mut papers, mut patents) = (0usize, 0usize);
    for (i, &kind) in data.kinds.iter().enumerate() {
        if i % 512 == 0 {
            (data.check)()?;
        }
        let Some(topic) = data.groups[i] else {
            continue;
        };
        match kind {
            Kind::Paper => {
                papers += 1;
                counts.entry(topic).or_default().papers.push((i, 1.));
            }
            Kind::Patent => {
                patents += 1;
                counts.entry(topic).or_default().patents.push((i, 1.));
            }
            Kind::Other => (),
        }
    }
    let mut rows = Vec::new();
    if papers > 0 && patents > 0 {
        for (topic, mix) in counts {
            (data.check)()?;
            let a = mix.papers.len();
            let b = mix.patents.len();
            // Integer comparison avoids fictitious tiny differences in ratios.
            if a as u128 * patents as u128 <= b as u128 * papers as u128 {
                continue;
            }
            let pa = a as f64 / papers as f64;
            let pb = b as f64 / patents as f64;
            let paper = summarize(data, &mix.papers)?;
            let patent = summarize(data, &mix.patents)?;
            data.budget.push("覆盖差额",&mut rows,json!({
                "topic_id":topic,"papers":a,"patents":b,
                "total_papers":papers,"total_patents":patents,"paper_share":pa,"patent_share":pb,
                "gap_pp":100.*(pa-pb),"expected_patents":pa*patents as f64,
                "paper_doc_id":paper.map(|v|data.records[v.exemplar].doc.id),
                "patent_doc_id":patent.map(|v|data.records[v.exemplar].doc.id),
            }))?;
        }
    }
    out.details["coverage"] = json!({
        "grouped_papers":papers,"grouped_patents":patents,
        "hypothesis":"以论文中各主题占比作为参照，列出专利覆盖占比较低的主题。"
    });
    emit(out, "gaps", rows);
    Ok(())
}

pub(super) fn measure(data: &Data<'_, '_>, out: &mut Output) -> Result<()> {
    let emerging = data.needs(super::Metric::Emerging);
    let shifting = data.needs(super::Metric::Drift);
    let mut buckets = BTreeMap::<(Option<i64>, i64), Vec<(usize, f64)>>::new();
    let mut assigned = BTreeMap::<i64, usize>::new();
    for (id, &year) in data.years.iter().enumerate() {
        if id % 512 == 0 {
            (data.check)()?;
        }
        let Some(year) = year else {
            continue;
        };
        if shifting {
            buckets.entry((None, year)).or_default().push((id, 1.));
        }
        if let Some(topic) = data.groups[id] {
            *assigned.entry(year).or_default() += 1;
            buckets
                .entry((Some(topic), year))
                .or_default()
                .push((id, 1.));
        }
    }
    let mut drift = Vec::new();
    let mut growing = Vec::new();
    let mut baseline_unavailable = 0usize;
    let mut dropped = 0usize;
    let mut last_topic = None;
    let mut previous: Option<(i64, Summary, usize)> = None;
    let mut history = BTreeMap::new();
    let bucket_vec: Vec<_> = buckets.into_iter().collect();
    let summaries: Vec<Option<Summary>> =
        if bucket_vec.len() >= 8 && rayon::current_num_threads() > 1 {
            bucket_vec
                .par_iter()
                .map(|(_, ids)| summarize(data, ids))
                .collect::<Result<_>>()?
        } else {
            bucket_vec
                .iter()
                .map(|(_, ids)| summarize(data, ids))
                .collect::<Result<_>>()?
        };
    for (((topic, year), ids), measured) in bucket_vec.into_iter().zip(summaries) {
        (data.check)()?;
        if topic != last_topic {
            last_topic = topic;
            previous = None;
            history.clear();
        }
        let size = ids.len();
        if emerging && let Some(g) = topic {
            let total = assigned[&year];
            let prior_total: usize = assigned.range(year - 3..year).map(|(_, n)| *n).sum();
            let prior: usize = history.range(year - 3..year).map(|(_, n)| *n).sum();
            if prior_total == 0 {
                baseline_unavailable += 1;
            } else if (size as u128) * (prior_total as u128) > (prior as u128) * (total as u128) {
                let a = size as f64 / total as f64;
                let b = prior as f64 / prior_total as f64;
                data.budget.push(
                    "研究组份额增长",
                    &mut growing,
                    json!({
                        "topic_id":g,"year":year,"documents":size,"prior_documents":prior,
                        "total_documents":total,"prior_total":prior_total,"share":a,"prior_share":b,
                        "baseline_from":year-3,"baseline_to":year-1,
                        "change_pp":100.*(a-b),"new_topic":history.is_empty(),
                        "doc_id":measured.as_ref().map(|v|data.records[v.exemplar].doc.id),
                    }),
                )?;
            }
            history.insert(year, size);
        }
        if !shifting {
            continue;
        }
        let Some(current) = measured else {
            dropped += 1;
            continue;
        };
        if let Some((prev_year, last, count)) = previous {
            let sim = cosine(&last.vector, &current.vector)?;
            data.budget.push("语义漂移",&mut drift,json!({
                "topic_id":topic,"source_year":prev_year,"target_year":year,"year_gap":year-prev_year,
                "source_documents":count,"target_documents":size,
                "source_doc_id":data.records[last.exemplar].doc.id,
                "target_doc_id":data.records[current.exemplar].doc.id,
                "similarity":sim,"drift":1.-f64::from(sim),
            }))?;
        }
        previous = Some((year, current, size));
    }
    out.details["trends"] = json!({
        "grouped_and_dated":assigned.values().sum::<usize>(),
        "missing_prior_baseline":baseline_unavailable,"excluded_zero_centers":dropped,
        "growth_baseline_calendar_years":3,"drift_basis":"consecutive_observed_years",
    });
    if emerging {
        emit(out, "emerging", growing);
    }
    if shifting {
        emit(out, "drift", drift);
    }
    Ok(())
}
