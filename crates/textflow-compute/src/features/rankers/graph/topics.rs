//! TopicRank and MultipartiteRank share lexical clusters and position weights.
use super::*;
use std::collections::BinaryHeap;

fn shortlist(doc: &Document, cfg: &AnalysisTuning) -> Vec<Candidate> {
    let mut list = doc.candidates(cfg, |_| true);
    let order = |c: &Candidate| {
        (
            Reverse(c.count),
            c.first,
            Reverse(terms(&c.key).len()),
            c.key,
        )
    };
    if list.len() > MAX_TOPICAL {
        list.select_nth_unstable_by_key(MAX_TOPICAL, order);
        list.truncate(MAX_TOPICAL);
    }
    // Cluster ids follow first occurrence. The lowest member is the topic's
    // representative, with the longer span preferred on a shared start.
    list.sort_unstable_by_key(|c| (c.first, Reverse(terms(&c.key).len()), c.key));
    list
}

fn similarity(left: &Phrase, right: &Phrase) -> f64 {
    let a = terms(left);
    let b = terms(right);
    let shared = a.iter().filter(|id| b.contains(id)).count();
    shared as f64 / (a.len() + b.len() - shared) as f64
}

fn clusters(items: &[Candidate], control: &RunControl) -> Result<Vec<Vec<usize>>> {
    let n = items.len();
    let mut groups: Vec<_> = (0..n).map(|i| vec![i]).collect();
    let mut matrix = vec![0.; n * n];
    let mut heap = BinaryHeap::new();
    // Positive finite similarities have the same bit order as their f64
    // order. Cluster sizes invalidate stale heap entries after each merge.
    for i in 0..n {
        for j in i + 1..n {
            let value = similarity(&items[i].key, &items[j].key);
            matrix[i * n + j] = value;
            matrix[j * n + i] = value;
            if value >= OVERLAP {
                heap.push((value.to_bits(), Reverse((i, j, 1, 1))));
            }
        }
    }
    while let Some((_, Reverse((i, j, a, b)))) = heap.pop() {
        if groups[i].len() != a || groups[j].len() != b {
            continue;
        }
        control.check()?;
        let removed = std::mem::take(&mut groups[j]);
        groups[i].extend(removed);
        for k in 0..n {
            if k == i || groups[k].is_empty() {
                continue;
            }
            // Average linkage, including zero similarities from the two
            // original clusters. An overlap chain must not join all topics.
            let value =
                (a as f64 * matrix[i * n + k] + b as f64 * matrix[j * n + k]) / (a + b) as f64;
            matrix[i * n + k] = value;
            matrix[k * n + i] = value;
            if value >= OVERLAP {
                let (l, r) = (i.min(k), i.max(k));
                heap.push((
                    value.to_bits(),
                    Reverse((l, r, groups[l].len(), groups[r].len())),
                ));
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    Ok(groups)
}

// Sampling by occurrence index keeps the first and last positions even in
// very long documents. Equal-sized samples have equal total influence only
// when their original counts also match.
struct Positions {
    seen: usize,
    count: usize,
    values: Vec<usize>,
}

impl Positions {
    fn push(&mut self, pos: usize) {
        let n = self.count.min(MAX_POSITIONS);
        if self.values.len() < n && self.seen == self.values.len() * (self.count - 1) / (n - 1) {
            self.values.push(pos);
        }
        self.seen += 1;
    }

    fn weight(&self, other: &Self, window: usize) -> f64 {
        let mut total = 0.;
        if window == 0 {
            for &x in &self.values {
                for &y in &other.values {
                    total += 1. / x.abs_diff(y).max(1) as f64;
                }
            }
        } else {
            let mut start = 0usize;
            for &x in &self.values {
                while start < other.values.len() && other.values[start] + window <= x {
                    start += 1;
                }
                for &y in &other.values[start..] {
                    if y >= x + window {
                        break;
                    }
                    total += 1. / x.abs_diff(y).max(1) as f64;
                }
            }
        }
        total * self.count as f64 / self.values.len() as f64 * other.count as f64
            / other.values.len() as f64
    }
}

fn positions(
    doc: &Document,
    items: &[Candidate],
    _tokens: &[String],
    gaps: &[bool],
    control: &RunControl,
) -> Result<Vec<Positions>> {
    let mut repeated = foldhash::HashMap::default();
    let mut offsets = Vec::with_capacity(items.len());
    for (id, c) in items.iter().enumerate() {
        let values = if c.count == 1 {
            vec![c.first]
        } else {
            repeated.insert(c.key, id);
            Vec::with_capacity(c.count.min(MAX_POSITIONS))
        };
        offsets.push(Positions {
            seen: 0,
            count: c.count,
            values,
        });
    }
    if repeated.is_empty() {
        return Ok(offsets);
    }
    let (mut a, mut b) = (GAP, GAP);
    for (index, &id) in doc.stream_ids.iter().enumerate() {
        if index.is_multiple_of(512) {
            control.check()?;
        }
        if gaps.get(index).copied().unwrap_or(false) || id == b {
            (a, b) = (GAP, GAP);
        }
        if id != GAP {
            for key in [[id, GAP, GAP], [b, id, GAP], [a, b, id]] {
                if let Some(&target) = repeated.get(&key) {
                    offsets[target].push(index + 2 - terms(&key).len());
                }
            }
        }
        (a, b) = (b, id);
    }
    debug_assert!(offsets.iter().all(
        |s| s.values.len() == s.count.min(MAX_POSITIONS) && (s.count == 1 || s.seen == s.count)
    ));
    Ok(offsets)
}

fn graph(
    items: &[Candidate],
    groups: &[Vec<usize>],
    positions: &[Positions],
    multipartite: bool,
    window: usize,
    control: &RunControl,
) -> Result<Edges> {
    let n = if multipartite {
        items.len()
    } else {
        groups.len()
    };
    let mut edges = vec![Vec::new(); n];
    for (i, group) in groups.iter().enumerate() {
        control.check()?;
        for (j, other) in groups.iter().enumerate().skip(i + 1) {
            let mut sum = 0.;
            for &a in group {
                let mut incoming = 0.;
                for &b in other {
                    let weight = positions[a].weight(&positions[b], window);
                    // Zero-weight rows would divide by zero in PageRank.
                    // Isolated vertices restart through the regular prior.
                    if weight == 0. {
                        continue;
                    }
                    if multipartite {
                        edges[a].push((b, weight));
                        edges[b].push((a, weight));
                    } else {
                        incoming += weight;
                    }
                }
                sum += incoming;
            }
            if !multipartite && sum > 0. {
                edges[i].push((j, sum));
                edges[j].push((i, sum));
            }
        }
    }
    if multipartite {
        // Boudin (2018), eq. 2. Arcs i -> j are initially symmetric. For
        // each i, aggregate the base weights of the other members of j's
        // partition before changing only the arc into its representative.
        let mut representative = vec![0; n];
        for group in groups {
            for &id in group {
                representative[id] = group[0];
            }
        }
        let mut siblings = vec![0.; n];
        for (source, row) in edges.iter_mut().enumerate() {
            siblings.fill(0.);
            for &(target, weight) in row.iter() {
                if representative[target] != target {
                    siblings[representative[target]] += weight;
                }
            }
            let bias = BOOST * (1. / items[source].first as f64).exp();
            for (target, weight) in row {
                *weight += bias * siblings[*target];
            }
        }
    }
    Ok(edges)
}

pub(super) fn rank(
    doc: &Document,
    tokens: &[String],
    gaps: &[bool],
    multipartite: bool,
    cfg: &AnalysisTuning,
    control: &RunControl,
) -> Result<Vec<(Candidate, f64)>> {
    let items = shortlist(doc, cfg);
    if items.is_empty() {
        return Ok(vec![]);
    }
    let groups = clusters(&items, control)?;
    let offsets = positions(doc, &items, tokens, gaps, control)?;
    let edges = graph(
        &items,
        &groups,
        &offsets,
        multipartite,
        cfg.rank_window,
        control,
    )?;
    let prior = vec![1.; edges.len()];
    let scores = page_rank(edges, prior, cfg, control)?;
    Ok(scores
        .into_iter()
        .enumerate()
        .map(|(i, score)| {
            let representative = if multipartite { i } else { groups[i][0] };
            (items[representative], score)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(a: usize, b: usize, first: usize) -> Candidate {
        Candidate {
            key: [a, b, GAP],
            first,
            count: 1,
        }
    }

    #[test]
    fn average_linkage_does_not_follow_a_single_overlapping_word_chain() {
        let items = [item(0, 1, 1), item(1, 2, 3), item(2, 3, 5)];
        assert_eq!(
            clusters(&items, &RunControl::default()).unwrap(),
            [vec![0, 1], vec![2]]
        );
    }

    #[test]
    fn multipartite_boost_is_directed_and_excludes_the_same_topic() {
        let items = [item(0, 1, 1), item(2, 3, 3), item(2, 4, 6)];
        let groups = [vec![0], vec![1, 2]];
        let offsets = items.map(|c| Positions {
            seen: 1,
            count: 1,
            values: vec![c.first],
        });
        let control = RunControl::default();
        let topic = graph(&items, &groups, &offsets, false, 0, &control).unwrap();
        assert_eq!(topic[0], vec![(1, 0.7)]);
        assert_eq!(topic[1], vec![(0, 0.7)]);
        let edges = graph(&items, &groups, &offsets, true, 0, &control).unwrap();
        let expected = 0.5 + BOOST * std::f64::consts::E * 0.2;
        assert!((edges[0][0].1 - expected).abs() < 1e-12);
        assert_eq!(edges[0][1], (2, 0.2));
        assert_eq!(edges[1], vec![(0, 0.5)]);
        assert_eq!(edges[2], vec![(0, 0.2)]);
    }

    #[test]
    fn occurrences_do_not_cross_boundaries_during_position_sampling() {
        let words = ["solar", "cell", "solar", "cell", "solar", "cell"].map(String::from);
        let gaps = [false, false, true, true, true, false];
        let control = RunControl::default();
        let doc = Document::scan(
            &words,
            &gaps,
            KeywordMethod::TopicRank,
            &AnalysisTuning::default(),
            &control,
        )
        .unwrap();
        let list = shortlist(&doc, &AnalysisTuning::default());
        let pos = positions(&doc, &list, &words, &gaps, &control).unwrap();
        let i = list.iter().position(|c| c.key == [0, 1, GAP]).unwrap();
        assert_eq!(pos[i].values, [1, 5]);
    }

    #[test]
    fn repeated_nouns_never_borrow_positions_from_a_reporting_verb() {
        let words = ["本文", "研究", "交通", "的", "研究", "与", "研究"].map(String::from);
        let control = RunControl::default();
        let doc = Document::scan(
            &words,
            &[],
            KeywordMethod::TopicRank,
            &AnalysisTuning::default(),
            &control,
        )
        .unwrap();
        let list = shortlist(&doc, &AnalysisTuning::default());
        let pos = positions(&doc, &list, &words, &[], &control).unwrap();
        let i = list
            .iter()
            .position(|c| doc.render(&c.key) == "研究")
            .unwrap();
        assert_eq!(pos[i].values, [5, 7]);
    }

    #[test]
    fn position_sample_preserves_first_and_last_occurrences() {
        let words: Vec<_> = (0..70).map(|_| "Signal".to_owned()).collect();
        let control = RunControl::default();
        let doc = Document::scan(
            &words,
            &[],
            KeywordMethod::TopicRank,
            &AnalysisTuning::default(),
            &control,
        )
        .unwrap();
        let list = shortlist(&doc, &AnalysisTuning::default());
        let pos = positions(&doc, &list, &words, &[], &control).unwrap();
        assert_eq!(pos.len(), 1);
        assert_eq!(pos[0].values.len(), MAX_POSITIONS);
        assert_eq!(pos[0].values.first(), Some(&1));
        assert_eq!(pos[0].values.last(), Some(&70));
        assert!(pos[0].values.windows(2).all(|w| w[1] > w[0]));
    }

    #[test]
    fn long_repeated_terms_bound_both_sample_size_and_graph_size() {
        let types = MAX_TOPICAL + 1;
        let repeats = MAX_POSITIONS * 3;
        let words: Vec<_> = (0..types * repeats)
            .flat_map(|i| [format!("term{}", i % types), ".".into()])
            .collect();
        let control = RunControl::default();
        let doc = Document::scan(
            &words,
            &[],
            KeywordMethod::TopicRank,
            &AnalysisTuning::default(),
            &control,
        )
        .unwrap();
        let list = shortlist(&doc, &AnalysisTuning::default());
        assert_eq!(list.len(), MAX_TOPICAL);
        let offsets = positions(&doc, &list, &words, &[], &control).unwrap();
        for (i, pos) in offsets.iter().enumerate() {
            assert_eq!(pos.values.len(), MAX_POSITIONS);
            assert_eq!(pos.values[0], i * 2 + 1);
            assert_eq!(
                pos.values[MAX_POSITIONS - 1],
                ((repeats - 1) * types + i) * 2 + 1
            );
        }
        let sample = |i: usize| Positions {
            values: offsets[i].values.clone(),
            count: MAX_POSITIONS,
            seen: MAX_POSITIONS,
        };
        let expected = 9. * sample(0).weight(&sample(1), 0);
        assert!((offsets[0].weight(&offsets[1], 0) - expected).abs() < 1e-12);
        let groups = clusters(&list, &control).unwrap();
        let edges = graph(&list, &groups, &offsets, true, 0, &control).unwrap();
        assert_eq!(edges.len(), MAX_TOPICAL);
        assert!(edges.iter().all(|row| row.len() == MAX_TOPICAL - 1));
    }
}
