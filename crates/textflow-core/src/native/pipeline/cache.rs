//! Disposable per-workflow cache. Never place derived state in project.db,
//! a project export, or a template. A cache failure cannot fail a valid run.
use super::store;
use anyhow::{Result, ensure};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};
use textflow_compute::RowCache;

pub struct Cache {
    pub(super) programs: textflow_compute::ProgramCache,
    db: Connection,
    read: bool,
    multiple: bool,
    written: HashSet<[u8; 32]>,
    error: bool,
    elapsed: Duration,
}
impl Cache {
    pub fn open(root: &Path, workflow: &str, read: bool, multiple: bool) -> Result<Self> {
        let folder = store::directory(root, "cache")?;
        let hex = store::digest(&json!(workflow))?;
        let path = store::child(&folder, &format!("prepared-{}.sqlite", &hex[7..39]))?;
        let existing = path.try_exists()?;
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::ZERO)?;
        // WITHOUT ROWID b-trees spill values larger than about a quarter
        // page to overflow pages. Store ordinary document payloads inline.
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA page_size=16384; PRAGMA cache_size=-16384;",
        )?;
        if existing {
            let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
            let foreign: i64 = db.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type IN ('trigger','view')",
                [],
                |r| r.get(0),
            )?;
            ensure!(app == 0x54465031 && foreign == 0, "缓存格式不一致");
        }
        db.execute_batch("PRAGMA journal_mode=MEMORY;
            PRAGMA synchronous=OFF; PRAGMA temp_store=MEMORY;
            PRAGMA application_id=0x54465031;
            CREATE TABLE IF NOT EXISTS prepared (id TEXT PRIMARY KEY, fingerprint BLOB NOT NULL, payload BLOB NOT NULL) WITHOUT ROWID;
            CREATE TEMP TABLE seen (id TEXT PRIMARY KEY) WITHOUT ROWID;
            BEGIN IMMEDIATE;")?;
        Ok(Self {
            programs: Default::default(),
            db,
            read,
            multiple,
            written: HashSet::new(),
            error: false,
            elapsed: Duration::ZERO,
        })
    }
    pub fn elapsed_ms(&self) -> f64 {
        self.elapsed.as_secs_f64() * 1000.
    }
    fn lookup(&self, id: &str, key: &[u8; 32]) -> rusqlite::Result<Option<Vec<u8>>> {
        // The fingerprint includes the document identifier and the exact
        // processor version. Store as BLOB, distinct from all legacy TEXT IDs.
        let id = if self.multiple {
            ValueRef::Blob(key)
        } else {
            ValueRef::Text(id.as_bytes())
        };
        self.db
            .prepare_cached("INSERT OR IGNORE INTO seen(id) VALUES(?1)")?
            .execute([id])?;
        if !self.read && !(self.multiple && self.written.contains(key)) {
            return Ok(None);
        }
        self.db.prepare_cached("SELECT payload FROM prepared WHERE id=?1 AND fingerprint=?2 AND length(payload)<=16777216")?
            .query_row(params![id,&key[..]],|r|r.get(0)).optional()
    }
    pub fn finish(self) -> Result<()> {
        ensure!(!self.error, "无法更新预处理缓存");
        self.db
            .execute_batch("DELETE FROM prepared WHERE id NOT IN (SELECT id FROM seen); COMMIT;")?;
        Ok(())
    }
}
impl RowCache for Cache {
    fn programs(&mut self) -> Option<&mut textflow_compute::ProgramCache> {
        Some(&mut self.programs)
    }

    fn load(&mut self, id: &str, key: &[u8; 32]) -> Option<Vec<u8>> {
        if self.error {
            return None;
        }
        let start = Instant::now();
        let value = self.lookup(id, key);
        self.elapsed += start.elapsed();
        match value {
            Ok(row) => row,
            Err(_) => {
                self.error = true;
                None
            }
        }
    }
    fn put(&mut self, id: &str, key: &[u8; 32], payload: &[u8]) {
        if self.error || payload.len() > 16 * 1024 * 1024 {
            return;
        }
        let start = Instant::now();
        let id = if self.multiple {
            ValueRef::Blob(key)
        } else {
            ValueRef::Text(id.as_bytes())
        };
        let status = self
            .db
            .prepare_cached(
                "INSERT OR REPLACE INTO prepared (id,fingerprint,payload) VALUES (?1,?2,?3)",
            )
            .and_then(|mut stmt| stmt.execute(params![id, &key[..], payload]));
        self.elapsed += start.elapsed();
        self.error = status.is_err();
        if self.multiple && !self.read && !self.error {
            self.written.insert(*key);
        }
    }
}
