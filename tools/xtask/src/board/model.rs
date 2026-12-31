//! Board state is a projection of append-only task revisions.
use super::cli::Filter;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, str::FromStr};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(super) struct Id(pub u64);

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TF-{:03}", self.0)
    }
}

impl FromStr for Id {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.to_ascii_uppercase()
            .strip_prefix("TF-")
            .filter(|raw| raw.bytes().all(|v| v.is_ascii_digit()))
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|n| *n > 0 && *n <= i64::MAX as u64)
            .map(Id)
            .ok_or_else(|| format!("Invalid task ID {s:?}, expected TF-001"))
    }
}

impl TryFrom<String> for Id {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<Id> for String {
    fn from(id: Id) -> Self {
        id.to_string()
    }
}

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
pub(super) enum Priority {
    P0,
    P1,
    #[default]
    P2,
    P3,
}

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Status {
    #[default]
    Backlog,
    Planned,
    InProgress,
    Blocked,
    Review,
    Done,
}

impl Status {
    pub const ALL: [Self; 6] = [
        Self::Backlog,
        Self::Planned,
        Self::InProgress,
        Self::Blocked,
        Self::Review,
        Self::Done,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Backlog => "待规划",
            Self::Planned => "已计划",
            Self::InProgress => "进行中",
            Self::Blocked => "阻塞",
            Self::Review => "待验收",
            Self::Done => "已完成",
        }
    }
    pub fn reserved(self) -> bool {
        matches!(self, Self::InProgress | Self::Blocked | Self::Review)
    }
    pub fn available(self) -> bool {
        matches!(self, Self::Backlog | Self::Planned)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Task {
    pub id: Id,
    pub version: u64,
    pub title: String,
    pub module: String,
    pub priority: Priority,
    pub status: Status,
    pub plan: String,
    pub accept: String,
    pub scope: Vec<String>,
    pub depends_on: Vec<Id>,
    pub owner: Option<String>,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub progress: String,
    pub blocker: Option<String>,
    pub evidence: Option<String>,
    pub commit: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Event {
    pub actor: String,
    pub branch: String,
    pub action: String,
    pub note: String,
    pub at: String,
    pub status: Status,
    pub version: u64,
}

#[derive(Debug, Serialize)]
pub(super) struct Entry {
    #[serde(flatten)]
    pub task: Task,
    pub history: Vec<Event>,
}

#[derive(Default)]
pub(super) struct Ledger {
    pub revision: u64,
    pub entries: BTreeMap<Id, Entry>,
}

#[derive(Serialize)]
pub(super) struct View<'a> {
    #[serde(flatten)]
    pub entry: &'a Entry,
    pub waiting_on: Vec<Id>,
    pub conflicts: Vec<Id>,
    pub ready: bool,
}

#[derive(Serialize)]
pub(super) struct Report<'a> {
    pub revision: u64,
    pub tasks: Vec<View<'a>>,
}

impl Ledger {
    pub fn task(&self, id: Id) -> Result<&Task> {
        self.entries
            .get(&id)
            .map(|entry| &entry.task)
            .ok_or_else(|| anyhow::anyhow!("Unknown task {id}"))
    }

    pub fn push(&mut self, seq: u64, task: Task, event: Event) -> Result<()> {
        let version = self.entries.get(&task.id).map_or(1, |v| v.task.version + 1);
        ensure!(
            seq == self.revision + 1
                && task.version == version
                && event.version == version
                && event.status == task.status
                && task.updated_at == event.at,
            "Inconsistent board history at event {seq}"
        );
        self.revision = seq;
        if let Some(entry) = self.entries.get_mut(&task.id) {
            entry.task = task;
            entry.history.push(event);
        } else {
            self.entries.insert(
                task.id,
                Entry {
                    task,
                    history: vec![event],
                },
            );
        }
        Ok(())
    }

    pub fn obstacles(&self, task: &Task) -> Result<(Vec<Id>, Vec<Id>)> {
        let mut waiting = Vec::new();
        for id in &task.depends_on {
            if self.task(*id)?.status != Status::Done {
                waiting.push(*id);
            }
        }
        let conflicts = self
            .entries
            .values()
            .map(|entry| &entry.task)
            .filter(|other| {
                other.id != task.id
                    && other.status.reserved()
                    && super::scope::overlap(&other.scope, &task.scope)
            })
            .map(|other| other.id)
            .collect();
        Ok((waiting, conflicts))
    }

    pub fn report(&self, filter: &Filter, selected: Option<Id>) -> Result<Report<'_>> {
        if let Some(id) = selected {
            self.task(id)?;
        }
        let mut tasks = Vec::new();
        for entry in self.entries.values() {
            let t = &entry.task;
            if selected.is_some_and(|v| v != t.id)
                || filter.status.is_some_and(|v| v != t.status)
                || filter
                    .owner
                    .as_ref()
                    .is_some_and(|v| t.owner.as_ref() != Some(v))
                || filter.module.as_ref().is_some_and(|v| v != &t.module)
            {
                continue;
            }
            let (waiting_on, conflicts) = if t.status.available() {
                self.obstacles(t)?
            } else {
                (vec![], vec![])
            };
            let ready = t.status.available()
                && !t.scope.is_empty()
                && !t.accept.is_empty()
                && waiting_on.is_empty()
                && conflicts.is_empty();
            if !filter.ready || ready {
                tasks.push(View {
                    entry,
                    waiting_on,
                    conflicts,
                    ready,
                });
            }
        }
        tasks.sort_by_key(|v| {
            let t = &v.entry.task;
            (t.status, t.priority, std::cmp::Reverse(&t.updated_at), t.id)
        });
        Ok(Report {
            revision: self.revision,
            tasks,
        })
    }
}
