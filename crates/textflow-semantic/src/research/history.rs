//! Independently bounded chronological windows. Scores shared by all
//! document kinds, earlier papers and earlier patents are evaluated once.
use super::{Data, Kind, emit};
use crate::{Output, Progress, index::Hit};
use anyhow::Result;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::BinaryHeap};

type Dated = (i64, usize);

struct Timeline {
    all: Vec<Dated>,
    papers: Vec<Dated>,
    patents: Vec<Dated>,
}

struct Past<'a> {
    rows: &'a [Dated],
    capped: bool,
}

impl<'a> Past<'a> {
    fn new(items: &'a [Dated], year: i64, limit: usize) -> Self {
        let end = items.partition_point(|&(y, _)| y < year);
        Self {
            rows: &items[end.saturating_sub(limit)..end],
            capped: end > limit,
        }
    }
}

#[derive(Default)]
struct Links {
    earlier: Option<Hit>,
    papers: BinaryHeap<Reverse<Hit>>,
    route: Option<Hit>,
    first: Option<Hit>,
    second: Option<Hit>,
}

impl Links {
    fn observe(&mut self, data: &Data<'_, '_>, hit: Hit, novelty: bool, patent: bool) {
        if novelty && self.earlier.is_none_or(|v| hit > v) {
            self.earlier = Some(hit);
        }
        if !patent || hit.score < data.options.min_similarity {
            return;
        }
        match data.kinds[hit.index()] {
            Kind::Other => (),
            Kind::Paper => {
                if self.papers.len() < data.options.top_k {
                    self.papers.push(Reverse(hit));
                } else if let Some(mut last) = self.papers.peek_mut()
                    && hit > last.0
                {
                    *last = Reverse(hit);
                }
            }
            Kind::Patent => {
                if self.route.is_none_or(|v| hit > v) {
                    self.route = Some(hit);
                }
                let Some(group) = data.groups[hit.index()] else {
                    return;
                };
                if self.first.is_none_or(|v| hit > v) {
                    if self
                        .first
                        .is_some_and(|v| data.groups[v.index()] != Some(group))
                    {
                        self.second = self.first;
                    }
                    self.first = Some(hit);
                } else if self
                    .first
                    .is_some_and(|v| data.groups[v.index()] != Some(group))
                    && self.second.is_none_or(|v| hit > v)
                {
                    self.second = Some(hit);
                }
            }
        }
    }
}

fn edge(data: &Data<'_, '_>, id: usize, source: Hit, rank: usize, past: &Past<'_>) -> Value {
    let (a, b) = (&data.records[source.index()], &data.records[id]);
    let (y, z) = (data.years[source.index()].unwrap(), data.years[id].unwrap());
    json!({
        "source_doc_id":a.doc.id,"source_title":a.doc.title,"source_year":y,
        "source_topic_id":data.groups[source.index()],"target_doc_id":b.doc.id,
        "target_title":b.doc.title,"target_year":z,"target_topic_id":data.groups[id],
        "year_gap":z-y,"rank":rank,"similarity":source.score,
        "prior_count":past.rows.len(),"horizon_capped":past.capped,
    })
}

struct Row {
    novelty: Value,
    transfer: Vec<Value>,
    route: Option<Value>,
    convergence: Option<Value>,
    caps: [usize; 3],
    candidates: [u64; 2],
}

