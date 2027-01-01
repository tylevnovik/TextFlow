//! Pinned Windows x64 runtime. DLLs are never taken from a model project or search path.
//! Consumers must keep RuntimeFiles alive for the lifetime of the native session.
use crate::{Model, ModelStore, Progress};
use anyhow::Result;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

pub const ID: &str = "ort-cpu-x64";
pub const RETIRED_ID: &str = "ort-directml-x64";
pub const MIGRATION: &str = "旧包 ort-directml-x64 已退役。使用 ORT CPU 请在模型中心单独安装 ort-cpu-x64，或运行 textflow-compute --model-install ort-cpu-x64。";

#[derive(Debug)]
pub struct RuntimeFiles {
    pub onnxruntime: PathBuf,
    // These handles deny writes and renames from verification through DLL load.
    _held: Vec<File>,
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) use win::extract;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::verified_runtime;

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn verified_runtime(_store: &ModelStore) -> Result<RuntimeFiles> {
    anyhow::bail!("此加速包仅适用于 Windows x64。")
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub(crate) fn extract(
    _stage: &Path,
    _model: &Model,
    _emit: &mut dyn FnMut(Progress),
    _cancel: &dyn Fn() -> bool,
) -> Result<()> {
    anyhow::bail!("此加速包仅适用于 Windows x64。")
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::*;
    use crate::store::{check_cancel, check_directory, check_file, transfer};
    use anyhow::{Context, ensure};
    use std::{fs, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    /// Only the exact signed-source archive digest has been accepted before here.
    /// Never use a path supplied by a ZIP member as an output filename.
    pub(crate) fn extract(
        stage: &Path,
        m: &Model,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        ensure!(m.id == ID, "未知的加速包");
        let total = m.download_bytes();
        for package in &m.archives {
            check_cancel(cancel)?;
            let path = stage.join(&package.name);
            let mut zip = zip::ZipArchive::new(File::open(&path)?).context("无法读取 NuGet 包")?;
            for asset in m
                .files
                .iter()
                .filter(|f| f.repository == package.repository)
            {
                check_cancel(cancel)?;
                let mut input = zip
                    .by_name(&asset.remote)
                    .with_context(|| format!("加速包缺少 {}", asset.remote))?;
                ensure!(
                    input.is_file() && input.size() == asset.size,
                    "加速包内容与清单不符"
                );
                let mut output = File::create_new(stage.join(&asset.name))?;
                emit(Progress {
                    file: format!("提取 {}", asset.name),
                    done: total,
                    total,
                });
                transfer(asset, &mut input, &mut output, &mut |_| {}, cancel)?;
                output.sync_all()?;
            }
            drop(zip);
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn hold_dir(path: &Path) -> Result<File> {
        let handle = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        check_directory(&handle.metadata()?)?;
        Ok(handle)
    }

    /// Pin both directories and all installed files using Win32 sharing modes.
    /// This function does not load code. Use the returned absolute paths only.
    pub fn verified_runtime(store: &ModelStore) -> Result<RuntimeFiles> {
        let spec = crate::model(ID)?;
        let path = store
            .installed(spec)
            .context("请先在模型中心安装或修复 ort-cpu-x64，旧版合用包不能替代它。")?;
        let mut held = vec![hold_dir(store.root())?, hold_dir(&path)?];
        let path = path.canonicalize()?;
        ensure!(
            path.parent() == Some(&store.root().canonicalize()?),
            "加速包路径无效"
        );
        for f in &spec.files {
            let mut input = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path.join(&f.name))
                .with_context(|| format!("无法读取或锁定 {}，请检查加速包", f.name))?;
            let meta = input.metadata()?;
            check_file(&meta)?;
            ensure!(
                meta.len() == f.size,
                "{} 的文件大小不符，请重新安装加速包。",
                f.name
            );
            transfer(f, &mut input, &mut std::io::sink(), &mut |_| {}, &|| false)?;
            held.push(input);
        }
        Ok(RuntimeFiles {
            onnxruntime: path.join("onnxruntime.dll"),
            _held: held,
        })
    }
}
