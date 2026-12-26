//! Opt-in, in-process dictionary reuse for callers submitting independent
//! analysis requests. The caller owns this session and decides its lifetime.
use super::{ProgramCache, Query, Report, RowCache, Rule, RunControl, snapshot};
use anyhow::{Result, ensure};
use serde_json::value::RawValue;
use std::{io, sync::Arc};
use textflow_files::LimitedCopy;

/// One read-only dictionary and at most one compiled program. This does
/// not cache input documents or results. Ordinary analyze() never reads it.
pub struct RuleSession {
    rules: Arc<[Rule]>,
    digest: String,
    // Only retain bytes that we emitted from typed rules. Never use the
    // client's source JSON (it may omit defaults or use a different order).
    encoded: Option<Box<RawValue>>,
    program: ProgramCache,
}

impl RuleSession {
    pub fn new(rules: Arc<[Rule]>) -> Result<Self> {
        for rule in rules.iter().filter(|r| r.enabled) {
            ensure!(
                !rule.source.trim().is_empty(),
                "词条不能为空，编号 {}",
                rule.id
            );
        }
        let mut serialized = LimitedCopy::new(io::sink(), 16 << 20);
        let digest = snapshot::record(&rules, &mut serialized)?;
        let encoded = serialized
            .take()
            .map(|bytes| -> Result<_> {
                Ok(RawValue::from_string(String::from_utf8(bytes.into_vec())?)?)
            })
            .transpose()?;
        Ok(Self {
            rules,
            digest,
            encoded,
            program: Default::default(),
        })
    }
    /// Digest of the canonical typed rules including default values.
    pub fn dictionary_hash(&self) -> &str {
        &self.digest
    }
    pub fn analyze(&mut self, query: Query) -> Result<Report> {
        self.analyze_cancellable(query, &RunControl::default(), |_, _| {})
    }
    pub fn analyze_cancellable(
        &mut self,
        mut query: Query,
        control: &RunControl,
        progress: impl FnMut(f32, &'static str),
    ) -> Result<Report> {
        ensure!(
            query.rules.is_empty(),
            "使用已加载的词表时，请移除请求中的 rules"
        );
        control.check()?;
        query.rules = self.rules.clone();
        let hashes = snapshot::Digests {
            input: if let Some(raw) = &self.encoded {
                snapshot::record(&query.wire(raw.as_ref()), io::sink())?
            } else {
                snapshot::record(&query, io::sink())?
            },
            dictionary: self.digest.clone(),
        };
        super::run_query(
            query,
            Some(hashes),
            Cache::Program(&mut self.program),
            control,
            progress,
        )
    }
}

pub(super) enum Cache<'a> {
    None,
    Rows(&'a mut dyn RowCache),
    Program(&'a mut ProgramCache),
}
impl<'a> From<Option<&'a mut dyn RowCache>> for Cache<'a> {
    fn from(value: Option<&'a mut dyn RowCache>) -> Self {
        value.map_or(Self::None, Self::Rows)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn both_encodings_keep_the_full_input_digest_and_ordinary_results() -> Result<()> {
        let rules = json!([
            {"kind":"phrase_lexicon","source":"北京 地铁","target":"轨道","id":"中\"文"},
            {"kind":"standard_terms","source":"city","target":"urban","id":"\n\\"}
        ]);
        let mut session = RuleSession::new(serde_json::from_value(rules.clone())?)?;
        assert!(session.encoded.is_some());
        for _ in 0..2 {
            for input in [
                json!({"documents":[{"doc_id":"1","raw_text":"CITY 北京 地铁","metadata":{"field":"引号\"与\\\n"}}]}),
                json!({"stage":"tokens","documents":[{"doc_id":"2","tokens":["city","urban"]}]}),
                json!({"stage":"filtered","documents":[{"doc_id":"3","filtered_tokens":["city","urban"]}]}),
            ] {
                let bound = session.analyze(serde_json::from_value(input.clone())?)?;
                let mut direct = input;
                direct["rules"] = rules.clone();
                let expected = crate::analyze(serde_json::from_value(direct)?)?;
                assert_eq!(bound.input_sha256, expected.input_sha256);
                assert_eq!(to_value(bound.tables)?, to_value(expected.tables)?);
            }
            // Same path as a typed dictionary above the byte budget.
            session.encoded = None;
        }
        Ok(())
    }

    #[test]
    fn a_cancelled_query_never_disables_the_session() -> Result<()> {
        let mut session = RuleSession::new(Arc::from([]))?;
        let control = RunControl::watched();
        control.start();
        let input = json!({"documents":[{"doc_id":"one","raw_text":"blue bird"}]});
        let first = session.analyze_cancellable(
            serde_json::from_value(input.clone())?,
            &control,
            |_, _| {
                control.request_stop();
            },
        );
        assert!(first.is_err_and(|e| e.is::<crate::Stopped>()));
        assert_eq!(
            session.analyze(serde_json::from_value(input)?)?.token_count,
            2
        );
        Ok(())
    }
}
