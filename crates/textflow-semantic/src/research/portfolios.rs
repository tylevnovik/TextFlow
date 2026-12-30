//! Fractional assignment prevents a multi-labelled record counting as multiple
//! full documents. Exact Rao-style diversity uses a resultant-vector identity
//! independent of the optional top-K table and its approximation level.
use super::{Data, Summary, emit, summarize};
use crate::{IndexKind, Output, index, matrix::Unit};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::json;
use std::collections::BTreeMap;

struct Portfolio<'a> {
    label: &'a str,
    n: usize,
    summary: Summary,
    topics: BTreeMap<i64, f64>,
    topic_mass: f64,
}

fn topic_overlap(a: &Portfolio<'_>, b: &Portfolio<'_>) -> Option<f64> {
    if a.topic_mass == 0. || b.topic_mass == 0. {
        return None;
    }
    let (x, y) = if a.topics.len() < b.topics.len() {
        (a, b)
    } else {
        (b, a)
    };
    let mut sum = 0.;
    for (g, &mass) in &x.topics {
        if let Some(other) = y.topics.get(g) {
            sum += (mass / x.topic_mass).min(other / y.topic_mass);
        }
    }
    Some(sum.clamp(0., 1.))
}

/// D = sum_ij p_i p_j (1 - u_i·u_j) = 1 - ||sum_i p_i u_i||².
/// Includes every labelled group, even when rows show only nearby pairs.
fn diversity(portfolios: &[Portfolio<'_>], mass: f64) -> f64 {
    let mut mean = vec![0.; portfolios[0].summary.vector.len()];
    for p in portfolios {
        let vector = &p.summary.vector;
        let norm = vector
            .iter()
            .map(|&x| f64::from(x).powi(2))
            .sum::<f64>()
            .sqrt();
        let scale = p.summary.mass / (mass * norm);
        for (x, &v) in mean.iter_mut().zip(vector) {
            *x += scale * f64::from(v);
        }
    }
    (1. - mean.iter().map(|x| x * x).sum::<f64>()).clamp(0., 1.)
}

pub(super) fn measure(data: &Data<'_, '_>, out: &mut Output, fields: bool) -> Result<()> {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut with_labels = 0;
    let mut label_buf = Vec::<&str>::new();
    for (id, record) in data.records.iter().enumerate() {
        if id % 512 == 0 {
            (data.check)()?;
        }
        let raw = if fields {
            record.discipline
        } else {
            record.institution
        };
        label_buf.clear();
        label_buf.extend(
            raw.split([';', '；', '|', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        );
        if label_buf.is_empty() {
            continue;
        }
        label_buf.sort_unstable();
        label_buf.dedup();
        with_labels += 1;
        let share = 1. / label_buf.len() as f64;
        for &label in &label_buf {
            groups.entry(label).or_default().push((id, share));
        }
    }
    let dim = data.matrix.first().map_or(0, |v| v.row.len());
    let cost = dim.saturating_mul(size_of::<f32>()).saturating_add(192);
    let _centers = data
        .budget
        .reserve("分组语义重心", groups.len().saturating_mul(cost))?;
    let group_vec: Vec<_> = groups.into_iter().collect();
    let built: Vec<Option<Portfolio<'_>>> =
        if group_vec.len() >= 8 && rayon::current_num_threads() > 1 {
            group_vec
                .into_par_iter()
                .map(|(label, members)| {
                    let Some(summary) = summarize(data, &members)? else {
                        return Ok(None);
                    };
                    let mut topics = BTreeMap::new();
                    let mut topic_mass = 0.;
                    if !fields {
                        for &(id, share) in &members {
                            if let Some(g) = data.groups[id] {
                                *topics.entry(g).or_insert(0.) += share;
                                topic_mass += share;
                            }
                        }
                    }
                    Ok(Some(Portfolio {
                        label,
                        n: members.len(),
                        summary,
                        topics,
                        topic_mass,
                    }))
                })
                .collect::<Result<_>>()?
        } else {
            group_vec
                .into_iter()
                .map(|(label, members)| {
                    let Some(summary) = summarize(data, &members)? else {
                        return Ok(None);
                    };
                    let mut topics = BTreeMap::new();
                    let mut topic_mass = 0.;
                    if !fields {
                        for &(id, share) in &members {
                            if let Some(g) = data.groups[id] {
                                *topics.entry(g).or_insert(0.) += share;
                                topic_mass += share;
                            }
                        }
                    }
                    Ok(Some(Portfolio {
                        label,
                        n: members.len(),
                        summary,
                        topics,
                        topic_mass,
                    }))
                })
                .collect::<Result<_>>()?
        };
    let mut portfolios = Vec::with_capacity(built.len());
    let mut dropped = 0;
    for item in built {
        if let Some(p) = item {
            portfolios.push(p);
        } else {
            dropped += 1;
        }
    }
    let key = if fields {
        "disciplines"
    } else {
        "institutions"
    };
    let count = portfolios.len();
    let mass = portfolios.iter().map(|p| p.summary.mass).sum::<f64>();
    let details = &mut out.details[key];
    *details = json!({
        "labels":count,"labelled_documents":with_labels,"excluded_zero_centers":dropped,
        "effective_mass":mass,"counting":"fractional","link_selection":"symmetric_top_k_union",
    });
    if fields && count > 0 {
        details["rao_semantic_diversity"] = json!(diversity(&portfolios, mass));
    }
    if count < 2 {
        emit(out, key, Vec::new());
        return Ok(());
    }
    let vectors: Vec<_> = portfolios
        .iter()
        .map(|p| Unit::new(&p.summary.vector, p.label))
        .collect::<Result<_>>()?;
    let k = data.options.top_k.min(count - 1);
    let _graph_space = data
        .budget
        .reserve("科研近邻图", index::storage(count, k))?;
    let (graph, audit) = index::build(
        &vectors,
        k,
        IndexKind::Auto,
        &data.budget,
        data.check,
        &mut |_, _| {},
    )?;
    details["index"] = audit;
    let mut rows = Vec::new();
    for (i, targets) in graph.iter().enumerate() {
        (data.check)()?;
        for (rank, hit) in targets.iter().enumerate() {
            let hid = hit.index();
            let id_u = i as u32;
            let other = graph[hid].iter().position(|v| v.id == id_u).map(|r| r + 1);
            if hid < i && other.is_some() {
                continue;
            }
            let (a, b, ra, rb) = if i < hid {
                (&portfolios[i], &portfolios[hid], Some(rank + 1), other)
            } else {
                (&portfolios[hid], &portfolios[i], other, Some(rank + 1))
            };
            let distance = 1. - f64::from(hit.score);
            let mut row = json!({
                "source":a.label,"target":b.label,"source_documents":a.n,"target_documents":b.n,
                "source_doc_id":data.records[a.summary.exemplar].doc.id,
                "target_doc_id":data.records[b.summary.exemplar].doc.id,
                "source_mass":a.summary.mass,"target_mass":b.summary.mass,
                "source_rank":ra,"target_rank":rb,"similarity":hit.score,"distance":distance,
            });
            if fields {
                row["weighted_distance_contribution"] =
                    json!(2. * distance * a.summary.mass * b.summary.mass / (mass * mass));
            } else {
                row["topic_overlap"] = json!(topic_overlap(a, b));
            }
            data.budget.push(
                if fields {
                    "学科距离"
                } else {
                    "机构近邻"
                },
                &mut rows,
                row,
            )?;
        }
    }
    emit(out, key, rows);
    Ok(())
}
