use super::*;
use sha2::{Digest, Sha256};
use std::{fmt::Write, io::Read, path::Path};
use textflow_neural::{Batch, FRAME_BYTES, Input};

pub struct Frame {
    pub bytes: Vec<u8>,
    pub count: usize,
}

pub struct Corpus {
    pub frames: Vec<Frame>,
    pub texts: usize,
    pub skipped: usize,
    pub sha256: String,
}

pub fn sha256(bytes: &[u8]) -> String {
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hash, "{byte:02x}").expect("infallible string write");
    }
    hash
}

fn encode(items: &mut Vec<Input>) -> Result<Frame> {
    let count = items.len();
    let mut bytes = serde_json::to_vec(&Batch {
        items: std::mem::take(items),
    })?;
    ensure!(
        bytes.len() <= FRAME_BYTES,
        "Request exceeds worker frame limit, reduce --batch"
    );
    bytes.push(b'\n');
    Ok(Frame { bytes, count })
}

pub fn parse(raw: &[u8], batch: usize) -> Result<Corpus> {
    ensure!((1..=MAX_BATCH).contains(&batch), "Invalid batch size");
    let mut frames = Vec::new();
    let mut items = Vec::new();
    let mut texts = 0;
    let mut skipped = 0;
    let text = std::str::from_utf8(raw).context("The corpus must be UTF-8")?;
    for (line, value) in text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
    {
        if value.trim().is_empty() {
            skipped += 1;
            continue;
        }
        ensure!(
            value.len() <= 256 * 1024,
            "Input line {} exceeds 256 KiB",
            line + 1
        );
        items.push(Input {
            text: value.into(),
            ..Input::default()
        });
        texts += 1;
        if items.len() == batch {
            frames.push(encode(&mut items)?);
        }
    }
    if !items.is_empty() {
        frames.push(encode(&mut items)?);
    }
    ensure!(texts > 0, "No nonblank corpus lines");
    Ok(Corpus {
        frames,
        texts,
        skipped,
        sha256: sha256(raw),
    })
}

pub fn load(file: &Path, batch: usize) -> Result<Corpus> {
    const MAX_BYTES: u64 = 128 << 20;
    let mut raw = Vec::new();
    fs::File::open(file)
        .with_context(|| format!("Reading corpus {}", file.display()))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Use a corpus of 128 MiB or less"
    );
    parse(&raw, batch)
}
