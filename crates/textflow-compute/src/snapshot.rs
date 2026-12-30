//! Hash the exact canonical JSON while it is written. A Snapshot owns its
//! query so a caller cannot apply a digest to a changed document or rule.
mod compressed;
use crate::{Query, Report, RowCache};
use anyhow::Result;
pub use compressed::SnapshotCache;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{self, BufWriter, Write};
use textflow_kernels::runtime;

struct DigestWriter<W> {
    inner: W,
    hash: Sha256,
}
impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
/// Digest a fully typed input without building a second in-memory JSON tree.
/// Hosts include their own codec/version and ordered port identity.
pub fn fingerprint<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    record(value, io::sink())
}
pub(crate) fn record<T: Serialize + ?Sized>(value: &T, sink: impl Write) -> Result<String> {
    let mut out = DigestWriter {
        inner: sink,
        hash: Sha256::new(),
    };
    {
        let mut buffer = BufWriter::with_capacity(65536, &mut out);
        serde_json::to_writer(&mut buffer, value)?;
        buffer.flush()?;
    }
    let mut digest = String::with_capacity(64);
    for b in out.hash.finalize() {
        use std::fmt::Write;
        write!(digest, "{b:02x}")?;
    }
    Ok(digest)
}

#[derive(Clone)]
pub(crate) struct Digests {
    pub(crate) input: String,
    pub(crate) dictionary: String,
}
pub struct Snapshot {
    query: Query,
    digests: Digests,
}
impl Snapshot {
    /// Stream the request to an optional compressor/file, digesting the
    /// dictionary separately on another worker for incremental reuse.
    pub fn capture(query: Query, sink: impl Write + Send) -> Result<Self> {
        let digests = Self::digests(&query, sink)?;
        Ok(Self { query, digests })
    }

    fn digests(query: &Query, sink: impl Write + Send) -> Result<Digests> {
        let data = || record(query, sink);
        let dictionary = || record(&query.rules, io::sink());
        let (input, dictionary) = if query.rules.len() >= 1024 && runtime::threads() > 1 {
            runtime::install(|| rayon::join(data, dictionary))
        } else {
            (data(), dictionary())
        };
        Ok(Digests {
            input: input?,
            dictionary: dictionary?,
        })
    }
    pub fn dictionary_hash(&self) -> &str {
        &self.digests.dictionary
    }
    pub fn input_sha256(&self) -> &str {
        &self.digests.input
    }
    pub fn analyze(
        self,
        cache: Option<&mut dyn RowCache>,
        progress: impl FnMut(f32, &'static str),
    ) -> Result<Report> {
        self.analyze_cancellable(cache, &crate::RunControl::default(), progress)
    }
    pub fn analyze_cancellable(
        self,
        cache: Option<&mut dyn RowCache>,
        control: &crate::RunControl,
        progress: impl FnMut(f32, &'static str),
    ) -> Result<Report> {
        crate::run_query(
            self.query,
            Some(self.digests),
            cache.into(),
            control,
            progress,
        )
    }

    pub fn analyze_monitored(
        self,
        cache: Option<&mut dyn RowCache>,
        control: &crate::RunControl,
        observe: impl FnMut(crate::AnalysisEvent<'_>),
    ) -> Result<Report> {
        crate::run_monitored(
            self.query,
            Some(self.digests),
            cache.into(),
            control,
            observe,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn hex(bytes: &[u8]) -> String {
        let mut v = String::new();
        for b in bytes {
            use std::fmt::Write;
            write!(v, "{b:02x}").unwrap()
        }
        v
    }
    pub(super) struct Tiny<W>(pub(super) W);
    impl<W: Write> Write for Tiny<W> {
        fn write(&mut self, v: &[u8]) -> io::Result<usize> {
            self.0.write(&v[..v.len().min(17)])
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    #[test]
    fn snapshot_matches_direct_digest_even_with_short_writes() -> Result<()> {
        let words = (0..5012)
            .map(|i| json!({"kind":"stopwords","source":format!("术语{i}"),"id":i.to_string()}))
            .collect::<Vec<_>>();
        let query: Query = serde_json::from_value(
            json!({"stage":"tokens","documents":[{"doc_id":"甲","tokens":["test","术语7"]}],"rules":words}),
        )?;
        let canonical = serde_json::to_vec(&query)?;
        let dictionary = serde_json::to_vec(&query.rules)?;
        let mut bytes = Vec::new();
        let request = Snapshot::capture(query, Tiny(&mut bytes))?;
        assert_eq!(bytes, canonical);
        assert_eq!(request.dictionary_hash(), hex(&Sha256::digest(&dictionary)));
        assert_eq!(request.input_sha256(), hex(&Sha256::digest(&canonical)));
        let direct = crate::analyze(serde_json::from_slice(&bytes)?)?;
        let replay = request.analyze(None, |_, _| {})?;
        assert_eq!(replay.input_sha256, direct.input_sha256);
        assert_eq!(replay.token_count, 1);
        Ok(())
    }
    #[test]
    fn failed_writer_never_returns_a_sealed_request() {
        assert!(Snapshot::capture(Query::default(), &mut [0u8; 1][..]).is_err());
    }
}
