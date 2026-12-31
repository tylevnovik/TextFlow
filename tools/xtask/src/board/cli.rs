use super::model::{Id, Priority, Status};

#[derive(clap::Args)]
#[command(
    after_help = "Run from a TextFlow worktree. Use TEXTFLOW_AGENT or --agent for writes.\nExamples:\n  cargo xtask board list --ready\n  cargo xtask board show TF-001 --json\n  cargo xtask board claim TF-001 --agent editor\n  cargo xtask board update TF-001 \"Checked the callers\" --agent editor"
)]
pub struct Args {
    /// Stable agent name. Defaults to TEXTFLOW_AGENT. Required for task changes.
    #[arg(long, global = true)]
    pub(super) agent: Option<String>,
    /// Fail if the task changed since the supplied task version.
    #[arg(long, global = true)]
    pub(super) if_version: Option<u64>,
    /// Print structured tasks, prerequisites, conflicts and history.
    #[arg(long, global = true)]
    pub(super) json: bool,
    #[command(subcommand)]
    pub(super) command: Option<Action>,
}

#[derive(clap::Subcommand)]
pub(super) enum Action {
    /// List tasks. With no command, list the whole board.
    List(Filter),
    /// Inspect one task, including all progress notes and handoffs.
    Show { id: Id },
    /// Print paths to the shared local database and generated views.
    Paths,
    /// Rebuild Markdown and HTML from the latest committed events.
    Export,
    /// Register a backlog item, plan it, or claim it immediately.
    Add(Create),
    /// Prepare a task for execution. Repeated scopes/dependencies replace the previous set.
    Plan(Edit),
    /// Amend a task without changing its status. Active tasks require their owner.
    Edit(Edit),
    /// Start work and reserve the task's declared paths.
    Claim { id: Id },
    /// Record a milestone on a task you hold.
    Update { id: Id, note: String },
    /// Record why an active task must wait. Its paths stay reserved.
    Blocked { id: Id, reason: String },
    /// Continue a blocked task or take a review back for corrections.
    Resume { id: Id, note: String },
    /// Return work to planned and free the paths for a handoff.
    Release { id: Id, note: String },
    /// Request acceptance with test evidence and an optional Git commit.
    Review(Check),
    /// Archive a verified result. A reviewer may close work submitted for review.
    Done(Check),
    /// Reopen a completed task if no started dependents rely on it.
    Reopen { id: Id, reason: String },
}

#[derive(Default, clap::Args)]
pub(super) struct Filter {
    #[arg(long)]
    pub status: Option<Status>,
    #[arg(long)]
    pub owner: Option<String>,
    #[arg(long)]
    pub module: Option<String>,
    /// Only unclaimed tasks with scope, acceptance and no outstanding dependencies or overlaps.
    #[arg(long)]
    pub ready: bool,
}

#[derive(clap::Args)]
pub(super) struct Create {
    pub title: String,
    #[command(flatten)]
    pub fields: Fields,
    /// Put the new task in Planned instead of the backlog.
    #[arg(long, conflicts_with_all = ["claim", "completed"])]
    pub planned: bool,
    /// Reserve the declared scope immediately. Requires --accept and --scope.
    #[arg(long, conflicts_with = "completed")]
    pub claim: bool,
    /// Register prior verified work at an existing commit, without simulating its progress.
    #[arg(long, requires = "evidence", value_name = "COMMIT")]
    pub completed: Option<String>,
    /// Recorded verification for prior work.
    #[arg(long, requires = "completed")]
    pub evidence: Option<String>,
}

#[derive(clap::Args)]
pub(super) struct Edit {
    pub id: Id,
    #[arg(long)]
    pub title: Option<String>,
    #[command(flatten)]
    pub fields: Fields,
}

#[derive(clap::Args)]
pub(super) struct Fields {
    /// Module or subsystem, required when creating a task.
    #[arg(long)]
    pub module: Option<String>,
    /// P0 is highest. New tasks default to P2.
    #[arg(long, ignore_case = true)]
    pub priority: Option<Priority>,
    /// Implementation steps or a reference to the plan.
    #[arg(long)]
    pub plan: Option<String>,
    /// Acceptance criteria.
    #[arg(long)]
    pub accept: Option<String>,
    /// Repository-relative writable path, optionally file#symbol. Repeat for multiple paths.
    #[arg(long)]
    pub scope: Vec<String>,
    /// Task IDs that must be done first. Repeat or separate with commas.
    #[arg(long, value_delimiter = ',')]
    pub depends_on: Vec<Id>,
    /// Remove all prerequisite IDs when replanning or editing.
    #[arg(long, conflicts_with = "depends_on")]
    pub clear_deps: bool,
}

#[derive(clap::Args)]
pub(super) struct Check {
    pub id: Id,
    #[arg(long)]
    pub evidence: String,
    /// A local Git revision. Resolved to its full commit ID before saving.
    #[arg(long)]
    pub commit: Option<String>,
}
