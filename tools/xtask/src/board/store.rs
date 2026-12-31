//! The common Git directory is shared by linked worktrees, including detached ones.
//! SQLite serializes validation and appends. Views are replaceable, never an input.
use super::{
    cli::{Action, Filter},
    model::{Event, Id, Ledger, Task},
    render,
    workspace::{Actor, Workspace},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{fs, time::Duration};

pub(super) struct Store<'a> {
    workspace: &'a Workspace,
    db: Connection,
}

impl<'a> Store<'a> {
    pub fn open(workspace: &'a Workspace) -> Result<Self> {
        let file = &workspace.paths.database;
        fs::create_dir_all(file.parent().context("No board directory")?)?;
        ensure!(!file.is_symlink(), "Refusing a redirected board database");
        let mut db =
            Connection::open(file).with_context(|| format!("Opening {}", file.display()))?;
        db.busy_timeout(Duration::from_secs(15))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let app: u32 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        if version == 0 && app == 0 {
            let count: i64 =
                tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
            ensure!(count == 0, "Unrecognized database at {}", file.display());
            tx.execute_batch(
                "CREATE TABLE revisions (
                    seq INTEGER PRIMARY KEY,
                    task_id INTEGER NOT NULL,
                    version INTEGER NOT NULL,
                    task TEXT NOT NULL,
                    event TEXT NOT NULL,
                    UNIQUE(task_id, version)
                 ) STRICT;
                 PRAGMA application_id=0x54464244;
                 PRAGMA user_version=1;",
            )?;
        } else {
            ensure!(
                version == 1 && app == 0x54464244,
                "Unknown board format at {}. Check the tool revision.",
                file.display()
            );
        }
        tx.commit()?;
        Ok(Self { workspace, db })
    }

    pub fn read(&self) -> Result<Ledger> {
        read(&self.db)
    }

    pub fn change(&mut self, action: &Action, actor: &Actor, expected: Option<u64>) -> Result<Id> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ledger = read(&tx)?;
        let at = tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')", [], |r| {
            r.get(0)
        })?;
        let (task, event) = ledger.prepare(action, actor, expected, &self.workspace.root, at)?;
        tx.execute(
            "INSERT INTO revisions(task_id,version,task,event) VALUES (?1,?2,?3,?4)",
            params![
                i64::try_from(task.id.0)?,
                i64::try_from(task.version)?,
                serde_json::to_string(&task)?,
                serde_json::to_string(&event)?
            ],
        )?;
        tx.commit()?;
        Ok(task.id)
    }

    pub fn publish(&mut self) -> Result<()> {
        // Reacquire the writer lock and reread. A concurrent writer may have
        // committed since our append. Never overwrite a newer view with an older one.
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ledger = read(&tx)?;
        let report = ledger.report(&Filter::default(), None)?;
        render::publish(&self.workspace.paths, &report)?;
        tx.commit()?;
        Ok(())
    }
}

fn read(db: &Connection) -> Result<Ledger> {
    let mut ledger = Ledger::default();
    let mut query =
        db.prepare("SELECT seq, task_id, version, task, event FROM revisions ORDER BY seq")?;
    let mut rows = query.query([])?;
    while let Some(r) = rows.next()? {
        let seq = u64::try_from(r.get::<_, i64>(0)?)?;
        let task: Task = serde_json::from_str(&r.get::<_, String>(3)?)?;
        let event: Event = serde_json::from_str(&r.get::<_, String>(4)?)?;
        ensure!(
            task.id.0 == u64::try_from(r.get::<_, i64>(1)?)?
                && task.version == u64::try_from(r.get::<_, i64>(2)?)?,
            "Corrupt task revision {seq}"
        );
        ledger.push(seq, task, event)?;
    }
    Ok(ledger)
}
