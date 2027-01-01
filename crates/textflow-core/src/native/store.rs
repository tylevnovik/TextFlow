//! v2 projects have a SQLite data plane plus small, readable JSON manifests.
//! Store the next manifest in the *same* transaction as the data. Replay a
//! committed but unpublished manifest after a crash. No user paths in the journal.
use crate::{model::field, repository::file};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use crate::archive::checksum;
pub(super) mod corpus;

const PENDING: &str = "native_pending_v1";
const METADATA: [&str; 3] = ["import_template", "corpus_views", "ingestion_specs"];

pub(crate) fn digest(payload: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut sorted = payload.clone();
    sorted.sort_all_objects();
    let mut s = "sha256:".to_string();
    for b in Sha256::digest(serde_json::to_vec(&sorted)?) {
        write!(&mut s, "{b:02x}")?;
    }
    Ok(s)
}

pub(super) fn id(prefix: &str) -> String {
    format!("{prefix}-{}", &Uuid::new_v4().simple().to_string()[..16])
}

pub(super) fn now() -> Result<String> {
    Ok(OffsetDateTime::now_utc().format(&Rfc3339)?)
}

pub(super) fn lock(workspace: &Path) -> Result<File> {
    let p = workspace.join(".studio.lock");
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p)?;
    lock.try_lock()
        .context("另一个 TextFlow 窗口正在保存同一工作区，请稍后重试")?;
    Ok(lock)
}

pub(super) fn save_new(path: &Path, data: &Value) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(path.parent().context("请输入目标文件名")?)?;
    {
        let mut writer = BufWriter::new(tmp.as_file());
        serde_json::to_writer_pretty(&mut writer, data)?;
        writer.flush()?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("无法保存，请选择新的文件名")?;
    Ok(())
}

pub(super) fn atomic(path: &Path, data: &Value) -> Result<()> {
    write_atomic(path, |f| write_json(f, data))
}

fn write_json(target: impl Write, data: &Value) -> Result<()> {
    let mut writer = BufWriter::with_capacity(64 << 10, target);
    serde_json::to_writer_pretty(&mut writer, data)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn write_atomic<T>(path: &Path, write: impl FnOnce(&mut File) -> Result<T>) -> Result<T> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("路径缺少父目录")?)?;
    let reply = write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    publish_metadata(tmp, path).with_context(|| format!("无法写入 {}", path.display()))?;
    Ok(reply)
}

/// Hash exactly the bytes accepted by the inner stream. Place buffering
/// outside this adapter so both snapshots and manifests hash whole blocks.
pub(super) struct DigestIo<T>(T, Sha256);

impl<T> DigestIo<T> {
    pub(super) fn new(inner: T) -> Self {
        Self(inner, Sha256::new())
    }

    pub(super) fn finish(self) -> [u8; 32] {
        self.1.finalize().into()
    }
}

impl<T: Read> Read for DigestIo<T> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }
}

impl<T: Write> Write for DigestIo<T> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(bytes)?;
        self.1.update(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

// The project can already be committed when its workspace index is replaced.
// A Windows reader can briefly deny FILE_SHARE_DELETE. Retry the *same*
// flushed file and never replay the database operation or remove the old file.
fn publish_metadata(tmp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    #[cfg(windows)]
    let tmp = {
        let mut pending = tmp;
        for ms in [10, 20, 40, 80] {
            match pending.persist(path) {
                Ok(_) => return Ok(()),
                Err(e) if matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                    pending = e.file;
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                Err(e) => return Err(e.into()),
            }
        }
        pending
    };
    tmp.persist(path)?;
    Ok(())
}

/// Recheck the on-disk identity when reading history. The open source
/// proves which project the user selected, not what now occupies its path.
pub(super) fn manifest(source: &crate::repository::ProjectSource) -> Result<Value> {
    let m = file(&child(source.root(), "project.json")?)?;
    ensure!(
        source.matches(field(&m, "id")),
        "项目身份已变化，请重新打开项目"
    );
    Ok(m)
}

/// Resolve one application-owned child. Defend against junctions and symlinks
/// in a project moved here from another computer.
pub(super) fn child(parent: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        Path::new(name).file_name() == Some(name.as_ref()) && !name.contains([':', '/', '\\']),
        "项目内文件名无效"
    );
    let target = parent.join(name);
    if target.try_exists()? {
        ensure!(
            !target.is_symlink()
                && target.canonicalize()?.parent() == Some(&parent.canonicalize()?),
            "项目路径异常，请检查链接"
        );
    } else {
        ensure!(!target.is_symlink(), "项目路径指向无效链接");
    }
    Ok(target)
}

