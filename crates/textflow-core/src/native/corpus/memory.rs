//! Coarse admission on the Studio worker. Row widths, sparse Excel ranges,
//! transcoding and custom mappings can exceed these estimates. Keep the
//! run's emergency checkpoints active during the read and before publication.
use crate::resources::{Budget, MIB, bytes, check_read};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, io::BufReader, path::Path};

#[cfg(test)]
mod tests;

// Transfer, decoder, delimiter detection and reader buffers. A streaming
// preview keeps three rows, not the whole file. Allow for a wider batch and
// the one-batch lookahead during import.
const BUFFERS: u64 = MIB / 4;
// repository::scan_corpus builds a 21-key JSON object per document plus
// provenance fields. Strings are counted separately. The two deduplication
// sets live only until transaction commit, before the workspace is rebuilt.
const ROW: u64 = 2560;
const KEYS: u64 = 256;

pub(super) fn start(budget: Budget) -> Result<()> {
    check_read(budget, BUFFERS, "读取文件信息")
}

#[derive(Clone, Copy, Default)]
pub(super) struct Source {
    pub len: u64,
    small: bool,
    preview: u64,
    import: u64,
    payload: u64,
}

impl Source {
    pub fn probe(path: &Path) -> Result<Self> {
        let metadata = fs::metadata(path)?;
        ensure!(metadata.is_file(), "请选择普通文件");
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let expanded = if ext == "xlsx" {
            textflow_files::xlsx_expanded_bytes(BufReader::new(fs::File::open(path)?))?
        } else {
            0
        };
        Ok(Self::new(&ext, metadata.len(), expanded))
    }

    pub fn check_preview(&self, budget: Budget) -> Result<()> {
        check_read(budget, self.preview, "预览所选文件")
    }

    fn new(ext: &str, len: u64, expanded: u64) -> Self {
        let stream = matches!(ext, "csv" | "tsv" | "jsonl");
        let window = len.min(MIB);
        let body = match ext {
            "csv" | "tsv" | "jsonl" => window * 4,
            "json" => len.saturating_mul(12), // decoded text and JSON tree
            "xlsx" => expanded.max(len).saturating_mul(4),
            "xls" => len.saturating_mul(8),
            _ => len.saturating_mul(6), // decoded text, mapping and examples
        };
        Self {
            len,
            small: len <= 4 * MIB && (stream || ext == "txt"),
            preview: BUFFERS.saturating_add(body),
            import: BUFFERS.saturating_add(if stream { window * 8 } else { body }),
            // XML includes markup which is absent in the final document.
            payload: len.max(expanded / 4),
        }
    }
}

// Count string data and collection storage without serializing another copy.
fn retained(value: &Value) -> u64 {
    let heap = match value {
        Value::String(s) => s.capacity() as u64,
        Value::Array(a) => a.iter().fold(0u64, |n, v| n.saturating_add(retained(v))),
        Value::Object(o) => o.iter().fold(0u64, |n, (k, v)| {
            n.saturating_add(48)
                .saturating_add(k.len() as u64)
                .saturating_add(retained(v))
        }),
        _ => 0,
    };
    heap.saturating_add(size_of::<Value>() as u64)
}

#[derive(Default, Clone, Copy)]
pub(super) struct Import {
    reader: u64,
    rows: u64,
    index: u64,
}

impl Import {
    /// Check predicted rows before copying. Once mapping starts, rely on
    /// the rows actually accepted, even for callers without a preview.
    pub fn without_rows(self) -> Self {
        Self {
            reader: self.reader,
            ..Self::default()
        }
    }

    pub fn source(&mut self, source: Source, count: u64) {
        self.reader = self.reader.max(source.import);
        self.rows = self
            .rows
            .saturating_add(source.payload)
            .saturating_add(count.saturating_mul(ROW));
        self.index = self.index.saturating_add(count.saturating_mul(KEYS));
    }

