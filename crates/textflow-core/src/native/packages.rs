//! Snapshot SQLite through its online backup API. A staged restore is opened
//! by the normal reader before it can appear in the workspace.
mod migrate;
mod transfer;
use super::{RunControl, Task, projects, store};
use crate::{
    model::field,
    repository::{ProjectSource, file},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Component, Path, PathBuf},
};
use transfer::Transfer;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn db_copy(source: &Path, path: &Path, task: &mut Task<'_>) -> Result<()> {
    use rusqlite::backup::{Backup, StepResult};
    task.step(0.03, "生成数据库快照")?;
    let db = store::connect(source, false)?;
    let mut target = rusqlite::Connection::open(path)?;
    let snapshot = Backup::new(&db, &mut target)?;
    let mut last = 0;
    loop {
        task.control.check()?;
        match snapshot.step(1024).context("无法生成数据库快照")? {
            StepResult::Done => return task.step(0.25, "数据库快照已完成"),
            StepResult::More => {
                let pages = snapshot.progress();
                let percent = i64::from(pages.pagecount - pages.remaining) * 100
                    / i64::from(pages.pagecount.max(1));
                if percent > last {
                    task.step(
                        0.03 + 0.22 * percent as f32 / 100.,
                        format!("生成数据库快照 · {percent}%"),
                    )?;
                    last = percent;
                }
            }
            _ => anyhow::bail!("项目数据库正忙，请稍后重试"),
        }
    }
}

fn options(path: &Path, length: u64) -> SimpleFileOptions {
    // Already compressed files cost CPU to deflate for little size benefit.
    // Keep the original bytes; the ZIP CRC still covers every member.
    let compressed = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "gz" | "zip" | "png" | "jpg" | "jpeg" | "xlsx" | "docx" | "webp" | "parquet"
            )
        });
    let opts = SimpleFileOptions::default().large_file(length >= u32::MAX as u64);
    if compressed {
        opts.compression_method(CompressionMethod::Stored)
    } else {
        opts.compression_method(CompressionMethod::Deflated)
            .compression_level(Some(4))
    }
}

fn excluded(relative: &Path, package: bool) -> bool {
    relative.starts_with("cache")
        || relative.starts_with("exports/backups")
        || matches!(
            relative.to_str(),
            Some("project.db-wal" | "project.db-shm" | "project.db-journal")
        )
        || (package
            && relative
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("tfproj")))
}

fn files(
    dir: &Path,
    relative: &Path,
    paths: &mut Vec<(PathBuf, u64)>,
    package: bool,
    control: &RunControl,
) -> Result<()> {
    ensure!(relative.components().count() < 128, "项目目录层级过深");
    let current = dir.join(relative);
    let real = current.canonicalize()?;
    for entry in fs::read_dir(&current)? {
        control.check()?;
        let entry = entry?;
        let rel = relative.join(entry.file_name());
        if excluded(&rel, package) {
            continue;
        }
        let kind = entry.file_type()?;
        ensure!(
            !kind.is_symlink() && entry.path().canonicalize()?.parent() == Some(real.as_path()),
            "项目包含链接，无法完整复制"
        );
        if kind.is_dir() {
            files(dir, &rel, paths, package, control)?;
        } else {
            ensure!(kind.is_file(), "项目包含非常规文件");
            paths.push((rel, entry.metadata()?.len()));
        }
    }
    Ok(())
}

fn enumerate(root: &Path, package: bool, task: &mut Task<'_>) -> Result<Vec<(PathBuf, u64)>> {
    task.step(0.01, "读取项目文件清单")?;
    let mut members = vec![];
    files(root, Path::new(""), &mut members, package, task.control)?;
    members.sort_unstable();
    ensure!(
        members.iter().any(|(p, _)| p == Path::new("project.db")),
        "项目数据库缺失"
    );
    Ok(members)
}

