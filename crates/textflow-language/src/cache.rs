//! Content-addressed cache scoped by the caller to a single project. No text,
//! query or model bytes are stored. Values are fixed-width f32 little endian.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use textflow_neural::{Input, PROTOCOL, Prediction};

/// Only keys which this particular full computation has successfully written
/// may be read by its later branches. Persist no run id in project files.
#[derive(Clone, Default)]
pub struct FreshVectors(Arc<Mutex<HashSet<[u8; 32]>>>);

impl FreshVectors {
    /// A damaged run scope cannot grant permission to read a previous run.
    /// The caller records this as a warning and recomputes the requested rows.
    fn keys(&self) -> Result<MutexGuard<'_, HashSet<[u8; 32]>>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("本次全量计算的向量记录不可用，已跳过缓存复用"))
    }
}

pub(super) struct VectorCache {
    db: Connection,
    fresh: Option<FreshVectors>,
    limit: u64,
    paused: Option<&'static str>,
}
const MIB: u64 = 1024 * 1024;
const RESERVE: u64 = 512 * MIB;
const VARIABLE: &str = "TEXTFLOW_VECTOR_CACHE_MIB";
const PAUSED: &str = "向量缓存达到上限或磁盘空间不足，已有向量仍可读取。本次不再写入新向量。";

fn allowance(config: Option<&str>) -> Result<u64> {
    config
        .map_or(Some(1024), |s| s.trim().parse::<u64>().ok())
        .and_then(|n| n.checked_mul(MIB))
        .with_context(|| format!("{VARIABLE} 应为以 MiB 为单位的非负整数"))
}

pub(super) fn key(fingerprint: &str, input: &Input) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"textflow-embeddings-v1");
    h.update(PROTOCOL.to_le_bytes());
    h.update(fingerprint);
    h.update([input.query as u8]);
    h.update(input.text.as_bytes());
    h.finalize().into()
}

type CacheRow = ([u8; 32], Arc<Prediction>);

/// Lend the existing SQLite connection to a single writer after lookups.
/// At most one extra Arc per inferred row is retained, never a vector copy.
/// Busy writers coalesce pending groups; only the final flush may wait for IO.
pub(super) fn with_writer(
    cache: Option<&mut VectorCache>,
    run: impl FnOnce(&mut dyn FnMut(Vec<CacheRow>)) -> Result<()>,
) -> Result<Option<String>> {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{TrySendError, sync_channel},
    };
    let Some(cache) = cache.filter(|c| c.paused.is_none()) else {
        return run(&mut |_| {}).map(|()| None);
    };
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (send, receive) = sync_channel::<Vec<CacheRow>>(2);
        let abort = &cancelled;
        let writer = std::thread::Builder::new()
            .name("vector-cache-writer".into())
            .spawn_scoped(scope, move || -> Result<()> {
                while let Ok(rows) = receive.recv() {
                    // A slow disk may have merged several queue entries.
                    // Keep transactions no larger than the original four groups.
                    for chunk in rows.chunks(4 * textflow_neural::MAX_GROUP_ROWS) {
                        if abort.load(Ordering::Acquire) || cache.paused.is_some() {
                            return Ok(());
                        }
                        cache.save(chunk.iter().map(|(key, row)| (key, row.as_ref())))?;
                    }
                }
                Ok(())
            });
        let writer = match writer {
            Ok(handle) => handle,
            Err(error) => return run(&mut |_| {}).map(|()| Some(error.to_string())),
        };
        let mut waiting = Vec::new();
        let result = run(&mut |rows| {
            if waiting.is_empty() {
                waiting = rows;
            } else {
                waiting.extend(rows);
            }
            if let Err(TrySendError::Full(rows)) = send.try_send(std::mem::take(&mut waiting)) {
                waiting = rows;
            }
        });
        if result.is_err() {
            cancelled.store(true, Ordering::Release);
        } else if !waiting.is_empty() {
            let _ = send.send(waiting);
        }
        drop(send);
        let saved = writer
            .join()
            .unwrap_or_else(|_| anyhow::bail!("向量缓存写入线程异常退出"));
        result?;
        Ok(saved.err().map(|e| e.to_string()))
    })
}

