use std::{
    collections::HashMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Model, ModelFile, catalog, download, model};

mod sources;
#[cfg(test)]
mod tests;

/// Sibling of the running executable, independent of workspace preferences.
pub const BUNDLED_DIR: &str = "bundled-models";
const RECEIPT: &str = "textflow-model.json";
const BUFFER_SIZE: usize = 128 * 1024;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Missing,
    Ready,
    Corrupt,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub id: String,
    pub state: State,
    pub bytes: u64,
    pub path: PathBuf,
    /// True only when the active copy is supplied by this application.
    #[serde(default)]
    pub bundled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
    pub file: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug)]
pub struct ModelStore {
    root: PathBuf,
    bundled: Option<PathBuf>,
}

impl ModelStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|parent| parent.join(BUNDLED_DIR)));
        Self {
            root: root.into(),
            bundled,
        }
    }
    /// Inspect or provision an explicit directory without using any fallback
    /// from the build or verification tool's own installation.
    pub fn user_only(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            bundled: None,
        }
    }
    /// The user-managed location. Individual models may resolve elsewhere.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Query the nearest existing parent. Opening the model center never
    /// creates the target directory or a placeholder model.
    pub fn free_bytes(&self) -> Option<u64> {
        let parent = self.root.ancestors().find(|p| p.is_dir())?;
        fs2::available_space(parent).ok()
    }
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.sources()?.resolve(model(id)?).path)
    }

    /// Cheap status for UI startup. Recheck content with verify before inference.
    pub fn inventory(&self) -> Result<Vec<Status>> {
        let sources = self.sources()?;
        Ok(catalog()
            .iter()
            .map(|m| sources.resolve(m).status(m))
            .collect())
    }

    /// None downloads only catalogued files. Some(path) never accesses the network.
    pub fn install(
        &self,
        id: &str,
        source: Option<&Path>,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
    ) -> Result<PathBuf> {
        self.install_model(model(id)?, source, emit, cancel)
    }

    /// Let a caller arbitrate stop vs. commit at the final publication boundary.
    pub fn install_with_publish(
        &self,
        id: &str,
        source: Option<&Path>,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
        publish: &dyn Fn() -> Result<()>,
    ) -> Result<PathBuf> {
        self.stage(model(id)?, source, emit, cancel, publish)
    }

    /// Full streaming hash verification. A model's directory never controls what is executed.
    pub fn verify(
        &self,
        id: &str,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
    ) -> Result<PathBuf> {
        self.verify_model(model(id)?, emit, cancel)
    }

    /// Use these exact bytes to initialize an inference session. Checking a path
    /// and then opening it separately would permit a concurrent replacement.
    pub fn load_verified(&self, id: &str) -> Result<HashMap<String, Vec<u8>>> {
        self.load_verified_matching(id, |_| true)
    }

    /// Verify user receipts and hash each selected file from either source
    /// before handing its exact bytes to a loader. A predicate only selects
    /// from the trusted catalog.
    pub fn load_verified_matching(
        &self,
        id: &str,
        include: fn(&str) -> bool,
    ) -> Result<HashMap<String, Vec<u8>>> {
        let mut files = HashMap::new();
        self.read_model(
            model(id)?,
            &mut |_| {},
            &|| false,
            Some(&mut files),
            include,
        )?;
        Ok(files)
    }

    /// Delete only assets listed in the trusted catalog, never unknown files or directories.
    pub fn remove(&self, id: &str) -> Result<()> {
        self.remove_model(model(id)?)
    }

    fn lock(&self) -> Result<File> {
        self.check_user_location()?;
        fs::create_dir_all(&self.root).context("无法建立模型目录")?;
        check_directory(&fs::symlink_metadata(&self.root)?)?;
        let path = self.root.join(".textflow-models.lock");
        if let Some(meta) = entry(&path)? {
            check_file(&meta)?;
        }
        let handle = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .context("模型目录不可写")?;
        handle
            .try_lock()
            .context("另一个进程正在管理模型，请稍后重试")?;
        Ok(handle)
    }
    fn install_model(
        &self,
        m: &Model,
        source: Option<&Path>,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
    ) -> Result<PathBuf> {
        self.stage(m, source, emit, cancel, &|| Ok(()))
    }
    fn stage(
        &self,
        m: &Model,
        source: Option<&Path>,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
        publish: &dyn Fn() -> Result<()>,
    ) -> Result<PathBuf> {
        check_cancel(cancel)?;
        let _lock = self.lock()?;
        ensure!(
            !m.offline_only() || source.is_some(),
            "Kokoro 已随包提供，请从同版程序的 bundled-models/{} 离线导入。",
            m.id
        );
        check_space(m, self.free_bytes())?;
        let dest = self.root.join(&m.id);
        let repair = if let Some(meta) = entry(&dest)? {
            check_directory(&meta)?;
            owned(&dest, m)?;
            // Keep unrelated notes on removal and never replace a mixed folder.
            for item in fs::read_dir(&dest)? {
                let name = item?.file_name();
                ensure!(
                    name == RECEIPT || m.files.iter().any(|f| name == f.name.as_str()),
                    "模型目录含有其他文件，无法覆盖。请先备份并移出其他文件。"
                );
            }
            true
        } else {
            false
        };

        if m.id == crate::acceleration::ID
            && let Some(path) = source
            && path.is_file()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
        {
            ensure!(
                m.archives
                    .iter()
                    .any(|a| name.eq_ignore_ascii_case(&a.name)
                        || name.eq_ignore_ascii_case(&a.remote)),
                "请选择独立 CPU 包 {}。旧版 DirectML 安装文件不适用。",
                m.archives[0].name
            );
        }
        let local = source.map(source_root).transpose()?;
        let scratch = tempfile::Builder::new()
            .prefix(".textflow-stage-")
            .tempdir_in(&self.root)
            .context("无法创建模型临时目录")?;
        let agent = local.is_none().then(download::client);
        let mut done = 0;
        for file in m.downloads() {
            check_cancel(cancel)?;
            emit(Progress {
                file: file.name.clone(),
                done,
                total: m.download_bytes(),
            });
            check_cancel(cancel)?;
            let mut input: Box<dyn Read + '_> = if let Some(ref folder) = local {
                Box::new(import_file(folder, file)?)
            } else {
                Box::new(download::open(
                    agent.as_ref().context("下载连接未初始化")?,
                    file,
                    cancel,
                ))
            };
            let path = scratch.path().join(&file.name);
            let mut output = File::create_new(&path).context("模型目录不可写")?;
            let mut progress = |current| {
                emit(Progress {
                    file: file.name.clone(),
                    done: done + current,
                    total: m.download_bytes(),
                })
            };
            transfer(file, &mut input, &mut output, &mut progress, cancel)
                .with_context(|| format!("写入 {} 失败", file.name))?;
            output.sync_all()?;
            drop(output);
            done += file.size;
        }
        if !m.archives.is_empty() {
            crate::acceleration::extract(scratch.path(), m, emit, cancel)?;
        }
        let times = m
            .files
            .iter()
            .map(|file| fs::metadata(scratch.path().join(&file.name)).map(|meta| stamp(&meta)))
            .collect::<std::io::Result<_>>()?;
        let record = Receipt {
            schema: 1,
            id: m.id.clone(),
            fingerprint: m.fingerprint(),
            modified: times,
        };
        let mut receipt = File::create_new(scratch.path().join(RECEIPT))?;
        receipt.write_all(&serde_json::to_vec(&record)?)?;
        receipt.sync_all()?;
        drop(receipt);
        check_cancel(cancel)?;
        publish()?;
        if repair {
            let previous = scratch.path().with_extension("previous");
            ensure!(entry(&previous)?.is_none(), "发现重名的暂存目录，请重试");
            fs::rename(&dest, &previous).context("原模型正在使用，请结束运行后重试")?;
            if let Err(err) = fs::rename(scratch.path(), &dest) {
                fs::rename(&previous, &dest)
                    .with_context(|| format!("请从 {} 恢复原模型", previous.display()))?;
                return Err(err).context("新模型未能写入，已恢复原模型");
            }
            remove_known(&previous, m)
                .with_context(|| format!("新模型已安装，旧文件保留在 {}", previous.display()))?;
        } else {
            fs::rename(scratch.path(), &dest).context("未能发布模型，请确认目录可写")?;
        }
        Ok(dest)
    }

    fn verify_model(
        &self,
        m: &Model,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
    ) -> Result<PathBuf> {
        self.read_model(m, emit, cancel, None, |_| true)
    }

    fn read_model(
        &self,
        m: &Model,
        emit: &mut dyn FnMut(Progress),
        cancel: &dyn Fn() -> bool,
        mut keep: Option<&mut HashMap<String, Vec<u8>>>,
        include: fn(&str) -> bool,
    ) -> Result<PathBuf> {
        check_cancel(cancel)?;
        let path = self.installed(m)?;
        let mut done = 0;
        for file in m.files.iter().filter(|f| include(&f.name)) {
            check_cancel(cancel)?;
            emit(Progress {
                file: file.name.clone(),
                done,
                total: m.bytes(),
            });
            let mut input = checked_file(&path.join(&file.name), file.size)?;
            let mut progress = |count| {
                emit(Progress {
                    file: file.name.clone(),
                    done: done + count,
                    total: m.bytes(),
                })
            };
            if let Some(files) = keep.as_mut() {
                let bytes = verified_bytes(file, &mut input, &mut progress, cancel)?;
                files.insert(file.name.clone(), bytes);
            } else {
                transfer(
                    file,
                    &mut input,
                    &mut std::io::sink(),
                    &mut progress,
                    cancel,
                )?;
            }
            done += file.size;
        }
        check_cancel(cancel)?;
        Ok(path)
    }

    pub(crate) fn installed(&self, m: &Model) -> Result<PathBuf> {
        let source = self.sources()?.resolve(m);
        source.check(m)?;
        Ok(source.path)
    }

    fn remove_model(&self, m: &Model) -> Result<()> {
        ensure!(
            !self.sources()?.resolve(m).bundled,
            "内置模型为只读，不能从模型库移除。"
        );
        let _lock = self.lock()?;
        let dir = self.root.join(&m.id);
        if entry(&dir)?.is_none() {
            return Ok(());
        }
        remove_known(&dir, m)
    }
}