pub(super) fn export(projects: &Path, p: &Value, mut task: Task<'_>) -> Result<Value> {
    let root = projects::find(projects, field(p, "project_id"))?;
    let archive = Path::new(field(p, "path"));
    ensure!(
        archive
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tfproj")),
        "项目包扩展名应为 .tfproj"
    );
    let parent = archive.parent().context("请选择备份位置")?;
    let mut members = enumerate(&root, true, &mut task)?;
    let scratch = tempfile::tempdir_in(parent)?;
    let snapshot = scratch.path().join("project.db");
    db_copy(&root, &snapshot, &mut task)?;
    for (path, length) in &mut members {
        if path == Path::new("project.db") {
            *length = snapshot.metadata()?.len();
        }
    }
    let total = members.iter().map(|(_, len)| u128::from(*len)).sum();
    let mut bytes = Transfer::new(total, 0.25, "写入备份");
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    let mut zip = ZipWriter::new(output.as_file_mut());
    let folder = root
        .file_name()
        .and_then(|s| s.to_str())
        .context("项目路径无效")?;
    for (path, length) in members {
        task.control.check()?;
        let name = path.to_str().context("项目文件名无效")?.replace('\\', "/");
        let source = if name == "project.db" {
            snapshot.clone()
        } else {
            root.join(&path)
        };
        let target = format!("{folder}/{name}");
        checked_name(&target)?;
        zip.start_file(target, options(&path, length))?;
        bytes.copy(&mut task, File::open(source)?, &mut zip, length)?;
    }
    task.step(0.90, "保存项目包目录")?;
    zip.finish()?;
    output.as_file().sync_all()?;
    task.commit("核对备份文件", "保存项目包")?;
    if p["replace_existing"] == true {
        output.persist(archive)?;
    } else {
        output
            .persist_noclobber(archive)
            .context("请指定新的备份文件名")?;
    }
    Ok(json!({"path":archive,"relative_path":archive}))
}

fn checked_name(name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    ensure!(
        !name.contains(['\\', ':', '\0'])
            && !name.starts_with('/')
            && name.split('/').all(|s| {
                let stem = s
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                !s.is_empty()
                    && s != "."
                    && s != ".."
                    && !s.ends_with([' ', '.'])
                    && !matches!(
                        stem.as_str(),
                        "nul" | "prn" | "con" | "aux" | "conin$" | "conout$"
                    )
                    && !stem
                        .strip_prefix("com")
                        .or_else(|| stem.strip_prefix("lpt"))
                        .is_some_and(|n| {
                            n.chars().count() == 1 && n.chars().next().unwrap().is_numeric()
                        })
            })
            && path.components().all(|c| matches!(c, Component::Normal(_)))
            && path.components().count() <= 128,
        "项目包路径无效"
    );
    Ok(path.to_owned())
}

fn extract(source: &Path, stage: &Path, task: &mut Task<'_>) -> Result<()> {
    task.step(0.01, "读取项目包目录")?;
    let mut zip = ZipArchive::new(File::open(source)?).context("请选择有效的 .tfproj 项目包")?;
    let roots: Vec<_> = zip
        .file_names()
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|name| {
            if name == "project.json" {
                Some(PathBuf::new())
            } else if name.ends_with("/project.json") && name.matches('/').count() == 1 {
                Some(PathBuf::from(name.split('/').next()?))
            } else {
                None
            }
        })
        .collect();
    ensure!(roots.len() == 1, "项目包需要且只能包含一个项目");
    let mut remaining = zip.decompressed_size().context("无法确认项目包解压大小")?;
    let mut bytes = Transfer::new(remaining, 0.01, "恢复文件");
    // The central directory gives a bound to check while streaming each entry.
    for i in 0..zip.len() {
        task.control.check()?;
        let item = zip.by_index(i)?;
        ensure!(!item.is_symlink(), "项目包内不允许链接");
        if item.is_dir() {
            continue;
        }
        let path = checked_name(&item.name()?)?;
        let relative = path
            .strip_prefix(&roots[0])
            .context("项目包出现项目外文件")?;
        ensure!(!relative.as_os_str().is_empty(), "无效的项目包目录");
        let length = item.size();
        remaining = remaining
            .checked_sub(u128::from(length))
            .context("项目包大小错误")?;
        ensure!(
            length == 0
                || !matches!(
                    relative.to_str(),
                    Some("project.db-wal" | "project.db-journal")
                ),
            "项目包含有未合并的数据库日志，请关闭原项目并重新备份"
        );
        if excluded(relative, true) {
            continue;
        }
        let target = stage.join(relative);
        fs::create_dir_all(target.parent().context("项目文件目录错误")?)?;
        let output = File::create_new(&target).context("项目包文件名冲突")?;
        bytes.copy(task, item, output, length)?;
    }
    ensure!(remaining == 0, "项目包文件总长度不一致");
    Ok(())
}

