//! Reuse compressed bytes only after checking the complete ordered JSON.
//! This never skips analysis. A separate artifact is still persisted for
//! every run, even if it has the same contents as an earlier one.
use super::{Result, Table, Value, runtime};
use flate2::{Compression, write::GzEncoder};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};
use textflow_files::Sheet;

const MIN_ROWS: usize = 4096;
const LIMIT: usize = 32 << 20;
type Digest = [u8; 32];
type Data = Arc<Vec<u8>>;

#[derive(Default)]
pub(in crate::native::pipeline) struct ArchiveCache {
    project: String,
    previous: HashMap<String, (usize, Digest, Data)>,
    pub(in crate::native::pipeline) hits: usize,
}

impl ArchiveCache {
    pub(in crate::native::pipeline) fn pack(
        &mut self,
        project: &str,
        incremental: bool,
        sheets: &[Sheet<'_>],
    ) -> Result<Vec<Table>> {
        if !incremental || self.project != project {
            self.previous.clear();
            self.project = project.to_owned();
        }
        let encode = |s: &Sheet<'_>| -> Result<(Table, Option<Digest>)> {
            let mut preview = Vec::new();
            for i in 0..s.count.min(50) {
                preview.push(s.row(i)?.into_owned());
            }
            let table = |data| Table {
                key: s.key.to_owned(),
                columns: s.fields.clone(),
                measures: s.measures.clone(),
                sheet_label: Some(s.label.to_owned()),
                audit_owner: None,
                lineage: None,
                count: s.count,
                data,
                preview: Value::Array(preview),
            };
            if s.count >= MIN_ROWS
                && let Some((n, hash, data)) = self.previous.get(s.key)
                && *n == s.count
                && *hash == s.digest()?
            {
                return Ok((table(data.clone()), Some(*hash)));
            }
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            let digest = if s.count >= MIN_ROWS {
                Some(s.write_hashed_json(&mut encoder)?)
            } else {
                s.write_json(&mut encoder)?;
                None
            };
            Ok((table(Arc::new(encoder.finish()?)), digest))
        };
        let encoded = if sheets.iter().map(|s| s.count).sum::<usize>() >= MIN_ROWS
            && runtime::threads() > 1
        {
            runtime::install(|| sheets.par_iter().map(encode).collect::<Result<Vec<_>>>())?
        } else {
            sheets.iter().map(encode).collect::<Result<Vec<_>>>()?
        };
        let mut free = LIMIT;
        let mut next = HashMap::new();
        let mut tables = Vec::with_capacity(encoded.len());
        self.hits = 0;
        for (table, digest) in encoded {
            if let Some(hash) = digest {
                if self
                    .previous
                    .get(&table.key)
                    .is_some_and(|(_, _, old)| Arc::ptr_eq(old, &table.data))
                {
                    self.hits += 1;
                }
                // Count actual capacity, not just the length of the payload.
                let bytes = table.data.capacity();
                if bytes <= free {
                    free -= bytes;
                    next.insert(table.key.clone(), (table.count, hash, table.data.clone()));
                }
            }
            tables.push(table);
        }
        self.previous = next;
        Ok(tables)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    #[test]
    fn a_different_row_count_needs_only_one_ordered_serialization() -> Result<()> {
        use serde::{Serialize, Serializer};
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Probe<'a>(&'a AtomicUsize);
        impl Serialize for Probe<'_> {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                self.0.fetch_add(1, Ordering::Relaxed);
                serde_json::json!({"v":7}).serialize(s)
            }
        }
        let count = AtomicUsize::new(0);
        let mut cache = ArchiveCache::default();
        for n in [MIN_ROWS, MIN_ROWS + 1] {
            let values = (0..n).map(|_| Probe(&count)).collect::<Vec<_>>();
            let sheet = Sheet::typed("result", "结果", &values)?;
            count.store(0, Ordering::Relaxed);
            cache.pack("a", true, &[sheet])?;
            assert_eq!(count.load(Ordering::Relaxed), n + 50);
            assert_eq!(cache.hits, 0);
        }
        Ok(())
    }
    #[test]
    fn reuses_only_exact_bytes_and_never_trusts_the_preview() -> Result<()> {
        let mut cache = ArchiveCache::default();
        let mut rows = (0..MIN_ROWS)
            .map(|i| serde_json::json!({"id":i,"title":"中文"}))
            .collect::<Vec<_>>();
        let run = |cache: &mut ArchiveCache, id: &str, incremental: bool, rows: &[Value]| {
            cache.pack(id, incremental, &[Sheet::json("results", "结果", rows)?])
        };
        let first = run(&mut cache, "p", false, &rows)?;
        assert_eq!(cache.hits, 0);
        let hit = run(&mut cache, "p", true, &rows)?;
        assert_eq!(cache.hits, 1);
        assert!(Arc::ptr_eq(&first[0].data, &hit[0].data));
        rows.last_mut().unwrap()["title"] = "改动".into();
        let next = run(&mut cache, "p", true, &rows)?;
        assert_eq!(cache.hits, 0);
        assert_eq!(first[0].preview, next[0].preview);
        assert_ne!(first[0].data, next[0].data);
        let mut json = Vec::new();
        flate2::read::GzDecoder::new(next[0].data.as_slice()).read_to_end(&mut json)?;
        assert_eq!(json, serde_json::to_vec(&rows)?);
        run(&mut cache, "q", true, &rows)?;
        assert_eq!(cache.hits, 0);
        run(&mut cache, "q", false, &rows)?;
        assert_eq!(cache.hits, 0);
        run(&mut cache, "q", true, &rows[..100])?;
        assert!(cache.previous.is_empty());
        Ok(())
    }
}
