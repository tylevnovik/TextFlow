//! Bounded, per-worker export reuse. Fingerprints include the complete ordered
//! data and schema, not the identity, mtime or filename of a previous run.
//! Only bytes taken from the private staging directory are cached. Earlier
//! exports may have been edited or removed and are never reopened on a hit.
mod large;
use crate::{Sheet, charts::Chart};
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
};

pub(crate) type Key = [u8; 32];
const LIMIT: usize = 16 * 1024 * 1024;
pub(crate) const MAX_ITEM: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 128;
type Words = Vec<(String, f64)>;

#[derive(Default)]
struct Entries {
    queue: VecDeque<(Key, Arc<[u8]>)>,
    size: usize,
}
impl Entries {
    fn get(&mut self, key: Key) -> Option<Arc<[u8]>> {
        let pos = self.queue.iter().position(|v| v.0 == key)?;
        let (_, v) = self.queue.remove(pos)?;
        self.queue.push_back((key, v.clone()));
        Some(v)
    }
    fn put(&mut self, key: Key, bytes: Arc<[u8]>) {
        if bytes.len() > MAX_ITEM || self.get(key).is_some() {
            return;
        }
        while self.queue.len() >= MAX_ENTRIES || self.size + bytes.len() > LIMIT {
            let (_, old) = self.queue.pop_front().unwrap();
            self.size -= old.len();
        }
        self.size += bytes.len();
        self.queue.push_back((key, bytes));
    }
}

#[derive(Default)]
pub struct ExportCache {
    project: String,
    files: Mutex<Entries>,
    large: Mutex<large::Large>,
    layouts: Mutex<VecDeque<u64>>,
    cloud: Mutex<Option<(Words, Option<Chart>)>>,
}
impl ExportCache {
    /// Reset on full execution, project changes and when the session is closed.
    pub fn begin(&mut self, project: &str, incremental: bool) {
        if !incremental || self.project != project {
            *self = Self {
                project: project.to_owned(),
                ..Default::default()
            };
        }
    }
    pub(crate) fn layout(
        &self,
        words: &[(String, f64)],
        build: impl FnOnce() -> Result<Option<Chart>>,
    ) -> Result<Option<Chart>> {
        if words.len() > 52 || words.iter().any(|(label, _)| label.len() > 4096) {
            return build();
        }
        // HTML and PNG may request the same layout at the same time.
        let Ok(mut cell) = self.cloud.lock() else {
            return build();
        };
        if let Some((terms, chart)) = &*cell
            && terms == words
        {
            return Ok(chart.clone());
        }
        let chart = build()?;
        *cell = Some((words.to_vec(), chart.clone()));
        Ok(chart)
    }
    pub(crate) fn write(
        &self,
        key: Key,
        path: &Path,
        render: impl FnOnce() -> Result<()>,
    ) -> Result<bool> {
        if self.restore(key, path)? {
            return Ok(true);
        }
        render()?;
        self.capture(key, path);
        Ok(false)
    }
    fn capture(&self, key: Key, path: &Path) {
        if let Some(bytes) = staged_bytes(path)
            && let Ok(mut set) = self.files.lock()
        {
            set.put(key, bytes);
        } else if can_spill(path)
            && let Some(item) = large::Stored::capture(path)
            && let Ok(mut large) = self.large.lock()
        {
            large.put(key, item)
        }
    }
    /// This inexpensive hint can only rule out a cache lookup. A matching
    /// layout, including a collision, still requires a full data fingerprint.
    /// When rows have changed, start rendering straight away so the archive
    /// worker can finish computing shared digests in the meantime.
    pub(crate) fn tabular(
        &self,
        tag: &str,
        tables: &[Sheet<'_>],
        path: &Path,
        render: impl FnOnce() -> Result<()>,
    ) -> Result<(Key, bool)> {
        let mut layout = DefaultHasher::new();
        tag.hash(&mut layout);
        for table in tables.iter().filter(|s| s.count > 0) {
            (table.key, table.label, &table.fields, table.count).hash(&mut layout);
        }
        let hint = layout.finish();
        if self.layouts.lock().is_ok_and(|q| q.contains(&hint)) {
            let key = Fingerprint::tabular(tag, tables)?;
            return Ok((key, self.write(key, path, render)?));
        }
        render()?;
        let key = Fingerprint::tabular(tag, tables)?;
        self.capture(key, path);
        if let Ok(mut q) = self.layouts.lock()
            && !q.contains(&hint)
        {
            if q.len() >= MAX_ENTRIES {
                q.pop_front();
            }
            q.push_back(hint);
        }
        Ok((key, false))
    }
    pub(crate) fn remember_html_body(&self, data: Box<[u8]>) -> Option<Key> {
        if data.len() > MAX_ITEM {
            return None;
        }
        let key = Sha256::new()
            .chain_update(b"html-body")
            .chain_update(&data)
            .finalize()
            .into();
        self.files.lock().ok()?.put(key, Arc::from(data));
        Some(key)
    }
    pub(crate) fn lookup(&self, key: Key) -> Option<Arc<[u8]>> {
        self.files.lock().ok()?.get(key)
    }
    pub(crate) fn restore(&self, key: Key, path: &Path) -> Result<bool> {
        let hit = self.lookup(key);
        if let Some(bytes) = hit {
            if path.extension().is_some_and(|ext| ext == "xlsx") {
                // Publish workbooks like the streaming writer. Expose only a
                // complete ZIP directory, including on a short write.
                let mut temp =
                    tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
                temp.write_all(&bytes)?;
                temp.persist_noclobber(path)?;
            } else {
                File::create_new(path)?.write_all(&bytes)?;
            }
            return Ok(true);
        }
        if can_spill(path) {
            let stored = self.large.lock().ok().and_then(|mut items| items.get(key));
            if let Some(stored) = stored {
                if stored.write(path).is_ok() {
                    return Ok(true);
                }
                // Preserve no-clobber semantics even if the cache failed.
                anyhow::ensure!(!path.try_exists()?, "目标文件已存在");
                if let Ok(mut items) = self.large.lock() {
                    items.invalidate(&stored);
                }
            }
        }
        Ok(false)
    }
}

fn can_spill(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("xlsx" | "csv")
    )
}

