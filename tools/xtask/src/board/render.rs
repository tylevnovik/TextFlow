use super::{
    ids,
    model::{Report, Status, Task, View},
    workspace::Paths,
};
use anyhow::{Context, Result, ensure};
use std::{fmt::Write as _, io::Write as _, path::Path};
use tempfile::NamedTempFile;

fn owner(t: &Task) -> &str {
    t.owner.as_deref().unwrap_or(if t.status == Status::Done {
        "历史补录"
    } else {
        "未分配"
    })
}

fn signal(v: &View<'_>) -> String {
    let t = &v.entry.task;
    if let Some(blocker) = &t.blocker {
        return format!("阻塞原因  {blocker}");
    }
    if t.status.available() {
        let mut notes = Vec::new();
        if !v.waiting_on.is_empty() {
            notes.push(format!("等待 {}", ids(&v.waiting_on)));
        }
        if !v.conflicts.is_empty() {
            notes.push(format!("范围重叠 {}", ids(&v.conflicts)));
        }
        if t.scope.is_empty() {
            notes.push("待定写入范围".to_owned());
        }
        if t.accept.is_empty() {
            notes.push("待定验收标准".to_owned());
        }
        if v.ready {
            notes.push("可认领".to_owned());
        }
        return notes.join(" · ");
    }
    t.evidence.as_ref().unwrap_or(&t.progress).clone()
}

pub(super) fn terminal(report: &Report<'_>, detail: bool, paths: &Paths) {
    println!(
        "TextFlow  项目看板     {} 项 · 版本 {}",
        report.tasks.len(),
        report.revision
    );
    if report.tasks.is_empty() {
        println!("没有匹配的任务。用 cargo xtask board add --help 查看登记方法。");
    }
    let mut last = None;
    for view in &report.tasks {
        let t = &view.entry.task;
        if last != Some(t.status) {
            println!("\n{}", t.status.label());
            last = Some(t.status);
        }
        println!(
            "  {}  {:?}  {}  [{}]  {}  v{}",
            t.id,
            t.priority,
            t.title,
            t.module,
            owner(t),
            t.version
        );
        let note = signal(view);
        if !note.is_empty() {
            println!("    {note}");
        }
        if detail {
            println!(
                "    范围  {}\n    前置  {}",
                t.scope.join("、"),
                ids(&t.depends_on)
            );
            for (label, value) in [
                ("计划", &*t.plan),
                ("验收", &t.accept),
                (
                    "进度",
                    if t.status == Status::InProgress {
                        ""
                    } else {
                        &t.progress
                    },
                ),
                ("分支", t.branch.as_deref().unwrap_or_default()),
                ("基线", t.base.as_deref().unwrap_or_default()),
                ("提交", t.commit.as_deref().unwrap_or_default()),
            ] {
                if !value.is_empty() {
                    println!("    {label}  {value}");
                }
            }
            for e in &view.entry.history {
                println!(
                    "    v{}  {}  {}  {}  {}  {}",
                    e.version, e.at, e.actor, e.branch, e.action, e.note
                );
            }
        }
    }
    if paths.html.is_file() {
        println!("\n看板  {}", paths.html.display());
    } else {
        println!("\n用 cargo xtask board export 生成本地看板。");
    }
}

fn md(input: &str) -> String {
    // Everything in the board may be authored by another agent. Keep notes text-only.
    let mut out = String::new();
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '|' | '~' | '!' | '#' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn markdown(report: &Report<'_>) -> String {
    let mut out = format!(
        "# TextFlow 项目看板\n\n版本 {} · {} 项 · 时间为 UTC · [打开交互看板](index.html)\n\n由 `cargo xtask board` 自动生成。用命令更新任务，手工修改会被替换。\n",
        report.revision,
        report.tasks.len()
    );
    for status in Status::ALL {
        let group = report
            .tasks
            .iter()
            .filter(|v| v.entry.task.status == status);
        let count = group.clone().count();
        writeln!(out, "\n## {} · {count}", status.label()).unwrap();
        for v in group {
            let t = &v.entry.task;
            writeln!(
                out,
                "\n### {} · {:?} · {}\n",
                t.id,
                t.priority,
                md(&t.title)
            )
            .unwrap();
            writeln!(
                out,
                "- {} · {} · v{} · {}",
                md(&t.module),
                md(owner(t)),
                t.version,
                t.updated_at
            )
            .unwrap();
            for (label, value) in [
                ("当前", signal(v)),
                ("计划", t.plan.clone()),
                ("验收标准", t.accept.clone()),
                ("写入", t.scope.join("、")),
                ("依赖", ids(&t.depends_on)),
                (
                    "进展",
                    if t.status == Status::InProgress {
                        String::new()
                    } else {
                        t.progress.clone()
                    },
                ),
                ("分支", t.branch.clone().unwrap_or_default()),
                ("基线", t.base.clone().unwrap_or_default()),
                ("提交", t.commit.clone().unwrap_or_default()),
            ] {
                if !value.is_empty() {
                    writeln!(out, "- {label}　{}", md(&value)).unwrap();
                }
            }
            out.push_str("\n<details><summary>登记历史</summary>\n\n");
            for e in &v.entry.history {
                writeln!(
                    out,
                    "- v{} · {} · {} · {} · {}　{}",
                    e.version,
                    e.at,
                    md(&e.actor),
                    md(&e.branch),
                    md(&e.action),
                    md(&e.note)
                )
                .unwrap();
            }
            out.push_str("\n</details>\n");
        }
    }
    out
}

fn replace(path: &Path, contents: &str) -> Result<()> {
    ensure!(
        !path.is_symlink(),
        "Refusing a redirected board view: {}",
        path.display()
    );
    let mut file = NamedTempFile::new_in(path.parent().context("No board directory")?)?;
    file.write_all(contents.as_bytes())?;
    file.flush()?;
    file.persist(path)
        .with_context(|| format!("Replacing {}", path.display()))?;
    Ok(())
}

pub(super) fn publish(paths: &Paths, report: &Report<'_>) -> Result<()> {
    let json = serde_json::to_string(report)?
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let page = include_str!("view/index.html")
        .replace("/*STYLES*/", include_str!("view/board.css"))
        .replace("/*SCRIPT*/", include_str!("view/board.js"))
        .replace("/*DATA*/", &json);
    replace(&paths.markdown, &markdown(report))?;
    replace(&paths.html, &page)?;
    replace(
        &paths.updates,
        &format!("window.receiveTextFlowBoard({json});\n"),
    )
}
