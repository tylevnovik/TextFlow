//! Disposable checkpoints of pure table nodes. They have no publication
//! authority. Recompute sources, privileges, reviews and exports every time.
//! A failed run may leave completed inputs here, never in the results index.
use super::{Frame, Node, RunControl, store};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Write},
    path::Path,
    sync::Arc,
};

const ITEM: usize = 8 << 20;
const TOTAL: usize = 96 << 20;
const MAX_ITEMS: usize = 1024;
const FORMAT: &str = "textflow-frame-7";
#[derive(Debug, Clone)]
pub(super) struct Identity {
    pub key: String,
    pub input: String,
    pub calculation: String,
    pub style: Option<String>,
}

pub(in crate::native::pipeline) struct Checkpoints {
    db: Option<Connection>,
    usage: Option<Usage>,
    pub(super) incremental: bool,
    run: String,
    // Scope is a single DAG evaluation. Keys are unique by port and instance.
    fingerprints: HashMap<String, String>,
}

#[derive(Clone, Copy)]
struct Usage {
    version: i64,
    items: i64,
    bytes: i64,
}

impl Usage {
    fn measure(db: &Connection, version: i64) -> Result<Self> {
        Ok(db.query_row(
            "SELECT count(*),coalesce(sum(length(payload)),0) FROM frames",
            [],
            |r| {
                Ok(Self {
                    version,
                    items: r.get(0)?,
                    bytes: r.get(1)?,
                })
            },
        )?)
    }
}