/// Keep a single immutable copy of the exact bytes that passed verification.
/// Read directly into its final allocation. The extra byte lets a concurrent
/// append be detected without growing the entire model buffer.
fn verified_bytes(
    file: &ModelFile,
    input: &mut File,
    emit: &mut dyn FnMut(u64),
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>> {
    let size = usize::try_from(file.size)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size.checked_add(1).context("模型大小无效")?)
        .context("内存不足，无法载入模型")?;
    let mut hash = Sha256::new();
    let mut last = 0;
    loop {
        check_cancel(cancel)?;
        let begin = bytes.len();
        let limit = (size + 1 - begin).min(BUFFER_SIZE);
        let read = input
            .take(limit as u64)
            .read_to_end(&mut bytes)
            .context("无法读取完整模型文件")?;
        ensure!(
            bytes.len() <= size,
            "{} 大于模型清单指定的 {} 字节",
            file.name,
            file.size
        );
        if read == 0 {
            break;
        }
        hash.update(&bytes[begin..]);
        if bytes.len() < size && bytes.len() - last >= 1024 * 1024 {
            last = bytes.len();
            emit(last as u64);
        }
    }
    ensure!(
        bytes.len() == size,
        "{} 不完整，需要 {} 字节，实际收到 {} 字节",
        file.name,
        file.size,
        bytes.len()
    );
    ensure!(
        crate::catalog::hex(&hash.finalize()) == file.sha256,
        "{} 的 SHA-256 校验失败，请重新下载或使用正确版本的离线文件。",
        file.name
    );
    emit(file.size);
    check_cancel(cancel)?;
    Ok(bytes)
}

