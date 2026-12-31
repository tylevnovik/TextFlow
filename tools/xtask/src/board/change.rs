//! All state and scope checks run inside the same SQLite transaction as the append.
use super::{
    cli::{Action, Create, Edit, Fields},
    model::{Event, Id, Ledger, Status, Task},
    scope::{normalize, text},
    workspace::{Actor, Workspace},
};
use anyhow::{Result, bail, ensure};
use std::{collections::BTreeSet, path::Path};

impl Action {
    pub fn resolve_commit(&mut self, workspace: &Workspace) -> Result<()> {
        let input = match self {
            Self::Add(c) => &mut c.completed,
            Self::Review(c) | Self::Done(c) => &mut c.commit,
            _ => return Ok(()),
        };
        if let Some(value) = input {
            *value = workspace.commit(value)?;
        }
        Ok(())
    }

    fn existing(&self) -> Result<Id> {
        Ok(match self {
            Self::Plan(change) | Self::Edit(change) => change.id,
            Self::Claim { id }
            | Self::Update { id, .. }
            | Self::Blocked { id, .. }
            | Self::Release { id, .. }
            | Self::Resume { id, .. }
            | Self::Reopen { id, .. } => *id,
            Self::Review(check) | Self::Done(check) => check.id,
            _ => bail!("Expected a task mutation"),
        })
    }
}

impl Task {
    fn create(id: Id, spec: &Create, root: &Path, at: &str) -> Result<Self> {
        let mut task = Self {
            id,
            version: 1,
            title: text(&spec.title, "title", 180)?,
            module: String::new(),
            priority: Default::default(),
            status: Status::Backlog,
            plan: String::new(),
            accept: String::new(),
            scope: vec![],
            depends_on: vec![],
            owner: None,
            branch: None,
            base: None,
            progress: String::new(),
            blocker: None,
            evidence: None,
            commit: None,
            created_at: at.to_owned(),
            updated_at: at.to_owned(),
        };
        task.patch(&spec.fields, root)?;
        ensure!(
            !task.module.is_empty(),
            "Specify the owning module with --module"
        );
        Ok(task)
    }

    fn patch(&mut self, fields: &Fields, root: &Path) -> Result<()> {
        if let Some(v) = &fields.module {
            self.module = text(v, "--module", 100)?;
        }
        if let Some(v) = fields.priority {
            self.priority = v;
        }
        if let Some(v) = &fields.plan {
            self.plan = text(v, "--plan", 3000)?;
        }
        if let Some(v) = &fields.accept {
            self.accept = text(v, "--accept", 2000)?;
        }
        if !fields.scope.is_empty() {
            self.scope = normalize(root, &fields.scope)?;
        }
        if fields.clear_deps || !fields.depends_on.is_empty() {
            self.depends_on = fields
                .depends_on
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        Ok(())
    }

    fn edit(&mut self, change: &Edit, root: &Path, plan: bool) -> Result<String> {
        ensure!(
            self.status.available()
                || (!plan && matches!(self.status, Status::InProgress | Status::Blocked)),
            "Cannot edit {} in {}. Resume or reopen it first.",
            self.id,
            self.status.label()
        );
        let previous = self.clone();
        if let Some(v) = &change.title {
            self.title = text(v, "--title", 180)?;
        }
        self.patch(&change.fields, root)?;
        if plan {
            self.status = Status::Planned;
        }
        ensure!(*self != previous, "No changes to {}", self.id);
        let mut edits = Vec::new();
        if self.title != previous.title {
            edits.push(format!("标题 {}", self.title));
        }
        if self.module != previous.module {
            edits.push(format!("模块 {}", self.module));
        }
        if self.priority != previous.priority {
            edits.push(format!("优先级 {:?}", self.priority));
        }
        if self.plan != previous.plan {
            edits.push(format!("计划 {}", self.plan));
        }
        if self.accept != previous.accept {
            edits.push(format!("验收 {}", self.accept));
        }
        if self.scope != previous.scope {
            edits.push(format!("范围 {}", self.scope.join("、")));
        }
        if self.depends_on != previous.depends_on {
            edits.push(format!("前置任务 {}", super::ids(&self.depends_on)));
        }
        Ok(edits.join(" · "))
    }

    fn claim(&mut self, actor: &Actor) -> Result<()> {
        ensure!(
            self.status.available(),
            "{} is already {} (owner {})",
            self.id,
            self.status.label(),
            self.owner.as_deref().unwrap_or("—")
        );
        self.status = Status::InProgress;
        self.owner = Some(actor.name.clone());
        self.branch = Some(actor.branch.clone());
        self.base = Some(actor.head.clone());
        Ok(())
    }

    fn free(&mut self, note: &str) {
        self.status = Status::Planned;
        self.owner = None;
        self.base = None;
        self.branch = None;
        self.blocker = None;
        self.evidence = None;
        self.commit = None;
        self.progress = note.to_owned();
    }
}

impl Ledger {
    fn validate(&self, task: &Task) -> Result<()> {
        let mut pending = task.depends_on.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            ensure!(id != task.id, "Dependency cycle involving {id}");
            if seen.insert(id) {
                pending.extend(&self.task(id)?.depends_on);
            }
        }
        if task.status.available() {
            return Ok(());
        }
        let (waiting, conflicts) = self.obstacles(task)?;
        ensure!(
            waiting.is_empty(),
            "{} is waiting for {}",
            task.id,
            super::ids(&waiting)
        );
        if task.status.reserved() {
            ensure!(
                !task.scope.is_empty() && !task.accept.is_empty(),
                "Set --scope and --accept before claiming {}",
                task.id
            );
            ensure!(
                conflicts.is_empty(),
                "{} overlaps reserved paths on {}. Inspect the owner and coordinate first.",
                task.id,
                super::ids(&conflicts)
            );
        }
        Ok(())
    }

