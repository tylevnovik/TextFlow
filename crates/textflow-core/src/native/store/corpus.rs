//! Read the full input projection of the selected run. A compute request
//! can omit metadata from this file, so its digest cannot stand in for it.
use super::{DigestIo, checksum, child};
use crate::{model::field, native::table_source::hex};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(PartialEq, Eq)]
pub(in crate::native) struct Snapshot {
    path: PathBuf,
    expected: Option<String>,
}

/// A cache may keep a read-only handle to one verified snapshot only.
/// All other cases use byte verification on each independent request.
#[derive(Default)]
pub(in crate::native) struct Receipt {
    #[cfg(windows)]
    protected: Option<same_file::Handle>,
}

impl Snapshot {
    pub(in crate::native) fn for_run(root: &Path, run: &Value) -> Result<Self> {
        let dir = child(&child(root, "runs")?, field(run, "run_id"))?;
        Ok(Self {
            path: child(&dir, "corpus_snapshot.json")?,
            expected: checksum(&run["execution_plan"], "corpus_sha256")?,
        })
    }

    pub(in crate::native) fn directory(&self) -> &Path {
        self.path.parent().expect("snapshot has a run directory")
    }

    fn open(&self) -> Result<File> {
        File::open(&self.path).context("找不到该次运行的原文快照。为避免错配，未使用当前语料。")
    }

    /// The parser must consume the entire JSON array, including its end.
    /// Do not publish any decoded documents before verification succeeds.
    pub(in crate::native) fn scan<T>(
        &self,
        read: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<T> {
        self.verify(&mut self.open()?, read)
    }

    fn verify<T>(
        &self,
        file: &mut File,
        read: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<T> {
        let Some(expected) = &self.expected else {
            return read(file);
        };
        let mut stream = DigestIo::new(file);
        let value = read(&mut stream)?;
        ensure!(
            hex(stream.finish()) == *expected,
            "原文快照内容校验失败，请检查原运行或项目备份"
        );
        Ok(value)
    }

    /// A batch reuses one prepared projection. Across commands, a timestamp
    /// and length do not prove identity, even if both are unchanged.
    pub(in crate::native) fn current(&self, _receipt: &Receipt) -> Result<bool> {
        if self.expected.is_none() {
            return Ok(false);
        }
        #[cfg(windows)]
        if let Some(held) = &_receipt.protected
            && let Ok(current) = same_file::Handle::from_path(&self.path)
        {
            return Ok(&current == held);
        }
        self.scan(|reader| {
            // This path checks only bytes. Read larger blocks than the
            // JSON decoder to avoid a file call per small copy buffer.
            let mut blocks = io::BufReader::with_capacity(256 << 10, reader);
            io::copy(&mut blocks, &mut io::sink())?;
            Ok(true)
        })
    }

    pub(in crate::native) fn load(&self) -> Result<(Vec<u8>, Receipt)> {
        #[cfg(windows)]
        if self.expected.is_some() {
            use std::os::windows::fs::OpenOptionsExt;
            // Permit reads, copies, renames and deletion, but no in-place
            // writes to the verified file until the cache drops its handle.
            const SHARE_READ_DELETE: u32 = 1 | 4;
            if let Ok(mut f) = File::options()
                .read(true)
                .share_mode(SHARE_READ_DELETE)
                .open(&self.path)
            {
                let data = self.bytes(&mut f)?;
                return Ok((
                    data,
                    Receipt {
                        protected: same_file::Handle::from_file(f).ok(),
                    },
                ));
            }
        }
        Ok((self.bytes(&mut self.open()?)?, Receipt::default()))
    }

    fn bytes(&self, file: &mut File) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(usize::try_from(file.metadata()?.len())?)?;
        self.verify(file, |reader| {
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    }
}

#[cfg(test)]
mod tests;