pub(crate) fn transfer(
    f: &ModelFile,
    input: &mut dyn Read,
    output: &mut dyn Write,
    emit: &mut dyn FnMut(u64),
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let mut buf = vec![0; BUFFER_SIZE];
    let mut hash = Sha256::new();
    let mut done = 0;
    let mut last = 0;
    loop {
        check_cancel(cancel)?;
        let got = input
            .read(&mut buf)
            .context("无法读取完整文件，请检查网络或离线文件")?;
        if got == 0 {
            break;
        }
        done += got as u64;
        ensure!(
            done <= f.size,
            "{} 大于模型清单指定的 {} 字节",
            f.name,
            f.size
        );
        output
            .write_all(&buf[..got])
            .context("模型写入失败，请检查磁盘剩余空间")?;
        hash.update(&buf[..got]);
        if done < f.size && done - last >= 1024 * 1024 {
            emit(done);
            last = done;
        }
    }
    ensure!(
        done == f.size,
        "{} 不完整，需要 {} 字节，实际收到 {} 字节",
        f.name,
        f.size,
        done
    );
    ensure!(
        crate::catalog::hex(&hash.finalize()) == f.sha256,
        "{} 的 SHA-256 校验失败，请重新下载或使用正确版本的离线文件。",
        f.name
    );
    emit(done);
    check_cancel(cancel)
}

pub(crate) fn check_cancel(cancel: &dyn Fn() -> bool) -> Result<()> {
    ensure!(!cancel(), "已取消模型操作");
    Ok(())
}

