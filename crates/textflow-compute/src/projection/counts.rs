//! Three compatible count tables share a scan. Pair support needs its own
//! post-focus sweep over windows, sentences or documents (associations.rs).
use super::Rows;
use crate::{
    AnalysisTuning, Frequency, Options, Request, Tables, TermDoc, TermYear, prepare::Prepared,
    shared_statistics, tuning::FrequencySort,
};
use std::{collections::HashMap, sync::Arc};

type CountRows = textflow_kernels::Tables<Arc<str>>;

pub(super) struct Plan {
    raw: Request,
    pub focused: Option<Request>,
    keep_tokens: bool,
}
impl Plan {
    pub fn new(options: &Options) -> Self {
        let mut raw = Request {
            frequency: options.frequency,
            by_document: options.term_document,
            by_year: options.term_year,
            cooccurrence: None,
        };
        let focused = options.focus.as_ref().map(|f| f.split(&mut raw));
        let keep_tokens = options.include_tokens
            || options.cooccurrence
            || options.semantic.is_some()
            || options.focus.is_some()
            || options.preview_stages;
        Self {
            raw,
            focused,
            keep_tokens,
        }
    }

    pub fn has_raw(&self) -> bool {
        self.raw.frequency || self.raw.by_document || self.raw.by_year
    }

    pub fn borrowed(&self, docs: &[Prepared]) -> CountRows {
        shared_statistics(
            docs.iter()
                .map(|d| (d.id.as_ref(), d.year, d.tokens.iter().map(String::as_str))),
            self.raw,
        )
    }

    pub fn scan(&self, input: &mut Rows<'_>) -> CountRows {
        if !self.keep_tokens
            && let Rows::Unique(docs) = input
        {
            shared_statistics(
                docs.iter_mut()
                    .map(|d| (d.id.as_ref(), d.year, std::mem::take(&mut d.tokens))),
                self.raw,
            )
        } else {
            self.borrowed(input.view())
        }
    }
}

/// The denominator is the pre-display token total of the relevant stream.
/// Per-year sizes already come from the same scan as their term counts.
pub(super) fn publish(
    (mut freq, mut by_doc, mut years, _): CountRows,
    docs: &[Prepared],
    frequency_total: usize,
    cfg: &AnalysisTuning,
    tables: &mut Tables,
) {
    if cfg.frequency_min_tf > 1 || cfg.frequency_min_df > 1 {
        freq.retain(|(_, tf, df, ..)| *tf >= cfg.frequency_min_tf && *df >= cfg.frequency_min_df);
    }
    // The shared kernel orders both sets by descending frequency, so
    // a streaming cutoff preserves its deterministic tie breakers.
    if cfg.document_min_count > 1 || cfg.document_term_limit > 0 {
        let mut kept = vec![
            0usize;
            if cfg.document_term_limit > 0 {
                docs.len()
            } else {
                0
            }
        ];
        by_doc.retain(|&(_, i, n)| {
            if n < cfg.document_min_count {
                return false;
            }
            if kept.is_empty() {
                return true;
            }
            kept[i] += 1;
            kept[i] <= cfg.document_term_limit
        });
    }
    if cfg.annual_min_tf > 1 || cfg.annual_min_df > 1 || cfg.annual_term_limit > 0 {
        let mut kept = HashMap::<i64, usize>::new();
        years.retain(|&(_, year, tf, df, _)| {
            if tf < cfg.annual_min_tf || df < cfg.annual_min_df {
                return false;
            }
            if cfg.annual_term_limit == 0 {
                return true;
            }
            let seen = kept.entry(year).or_default();
            *seen += 1;
            *seen <= cfg.annual_term_limit
        });
    }
    tables.frequency_table = freq
        .into_iter()
        .map(|(term, tf, df, first_year, last_year)| Frequency {
            word_length: term.chars().count(),
            term,
            tf,
            df,
            first_year,
            last_year,
            ratio: tf as f64 / frequency_total.max(1) as f64,
            avg_per_doc: tf as f64 / df as f64,
            retained_tokens: frequency_total,
            documents_in_scope: docs.len(),
            coverage_ratio: df as f64 / docs.len().max(1) as f64,
        })
        .collect();
    if cfg.frequency_sort != FrequencySort::Total {
        tables.frequency_table.sort_unstable_by(|a, b| {
            match cfg.frequency_sort {
                FrequencySort::Coverage => b.df.cmp(&a.df),
                _ => b.avg_per_doc.total_cmp(&a.avg_per_doc),
            }
            .then_with(|| b.tf.cmp(&a.tf))
            .then_with(|| a.term.cmp(&b.term))
        });
    }
    tables.term_document_table = by_doc
        .into_iter()
        .map(|(term, i, term_count_in_doc)| {
            let d = &docs[i];
            TermDoc {
                term,
                doc_id: d.id.clone(),
                title: d.title.clone(),
                year: d.year,
                source: d.source.clone(),
                term_count_in_doc,
                document_order: i + 1,
            }
        })
        .collect();
    tables.term_year_table = years
        .into_iter()
        .map(|(term, year, tf, df, size)| TermYear {
            term,
            year,
            tf_in_year: tf,
            df_in_year: df,
            ratio_in_year: tf as f64 / size as f64,
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_the_last_stream_preserves_order_and_pre_cutoff_denominators() {
        let mut docs = [
            Prepared {
                id: "a".into(),
                year: Some(2024),
                tokens: ["red", "red", "blue"].map(String::from).into(),
                ..Default::default()
            },
            Prepared {
                id: "b".into(),
                tokens: ["blue", "green"].map(String::from).into(),
                ..Default::default()
            },
        ];
        let o = Options {
            frequency: true,
            term_document: true,
            term_year: true,
            cooccurrence: false,
            ..Default::default()
        };
        let plan = Plan::new(&o);
        let expected = plan.scan(&mut Rows::Shared(&docs));
        let rows = plan.scan(&mut Rows::Unique(&mut docs));
        assert_eq!(rows, expected);
        assert!(docs.iter().all(|d| d.tokens.is_empty()));
        let tuning = AnalysisTuning {
            frequency_min_tf: 2,
            annual_min_tf: 2,
            document_term_limit: 1,
            ..Default::default()
        };
        let mut tables = Tables::default();
        publish(rows, &docs, 5, &tuning, &mut tables);
        assert_eq!(tables.frequency_table.len(), 2);
        assert_eq!(tables.frequency_table[0].ratio, 2. / 5.);
        assert_eq!(tables.term_document_table.len(), 2);
        assert_eq!(tables.term_document_table[1].term.as_ref(), "blue");
        assert_eq!(tables.term_year_table.len(), 1);
        assert_eq!(tables.term_year_table[0].ratio_in_year, 2. / 3.);
    }
}
