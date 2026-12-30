//! Exercise the same ranking and catalog used by F2. Only static titles,
//! task hints and built-in definition metadata go into the capture.
use super::*;
use anyhow::{Context as _, Result, ensure};
use coach::{Goal, tasks::TASKS};

impl Studio {
    pub(crate) fn check_coach_index(&self) -> Result<Vec<Value>> {
        let all = guide_entries(self, Section::All);
        let mut report = Vec::new();
        let mut check = |target: Target, query: String, how: &str, aliases: &str| -> Result<()> {
            let entry = all
                .iter()
                .find(|e| e.target == target)
                .with_context(|| format!("not in F2: {target:?}"))?;
            let rank = |q: &str| {
                guided_matches(&all, q, true)
                    .iter()
                    .position(|&i| all[i].target == target)
                    .map(|at| at + 1)
            };
            let id = match &target {
                Target::Coach(Goal::Parameter(kind, key, _)) => {
                    let id = format!("{kind} {key}");
                    ensure!(rank(&id) == Some(1), "F2 field by ID: {id}");
                    id
                }
                Target::Coach(Goal::Add(kind)) => kind.clone(),
                Target::Coach(Goal::Action(task)) => format!("{task:?}"),
                Target::Course(path) => format!("{path:?}"),
                _ => unreachable!(),
            };
            report.push(json!({
                "page": entry.page.label(), "group": entry.group, "id": id,
                "title": entry.title, "query": query, "rank": rank(&query),
                "how": how, "aliases": aliases,
            }));
            Ok(())
        };
        for &task in TASKS {
            check(
                Target::Coach(Goal::Action(task)),
                task.title().into(),
                task.how(),
                task.aliases(),
            )?;
        }
        for (track, _) in self.coach_paths() {
            check(
                Target::Course(track),
                track.title().into(),
                track.how(),
                track.keywords(),
            )?;
        }
        for def in self.ws.node_definitions.iter() {
            check(
                Target::Coach(Goal::Add(def.kind.clone())),
                format!("添加{}", def.title),
                &def.description,
                &def.kind,
            )?;
            for p in &def.params {
                check(
                    Target::Coach(Goal::Parameter(def.kind.clone(), p.param_id.clone(), None)),
                    format!("{} {}", def.title, p.label),
                    &p.description,
                    &p.param_id,
                )?;
            }
        }
        ensure!(report.len() == all.iter().filter(|e| e.target != Target::Resume).count());
        Ok(report)
    }
}
