//! Cache one project's read-only rules between committed runs. This
//! connection accepts workflow output and isolated document edits, never
//! dictionary edits. SQLite data_version is comparable only on one connection.
use super::{
    plan::{Plan, RESOURCES},
    store,
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use same_file::Handle;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use textflow_compute::Rule;
use textflow_files::ExportCache;

#[derive(Default)]
pub(crate) struct Session {
    pub(crate) control: textflow_compute::RunControl,
    pub(crate) workspace: std::path::PathBuf,
    pub(crate) published: Option<crate::repository::PublishedManifest>,
    active: Option<Active>,
    exports: ExportCache,
    archive: super::history::ArchiveCache,
}

impl Drop for Session {
    fn drop(&mut self) {
        // The engine replaces this session on a project switch and drops
        // it on shutdown. Pure readers never opened a workflow workspace.
        if !self.workspace.as_os_str().is_empty() {
            textflow_compute::semantic::release_warm_worker();
        }
    }
}

pub(super) struct Transaction<'a> {
    pub db: &'a Connection,
    pub m: &'a mut Value,
    pub compilation: &'a mut super::plan::Compilation,
    pub rule_cache: &'a mut Rules,
    pub plugin_cache: &'a mut super::super::plugins::Programs,
    pub exports_cache: &'a mut ExportCache,
    pub archive: &'a mut super::history::ArchiveCache,
    pub saved: &'a mut Option<Box<super::memo::Saved>>,
}

struct Active {
    db: Connection,
    file: Handle,
    compilation: super::plan::Compilation,
    rules: Rules,
    plugins: super::super::plugins::Programs,
    saved: Option<Box<super::memo::Saved>>,
}
struct Entry {
    revision: i64,
    selection: String,
    rules: Arc<[Rule]>,
}
#[derive(Default)]
pub(super) struct Rules {
    entry: Option<Entry>,
    scopes: super::plan::dictionary::Windows,
    pub(super) requests: textflow_compute::SnapshotCache,
    pub(super) programs: textflow_compute::ProgramCache,
    pub(super) analysis: Option<Box<super::memo::Analysis>>,
    pub(super) branches: textflow_compute::BranchCache,
}
impl Rules {
    pub(super) fn read(
        &mut self,
        db: &Connection,
        plan: &mut Plan,
        incremental: bool,
        control: &textflow_compute::RunControl,
    ) -> Result<(Arc<[Rule]>, bool)> {
        // BEGIN IMMEDIATE already excludes commits from other writers until
        // both the selected rules and the new results have been recorded.
        let revision: i64 = db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        let selection = store::digest(&json!([
            plan.dictionary_scopes(),
            plan.ordered()
                .filter(|n| RESOURCES.contains(&n.node_type.as_str()))
                .map(|n| (&n.node_id, &n.node_type, &n.config))
                .collect::<Vec<_>>()
        ]))?;
        let mut next = None;
        let reusable = incremental && !plan.options.text_routes.is_empty();
        let retained = reusable.then(|| std::mem::take(&mut self.branches));
        let result = self.load(revision, selection, incremental, || {
            let (rules, scopes) = plan.rules(db, control)?;
            next = Some(scopes);
            Ok(rules)
        })?;
        if let Some(scopes) = next {
            self.scopes = scopes;
        }
        // The independent branch cache checks every selected rule and
        // document. An edit in a sibling must not evict unrelated analyses.
        if let Some(cache) = retained {
            self.branches = cache;
        }
        self.scopes.bind(&mut plan.options)?;
        Ok(result)
    }

    fn load(
        &mut self,
        revision: i64,
        selection: String,
        incremental: bool,
        fetch: impl FnOnce() -> Result<Vec<Rule>>,
    ) -> Result<(Arc<[Rule]>, bool)> {
        if incremental
            && let Some(entry) = &self.entry
            && entry.revision == revision
            && entry.selection == selection
        {
            return Ok((entry.rules.clone(), true));
        }
        *self = Self::default();
        let rules: Arc<[Rule]> = fetch()?.into();
        const LIMIT: usize = 32 * 1024 * 1024;
        let bytes = std::mem::size_of_val(rules.as_ref())
            + rules
                .iter()
                .map(|r| crate::materialize::rule_heap(r) as usize)
                .sum::<usize>();
        if bytes <= LIMIT {
            self.entry = Some(Entry {
                revision,
                selection,
                rules: rules.clone(),
            });
        }
        Ok((rules, false))
    }
}

impl Session {
    /// Document inserts and removals normally change one row. An edited row
    /// is deleted and reinserted at the same position. If the change count
    /// indicates a cascade, discard even the dictionary snapshot. All other
    /// writers (including the dictionary editor) still invalidate via SQLite.
    pub(in crate::native) fn change_document<T>(
        &mut self,
        root: &Path,
        key: &str,
        expected: u64,
        edit: impl FnOnce(&Connection, &mut Value) -> Result<T>,
    ) -> Result<T> {
        self.mutate(root, key, |tx| {
            *tx.saved = None;
            tx.rule_cache.requests = Default::default();
            let before = tx.db.total_changes();
            let reply = edit(tx.db, tx.m)?;
            if tx.db.total_changes().checked_sub(before) != Some(expected) {
                *tx.rule_cache = Default::default();
            }
            Ok(reply)
        })
    }

    /// Saving only the graph is not an external edit to document/rule tables.
    /// Keep the same SQLite connection so data_version still detects other writers.
    pub(in crate::native) fn save_graph<T>(
        &mut self,
        root: &Path,
        key: &str,
        edit: impl FnOnce(&mut Value) -> Result<T>,
    ) -> Result<T> {
        self.mutate(root, key, |tx| edit(tx.m))
    }

