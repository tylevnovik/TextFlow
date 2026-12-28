//! Choose one directory for a model. Never combine files across sources or
//! silently replace a damaged or out-of-date user copy with a bundled one.
use super::*;
use crate::Task;

pub(super) struct Sources<'a> {
    user: &'a Path,
    use_user: bool,
    bundled: Option<&'a Path>,
}

pub(super) struct Source {
    pub path: PathBuf,
    pub bundled: bool,
    present: bool,
}

impl ModelStore {
    // An environment override can point to the bundle or a (possibly new)
    // subdirectory. Check aliases as well, before creating even a lock file.
    fn inside_bundle(&self) -> Result<bool> {
        let Some(bundle) = &self.bundled else {
            return Ok(false);
        };
        if self.root.starts_with(bundle) {
            return Ok(true);
        }
        if entry(bundle)?.is_some() {
            for parent in std::path::absolute(&self.root)?.ancestors() {
                if entry(parent)?.is_some() {
                    return Ok(parent.canonicalize()?.starts_with(bundle.canonicalize()?));
                }
            }
        }
        Ok(false)
    }

    pub(crate) fn check_user_location(&self) -> Result<()> {
        ensure!(
            !self.inside_bundle()?,
            "内置模型目录为只读，请为用户模型选择其他文件夹。"
        );
        Ok(())
    }

    pub(super) fn sources(&self) -> Result<Sources<'_>> {
        let mut bundled = None;
        if let Some(dir) = &self.bundled
            && let Some(meta) = entry(dir)?
        {
            check_directory(&meta)?;
            bundled = Some(dir.as_path());
        }
        let use_user = if let Some(meta) = entry(&self.root)? {
            check_directory(&meta)?;
            !self.inside_bundle()?
        } else {
            false
        };
        Ok(Sources {
            user: &self.root,
            use_user,
            bundled,
        })
    }
}

impl Sources<'_> {
    pub(super) fn resolve(&self, m: &Model) -> Source {
        let path = self.user.join(&m.id);
        // Only an absent directory permits fallback. A metadata error or a
        // malformed receipt belongs to this specific model and must surface.
        let present = self.use_user && !matches!(entry(&path), Ok(None));
        if !present
            && m.task != Task::Acceleration
            && let Some(dir) = self.bundled
        {
            let path = dir.join(&m.id);
            if !matches!(entry(&path), Ok(None)) {
                return Source {
                    path,
                    bundled: true,
                    present: true,
                };
            }
        }
        Source {
            path,
            bundled: false,
            present,
        }
    }
}

impl Source {
    pub(super) fn check(&self, m: &Model) -> Result<Option<Receipt>> {
        ensure!(
            self.present,
            "尚未安装 {}，请在模型中心下载或离线导入。",
            m.name
        );
        if self.bundled {
            // An archive has no per-machine ownership receipt; it contains
            // only the exact files named and hashed by the built-in catalog.
            check_directory(&fs::symlink_metadata(&self.path)?)?;
            Ok(None)
        } else {
            owned(&self.path, m).map(Some)
        }
    }

    pub(super) fn status(self, m: &Model) -> Status {
        let mut status = Status {
            id: m.id.clone(),
            state: if self.present {
                State::Corrupt
            } else {
                State::Missing
            },
            bytes: 0,
            path: self.path.clone(),
            bundled: self.bundled,
        };
        if !self.present {
            return status;
        }
        let Ok(receipt) = self.check(m) else {
            return status;
        };
        let mut valid = true;
        for (index, file) in m.files.iter().enumerate() {
            match entry(&self.path.join(&file.name)) {
                Ok(Some(meta)) if check_file(&meta).is_ok() => {
                    status.bytes += meta.len();
                    valid &= meta.len() == file.size
                        && receipt
                            .as_ref()
                            .is_none_or(|r| stamp(&meta) == r.modified[index]);
                }
                _ => valid = false,
            }
        }
        if valid {
            status.state = State::Ready;
        }
        status
    }
}
