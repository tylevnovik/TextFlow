//! Local project coordination. No board state is tracked, packaged or sent off-machine.
mod change;
mod cli;
mod model;
mod render;
mod scope;
mod store;
mod workspace;

use anyhow::{Result, ensure};
pub use cli::Args;
use cli::{Action, Filter};
use model::Id;
use store::Store;
use workspace::Workspace;

fn ids(values: &[Id]) -> String {
    if values.is_empty() {
        return "—".into();
    }
    values
        .iter()
        .map(Id::to_string)
        .collect::<Vec<_>>()
        .join("、")
}

pub fn run(args: Args) -> Result<()> {
    let workspace = Workspace::discover()?;
    let paths = &workspace.paths;
    let command = args
        .command
        .unwrap_or_else(|| Action::List(Filter::default()));
    let read_only = matches!(
        command,
        Action::List(_) | Action::Show { .. } | Action::Paths | Action::Export
    );
    ensure!(
        !read_only || args.if_version.is_none(),
        "--if-version only applies to task changes"
    );
    if matches!(command, Action::Export | Action::Paths) {
        if matches!(command, Action::Export) {
            Store::open(&workspace)?.publish()?;
        }
        if args.json {
            println!("{}", serde_json::to_string_pretty(paths)?);
        } else {
            println!(
                "数据库  {}\n看板    {}\n文档    {}",
                paths.database.display(),
                paths.html.display(),
                paths.markdown.display()
            );
        }
        return Ok(());
    }

    let mut store = Store::open(&workspace)?;
    let (filter, selected) = match command {
        Action::List(query) => (query, None),
        Action::Show { id } => (Filter::default(), Some(id)),
        mut change => {
            let actor = workspace.actor(args.agent)?;
            change.resolve_commit(&workspace)?;
            let id = store.change(&change, &actor, args.if_version)?;
            if let Err(error) = store.publish() {
                eprintln!(
                    "{id} 已写入数据库。视图刷新失败，排查后执行 cargo xtask board export，勿重复登记。{error:#}"
                );
            }
            (Filter::default(), Some(id))
        }
    };
    let ledger = store.read()?;
    let report = ledger.report(&filter, selected)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        render::terminal(&report, selected.is_some(), paths);
    }
    Ok(())
}