fn check_space(m: &Model, free: Option<u64>) -> Result<()> {
    if let Some(free) = free {
        ensure!(
            free >= m.staging_bytes(),
            "模型盘可用空间不足。安装需要约 {:.1} MB，仅剩 {:.1} MB。可在模型中心切换至其他磁盘的文件夹，或在启动前设置 TEXTFLOW_MODEL_DIR。",
            m.staging_bytes() as f64 / 1e6,
            free as f64 / 1e6
        );
    }
    Ok(())
}

fn source_root(source: &Path) -> Result<PathBuf> {
    let source = std::path::absolute(source)?;
    let meta = fs::symlink_metadata(&source).context("找不到离线模型文件或文件夹")?;
    let mut root = if meta.is_file() {
        check_file(&meta)?;
        source.parent().context("离线文件没有父目录")?.to_owned()
    } else {
        source
    };
    if root.file_name().is_some_and(|f| f == "onnx")
        && entry(&root.join("config.json"))?.is_none()
        && let Some(parent) = root.parent()
    {
        root = parent.to_owned();
    }
    check_directory(&fs::symlink_metadata(&root)?)?;
    Ok(root)
}

fn import_file(root: &Path, f: &ModelFile) -> Result<File> {
    let original = root.join(&f.remote);
    let flat = root.join(original.file_name().context("模型清单无效")?);
    let local = root.join(&f.name);
    // A copied TextFlow folder has the canonical names. A Hugging Face download
    // may retain the converted model's original name or the onnx/ subdirectory.
    for path in [&flat, &original, &local] {
        if let Some(parent) = path.parent()
            && parent != root
            && let Some(meta) = entry(parent)?
        {
            check_directory(&meta)?;
        }
        if entry(path)?.is_some() {
            return checked_file(path, f.size);
        }
    }
    bail!(
        "离线目录缺少 {}，需要 {}，请按该模型的文件清单准备。",
        f.name,
        f.remote
    )
}

fn entry(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("无法读取 {}", path.display())),
    }
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

pub(crate) fn check_file(meta: &Metadata) -> Result<()> {
    ensure!(
        !linked(meta) && meta.is_file(),
        "模型文件必须是普通文件，不支持链接或重解析点"
    );
    Ok(())
}

pub(crate) fn check_directory(meta: &Metadata) -> Result<()> {
    ensure!(
        !linked(meta) && meta.is_dir(),
        "模型目录不可使用文件、链接或重解析点"
    );
    Ok(())
}

fn checked_file(path: &Path, size: u64) -> Result<File> {
    let meta =
        fs::symlink_metadata(path).with_context(|| format!("缺少模型文件 {}", path.display()))?;
    check_file(&meta)?;
    ensure!(
        meta.len() == size,
        "{} 的文件大小不符，应为 {} 字节。请使用清单指定的版本。",
        path.display(),
        size
    );
    File::open(path).with_context(|| format!("无法读取模型文件 {}", path.display()))
}

fn stamp(meta: &Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u8,
    id: String,
    fingerprint: String,
    modified: Vec<u128>,
}

fn owned(dir: &Path, m: &Model) -> Result<Receipt> {
    check_directory(&fs::symlink_metadata(dir)?)?;
    let path = dir.join(RECEIPT);
    let meta = fs::symlink_metadata(&path)
        .context("未找到 TextFlow 模型安装记录，已保留目录。请将模型从外部目录导入。")?;
    check_file(&meta)?;
    ensure!(meta.len() <= 8192, "模型安装记录无效");
    let r: Receipt = serde_json::from_reader(File::open(path)?.take(8192))
        .context("模型安装记录损坏，已保留目录")?;
    ensure!(
        r.schema == 1
            && r.id == m.id
            && r.fingerprint == m.fingerprint()
            && r.modified.len() == m.files.len(),
        "目录中存在其他版本的模型，请先备份并移出旧目录。"
    );
    for file in &m.files {
        if let Some(meta) = entry(&dir.join(&file.name))? {
            check_file(&meta)?;
        }
    }
    Ok(r)
}

fn remove_known(dir: &Path, m: &Model) -> Result<()> {
    owned(dir, m)?;
    for file in &m.files {
        let path = dir.join(&file.name);
        if let Some(meta) = entry(&path)? {
            check_file(&meta)?;
            fs::remove_file(&path).with_context(|| {
                format!(
                    "无法移除 {}，请先结束正在使用此模型的任务。",
                    path.display()
                )
            })?;
        }
    }
    fs::remove_file(dir.join(RECEIPT))?;
    match fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(e) => Err(e).context("无法移除空的模型目录"),
    }
}
