//! A sealed and size-bounded copy for projects with large, immutable rule sets.
//! This never reads back a previous run's request, even after a cache miss.
use super::{Digests, Query, Snapshot, record};
use crate::Rule;
use anyhow::Result;
use flate2::{Compression, write::GzEncoder};
use std::{
    io::{self, Write},
    sync::{Arc, Weak},
};
use textflow_files::LimitedCopy;
use textflow_kernels::runtime;

const MAX_REQUEST: usize = 8 << 20;
#[derive(Default)]
pub struct SnapshotCache(Option<CachedRequest>);
struct CachedRequest {
    rules: Weak<[Rule]>,
    remaining: String,
    digests: Digests,
    gzip: Box<[u8]>,
}

impl SnapshotCache {
    /// Returns true only if the exact original request was copied. Callers
    /// entering a different project must drop this per-connection cache.
    pub fn capture(
        &mut self,
        query: Query,
        mut out: impl Write + Send,
    ) -> Result<(Snapshot, bool)> {
        // Enumerate every field. A future input must be included or this
        // destructuring will no longer compile.
        let Query {
            stage,
            documents,
            rules,
            options,
        } = &query;
        let shared = rules.len() >= 1024 && Arc::strong_count(rules) > 1;
        let signature = || record(&(stage, documents, options), io::sink());
        let mut checked = None;
        // A weak handle makes address reuse and Arc::make_mut safe.
        if shared
            && let Some(last) = &self.0
            && last
                .rules
                .upgrade()
                .is_some_and(|old| Arc::ptr_eq(&old, rules))
        {
            let current = signature()?;
            if last.remaining == current {
                out.write_all(&last.gzip)?;
                out.flush()?;
                return Ok((
                    Snapshot {
                        query,
                        digests: last.digests.clone(),
                    },
                    true,
                ));
            }
            checked = Some(current);
        }
        self.0 = None;
        let tee = LimitedCopy::new(out, if shared { MAX_REQUEST } else { 0 });
        let mut encoder = GzEncoder::new(tee, Compression::fast());
        let mut write = || Snapshot::digests(&query, &mut encoder);
        // The canonical request and dictionary already occupy two tasks.
        // Use a third when available, never a second thread pool.
        let (digests, remaining) = if shared && checked.is_none() && runtime::threads() > 2 {
            let (d, h) = runtime::install(|| rayon::join(write, signature));
            (d?, Some(h?))
        } else {
            let digests = write()?;
            if shared && checked.is_none() {
                checked = Some(signature()?)
            }
            (digests, checked)
        };
        let mut sink = encoder.finish()?;
        sink.flush()?;
        if let (Some(remaining), Some(gzip)) = (remaining, sink.take()) {
            self.0 = Some(CachedRequest {
                rules: Arc::downgrade(rules),
                remaining,
                digests: digests.clone(),
                gzip,
            });
        }
        Ok((Snapshot { query, digests }, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, Stage};
    use serde_json::json;
    use std::io::Read;
    #[test]
    fn request_identity_includes_data_order_stage_options_and_shared_rules() -> Result<()> {
        let mut input: Query = serde_json::from_value(json!({
            "stage":"tokens",
            "documents":[{"doc_id":"a","tokens":["x"]},{"doc_id":"b","tokens":["y"]}],
            "rules":(0..1024).map(|i|json!({"kind":"stopwords","source":format!("词{i}"),"id":i.to_string()})).collect::<Vec<_>>()
        }))?;
        let mut cache = SnapshotCache::default();
        let check = |cache: &mut SnapshotCache, q: &Query, expected| -> Result<()> {
            let query = Query {
                documents: q.documents.clone(),
                rules: q.rules.clone(),
                stage: q.stage,
                options: q.options.clone(),
            };
            let mut bytes = Vec::new();
            let (snapshot, reused) = cache.capture(query, super::super::tests::Tiny(&mut bytes))?;
            assert_eq!(reused, expected);
            let mut json_bytes = vec![];
            flate2::read::GzDecoder::new(bytes.as_slice()).read_to_end(&mut json_bytes)?;
            assert_eq!(json_bytes, serde_json::to_vec(q)?);
            assert_eq!(snapshot.input_sha256(), record(q, io::sink())?);
            assert_eq!(snapshot.dictionary_hash(), record(&q.rules, io::sink())?);
            Ok(())
        };
        check(&mut cache, &input, false)?;
        check(&mut cache, &input, true)?;
        input.documents.reverse();
        check(&mut cache, &input, false)?;
        input.documents[0].year = Some(2026);
        check(&mut cache, &input, false)?;
        input.documents.push(Document {
            doc_id: "c".into(),
            ..Default::default()
        });
        check(&mut cache, &input, false)?;
        input.options.similarity = !input.options.similarity;
        check(&mut cache, &input, false)?;
        input.stage = Stage::Filtered;
        check(&mut cache, &input, false)?;
        Arc::make_mut(&mut input.rules)[0].enabled = false;
        check(&mut cache, &input, false)?;
        check(&mut cache, &input, true)?;
        // A newly allocated copy must also go through the normal path.
        input.rules = input.rules.to_vec().into();
        check(&mut cache, &input, false)?;
        let failed = cache.capture(
            Query {
                rules: input.rules.clone(),
                ..input
            },
            &mut [0u8; 1][..],
        );
        assert!(failed.is_err());
        Ok(())
    }
}