fn staged_bytes(path: &Path) -> Option<Arc<[u8]>> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ITEM as u64 {
        return None;
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .ok()?
        .take(MAX_ITEM as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    (metadata.len() == data.len() as u64).then(|| Arc::from(data))
}

pub(crate) struct Fingerprint(Sha256);
impl Write for Fingerprint {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Fingerprint {
    pub(crate) fn sheet(sheet: &Sheet<'_>) -> Result<Key> {
        let mut value = Self(Sha256::new());
        sheet.write_json(&mut value)?;
        Ok(value.0.finalize().into())
    }
    pub(crate) fn write_sheet(sheet: &Sheet<'_>, target: &mut dyn Write) -> Result<Key> {
        struct Tee<'a>(&'a mut dyn Write, Sha256);
        impl Write for Tee<'_> {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                let count = self.0.write(buf)?;
                self.1.update(&buf[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let mut tee = Tee(target, Sha256::new());
        sheet.write_json(&mut tee)?;
        Ok(tee.1.finalize().into())
    }
    pub(crate) fn tabular(tag: &str, tables: &[Sheet<'_>]) -> Result<Key> {
        let mut value = Self(Sha256::new());
        value.0.update(tag.as_bytes());
        for sheet in tables.iter().filter(|s| s.count > 0) {
            serde_json::to_writer(
                &mut value,
                &(sheet.key, sheet.label, &sheet.fields, sheet.count),
            )?;
            value.0.update(sheet.digest()?);
        }
        Ok(value.0.finalize().into())
    }
    pub(crate) fn svg(content: &str) -> Key {
        let mut digest = Sha256::new();
        digest.update(b"svg");
        digest.update(content.as_bytes());
        digest.finalize().into()
    }
    pub(crate) fn png(svg: &str, dpi: u32) -> Key {
        let mut value = Sha256::new();
        value.update(b"png");
        value.update(dpi.to_le_bytes());
        value.update(svg.as_bytes());
        value.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn layout_hint_only_skips_impossible_hits_and_is_bounded() -> Result<()> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let mut cache = ExportCache::default();
        cache.begin("project", false);
        let write = |name: &str, table: &[Value], contents: &str| -> Result<bool> {
            let sheet = Sheet::json("terms", "词项", table)?;
            let path = dir.path().join(name);
            let (_, cached) =
                cache.tabular("csv", &[sheet], &path, || Ok(fs::write(&path, contents)?))?;
            Ok(cached)
        };
        let same = [json!({"v":"raw"})];
        assert!(!write("a.csv", &same, "a")?);
        assert!(!write("b.csv", &[json!({"v":"other"})], "b")?);
        assert!(write("second.csv", &same, "not reached")?);
        assert_eq!(fs::read_to_string(dir.path().join("second.csv"))?, "a");
        assert_eq!(cache.layouts.lock().unwrap().len(), 1);
        for n in 1..=MAX_ENTRIES + 3 {
            let values = vec![same[0].clone(); n + 1];
            assert!(!write(&format!("f{n}.csv"), &values, "data")?);
        }
        assert_eq!(cache.layouts.lock().unwrap().len(), MAX_ENTRIES);
        cache.begin("other", true);
        assert!(cache.layouts.lock().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn keys_cover_schema_order_values_and_resolution() -> Result<()> {
        let data = vec![json!({"a":12,"b":14})];
        let mut sheet = Sheet::json("example", "values", &data)?;
        let full = Fingerprint::tabular("xlsx", &[sheet.clone()])?;
        assert_ne!(full, Fingerprint::tabular("csv", &[sheet.clone()])?);
        sheet.fields.reverse();
        assert_ne!(full, Fingerprint::tabular("xlsx", &[sheet.clone()])?);
        let changed = vec![json!({"a":12,"b":15})];
        assert_ne!(
            full,
            Fingerprint::tabular("xlsx", &[Sheet::json("example", "values", &changed)?])?
        );
        assert_ne!(Fingerprint::png("xy", 320), Fingerprint::png("xy", 321));
        assert_ne!(Fingerprint::png("xy", 320), Fingerprint::png("ab", 320));
        Ok(())
    }

    #[test]
    fn bounded_lru_promotes_hits() {
        let mut set = Entries::default();
        for i in 0..=MAX_ENTRIES {
            if i == MAX_ENTRIES {
                assert!(set.get([0; 32]).is_some());
            }
            set.put([i as u8; 32], Arc::from([i as u8]));
        }
        assert!(set.get([1; 32]).is_none());
        assert!(set.get([0; 32]).is_some());
        assert_eq!(set.size, MAX_ENTRIES);
    }
}