    fn mutate<T>(
        &mut self,
        root: &Path,
        key: &str,
        edit: impl FnOnce(Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.mutate_checked(root, key, edit, || Ok(()))
    }

    pub(super) fn mutate_checked<T>(
        &mut self,
        root: &Path,
        key: &str,
        edit: impl FnOnce(Transaction<'_>) -> Result<T>,
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<T> {
        self.published = None;
        let path = store::child(root, "project.db")?;
        let file = Handle::from_path(&path)?;
        if self.active.as_ref().is_none_or(|slot| slot.file != file) {
            self.active = None;
            let db = store::connect(root, true)?;
            ensure!(
                Handle::from_path(&path)? == file,
                "项目数据库已被替换，请重新打开"
            );
            self.active = Some(Active {
                db,
                file,
                compilation: Default::default(),
                rules: Rules::default(),
                plugins: Default::default(),
                saved: None,
            });
        }
        let active = self.active.as_mut().unwrap();
        let reply = store::mutate_on(
            &mut active.db,
            root,
            key,
            |tx, m| {
                edit(Transaction {
                    db: tx,
                    m,
                    compilation: &mut active.compilation,
                    rule_cache: &mut active.rules,
                    plugin_cache: &mut active.plugins,
                    exports_cache: &mut self.exports,
                    archive: &mut self.archive,
                    saved: &mut active.saved,
                })
            },
            before_commit,
        );
        if reply.is_err() || (active.rules.entry.is_none() && active.saved.is_none()) {
            self.active = None;
        }
        reply.map(|(value, manifest)| {
            self.published = Some(manifest);
            value
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_elsewhere_revoke_a_cached_dictionary_even_when_size_is_unchanged() -> Result<()> {
        for mode in ["DELETE", "WAL"] {
            let scratch = tempfile::tempdir()?;
            let db_path = scratch.path().join("project.db");
            let external = Connection::open(&db_path)?;
            external.pragma_update(None, "journal_mode", mode)?;
            external.execute_batch(
                "CREATE TABLE schema_meta(key TEXT PRIMARY KEY,value TEXT);
                INSERT INTO schema_meta VALUES('schema_version','2026-05-v1');
                CREATE TABLE corpus_documents(id TEXT PRIMARY KEY);
                INSERT INTO corpus_documents VALUES('one');
                CREATE TABLE dependent(doc_id TEXT REFERENCES corpus_documents(id) ON DELETE CASCADE);
                INSERT INTO dependent VALUES('one');
                CREATE TABLE entries(term TEXT);
                INSERT INTO entries VALUES('甲');",
            )?;
            store::atomic(
                &scratch.path().join("project.json"),
                &json!({
                    "id":"test","schema_version":"2.0.0","updated_at":"then",
                    "workflow_definitions":[],"run_history":[],"dictionary_set":{"storage":"project.db"},
                    "results":{"storage":"project.db"},"corpus_views":[]
                }),
            )?;
            let mut s = Session::default();
            let read = |s: &mut Session, key: &str, incremental: bool| {
                s.mutate(scratch.path(), "test", |tx| {
                    let db = tx.db;
                    let cache = tx.rule_cache;
                    let revision: i64 = db.query_row("PRAGMA data_version", [], |r| r.get(0))?;
                    let (rules, hit) = cache.load(revision, key.into(), incremental, || {
                        Ok(vec![Rule {
                            source: db.query_row("SELECT term FROM entries", [], |r| r.get(0))?,
                            kind: textflow_compute::Kind::Stopwords,
                            id: "1".into(),
                            enabled: true,
                            target: None,
                        }])
                    })?;
                    Ok((rules[0].source.clone(), hit))
                })
            };
            assert_eq!(read(&mut s, "one", true)?, ("甲".into(), false));
            assert_eq!(read(&mut s, "one", true)?, ("甲".into(), true));
            s.change_document(scratch.path(), "test", 1, |db, _| {
                db.execute("INSERT INTO corpus_documents VALUES('two')", [])?;
                Ok(())
            })?;
            assert_eq!(read(&mut s, "one", true)?, ("甲".into(), true));
            // One explicit deletion plus the foreign-key side effect invalidates
            // the proof that only the selected document was modified.
            s.change_document(scratch.path(), "test", 1, |db, _| {
                db.execute("DELETE FROM corpus_documents WHERE id='one'", [])?;
                Ok(())
            })?;
            assert_eq!(read(&mut s, "one", true)?, ("甲".into(), false));
            external.execute("UPDATE entries SET term='乙'", [])?;
            // A subsequent Studio edit must not hide an intervening writer.
            s.change_document(scratch.path(), "test", 1, |db, _| {
                db.execute("DELETE FROM corpus_documents WHERE id='two'", [])?;
                Ok(())
            })?;
            assert_eq!(read(&mut s, "one", true)?, ("乙".into(), false));
            assert_eq!(read(&mut s, "one", true)?, ("乙".into(), true));
            assert_eq!(read(&mut s, "one", false)?, ("乙".into(), false));
            assert_eq!(read(&mut s, "two", true)?, ("乙".into(), false));
            external.execute_batch(
                "CREATE TRIGGER edits AFTER INSERT ON schema_meta BEGIN DELETE FROM entries;END;",
            )?;
            assert!(read(&mut s, "two", true).is_err());
            assert_eq!(
                external.query_row("SELECT term FROM entries", [], |r| r.get::<_, String>(0))?,
                "乙"
            );
        }
        Ok(())
    }
}
