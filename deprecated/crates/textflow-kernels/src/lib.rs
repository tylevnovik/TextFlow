//! CPU kernels independent of the desktop and of the Python runtime.
//! Strings are interned in encounter order. This order is part of the
//! co-occurrence table's contract, including the order of equal-count pairs.
#![forbid(unsafe_code)]
mod pairs;
pub mod phrases;
pub mod runtime;
pub mod similarity;
use foldhash::fast::RandomState;
use indexmap::IndexSet;
use rayon::prelude::*;
use std::{cmp::Reverse, collections::HashMap, sync::Arc};

pub type Document = (String, Option<i64>, Vec<String>);
pub type FrequencyRow = (String, usize, usize, Option<i64>, Option<i64>);
pub type DocumentRow<W = String> = (W, usize, usize);
pub type YearRow<W = String> = (W, i64, usize, usize, usize);
pub type PairRow<W = String> = (W, W, usize);
pub type Tables<W = String> = (
    Vec<FrequencyRow>,
    Vec<DocumentRow<W>>,
    Vec<YearRow<W>>,
    Vec<PairRow<W>>,
);

#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    pub frequency: bool,
    pub by_document: bool,
    pub by_year: bool,
    pub cooccurrence: Option<(usize, usize)>,
}

#[derive(Default)]
struct Counts {
    tokens: usize,
    documents: usize,
    first: Option<i64>,
    last: Option<i64>,
}

impl Counts {
    fn record(&mut self, count: usize, year: Option<i64>) {
        self.tokens += count;
        self.documents += 1;
        if let Some(y) = year {
            self.first = Some(self.first.map_or(y, |v| v.min(y)));
            self.last = Some(self.last.map_or(y, |v| v.max(y)));
        }
    }
}

/// Project a shared filtered corpus into only the tables requested. Each input
/// row has a unique document id, checked by the caller before entering the kernel.
pub fn token_statistics(corpus: Vec<Document>, request: Request) -> Tables {
    statistics(corpus.into_iter(), request)
}

/// One implementation can either consume owned rows as it goes, or borrow
/// their strings when an independent TF-IDF branch is still reading them.
pub fn statistics<D, T, S>(
    corpus: impl ExactSizeIterator<Item = (D, Option<i64>, T)>,
    request: Request,
) -> Tables
where
    D: AsRef<str>,
    T: IntoIterator<Item = S>,
    T::IntoIter: ExactSizeIterator,
    S: AsRef<str> + std::hash::Hash + Eq,
{
    projected(corpus, request, |_, s| s.to_owned())
}

/// Preserve the kernel's dense word IDs when building native result tables.
/// Allocate UTF-8 bytes once per emitted word, even for millions of edges.
/// The Python adapter keeps its owned string API and skips the shared pool.
pub fn shared_statistics<D, T, S>(
    corpus: impl ExactSizeIterator<Item = (D, Option<i64>, T)>,
    request: Request,
) -> Tables<Arc<str>>
where
    D: AsRef<str>,
    T: IntoIterator<Item = S>,
    T::IntoIter: ExactSizeIterator,
    S: AsRef<str> + std::hash::Hash + Eq,
{
    let mut words = Vec::<Option<Arc<str>>>::new();
    projected(corpus, request, |id, term| {
        if id >= words.len() {
            words.resize_with(id + 1, || None);
        }
        words[id].get_or_insert_with(|| Arc::from(term)).clone()
    })
}