pub(super) fn directory(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = child(parent, name)?;
    if !path.try_exists()? {
        fs::create_dir(&path)?;
    }
    ensure!(path.is_dir(), "项目目录被其他文件占用");
    Ok(path)
}

pub(super) fn connect(root: &Path, write: bool) -> Result<Connection> {
    let flag = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        child(root, "project.db")?,
        flag | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(4))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON;")?;
    if write {
        db.execute_batch("PRAGMA synchronous=FULL;")?;
    }
    check_schema(&db, write)?;
    Ok(db)
}

fn check_schema(db: &Connection, write: bool) -> Result<()> {
    let version: String = db.query_row(
        "SELECT value FROM schema_meta WHERE key='schema_version'",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        version == "2026-05-v1",
        "此数据库版本无法直接写入。请备份原项目，尝试通过“迁移旧项目”另存副本。"
    );
    if write {
        let triggers: i64 = db.query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger'",
            [],
            |r| r.get(0),
        )?;
        ensure!(triggers == 0, "数据库含有非标准触发器，已取消写入");
    }
    Ok(())
}

fn pending(db: &Connection) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT value FROM schema_meta WHERE key=?1",
            [PENDING],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn validate(m: &Value) -> Result<()> {
    ensure!(
        m["schema_version"] == "2.0.0"
            && !field(m, "id").is_empty()
            && m["dictionary_set"]["storage"] == "project.db"
            && m["results"]["storage"] == "project.db"
            && m["workflow_definitions"].is_array()
            && m["run_history"].is_array(),
        "不是标准 v2 项目，写入已取消"
    );
    Ok(())
}

pub(super) fn metadata(root: &Path, m: &Value) -> Result<()> {
    let dir = directory(root, "metadata")?;
    for key in METADATA {
        let target = child(&dir, &format!("{key}.json"))?;
        if !target.try_exists()? || file(&target).ok().as_ref() != Some(&m[key]) {
            atomic(&target, &m[key])?;
        }
    }
    Ok(())
}

// Encode the exact pretty-printed manifest while SQLite records the compact
// journal. No project path or connection is available to this worker. A
// capacity miss simply uses the ordinary streaming writer after commit.
fn encode_manifest(manifest: &Value, capacity: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(capacity).ok()?;
    bytes.resize(capacity, 0);
    let mut cursor = std::io::Cursor::new(bytes.as_mut_slice());
    write_json(&mut cursor, manifest).ok()?;
    let len = cursor.position() as usize;
    bytes.truncate(len);
    Some(bytes)
}

fn publish(
    root: &Path,
    db: &Connection,
    journal: &Value,
    checked: Option<&str>,
    prepared: Option<&[u8]>,
) -> Result<[u8; 32]> {
    let path = child(root, "project.json")?;
    let m = &journal["manifest"];
    validate(m)?;
    let bytes = fs::read(&path)?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    // Validate the exact read revision, including changes that leave
    // updated_at untouched. An interrupted publish may have finished the
    // rename before it could clear the SQLite journal.
    let current_sha = super::table_source::hex(digest);
    let already_published = if checked == Some(current_sha.as_str()) {
        false
    } else {
        let current: Value = serde_json::from_slice(&bytes)?;
        let same = current == *m;
        let old_journal = journal.get("previous_sha256").is_none()
            && current["updated_at"] == journal["previous"];
        ensure!(
            current["id"] == m["id"]
                && (old_journal || journal["previous_sha256"] == current_sha || same),
            "项目在另一个程序中已变更，已保留待恢复版本"
        );
        same
    };
    drop(bytes);
    metadata(root, m)?;
    let published = if already_published {
        digest
    } else {
        write_atomic(&path, |file| {
            let mut writer = DigestIo::new(file);
            match prepared {
                Some(bytes) => writer.write_all(bytes)?,
                None => write_json(&mut writer, m)?,
            }
            Ok(writer.finish())
        })?
    };
    db.execute("DELETE FROM schema_meta WHERE key=?1", [PENDING])?;
    Ok(published)
}