fn accept(
    dir: &Path,
    dest: &Path,
    m: &mut Value,
    rename: Option<&str>,
    task: &mut Task<'_>,
) -> Result<()> {
    task.step(0.89, "检查数据库完整性")?;
    projects::layout(dir)?;
    store::validate(m)?;
    let mut db = store::connect(dir, true)?;
    let watch = task.control.clone();
    db.progress_handler(16_384, Some(move || watch.is_stopping()))?;
    let integrity = db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0));
    db.progress_handler(0, None::<fn() -> bool>)?;
    task.control.check()?;
    let result = integrity?;
    ensure!(result == "ok", "项目数据库完整性检查失败");
    ensure!(
        db.query_row(
            "SELECT COUNT(*) FROM schema_meta WHERE key='native_pending_v1'",
            [],
            |row| row.get::<_, i64>(0)
        )? == 0,
        "项目存在未完成写入，请先在原工作区恢复"
    );
    drop(db);
    task.step(0.93, "核对项目与数据文件")?;
    if let Some(name) = rename {
        projects::identity(m, dest, name)?;
    } else {
        m["paths"]["root"] =
            format!("projects/{}", dest.file_name().unwrap().to_string_lossy()).into();
    }
    // Layout and data paths are relative to this copy, never to the source machine.
    for key in ["corpus", "dictionaries", "runs", "cache", "exports"] {
        m["paths"][format!("{key}_dir")] = key.into();
    }
    store::metadata(dir, m)?;
    store::atomic(&dir.join("project.json"), m)?;
    ProjectSource::verify_staged(dir, field(m, "id"))?;
    Ok(())
}

pub(super) fn import(
    cfg: &crate::engine::Config,
    projects: &Path,
    p: &Value,
    mut task: Task<'_>,
) -> Result<Value> {
    let stage = tempfile::Builder::new()
        .prefix(".tf-import-")
        .tempdir_in(projects)?;
    let path = Path::new(field(p, "path"));
    let directory = path.is_dir()
        || path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("project.json"));
    if directory {
        migrate::copy_source(path, stage.path(), &mut task)?;
    } else {
        extract(path, stage.path(), &mut task)?;
    }
    let mut m = file(&stage.path().join("project.json"))?;
    if directory || p["migrate"] == true || migrate::legacy(&m) {
        return migrate::publish(cfg, projects, stage, m, &mut task);
    }
    store::validate(&m)?;
    let mut duplicate = false;
    for folder in fs::read_dir(projects)? {
        task.control.check()?;
        let entry = folder?;
        let path = entry.path();
        if entry.file_type()?.is_dir()
            && path.extension().is_some_and(|s| s == "tfproj")
            && path.join("project.json").is_file()
            && file(&path.join("project.json"))?["id"] == m["id"]
        {
            duplicate = true;
            break;
        }
    }
    let name = field(&m, "name").trim();
    ensure!(!name.is_empty(), "项目包缺少名称");
    let renamed = duplicate.then(|| format!("{name} 导入副本"));
    let dest = projects::destination(projects, renamed.as_deref().unwrap_or(name))?;
    accept(stage.path(), &dest, &mut m, renamed.as_deref(), &mut task)?;
    task.commit("核对恢复内容", "添加恢复的项目")?;
    fs::rename(stage.path(), &dest)?;
    let _ = stage.keep();
    projects::remember(projects, field(&m, "id"), false).context(crate::outcome::Committed(
        "操作已提交，导入完成，请刷新项目列表",
    ))?;
    Ok(projects::summary(&dest, &m))
}

pub(super) fn duplicate(projects: &Path, p: &Value, mut task: Task<'_>) -> Result<Value> {
    let source = projects::find(projects, field(p, "project_id"))?;
    let name = field(p, "name").trim();
    ensure!(!name.is_empty(), "请填写副本名称");
    let dest = projects::destination(projects, name)?;
    let mut m = file(&source.join("project.json"))?;
    textflow_files::publish(&dest, |dir| {
        let mut paths = enumerate(&source, false, &mut task)?;
        db_copy(&source, &dir.join("project.db"), &mut task)?;
        paths.retain(|(path, _)| path != Path::new("project.db"));
        let total = paths.iter().map(|(_, len)| u128::from(*len)).sum();
        let mut bytes = Transfer::new(total, 0.25, "复制文件");
        for (path, length) in paths {
            task.control.check()?;
            let out = dir.join(&path);
            fs::create_dir_all(out.parent().context("项目目录无效")?)?;
            bytes.copy(
                &mut task,
                File::open(source.join(path))?,
                File::create_new(out)?,
                length,
            )?;
        }
        accept(dir, &dest, &mut m, Some(name), &mut task)?;
        task.commit("核对副本内容", "添加项目副本")
    })?;
    projects::remember(projects, field(&m, "id"), false).context(crate::outcome::Committed(
        "操作已提交，副本已创建，请刷新项目列表",
    ))?;
    Ok(projects::summary(&dest, &m))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_are_local_and_portable() {
        for name in [
            "/file",
            "../file",
            "x/../file",
            "x/./file",
            "C:/x",
            "dir\\file",
            "x/aux.txt",
            "file:stream",
            "dir./x",
            "NUL",
            "x/.. /y",
            "com1.txt",
        ] {
            assert!(checked_name(name).is_err(), "{name}");
        }
        assert!(checked_name("城市.tfproj/corpus/imported/研究.csv").is_ok());
    }
}
