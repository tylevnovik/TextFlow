//! Workbooks and large CSVs use private, unnamed temporary files rather
//! than keeping large allocations in the UI process. Never link or reopen
//! published run outputs. A missing/damaged cache always permits rendering.
use super::{Arc, File, Key, Mutex, Path, VecDeque, io};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, Write};

const BUDGET: u64 = 256 << 20;
const MAXIMUM: u64 = 128 << 20;
const MAX_FILES: usize = 12;

#[derive(Default)]
pub(super) struct Large {
    entries: VecDeque<(Key, Arc<Stored>)>,
    used: u64,
}

impl Large {
    pub(super) fn get(&mut self, key: Key) -> Option<Arc<Stored>> {
        let i = self.entries.iter().position(|e| e.0 == key)?;
        let pair = self.entries.remove(i)?;
        let item = pair.1.clone();
        self.entries.push_back(pair);
        Some(item)
    }
    pub(super) fn put(&mut self, key: Key, item: Stored) {
        if self.get(key).is_some() {
            return;
        }
        while self.used + item.length > BUDGET || self.entries.len() >= MAX_FILES {
            self.used -= self.entries.pop_front().unwrap().1.length;
        }
        self.used += item.length;
        self.entries.push_back((key, Arc::new(item)));
    }
    pub(super) fn invalidate(&mut self, bad: &Arc<Stored>) {
        // Another output may already have regenerated this fingerprint.
        if let Some(i) = self
            .entries
            .iter()
            .position(|(_, item)| Arc::ptr_eq(bad, item))
            && let Some((_, item)) = self.entries.remove(i)
        {
            self.used -= item.length;
        }
    }
}

pub(super) struct Stored {
    file: Mutex<File>,
    length: u64,
    digest: Key,
}

fn transfer(source: &mut File, target: &mut File, bytes: u64) -> io::Result<Key> {
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut input = source.take(bytes + 1);
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        target.write_all(&buf[..n])?;
    }
    if input.limit() != 1 {
        return Err(io::Error::other("unexpected cache size"));
    }
    Ok(hash.finalize().into())
}
impl Stored {
    pub(super) fn capture(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        let length = meta.len();
        if !meta.is_file() || length <= super::MAX_ITEM as u64 || length > MAXIMUM {
            return None;
        }
        let mut file = tempfile::tempfile().ok()?;
        let digest = transfer(&mut File::open(path).ok()?, &mut file, length).ok()?;
        Some(Self {
            file: Mutex::new(file),
            length,
            digest,
        })
    }
    pub(super) fn write(&self, path: &Path) -> io::Result<()> {
        let mut scratch = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        let mut src = self
            .file
            .lock()
            .map_err(|_| io::Error::other("cache unavailable"))?;
        src.rewind()?;
        let hash = transfer(&mut src, scratch.as_file_mut(), self.length)?;
        if hash != self.digest {
            return Err(io::Error::other("invalid cached export"));
        }
        scratch.persist_noclobber(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::ExportCache;
    use std::fs;
    #[test]
    fn reuse_survives_modified_exports_and_rejects_partial_files() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut cache = ExportCache::default();
        cache.begin("first", false);
        let original = dir.path().join("first.xlsx");
        let next = dir.path().join("next.xlsx");
        let bytes = vec![57u8; super::super::MAX_ITEM + 64];
        let key = [33; 32];
        assert!(!cache.write(key, &original, || Ok(fs::write(&original, &bytes)?))?);
        fs::write(&original, b"user edits")?;
        cache.begin("first", true);
        assert!(cache.write(key, &next, || unreachable!())?);
        assert_eq!(fs::read(&next)?, bytes);
        assert_eq!(fs::read(&original)?, b"user edits");
        let handle = cache.large.lock().unwrap().get(key).unwrap();
        handle.file.lock().unwrap().set_len(4)?;
        let fallback = dir.path().join("fallback.xlsx");
        assert!(!cache.write(key, &fallback, || Ok(fs::write(&fallback, &bytes)?))?);
        assert_eq!(fs::read(&fallback)?, bytes);
        let last = dir.path().join("last.xlsx");
        assert!(cache.write(key, &last, || unreachable!())?);
        assert_eq!(fs::read(&last)?, bytes);
        assert_eq!(cache.large.lock().unwrap().used, bytes.len() as u64);
        cache.begin("second", true);
        assert_eq!(cache.large.lock().unwrap().used, 0);
        Ok(())
    }
}
