//! Reissue every sink into a private subdirectory before committing any.
//! A single evicted or corrupt cache item takes the ordinary compute path.
use super::*;
use textflow_compute::RunControl;
use textflow_files::ExportCache;

impl Export {
    pub(in crate::native::pipeline) fn cacheable(&self) -> bool {
        self.files.len() == self.tickets.len()
    }
}

pub(in crate::native::pipeline) struct Delivery<'a> {
    pub dir: &'a Path,
    pub run: &'a str,
    pub plan: &'a Plan,
    pub title: &'a str,
    pub scope: &'a str,
    pub cache: &'a ExportCache,
    pub control: &'a RunControl,
}

pub(in crate::native::pipeline) fn reissue(
    target: &Delivery<'_>,
    report: &textflow_compute::Report,
    previous: &str,
    source: &str,
    exports: &mut [Export],
) -> Result<bool> {
    let stage = tempfile::Builder::new()
        .prefix(".reissue-")
        .tempdir_in(target.dir)?;
    const FOLDERS: [&str; 3] = ["outputs", "charts", "report"];
    for folder in FOLDERS {
        // Fresh private stage. Create a new directory or fail on any
        // pre-existing entry, including a symlink.
        fs::create_dir(stage.path().join(folder))?;
    }
    let mut meta = textflow_compute::exchange::analysis_report(report, target.title)?;
    meta.notes.push(run_note(target));
    meta.notes.push(format!(
        "输入及分析参数与 {source} 完全相同，本次复用该次计算的结果。"
    ));
    let old = format!("runs/{previous}/");
    let restore = |sink: &mut Export| -> Result<bool> {
        let start = Instant::now();
        ensure!(sink.cacheable(), "无法恢复完整的导出文件");
        // The ticket holds only the HTML body. Restore the current run's
        // notes and timing with this specific node's title, even if another
        // report shares the same table selection and cached body.
        let custom = target
            .plan
            .graph
            .node(&sink.node)
            .filter(|n| n.node_type == "save_html_report")
            .map(|node| {
                let mut header = Report {
                    title: options::report_title(node).unwrap_or(meta.title),
                    summary: meta.summary.clone(),
                    notes: meta.notes.clone(),
                    sheets: vec![],
                };
                panel_header(&mut header, target, node, Some(source));
                header
            });
        let header = custom.as_ref().unwrap_or(&meta);
        // One CSV sink can contain nearly all files. Divide those independent
        // writes on the same pool and collect in the original ticket order.
        let restore_file = |(name, ticket): (&mut String, &textflow_files::ExportTicket)| -> Result<Option<FileChecksum>> {
            target.control.check()?;
            // These paths were created in this process, never loaded from
            // project.json. Only the prefix with the new run id changes.
            let relative = name.strip_prefix(&old).context("导出文件不属于上次运行")?;
            let path = Path::new(relative);
            ensure!(
                path.components().all(|c| matches!(c, Component::Normal(_)))
                    && FOLDERS.iter().any(|f| path.starts_with(f)),
                "导出文件名无效"
            );
            let dest = stage.path().join(path);
            let parent = path.parent().context("无效的输出路径")?;
            if !FOLDERS.iter().any(|f| parent == Path::new(f)) {
                fs::create_dir_all(stage.path().join(parent))?;
            }
            if !ticket.restore(target.cache, &dest, header)? {
                return Ok(None);
            }
            // Check the final closed file, including the new HTML header.
            let checksum = transfer(&dest, io::sink(), target.control, None)?;
            *name = format!("runs/{}/{relative}", target.run);
            Ok(Some(checksum))
        };
        let restored: Vec<_> = if sink.files.len() >= 4 && runtime::threads() > 1 {
            runtime::install(|| {
                sink.files
                    .par_iter_mut()
                    .zip(&sink.tickets)
                    .map(restore_file)
                    .collect::<Result<_>>()
            })?
        } else {
            sink.files
                .iter_mut()
                .zip(&sink.tickets)
                .map(restore_file)
                .collect::<Result<_>>()?
        };
        let Some(checksums) = restored.into_iter().collect() else {
            return Ok(false);
        };
        sink.checksums = checksums;
        sink.reused = sink.files.len();
        sink.elapsed = start.elapsed().as_secs_f64() * 1000.;
        Ok(true)
    };
    let hits: Vec<bool> = if exports.len() > 1 && runtime::threads() > 1 {
        runtime::install(|| exports.par_iter_mut().map(restore).collect::<Result<_>>())?
    } else {
        exports.iter_mut().map(restore).collect::<Result<_>>()?
    };
    target.control.check()?;
    if hits.contains(&false) {
        return Ok(false);
    }
    for folder in FOLDERS {
        fs::rename(stage.path().join(folder), target.dir.join(folder))?;
    }
    Ok(true)
}
