//! Read-only checks for the four public teaching corpora.
//! Source pages are optional inputs. Never evaluate markup or update a reviewed CSV.

mod consumer;
mod workshop;

use crate::common::root;
use anyhow::{Context, Result, ensure};
use std::fs;

pub use consumer::{ConsumerArgs, verify as consumer};
pub use workshop::{WorkshopArgs, verify as workshop};

fn read_csv(name: &str, header: &str, count: usize) -> Result<String> {
    let path = root().join("resources/coach").join(name);
    let csv = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    ensure!(
        csv.ends_with('\n') && !csv.contains('\r'),
        "{name} 应使用 LF 换行"
    );
    let mut lines = csv.lines();
    ensure!(lines.next() == Some(header), "{name} 表头不符");
    ensure!(lines.count() == count, "{name} 应有 {count} 行数据");
    Ok(csv)
}

// The reviewed pages use Chinese punctuation. Reject unexpected markup and CSV
// delimiters instead of discarding a clause or silently shifting a column.
fn clean_text(text: &str) -> bool {
    !text.contains(['<', '>', '&', '"', ',', '\r', '\n'])
}