    pub fn prepare(
        &self,
        action: &Action,
        actor: &Actor,
        expected: Option<u64>,
        root: &Path,
        at: String,
    ) -> Result<(Task, Event)> {
        let (task, kind, note) = if let Action::Add(spec) = action {
            ensure!(
                expected.is_none(),
                "--if-version only applies to existing tasks"
            );
            let id = Id(self.entries.len() as u64 + 1);
            let mut task = Task::create(id, spec, root, &at)?;
            let kind = if spec.claim {
                task.claim(actor)?;
                "创建并认领"
            } else if spec.planned {
                task.status = Status::Planned;
                "列入计划"
            } else if let (Some(commit), Some(evidence)) = (&spec.completed, &spec.evidence) {
                task.status = Status::Done;
                task.evidence = Some(text(evidence, "--evidence", 3000)?);
                task.commit = Some(commit.clone());
                "补录验收"
            } else {
                "创建"
            };
            let note = match (&task.commit, &task.evidence) {
                (Some(commit), Some(evidence)) => format!("{evidence} · {commit}"),
                _ if spec.claim => format!("{} · {}", task.title, actor.head),
                _ => task.title.clone(),
            };
            (task, kind, note)
        } else {
            let mut task = self.task(action.existing()?)?.clone();
            if let Some(expected) = expected {
                ensure!(
                    task.version == expected,
                    "{} is at version {}, expected {expected}. Read it again.",
                    task.id,
                    task.version
                );
            }
            let (kind, note) = self.transition(&mut task, action, actor, root)?;
            task.version += 1;
            task.updated_at.clone_from(&at);
            (task, kind, note)
        };
        self.validate(&task)?;
        let event = Event {
            actor: actor.name.clone(),
            branch: actor.branch.clone(),
            action: kind.to_owned(),
            note,
            at,
            status: task.status,
            version: task.version,
        };
        Ok((task, event))
    }

    fn transition(
        &self,
        task: &mut Task,
        action: &Action,
        actor: &Actor,
        root: &Path,
    ) -> Result<(&'static str, String)> {
        use Status::*;
        let id = task.id;
        let status = task.status;
        let reviewer = status == Review && matches!(action, Action::Done(_));
        if status.reserved() && !reviewer {
            ensure!(
                task.owner.as_ref() == Some(&actor.name),
                "{id} is held by {}. Ask them to release it before a handoff.",
                task.owner.as_deref().unwrap_or("—")
            );
        }
        Ok(match action {
            Action::Plan(c) => ("计划", task.edit(c, root, true)?),
            Action::Edit(c) => ("调整", task.edit(c, root, false)?),
            Action::Claim { .. } => {
                task.claim(actor)?;
                (
                    "认领",
                    format!("{} · {}", actor.head, task.scope.join("、")),
                )
            }
            Action::Update { note, .. } if status.reserved() => {
                task.progress = text(note, "progress", 3000)?;
                ("进展", task.progress.clone())
            }
            Action::Blocked { reason, .. } if matches!(status, InProgress | Blocked) => {
                let reason = text(reason, "reason", 2000)?;
                task.status = Blocked;
                task.blocker = Some(reason.clone());
                ("阻塞", reason)
            }
            Action::Resume { note, .. } if matches!(status, Blocked | Review) => {
                task.status = InProgress;
                task.progress = text(note, "resume note", 3000)?;
                task.blocker = None;
                task.evidence = None;
                task.commit = None;
                ("继续", task.progress.clone())
            }
            Action::Release { note, .. } if status.reserved() => {
                let note = text(note, "handoff", 3000)?;
                task.free(&note);
                ("交接", note)
            }
            Action::Reopen { reason, .. } if status == Done => {
                if let Some(consumer) = self
                    .entries
                    .values()
                    .map(|e| &e.task)
                    .find(|other| !other.status.available() && other.depends_on.contains(&id))
                {
                    bail!(
                        "{} already relies on {id}. Open a follow-up or resolve the dependent task first.",
                        consumer.id
                    );
                }
                let note = text(reason, "reason", 2000)?;
                task.free(&note);
                ("重开", note)
            }
            Action::Review(c) | Action::Done(c) if status == InProgress || reviewer => {
                let done = matches!(action, Action::Done(_));
                task.status = if done { Done } else { Review };
                let mut note = text(&c.evidence, "--evidence", 3000)?;
                task.evidence = Some(note.clone());
                if let Some(commit) = &c.commit {
                    task.commit = Some(commit.clone());
                }
                if let Some(commit) = &task.commit {
                    note.push_str(&format!(" · {commit}"));
                }
                (if done { "验收" } else { "提交验收" }, note)
            }
            _ => bail!(
                "Cannot apply this action to {id} in {}. Inspect it with cargo xtask board show {id}.",
                status.label()
            ),
        })
    }
}