fn projected<D, T, S, W: Ord>(
    corpus: impl ExactSizeIterator<Item = (D, Option<i64>, T)>,
    request: Request,
    mut word: impl FnMut(usize, &str) -> W,
) -> Tables<W>
where
    D: AsRef<str>,
    T: IntoIterator<Item = S>,
    T::IntoIter: ExactSizeIterator,
    S: AsRef<str> + std::hash::Hash + Eq,
{
    let mut vocabulary = IndexSet::<S, RandomState>::default();
    let mut totals: Vec<Counts> = Vec::new();
    let mut annual = HashMap::<(usize, i64), Counts, RandomState>::default();
    let mut year_sizes = HashMap::<i64, usize>::new();
    let mut pairs = pairs::Streams::default();
    let mut document_counts = Vec::new();
    let mut doc_ids = Vec::with_capacity(corpus.len());
    let mut local = Vec::<usize>::new();
    let mut active = Vec::new();
    let grouped = request.frequency || request.by_document || request.by_year;
    for (row, (doc_id, year, tokens)) in corpus.enumerate() {
        let tokens = tokens.into_iter();
        if request.by_document {
            doc_ids.push(doc_id);
        }
        if request.by_year
            && let Some(y) = year
        {
            *year_sizes.entry(y).or_default() += tokens.len();
        }
        for token in tokens {
            let (id, new) = vocabulary.insert_full(token);
            if new && request.frequency {
                totals.push(Counts::default());
            }
            if grouped {
                if new {
                    local.push(0);
                }
                if local[id] == 0 {
                    active.push(id);
                }
                local[id] += 1;
            }
            if request.cooccurrence.is_some() {
                pairs.push(id);
            }
        }
        for id in active.drain(..) {
            let count = std::mem::take(&mut local[id]);
            if request.frequency {
                totals[id].record(count, year);
            }
            if request.by_document {
                document_counts.push((id, row, count));
            }
            if request.by_year
                && let Some(y) = year
            {
                annual.entry((id, y)).or_default().record(count, None);
            }
        }
        if request.cooccurrence.is_some() {
            pairs.finish_row();
        }
    }
    drop(active);
    drop(local);
    let mut frequency: Vec<FrequencyRow> = totals
        .into_iter()
        .enumerate()
        .map(|(id, t)| {
            (
                vocabulary[id].as_ref().to_owned(),
                t.tokens,
                t.documents,
                t.first,
                t.last,
            )
        })
        .collect();
    frequency.sort_unstable_by(|a, b| (b.1, b.2).cmp(&(a.1, a.2)).then_with(|| a.0.cmp(&b.0)));
    if document_counts.len() >= 8192 {
        // Compare integer ranks instead of walking UTF-8 strings at every
        // comparison. Both ranks are total orderings, independent of scheduling.
        let rank = |n: usize, items: &dyn Fn(usize, usize) -> std::cmp::Ordering| {
            let mut order = (0..n).collect::<Vec<_>>();
            order.sort_unstable_by(|&a, &b| items(a, b));
            let mut ranks = vec![0; n];
            for (i, id) in order.into_iter().enumerate() {
                ranks[id] = i;
            }
            ranks
        };
        let terms = rank(vocabulary.len(), &|i, j| {
            vocabulary[i].as_ref().cmp(vocabulary[j].as_ref())
        });
        let docs = rank(doc_ids.len(), &|i, j| {
            doc_ids[i].as_ref().cmp(doc_ids[j].as_ref())
        });
        let key = |&(term, row, n): &(usize, usize, usize)| (Reverse(n), terms[term], docs[row]);
        if document_counts.len() >= 32_768 && runtime::threads() > 1 {
            runtime::install(|| document_counts.par_sort_unstable_by_key(key));
        } else {
            document_counts.sort_unstable_by_key(key);
        }
    } else {
        document_counts.sort_unstable_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| vocabulary[a.0].as_ref().cmp(vocabulary[b.0].as_ref()))
                .then_with(|| doc_ids[a.1].as_ref().cmp(doc_ids[b.1].as_ref()))
        });
    }
    let documents = document_counts
        .into_iter()
        .map(|(id, i, count)| (word(id, vocabulary[id].as_ref()), i, count))
        .collect();
    let mut years: Vec<YearRow<W>> = annual
        .into_iter()
        .map(|((id, y), t)| {
            (
                word(id, vocabulary[id].as_ref()),
                y,
                t.tokens,
                t.documents,
                year_sizes[&y],
            )
        })
        .collect();
    years.sort_unstable_by(|a, b| {
        (b.2, b.3)
            .cmp(&(a.2, a.3))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    let edges = request
        .cooccurrence
        .map(|(width, min)| {
            pairs
                .count(vocabulary.len(), width, min, true)
                .into_iter()
                .map(|((a, b), n)| {
                    (
                        word(a, vocabulary[a].as_ref()),
                        word(b, vocabulary[b].as_ref()),
                        n,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    (frequency, documents, years, edges)
}

#[cfg(feature = "python")]
mod bindings {
    use super::*;
    use pyo3::prelude::*;

    #[pyfunction]
    #[pyo3(signature = (corpus, frequency, by_document, by_year, cooccurrence=None))]
    fn aggregate(
        py: Python<'_>,
        corpus: Vec<Document>,
        frequency: bool,
        by_document: bool,
        by_year: bool,
        cooccurrence: Option<(usize, usize)>,
    ) -> Tables {
        let request = Request {
            frequency,
            by_document,
            by_year,
            cooccurrence,
        };
        py.detach(move || token_statistics(corpus, request))
    }

    #[pyfunction]
    fn csr_top_pairs(
        py: Python<'_>,
        doc_ids: Vec<String>,
        indptr: &[u8],
        indices: &[u8],
        data: &[u8],
        minimum: f64,
        limit: usize,
    ) -> PyResult<Vec<similarity::Pair>> {
        use pyo3::exceptions::PyValueError;
        // Immutable bytes keep the input alive while the GIL is released. No
        // per-element Python boxing or reliance on NumPy's C ABI.
        py.detach(move || {
            if !indptr.len().is_multiple_of(4)
                || !indices.len().is_multiple_of(4)
                || !data.len().is_multiple_of(8)
            {
                return Err(PyValueError::new_err("invalid CSR byte lengths"));
            }
            let numbers = |bytes: &[u8]| {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|w| u32::from_le_bytes(*w) as usize)
                    .collect::<Vec<_>>()
            };
            let weights = data
                .as_chunks::<8>()
                .0
                .iter()
                .map(|w| f64::from_le_bytes(*w))
                .collect::<Vec<_>>();
            similarity::top_pairs(
                &doc_ids,
                &numbers(indptr),
                &numbers(indices),
                &weights,
                minimum,
                limit,
            )
            .map_err(PyValueError::new_err)
        })
    }

    #[pyclass(frozen, module = "textflow_kernels")]
    struct PhraseIndex(phrases::PhraseIndex);

    #[pymethods]
    impl PhraseIndex {
        #[new]
        fn new(py: Python<'_>, sources: Vec<String>) -> PyResult<Self> {
            py.detach(move || phrases::PhraseIndex::new(&sources))
                .map(Self)
                .map_err(pyo3::exceptions::PyValueError::new_err)
        }

        fn candidates(&self, py: Python<'_>, text: &str) -> Vec<usize> {
            py.detach(|| self.0.candidates(text))
        }
    }

    #[pymodule]
    fn textflow_kernels(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add("ABI_VERSION", 1)?;
        m.add_class::<PhraseIndex>()?;
        m.add_function(wrap_pyfunction!(aggregate, m)?)?;
        m.add_function(wrap_pyfunction!(csr_top_pairs, m)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Document> {
        vec![
            (
                "b".into(),
                Some(2024),
                vec!["乙".into(), "甲".into(), "乙".into(), "丙".into()],
            ),
            ("a".into(), None, vec!["甲".into(), "乙".into()]),
            ("c".into(), Some(2020), vec!["丙".into()]),
            ("d".into(), Some(2010), vec![]),
        ]
    }

    #[test]
    fn missing_years_survive_by_document_and_do_not_distort_time() {
        let (freq, docs, years, edges) = token_statistics(
            sample(),
            Request {
                frequency: true,
                by_document: true,
                by_year: true,
                cooccurrence: Some((3, 1)),
            },
        );
        assert_eq!(freq[0], ("乙".into(), 3, 2, Some(2024), Some(2024)));
        assert!(freq.contains(&("丙".into(), 2, 2, Some(2020), Some(2024))));
        assert_eq!(docs[0], ("乙".into(), 0, 2));
        assert_eq!(docs.len(), 6);
        assert_eq!(years[0], ("乙".into(), 2024, 2, 1, 4));
        assert_eq!(years.len(), 4);
        assert_eq!(
            edges,
            vec![
                ("乙".into(), "甲".into(), 3),
                ("乙".into(), "丙".into(), 2),
                ("甲".into(), "丙".into(), 1)
            ]
        );
    }

    #[test]
    fn every_projection_matches_the_combined_pass() {
        let run = |mask: u8| {
            token_statistics(
                sample(),
                Request {
                    frequency: mask & 1 != 0,
                    by_document: mask & 2 != 0,
                    by_year: mask & 4 != 0,
                    cooccurrence: (mask & 8 != 0).then_some((2, 2)),
                },
            )
        };
        let all = run(15);
        for mask in 0..16 {
            let (a, b, c, d) = run(mask);
            assert_eq!(a, if mask & 1 != 0 { all.0.clone() } else { vec![] });
            assert_eq!(b, if mask & 2 != 0 { all.1.clone() } else { vec![] });
            assert_eq!(c, if mask & 4 != 0 { all.2.clone() } else { vec![] });
            assert_eq!(d, if mask & 8 != 0 { all.3.clone() } else { vec![] });
        }
    }

    #[test]
    fn shared_labels_preserve_owned_results_and_span_tables() {
        for mask in 0..16 {
            let req = Request {
                frequency: mask & 1 != 0,
                by_document: mask & 2 != 0,
                by_year: mask & 4 != 0,
                cooccurrence: (mask & 8 != 0).then_some((3, 1)),
            };
            let expected = token_statistics(sample(), req);
            let (frequency, documents, years, edges) = shared_statistics(sample().into_iter(), req);
            if mask == 15 {
                assert!(Arc::ptr_eq(&documents[0].0, &years[0].0));
                assert!(Arc::ptr_eq(&years[0].0, &edges[0].0));
            }
            let owned: Tables = (
                frequency,
                documents
                    .into_iter()
                    .map(|(t, id, n)| (t.to_string(), id, n))
                    .collect(),
                years
                    .into_iter()
                    .map(|(t, y, a, b, c)| (t.to_string(), y, a, b, c))
                    .collect(),
                edges
                    .into_iter()
                    .map(|(a, b, n)| (a.to_string(), b.to_string(), n))
                    .collect(),
            );
            assert_eq!(owned, expected);
        }
    }
    #[test]
    fn first_seen_pair_order_breaks_ties() {
        let result = token_statistics(
            vec![("x".into(), None, vec!["z".into(), "b".into(), "a".into()])],
            Request {
                cooccurrence: Some((2, 1)),
                ..Default::default()
            },
        );
        assert_eq!(
            result.3,
            vec![("z".into(), "b".into(), 1), ("b".into(), "a".into(), 1)]
        );
    }
}