fn compare(id: usize, data: &Data<'_, '_>, timeline: &Timeline) -> Result<Row> {
    (data.check)()?;
    let doc = data.records[id].doc;
    let stamp = data.years[id];
    // Invalid years and the year zero sentinel both give an empty prefix.
    let year = stamp.unwrap_or_default();
    let limit = data.options.prior_limit;
    use super::Metric;
    let patent = data.kinds[id] == Kind::Patent && data.metric != Some(Metric::Novelty);
    let transfer_only = data.metric == Some(Metric::Transfer);
    let patents_only = matches!(data.metric, Some(Metric::Routes | Metric::Convergence));
    let all = Past::new(&timeline.all, year, limit);
    let papers = Past::new(&timeline.papers, if patent { year } else { 0 }, limit);
    let patents = Past::new(&timeline.patents, if patent { year } else { 0 }, limit);
    let mut links = Links::default();
    let row = data.matrix[id];
    let mut score = |slice: &[Dated], novelty: bool| -> Result<()> {
        let (pairs, rem) = slice.as_chunks::<2>();
        for (pi, &[(_, ja), (_, jb)]) in pairs.iter().enumerate() {
            if pi % 256 == 0 {
                (data.check)()?;
            }
            let (sa, sb) = row.similarity_2(data.matrix[ja], data.matrix[jb]);
            links.observe(
                data,
                Hit {
                    id: ja as u32,
                    score: sa,
                },
                novelty,
                patent,
            );
            links.observe(
                data,
                Hit {
                    id: jb as u32,
                    score: sb,
                },
                novelty,
                patent,
            );
        }
        if let Some(&(_, j)) = rem.first() {
            links.observe(
                data,
                Hit {
                    id: j as u32,
                    score: row.similarity(data.matrix[j]),
                },
                novelty,
                patent,
            );
        }
        Ok(())
    };
    if transfer_only {
        score(papers.rows, false)?;
    } else if patents_only {
        score(patents.rows, false)?;
    } else {
        score(all.rows, true)?;
    }
    if data.metric.is_none()
        && patent
        && let Some(&first) = all.rows.first()
    {
        // A class-specific window can reach farther into the past, but never
        // excludes a same-class item already in the global window.
        for rows in [papers.rows, patents.rows] {
            let extra = rows.partition_point(|&v| v < first);
            score(&rows[..extra], false)?;
        }
    }
    let best = links.earlier;
    let novelty = if data.needs(Metric::Novelty) {
        json!({
            "doc_id":doc.id,"title":doc.title,"year":stamp,
            "prior_count":all.rows.len(),"earliest_year":all.rows.first().map(|v|v.0),
            "matched_doc_id":best.map(|v|data.records[v.index()].doc.id),
            "matched_year":best.and_then(|v|data.years[v.index()]),
            "similarity":best.map(|v|v.score),"novelty":best.map(|v|1.-v.score as f64),
            "horizon_capped":all.capped,
            "status":if stamp.is_none() {"缺少年份"} else if best.is_none() {"无更早记录"} else {"已比较"}
        })
    } else {
        Value::Null
    };
    let transfer: Vec<_> = links
        .papers
        .into_sorted_vec()
        .into_iter()
        .enumerate()
        .map(|(i, v)| edge(data, id, v.0, i + 1, &papers))
        .collect();
    let route = links.route.map(|v| edge(data, id, v, 1, &patents));
    let convergence = links.first.zip(links.second).map(|(a, b)| {
        json!({
            "doc_id":doc.id,"title":doc.title,"year":stamp,
            "source_doc_a":data.records[a.index()].doc.id,"source_doc_b":data.records[b.index()].doc.id,
            "source_year_a":data.years[a.index()],"source_year_b":data.years[b.index()],
            "topic_a":data.groups[a.index()],"topic_b":data.groups[b.index()],
            "similarity_a":a.score,"similarity_b":b.score,"bridge_similarity":b.score,
            "source_distance":1.-data.matrix[a.index()].similarity(data.matrix[b.index()]) as f64,
            "prior_count":patents.rows.len(),"horizon_capped":patents.capped,
        })
    });
    if !novelty.is_null() {
        data.budget.row("文献新颖度", &novelty)?;
    }
    for v in &transfer {
        data.budget.row("论文与专利关联", v)?;
    }
    if let Some(v) = &route {
        data.budget.row("技术路线候选", v)?;
    }
    if let Some(v) = &convergence {
        data.budget.row("技术融合线索", v)?;
    }
    Ok(Row {
        novelty,
        transfer,
        route,
        convergence,
        candidates: [papers.rows.len() as u64, patents.rows.len() as u64],
        caps: [
            all.capped as usize,
            papers.capped as usize,
            patents.capped as usize,
        ],
    })
}

pub(super) fn measure(
    data: &Data<'_, '_>,
    out: &mut Output,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let mut all: Vec<_> = data
        .years
        .iter()
        .enumerate()
        .filter_map(|(id, y)| y.map(|v| (v, id)))
        .collect();
    all.sort_unstable();
    let collect = |kind| {
        all.iter()
            .copied()
            .filter(|&(_, i)| data.kinds[i] == kind)
            .collect::<Vec<_>>()
    };
    let timeline = Timeline {
        papers: collect(Kind::Paper),
        patents: collect(Kind::Patent),
        all,
    };
    let n = data.records.len();
    let mut novelty = Vec::with_capacity(n);
    let mut transfer = Vec::new();
    let mut routes = Vec::new();
    let mut convergence = Vec::new();
    let mut caps = [0usize; 3];
    let mut pairs = [0u64; 2];
    for start in (0..n).step_by(256) {
        (data.check)()?;
        progress(0.1 + 0.5 * start as f32 / n as f32, "对照更早文献和专利");
        let rows: Vec<_> = (start..(start + 256).min(n))
            .into_par_iter()
            .map(|id| compare(id, data, &timeline))
            .collect::<Result<_>>()?;
        for row in rows {
            for (n, incr) in pairs.iter_mut().zip(row.candidates) {
                *n += incr;
            }
            if !row.novelty.is_null() {
                novelty.push(row.novelty);
            }
            transfer.extend(row.transfer);
            routes.extend(row.route);
            convergence.extend(row.convergence);
            for (n, incr) in caps.iter_mut().zip(row.caps) {
                *n += incr;
            }
        }
    }
    out.details["history"] = json!({
        "strictly_earlier_years":true,"prior_limit_per_kind":data.options.prior_limit,
        "route_hits":routes.len(),
        "paper_candidates":pairs[0],"patent_candidates":pairs[1],
        "dated_papers":timeline.papers.len(),"dated_patents":timeline.patents.len(),
        "novelty_capped":caps[0],"papers_capped":caps[1],"patents_capped":caps[2],
        "tie_break":"input_order","threshold_applies_to":["transfer","routes","convergence"],
    });
    use super::Metric;
    if data.needs(Metric::Novelty) {
        emit(out, "novelty", novelty);
    }
    if data.needs(Metric::Transfer) {
        emit(out, "transfer", transfer);
    }
    if data.needs(Metric::Routes) {
        emit(out, "routes", routes);
    }
    if data.needs(Metric::Convergence) {
        emit(out, "convergence", convergence);
    }
    Ok(())
}