/// A normal open needs no writes. Retry after obtaining the workspace lock so
/// another window cannot race the publication of an in-flight command.
pub(crate) fn recover(root: &Path) -> Result<bool> {
    if pending(&connect(root, false)?)?.is_some() {
        let _guard = lock(
            root.parent()
                .and_then(Path::parent)
                .context("项目目录无效")?,
        )?;
        recover_locked(root)?;
        return Ok(true);
    }
    Ok(false)
}
pub(super) fn recover_locked(root: &Path) -> Result<()> {
    let db = connect(root, true)?;
    if let Some(data) = pending(&db)? {
        let journal: Value = serde_json::from_str(&data).context("保存记录损坏")?;
        publish(root, &db, &journal, None, None)?;
    }
    Ok(())
}

pub(super) fn mutate<T>(
    root: &Path,
    project_id: &str,
    edit: impl FnOnce(&Connection, &mut Value) -> Result<T>,
) -> Result<T> {
    let mut db = connect(root, true)?;
    mutate_on(&mut db, root, project_id, edit, || Ok(())).map(|(reply, _)| reply)
}

pub(super) fn mutate_on<T>(
    db: &mut Connection,
    root: &Path,
    project_id: &str,
    edit: impl FnOnce(&Connection, &mut Value) -> Result<T>,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<(T, crate::repository::PublishedManifest)> {
    if pending(db)?.is_some() {
        recover_locked(root)?;
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Revalidate under the write lock, including on a reused connection.
    check_schema(&tx, true)?;
    let path = child(root, "project.json")?;
    let bytes = fs::read(&path)?;
    let previous_sha256 = super::table_source::sha(&bytes);
    let mut m: Value =
        serde_json::from_slice(&bytes).with_context(|| format!("无法读取 {}", path.display()))?;
    drop(bytes);
    validate(&m)?;
    ensure!(m["id"] == project_id, "项目编号已变化，请重新打开项目");
    let previous = m["updated_at"].take();
    m["updated_at"] = now()?.into();
    let value = edit(&tx, &mut m)?;
    ensure!(m["id"] == project_id, "编辑不得修改项目编号");
    validate(&m)?;
    let doc_count: i64 = tx.query_row("SELECT COUNT(*) FROM corpus_documents", [], |r| r.get(0))?;
    m["document_count"] = doc_count.into();
    m["run_count"] = m["run_history"].as_array().unwrap().len().into();
    let mut journal = json!({"previous":previous,"previous_sha256":previous_sha256});
    journal["manifest"] = m;
    let encoded = serde_json::to_string(&journal)?;
    let prepared = std::thread::scope(|scope| -> Result<_> {
        let len = encoded.len();
        let manifest = &journal["manifest"];
        let worker =
            if (128 << 10..=2 << 20).contains(&len) && textflow_kernels::runtime::threads() > 1 {
                std::thread::Builder::new()
                    .name("textflow-manifest".into())
                    .spawn_scoped(scope, move || {
                        encode_manifest(manifest, (len * 3).min(4 << 20))
                    })
                    .ok()
            } else {
                None
            };
        tx.execute(
            "INSERT INTO schema_meta (key,value) VALUES (?1,?2)",
            [PENDING, &encoded],
        )?;
        // The complete journal and result tables are now staged. An error here
        // rolls back both. After commit even a failed manifest write is instead
        // a recoverable, committed operation and its files must be retained.
        before_commit()?;
        tx.commit()?;
        Ok(worker.and_then(|w| w.join().ok().flatten()))
    })?;
    drop(encoded);
    let stamp = publish(
        root,
        db,
        &journal,
        Some(&previous_sha256),
        prepared.as_deref(),
    )
    .context(crate::outcome::Committed(
        "操作已提交，清单尚未发布。请重新打开工作区恢复，勿重复提交",
    ))?;
    Ok((
        value,
        crate::repository::PublishedManifest {
            sha256: stamp,
            manifest: journal["manifest"].take(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_manifest_encoding_preserves_the_published_bytes() -> Result<()> {
        let manifest = json!({"title":"中文\n测试", "rows":[null,0.125,18446744073709551615u64]});
        let mut expected = Vec::new();
        write_json(&mut expected, &manifest)?;
        assert_eq!(encode_manifest(&manifest, expected.len() - 1), None);
        assert_eq!(encode_manifest(&manifest, expected.len()), Some(expected));
        Ok(())
    }
    use anyhow::bail;
    #[cfg(windows)]
    #[test]
    fn atomic_retries_a_short_windows_file_lock_and_preserves_a_busy_destination() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("workspace.json");
        let hold = || File::options().read(true).share_mode(3).open(&path);
        let contents = || -> Result<Value> { Ok(serde_json::from_slice(&fs::read(&path)?)?) };
        atomic(&path, &json!({"revision":1}))?;
        let reader = hold()?;
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(reader);
        });
        atomic(&path, &json!({"revision":2}))?;
        release.join().unwrap();
        assert_eq!(contents()?["revision"], 2);
        let _reader = hold()?;
        assert!(atomic(&path, &json!({"revision":3})).is_err());
        assert_eq!(contents()?["revision"], 2);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_same_timestamp_external_edit_blocks_publish_and_recovery_until_reconciled() -> Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path().join("projects/commit.tfproj");
        fs::create_dir_all(&root)?;
        let mut db = Connection::open(root.join("project.db"))?;
        db.execute_batch(
            "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
            CREATE TABLE corpus_documents(id TEXT);",
        )?;
        let path = root.join("project.json");
        let original = json!({"id":"x","schema_version":"2.0.0","updated_at":"unchanged","workflow_definitions":[],"run_history":[],
            "dictionary_set":{"storage":"project.db"},"results":{"storage":"project.db"},"name":"left"});
        atomic(&path, &original)?;
        let size = path.metadata()?.len();
        let mut other = original.clone();
        other["name"] = "disk".into();
        let write = mutate_on(
            &mut db,
            &root,
            "x",
            |tx, manifest| {
                manifest["name"] = "mine".into();
                tx.execute("INSERT INTO corpus_documents VALUES ('a')", [])?;
                Ok(())
            },
            || atomic(&path, &other),
        );
        assert!(write.err().unwrap().to_string().contains("操作已提交"));
        assert_eq!(size, path.metadata()?.len());
        assert!(recover(&root).is_err());
        assert_eq!(file(&path)?, other);
        let staged = pending(&db)?.unwrap();
        atomic(&path, &original)?;
        assert!(recover(&root)?);
        let applied = file(&path)?;
        assert_eq!(applied["name"], "mine");
        assert_eq!(applied["document_count"], 1);
        // Crash after the rename but before deletion of the journal.
        db.execute("INSERT INTO schema_meta VALUES(?1,?2)", [PENDING, &staged])?;
        assert!(recover(&root)?);
        assert!(pending(&db)?.is_none());
        assert_eq!(file(&path)?, applied);
        let (_, held) = mutate_on(
            &mut db,
            &root,
            "x",
            |_, m| {
                m["notes"] = "换行与表情 🛰\n".repeat(3200).into();
                Ok(())
            },
            || Ok(()),
        )?;
        assert_eq!(
            held.sha256,
            <[u8; 32]>::from(Sha256::digest(fs::read(&path)?))
        );
        assert_eq!(held.manifest, file(&path)?);
        Ok(())
    }

    #[test]
    fn rollback_and_recover_committed_sqlite_update() -> Result<()> {
        let work = tempfile::tempdir()?;
        let root = work.path().join("projects/new.tfproj");
        fs::create_dir_all(&root)?;
        let db = Connection::open(root.join("project.db"))?;
        db.execute_batch(
            "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
            CREATE TABLE corpus_documents(id TEXT);",
        )?;
        let path = root.join("project.json");
        let mut manifest = json!({"id":"x","schema_version":"2.0.0","updated_at":"then","workflow_definitions":[],"run_history":[],
            "dictionary_set":{"storage":"project.db"},"results":{"storage":"project.db"},"corpus_views":[]});
        atomic(&path, &manifest)?;
        let failure = mutate::<()>(&root, "x", |db, _| {
            db.execute("INSERT INTO corpus_documents VALUES ('a')", [])?;
            bail!("failure")
        });
        assert!(failure.is_err());
        assert_eq!(file(&path)?, manifest);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM corpus_documents", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        manifest["updated_at"] = json!("next");
        manifest["corpus_views"] = json!([{"name":"例"}]);
        db.execute(
            "INSERT INTO schema_meta VALUES (?1,?2)",
            [
                PENDING,
                &json!({"previous":"then","manifest":manifest}).to_string(),
            ],
        )?;
        recover(&root)?;
        recover(&root)?;
        assert!(pending(&db)?.is_none());
        assert_eq!(file(&path)?, manifest);
        assert_eq!(
            file(&root.join("metadata/corpus_views.json"))?,
            manifest["corpus_views"]
        );
        mutate(&root, "x", |db, _| {
            db.execute("INSERT INTO corpus_documents VALUES ('a')", [])?;
            Ok(())
        })?;
        assert_eq!(file(&path)?["document_count"], 1);
        assert!(child(&root, "../outside").is_err());
        let _locked = lock(work.path())?;
        assert!(lock(work.path()).is_err());
        Ok(())
    }
}