fn open(root: &Path) -> Result<Connection> {
    let dir = store::directory(root, "cache")?;
    let path = store::child(&dir, "frames-v1.sqlite")?;
    let existing = path.try_exists()?;
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(std::time::Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096;")?;
    if existing {
        let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let foreign: i64 = db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type IN ('trigger','view')",
            [],
            |r| r.get(0),
        )?;
        ensure!(app == 0x54464631 && foreign == 0, "检查点格式不一致");
    }
    db.execute_batch("PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;
        PRAGMA application_id=0x54464631;
        CREATE TABLE IF NOT EXISTS frames(
            identity TEXT NOT NULL UNIQUE, source TEXT NOT NULL, checksum BLOB NOT NULL, payload BLOB NOT NULL
        );")?;
    Ok(db)
}

impl Checkpoints {
    /// An inventory counts intact envelopes, never assumes that a particular
    /// draft can reuse them. Opening the attempts dialog cannot create caches.
    pub(in crate::native::pipeline) fn inventory(root: &Path) -> Result<HashMap<String, usize>> {
        let mut counts = HashMap::new();
        let cache = store::child(root, "cache")?;
        if !cache.try_exists()? {
            return Ok(counts);
        }
        let path = store::child(&cache, "frames-v1.sqlite")?;
        if !path.try_exists()? {
            return Ok(counts);
        }
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::ZERO)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA cache_size=-2048;",
        )?;
        ensure!(
            db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? == 0x54464631,
            "检查点格式不一致"
        );
        ensure!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='frames' AND sql NOT LIKE 'CREATE VIRTUAL%'",[],|r|r.get::<_,i64>(0))? == 1,
            "检查点表不可用");
        let mut query = db.prepare(
            "SELECT identity,source,checksum,payload FROM frames WHERE length(source)<=64
             AND length(identity)=64 AND length(checksum)=32 AND length(payload)<=?1 LIMIT ?2",
        )?;
        let mut rows = query.query(params![ITEM as i64, (MAX_ITEMS + 1) as i64])?;
        let mut bytes = 0;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            let key = row.get_ref(0)?.as_str()?;
            let source = row.get_ref(1)?.as_str()?;
            let data = row.get_ref(3)?.as_blob()?;
            bytes += data.len();
            n += 1;
            ensure!(bytes <= TOTAL && n <= MAX_ITEMS, "检查点超过工作区预算");
            if source.starts_with("run-") && row.get_ref(2)?.as_blob()? == seal(key, source, data) {
                *counts.entry(source.to_owned()).or_insert(0) += 1;
            }
        }
        Ok(counts)
    }

    pub(in crate::native::pipeline) fn new(
        root: &Path,
        run: &str,
        incremental: bool,
        enabled: bool,
    ) -> Self {
        Self {
            db: enabled.then(|| open(root).ok()).flatten(),
            usage: None,
            incremental,
            run: run.into(),
            fingerprints: HashMap::new(),
        }
    }
    pub(super) fn identity(
        &mut self,
        n: &Node,
        keys: &[String],
        args: &[Arc<Frame>],
    ) -> Option<Identity> {
        self.db.as_ref()?;
        // Single-output pure transformations. Joins and authorization steps
        // are lowered independently. Always revalidate references, approvals,
        // and any plugin's exact bytes and capabilities, including after undo.
        if keys.is_empty()
            || n.outputs.len() != 1
            || matches!(n.node_type.as_str(), "apply_review" | "compose_report")
            || !crate::views::is_view(&n.node_type)
        {
            return None;
        }
        let mut hashes = Vec::with_capacity(keys.len());
        for (key, input) in keys.iter().zip(args) {
            if !self.fingerprints.contains_key(key) {
                self.fingerprints
                    .insert(key.clone(), textflow_compute::fingerprint(&**input).ok()?);
            }
            hashes.push(self.fingerprints.get(key)?.clone());
        }
        let input = textflow_compute::fingerprint(&hashes).ok()?;
        let (calculation, style) = super::presentation::signatures(n)?;
        let key = textflow_compute::fingerprint(&(
            FORMAT,
            env!("CARGO_PKG_VERSION"),
            &n.node_type,
            &n.outputs[0].port_id,
            &calculation,
            &input,
        ))
        .ok()?;
        Some(Identity {
            key,
            input,
            calculation,
            style,
        })
    }
    pub(super) fn read(
        &self,
        key: &str,
        args: &[Arc<Frame>],
        control: &RunControl,
    ) -> Option<(String, Frame)> {
        if !self.incremental {
            return None;
        }
        let (source,checksum,bytes):(String,Vec<u8>,Vec<u8>)=self.db.as_ref()?.prepare_cached(
            "SELECT source,checksum,payload FROM frames WHERE identity=?1 AND length(source)<=64
             AND length(checksum)=32 AND length(payload)<=?2").ok()?.query_row(params![key, ITEM as i64],
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).ok()?;
        if checksum.as_slice() != seal(key, &source, &bytes) || !source.starts_with("run-") {
            return None;
        }
        let lengths = args.iter().map(|a| a.rows.len()).collect::<Vec<_>>();
        let data = Frame::read_checkpoint(&bytes, &lengths, control).ok()?;
        Some((source, data))
    }
    pub(super) fn save(&mut self, key: &str, output: &str, data: &Frame) -> Result<()> {
        let Some(db) = &mut self.db else {
            return Ok(());
        };
        let mut out = Limited(Vec::new());
        let digest = data.write_checkpoint_digest(&mut out)?;
        let bytes = out.0;
        let checksum = seal(key, &self.run, &bytes);
        // The transaction binds the reservation to this exact database
        // snapshot. Recount only after another connection has written.
        use rusqlite::OptionalExtension;
        let tx = db.transaction()?;
        let version: i64 = tx.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let mut usage = match self.usage.filter(|u| u.version == version) {
            Some(u) => u,
            None => Usage::measure(&tx, version)?,
        };
        let previous: Option<i64> = tx
            .query_row(
                "SELECT length(payload) FROM frames WHERE identity=?1",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        usage.items += i64::from(previous.is_none());
        usage.bytes = usage
            .bytes
            .checked_sub(previous.unwrap_or(0))
            .and_then(|n| n.checked_add(bytes.len() as i64))
            .ok_or_else(|| anyhow::anyhow!("检查点大小无效"))?;
        tx.execute(
            "INSERT OR REPLACE INTO frames(identity,source,checksum,payload) VALUES(?,?,?,?)",
            params![key, &self.run, &checksum[..], &bytes],
        )?;
        if usage.items > MAX_ITEMS as i64 || usage.bytes > TOTAL as i64 {
            // Leave room for a batch of inserts while enforcing both hard
            // caps at every commit, including after replacing an existing key.
            tx.execute(
                "DELETE FROM frames WHERE rowid IN (SELECT seq FROM (
            SELECT rowid AS seq, row_number() OVER (ORDER BY rowid DESC) AS position,
            sum(length(payload)) OVER (ORDER BY rowid DESC) AS bytes FROM frames
        ) WHERE position>?1 OR bytes>?2)",
                params![(MAX_ITEMS * 7 / 8) as i64, (TOTAL * 7 / 8) as i64],
            )?;
            usage = Usage::measure(&tx, version)?;
        }
        tx.commit()?;
        self.usage = Some(usage);
        self.fingerprints.insert(output.to_owned(), digest);
        Ok(())
    }
}

fn seal(key: &str, source: &str, bytes: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(key)
        .chain_update(source)
        .chain_update([0])
        .chain_update(bytes)
        .finalize()
        .into()
}

struct Limited(Vec<u8>);
impl Write for Limited {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.len() + buf.len() > ITEM {
            return Err(io::Error::other("检查点超过单项预算"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_and_external_writes_keep_eviction_batched_and_bounded() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut cache = Checkpoints::new(temp.path(), "run-one", true, true);
        let frame = Frame::from_rows(vec![serde_json::json!({"value": 42})])?;
        let mut second = Checkpoints::new(temp.path(), "run-two", true, true);
        cache.save(&format!("{:064x}", 0), "a", &frame)?;
        second.save(&format!("{:064x}", 1), "b", &frame)?;
        for i in 1..MAX_ITEMS {
            cache.save(&format!("{i:064x}"), "c", &frame)?;
        }
        assert_eq!(cache.usage.unwrap().items, MAX_ITEMS as i64);
        cache.save(&format!("{MAX_ITEMS:064x}"), "last", &frame)?;
        assert_eq!(cache.usage.unwrap().items, (MAX_ITEMS * 7 / 8) as i64);
        assert_eq!(
            Checkpoints::inventory(temp.path())?["run-one"],
            MAX_ITEMS * 7 / 8
        );
        Ok(())
    }
}