impl VectorCache {
    pub fn open(path: &Path, fresh: Option<FreshVectors>) -> Result<Self> {
        let raw = std::env::var_os(VARIABLE);
        let limit = allowance(raw.as_ref().map(|s| s.to_string_lossy()).as_deref())?;
        let free = path
            .ancestors()
            .find(|p| p.is_dir())
            .or_else(|| path.is_relative().then_some(Path::new(".")))
            .and_then(|p| fs2::available_space(p).ok());
        Self::bounded(path, fresh, limit, free)
    }
    fn bounded(
        path: &Path,
        fresh: Option<FreshVectors>,
        limit: u64,
        free: Option<u64>,
    ) -> Result<Self> {
        ensure!(limit > 0, "{VARIABLE} 已关闭磁盘向量缓存");
        let existing = path.try_exists()?;
        let len = if existing {
            let meta = path.symlink_metadata()?;
            ensure!(meta.is_file(), "向量缓存路径并非常规文件");
            meta.len()
        } else {
            0
        };
        let limit = free.map_or(limit, |bytes| {
            limit.min(len.saturating_add(bytes.saturating_sub(RESERVE)))
        });
        let paused = (limit <= len || (!existing && limit < MIB)).then_some(PAUSED);
        ensure!(
            existing || paused.is_none(),
            "磁盘空间不足，已跳过创建向量缓存"
        );
        let dir = path.parent().context("缺少向量缓存目录")?;
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
        if let Ok(m) = path.symlink_metadata() {
            ensure!(m.is_file(), "向量缓存路径并非常规文件");
        }
        let access = if paused.is_some() {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        };
        let db = Connection::open_with_flags(
            path,
            access | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_millis(150))?;
        db.execute_batch("PRAGMA trusted_schema=OFF;")?;
        if existing {
            let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
            let foreign: i64 = db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type IN ('trigger','view')",
                [],
                |r| r.get(0),
            )?;
            ensure!(app == 0x54465631 && foreign == 0, "缓存文件格式不匹配");
        }
        if !existing {
            // Store the vector in a table leaf. A 4 KiB WITHOUT ROWID index
            // needs one overflow page even for a typical 384-dimensional row.
            db.execute_batch(
                "PRAGMA page_size=16384;
                PRAGMA application_id=0x54465631;
                CREATE TABLE IF NOT EXISTS textflow_vectors_v1 (
                  k BLOB NOT NULL PRIMARY KEY, value BLOB NOT NULL, digest BLOB NOT NULL,
                  tokens INTEGER NOT NULL
                );",
            )?;
        }
        db.execute_batch(
            "PRAGMA mmap_size=134217728; PRAGMA cache_size=-12288; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
        )?;
        if paused.is_none() {
            let bytes: u32 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            let pages = (limit / u64::from(bytes)).min(0xffff_fffe);
            db.query_row(&format!("PRAGMA max_page_count={pages}"), [], |_| Ok(()))?;
        }
        Ok(Self {
            db,
            fresh,
            limit,
            paused,
        })
    }

    pub fn record(&self, details: &mut serde_json::Value) {
        details["vector_cache_limit_bytes"] = self.limit.into();
        if let Some(reason) = self.paused {
            details["cache_warning"] = reason.into();
        }
    }
    pub fn get(&self, key: &[u8; 32], dimensions: usize) -> Result<Option<Prediction>> {
        if let Some(fresh) = &self.fresh
            && !fresh.keys()?.contains(key)
        {
            return Ok(None);
        }
        let mut query = self.db.prepare_cached(
            "SELECT value, digest, tokens FROM textflow_vectors_v1 WHERE k=?1 AND length(value)=?2 AND length(digest)=32",
        )?;
        Self::fetch_one(&mut query, key, dimensions)
    }
    pub fn get_batch(
        &self,
        keys: &[[u8; 32]],
        dimensions: usize,
    ) -> Result<Vec<Option<Prediction>>> {
        let mut out = vec![None; keys.len()];
        if keys.is_empty() {
            return Ok(out);
        }
        let fresh_guard = self.fresh.as_ref().map(FreshVectors::keys).transpose()?;
        let tx = self.db.unchecked_transaction()?;
        {
            let mut query = tx.prepare_cached(
                "SELECT value, digest, tokens FROM textflow_vectors_v1 WHERE k=?1 AND length(value)=?2 AND length(digest)=32",
            )?;
            for (slot, key) in out.iter_mut().zip(keys) {
                if let Some(set) = &fresh_guard
                    && !set.contains(key)
                {
                    continue;
                }
                *slot = Self::fetch_one(&mut query, key, dimensions)?;
            }
        }
        drop(fresh_guard);
        let _ = tx.commit();
        Ok(out)
    }
    fn fetch_one(
        query: &mut rusqlite::CachedStatement<'_>,
        key: &[u8; 32],
        dimensions: usize,
    ) -> Result<Option<Prediction>> {
        let hit = query
            .query_row(params![key, (dimensions * 4) as i64], |row| {
                let bytes = row.get_ref(0)?.as_blob()?;
                let digest = row.get_ref(1)?.as_blob()?;
                let tokens = row.get::<_, u32>(2)? as usize;
                if digest != checksum(key, tokens, bytes) {
                    return Ok(None);
                }
                let values = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|i| f32::from_le_bytes(*i))
                    .collect();
                Ok(Some(Prediction {
                    values,
                    tokens,
                    ..Default::default()
                }))
            })
            .optional()?;
        Ok(hit.flatten())
    }
    pub fn save<'a>(
        &mut self,
        rows: impl Iterator<Item = (&'a [u8; 32], &'a Prediction)>,
    ) -> Result<()> {
        if self.paused.is_some() {
            return Ok(());
        }
        let result = self.write_batch(rows);
        if let Err(err) = &result
            && err
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code)
                == Some(rusqlite::ErrorCode::DiskFull)
        {
            self.paused = Some(PAUSED);
            return Ok(());
        }
        result
    }
    fn write_batch<'a>(
        &mut self,
        rows: impl Iterator<Item = (&'a [u8; 32], &'a Prediction)>,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        let mut written = Vec::new();
        {
            let mut write=tx.prepare_cached("INSERT OR REPLACE INTO textflow_vectors_v1(k,value,digest,tokens) VALUES(?1,?2,?3,?4)")?;
            let mut buf = Vec::new();
            for (key, row) in rows.filter(|(_, r)| !r.truncated) {
                buf.clear();
                buf.extend(row.values.iter().flat_map(|v| v.to_le_bytes()));
                write.execute(params![
                    key,
                    buf,
                    checksum(key, row.tokens, &buf),
                    row.tokens as i64
                ])?;
                if self.fresh.is_some() {
                    written.push(*key)
                }
            }
        }
        tx.commit()?;
        if let Some(fresh) = &self.fresh {
            fresh.keys()?.extend(written);
        }
        Ok(())
    }
}
fn checksum(key: &[u8; 32], tokens: usize, data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(key);
    h.update((tokens as u64).to_le_bytes());
    h.update(data);
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_and_scoped_by_model_role_and_text() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("vectors.db");
        let scope = FreshVectors::default();
        let mut cache = VectorCache::open(&path, Some(scope.clone()))?;
        let a = Input {
            text: "气候".into(),
            ..Default::default()
        };
        let da = key("first", &a);
        let row = Prediction {
            values: vec![0.3, 0.5],
            tokens: 5,
            ..Default::default()
        };
        cache.save(std::iter::once((&da, &row)))?;
        assert!(cache.get(&da, 2)?.is_some());
        drop(cache);
        assert!(
            VectorCache::open(&path, Some(scope))?
                .get(&da, 2)?
                .is_some()
        );
        assert!(
            VectorCache::open(&path, Some(FreshVectors::default()))?
                .get(&da, 2)?
                .is_none()
        );
        let cache = VectorCache::open(&path, None)?;
        assert_eq!(cache.get(&da, 2)?.unwrap().values, row.values);
        assert!(cache.get(&da, 3)?.is_none());
        assert_ne!(da, key("second", &a));
        assert_ne!(da, key("first", &Input { query: true, ..a }));
        cache
            .db
            .execute("UPDATE textflow_vectors_v1 SET value=zeroblob(8)", [])?;
        assert!(cache.get(&da, 2)?.is_none());
        Ok(())
    }
    #[test]
    fn poisoned_refresh_scope_never_grants_access_to_earlier_runs() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("vectors.db");
        let old = [1; 32];
        let current = [2; 32];
        let row = Prediction {
            values: vec![1., 0.],
            tokens: 3,
            ..Default::default()
        };
        let mut previous = VectorCache::open(&path, None)?;
        previous.save(std::iter::once((&old, &row)))?;
        let scope = FreshVectors::default();
        let mut cache = VectorCache::open(&path, Some(scope.clone()))?;
        cache.save(std::iter::once((&current, &row)))?;
        let keys = [old, current];
        let hits = cache.get_batch(&keys, 2)?;
        assert!(hits[0].is_none() && hits[1].is_some());
        assert!(
            std::thread::spawn(move || {
                let _guard = scope.0.lock().unwrap();
                panic!("interrupted refresh");
            })
            .join()
            .is_err()
        );
        assert!(cache.get(&old, 2).is_err());
        assert!(cache.get_batch(&keys, 2).is_err());
        assert!(previous.get_batch(&keys, 2)?.iter().all(Option::is_some));
        Ok(())
    }

    #[test]
    fn a_foreign_database_is_never_repurposed() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("foreign.sqlite");
        Connection::open(&path)?.execute_batch("CREATE TABLE user_data (id INTEGER);")?;
        assert!(VectorCache::open(&path, None).is_err());
        let db = Connection::open(&path)?;
        let count: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1);
        Ok(())
    }

    #[test]
    fn disk_limit_does_not_evict_or_damage_previous_rows() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("vectors.db");
        assert_eq!(allowance(None)?, 1024 * MIB);
        assert_eq!(allowance(Some("0"))?, 0);
        assert!(allowance(Some("-5")).is_err());
        assert!(VectorCache::bounded(&path, None, 0, None).is_err());
        assert!(VectorCache::bounded(&path, None, MIB, Some(RESERVE)).is_err());
        assert!(!path.exists());
        let mut cache = VectorCache::bounded(&path, None, MIB, None)?;
        let prediction = Prediction {
            values: vec![0.125; 512],
            tokens: 25,
            ..Default::default()
        };
        for i in 0_u32..1024 {
            let key = Sha256::digest(i.to_le_bytes()).into();
            cache.save(std::iter::once((&key, &prediction)))?;
            if cache.paused.is_some() {
                break;
            }
        }
        let first = Sha256::digest(0_u32.to_le_bytes()).into();
        let mut details = serde_json::json!({});
        cache.record(&mut details);
        assert_eq!(details["cache_warning"], PAUSED);
        assert_eq!(details["vector_cache_limit_bytes"], MIB);
        assert!(path.metadata()?.len() <= MIB);
        assert_eq!(cache.get(&first, 512)?.unwrap().values, prediction.values);
        drop(cache);
        let mut read = VectorCache::bounded(&path, None, 8 * MIB, Some(RESERVE))?;
        assert!(read.paused.is_some());
        let extra = [9; 32];
        read.save(std::iter::once((&extra, &prediction)))?;
        assert!(read.get(&extra, 512)?.is_none());
        assert!(read.get(&first, 512)?.is_some());
        drop(read);
        let mut writable = VectorCache::bounded(&path, None, 8 * MIB, None)?;
        writable.save(std::iter::once((&extra, &prediction)))?;
        assert!(writable.get(&extra, 512)?.is_some());
        Ok(())
    }

    #[test]
    fn background_cache_reports_io_errors_and_publishes_only_committed_keys() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("vectors.db");
        let scope = FreshVectors::default();
        let mut cache = VectorCache::open(&path, Some(scope.clone()))?;
        let row = Arc::new(Prediction {
            tokens: 3,
            values: vec![1., 0.],
            ..Default::default()
        });
        let ok = with_writer(Some(&mut cache), |save| {
            save(vec![([11; 32], row.clone())]);
            Ok(())
        })?;
        assert_eq!(ok, None);
        assert!(cache.get(&[11; 32], 2)?.is_some());
        cache.db.pragma_update(None, "query_only", true)?;
        let warning = with_writer(Some(&mut cache), |save| {
            save(vec![([12; 32], row.clone())]);
            Ok(())
        })?;
        assert!(warning.is_some());
        assert!(!scope.keys()?.contains(&[12; 32]));
        drop(cache);
        let current = VectorCache::open(&path, Some(scope))?;
        assert!(current.get(&[11; 32], 2)?.is_some());
        assert!(current.get(&[12; 32], 2)?.is_none());
        let other = VectorCache::open(&path, Some(FreshVectors::default()))?;
        assert!(other.get(&[11; 32], 2)?.is_none());
        Ok(())
    }

    #[test]
    fn asynchronous_full_disk_preserves_prior_transactions() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("bounded.db");
        let mut cache = VectorCache::bounded(&path, None, MIB, None)?;
        let row = Arc::new(Prediction {
            tokens: 3,
            values: vec![0.5; 512],
            ..Default::default()
        });
        let first = [1; 32];
        cache.save(std::iter::once((&first, row.as_ref())))?;
        let warning = with_writer(Some(&mut cache), |save| {
            for batch in 0..16u32 {
                save(
                    (0..64u32)
                        .map(|i| {
                            (
                                Sha256::digest((batch * 64 + i).to_le_bytes()).into(),
                                row.clone(),
                            )
                        })
                        .collect(),
                );
            }
            Ok(())
        })?;
        assert_eq!(warning, None);
        assert_eq!(cache.paused, Some(PAUSED));
        assert!(path.metadata()?.len() <= MIB);
        assert!(cache.get(&first, 512)?.is_some());
        Ok(())
    }

    #[test]
    fn slow_writer_never_stops_inference_and_joins_before_return() -> Result<()> {
        use std::sync::mpsc::sync_channel;
        let dir = tempfile::tempdir()?;
        let scope = FreshVectors::default();
        let mut cache = VectorCache::open(&dir.path().join("slow.db"), Some(scope.clone()))?;
        let row = Arc::new(Prediction {
            tokens: 3,
            values: vec![1., 0.],
            ..Default::default()
        });
        // Block visibility of the first transaction until the producer has
        // submitted more groups than fit in the two-slot channel.
        let (locked, ready) = sync_channel(1);
        let (resume, complete) = sync_channel(1);
        std::thread::scope(|threads| -> Result<()> {
            let lock = &scope;
            let guard = threads.spawn(move || -> Result<()> {
                let _guard = lock.keys()?;
                locked.send(())?;
                complete.recv_timeout(Duration::from_secs(5))?;
                Ok(())
            });
            ready.recv_timeout(Duration::from_secs(5))?;
            let warning = with_writer(Some(&mut cache), |save| {
                for i in 0..12 {
                    save(vec![([i; 32], row.clone())]);
                }
                resume.send(())?;
                Ok(())
            })?;
            guard.join().unwrap()?;
            assert!(warning.is_none());
            Ok(())
        })?;
        for i in 0..12 {
            assert!(cache.get(&[i; 32], 2)?.is_some());
        }
        Ok(())
    }
}