    fn peak(&self) -> u64 {
        self.rows.max(self.reader.saturating_add(self.index))
    }

    pub fn check(&self, budget: Budget) -> Result<()> {
        check_read(budget, self.peak(), "导入并重新载入项目")
    }

    pub fn reload(&self, budget: Budget) -> Result<()> {
        check_read(budget, self.rows, "重新载入项目语料")
    }

    pub fn row(&mut self, id: &str, payload: u64) {
        self.rows = self.rows.saturating_add(ROW).saturating_add(payload);
        self.index = self
            .index
            .saturating_add(KEYS)
            .saturating_add(id.len() as u64);
    }

    pub fn document(&mut self, doc: &Value) {
        let mut payload = retained(&doc["extra_metadata"]);
        if let Some(fields) = doc.as_object() {
            for s in fields.values().filter_map(Value::as_str) {
                payload = payload.saturating_add(s.len() as u64);
            }
        }
        self.row(crate::model::field(doc, "doc_id"), payload);
    }
}

#[derive(Default)]
pub(super) struct Preview {
    retained: u64,
    peak: u64,
    import: Import,
    reduced: bool,
    width: usize,
}

impl Preview {
    /// Preserve selection order. Admit the longest prefix that fits in the
    /// remaining budget, or reject before hashing even the first file.
    pub fn batch(&mut self, budget: Budget, files: impl Iterator<Item = Source>) -> Result<usize> {
        let mut total = self.retained;
        let mut width = 0;
        for file in files {
            if width > 0 && !file.small {
                break;
            }
            let next = total.saturating_add(file.preview);
            if width > 0 && budget.usable_bytes.is_some_and(|b| next > b) {
                self.reduced = true;
                break;
            }
            check_read(budget, next, "预览所选文件")?;
            total = next;
            width += 1;
            if !file.small {
                break;
            }
        }
        self.peak = self.peak.max(total);
        self.width = self.width.max(width);
        Ok(width)
    }

    pub fn keep(&mut self, budget: Budget, file: Source, sample: &Value) -> Result<()> {
        self.retained = self.retained.saturating_add(retained(sample));
        self.peak = self.peak.max(self.retained);
        if let Some(n) = sample["reader"]["count"].as_u64() {
            self.import.source(file, n);
        }
        check_read(budget, self.retained, "保留所选文件的预览")
    }

    /// The second, streaming pass holds three ID indexes, one body index,
    /// and at most one file reader in addition to the bounded previews.
    pub fn plan(&mut self, budget: Budget, keys: u64) -> Result<()> {
        let peak = self
            .retained
            .saturating_add(keys)
            .saturating_add(self.import.reader);
        self.peak = self.peak.max(peak);
        check_read(budget, peak, "核对所有行及重复项")
    }

    pub fn keep_plans(&mut self, value: &Value) {
        self.retained = self.retained.saturating_add(retained(value));
    }

    pub fn report(&self, budget: Budget) -> Value {
        let import = self.import.peak();
        let mut summary = format!(
            "预估内存 · 预览 {}，导入新文件 {}",
            bytes(self.peak),
            bytes(import)
        );
        if let Some(usable) = budget.usable_bytes {
            summary.push_str(&format!(
                "，为系统预留 {} 后可用 {}",
                bytes(budget.reserve_bytes),
                bytes(usable)
            ));
        }
        summary.push_str("。导入时会另计已有文档。");
        if self.reduced {
            summary.push_str(&format!(
                "已按可用内存调整并发，最多同时预览 {} 个文件。",
                self.width
            ));
        }
        let tight = budget
            .usable_bytes
            .is_some_and(|b| import.saturating_add(self.retained) > b);
        if tight {
            summary.push_str("建议释放内存或分批导入。");
        }
        json!({"preview_bytes":self.peak, "import_bytes":import, "usable_bytes":budget.usable_bytes,
            "max_parallel":self.width, "reduced":self.reduced, "tight":tight, "summary":summary})
    }
}
