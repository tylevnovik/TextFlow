//! A frozen request can contain several dictionary selections. Keep one
//! ordered copy of each source table and address its entries by range.
//! Runtime offsets are local to the request. The incremental identity must
//! depend only on the selected rule contents, in their actual application order.
use crate::{Options, Rule};
use anyhow::{Result, ensure};
use serde::{Serialize, Serializer};

impl Options {
    pub(crate) fn validate_dictionary(&self, count: usize) -> Result<()> {
        let mut end = 0;
        if let Some(spans) = &self.dictionary_spans {
            for span in spans {
                ensure!(
                    span.start >= end && !span.is_empty() && span.end <= count,
                    "词表范围必须按快照顺序排列，且不能重叠、越界或包含空区间"
                );
                end = span.end;
            }
        }
        Ok(())
    }

    pub(crate) fn selected_rules<'a>(
        &'a self,
        rules: &'a [Rule],
    ) -> impl Iterator<Item = (usize, &'a Rule)> {
        let all = self.dictionary_spans.is_none().then_some(0..rules.len());
        all.into_iter()
            .chain(self.dictionary_spans.iter().flatten().cloned())
            .flat_map(|span| span.map(|index| (index, &rules[index])))
    }

    pub(crate) fn scoped_digest(&self, rules: &[Rule]) -> Result<Option<String>> {
        struct Selected<'a>(&'a Options, &'a [Rule]);
        impl Serialize for Selected<'_> {
            fn serialize<S: Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.collect_seq(self.0.selected_rules(self.1).map(|(_, rule)| rule))
            }
        }
        if self.dictionary_spans.is_none() {
            return Ok(None);
        }
        self.validate_dictionary(rules.len())?;
        crate::snapshot::record(&Selected(self, rules), std::io::sink()).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assignments_are_ordered_and_digest_the_contents_not_the_storage_offsets() -> Result<()> {
        let pool: Vec<Rule> = serde_json::from_value(json!([
          {"id":"not-used","kind":"stopwords","source":"x"},
          {"id":"early","kind":"synonym_map","source":"y","target":"early"},
          {"id":"not-used-2","kind":"stopwords","source":"x"},
          {"id":"late","kind":"synonym_map","source":"y","target":"late"}]))?;
        let mut options = Options {
            dictionary_spans: Some(vec![1..2, 3..4]),
            ..Default::default()
        };
        let digest = options.scoped_digest(&pool)?.unwrap();
        let contiguous = [pool[1].clone(), pool[3].clone()];
        assert_eq!(
            digest,
            crate::snapshot::record(&contiguous, std::io::sink())?
        );
        let (prev, next) = (
            options.clone(),
            Options {
                dictionary_spans: Some(vec![0..2, 2..2]),
                ..Default::default()
            },
        );
        assert!(next.scoped_digest(&pool).is_err());
        for spans in [
            vec![1..2, 1..3],
            vec![3..4, 0..1],
            vec![0..1, 2..5],
            vec![2..3, 4..4],
        ] {
            options.dictionary_spans = Some(spans);
            assert!(options.scoped_digest(&pool).is_err());
        }
        options.dictionary_spans = Some(vec![]);
        assert_eq!(options.selected_rules(&pool).count(), 0);
        options.dictionary_spans = None;
        assert_eq!(options.selected_rules(&pool).count(), 4);
        assert!(options.scoped_digest(&pool)?.is_none());
        assert_eq!(
            prev.selected_rules(&pool)
                .map(|(i, _)| i)
                .collect::<Vec<_>>(),
            [1, 3]
        );
        Ok(())
    }

    #[test]
    fn neighboring_scopes_do_not_leak_and_replay_the_original_program() -> Result<()> {
        let mut q: crate::Query = serde_json::from_value(json!({
            "stage":"raw","documents":[{"doc_id":"a","raw_text":"alpha beta both"}],
            "rules":[
              {"kind":"stopwords","source":"both","id":"shared"},
              {"kind":"standard_terms","source":"alpha","target":"left","id":"a1"},
              {"kind":"standard_terms","source":"alpha","target":"right","id":"b1"},
              {"kind":"stopwords","source":"beta","id":"b2"}],
            "options":{"include_tokens":true,"audit":true,"min_term_frequency":1,
                "dictionary_spans":[{"start":0,"end":2}]}
        }))?;
        let mut other = q.options.clone();
        other.dictionary_spans = Some(vec![0..1, 2..4]);
        q.options.text_routes.push(crate::TextRoute {
            name: "right".into(),
            options: other,
            steps: [("tokenize".into(), "other-tokenize".into())].into(),
            outputs: vec![],
        });
        let saved = serde_json::to_vec(&q)?;
        let report = crate::analyze(q)?;
        assert_eq!(
            report.tables.filtered_documents[0].filtered_tokens,
            ["left", "beta"]
        );
        assert_eq!(
            report.tables.view("filtered_documents__2", 1)?.1[0]["filtered_tokens"],
            json!(["right"])
        );
        assert_eq!(report.routes[1].shared_from, None);
        for (route, id) in [(1, "a1"), (2, "b1")] {
            let trace = crate::inspect_document(
                serde_json::from_slice(&saved)?,
                route,
                "a",
                &crate::RunControl::default(),
            )?;
            assert_eq!(trace.rules[0].rule_entry_id, id);
        }
        let mut bad: crate::Query = serde_json::from_slice(&saved)?;
        bad.options.text_routes[0]
            .options
            .dictionary_spans
            .as_mut()
            .unwrap()[0]
            .end = 99;
        assert!(crate::validate_query(&bad).is_err());
        Ok(())
    }
}
