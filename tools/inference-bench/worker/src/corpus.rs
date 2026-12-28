use super::*;
use sha2::{Digest, Sha256};
use std::{fmt::Write, io::Read};
use textflow_neural::{Batch, BatchGroup, FRAME_BYTES, Input, VectorRequest};

pub struct Frame {
    pub bytes: Vec<u8>,
    pub count: usize,
    // Only NER needs the original UTF-8 boundaries to check returned spans.
    pub ner_texts: Vec<String>,
}

pub struct Corpus {
    pub frames: Vec<Frame>,
    pub batches: usize,
    pub last_batch: usize,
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

fn encode(batches: Vec<Batch>, options: &Options) -> Result<Frame> {
    let group = BatchGroup { batches };
    ensure!(group.valid(), "Invalid batch group");
    let count = group.batches.iter().map(|b| b.items.len()).sum();
    let (mut bytes, ner_texts) = if options.compact() {
        // Opt in for every frame, even a single batch or partial tail.
        (
            serde_json::to_vec(&VectorRequest { vectors: group })?,
            Vec::new(),
        )
    } else {
        let bytes = if let [batch] = group.batches.as_slice() {
            serde_json::to_vec(batch)?
        } else {
            ensure!(options.backend.grouped(), "Backend does not accept groups");
            serde_json::to_vec(&group)?
        };
        let texts = if options.model.task == Task::Ner {
            group
                .batches
                .into_iter()
                .flat_map(|b| b.items)
                .map(|i| i.text)
                .collect()
        } else {
            Vec::new()
        };
        (bytes, texts)
    };
    ensure!(
        bytes.len() <= FRAME_BYTES,
        "Request exceeds worker frame limit, reduce --group or --batch"
    );
    bytes.push(b'\n');
    Ok(Frame {
        bytes,
        count,
        ner_texts,
    })
}

fn parse_line(value: &str, task: Task) -> Result<Input> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pair {
        text: String,
        pair: String,
    }
    let input = if matches!(task, Task::ZeroShot | Task::Rerank) {
        ensure!(
            value.trim_start().starts_with('{'),
            "Expected a JSON object with text and pair"
        );
        let Pair { text, pair } = serde_json::from_str(value).context("Invalid text pair")?;
        ensure!(
            !text.trim().is_empty() && !pair.trim().is_empty(),
            "Expected nonblank text and pair fields"
        );
        Input {
            text,
            pair: Some(pair),
            query: false,
        }
    } else {
        Input {
            text: value.into(),
            ..Input::default()
        }
    };
    const LIMIT: usize = 256 * 1024;
    ensure!(
        input.text.len() <= LIMIT && input.pair.as_ref().is_none_or(|p| p.len() <= LIMIT),
        "Input exceeds 256 KiB per text"
    );
    Ok(input)
}

pub fn parse(raw: &[u8], options: &Options) -> Result<Corpus> {
    let mut frames = Vec::new();
    let mut pending = Vec::new();
    let mut batches = 0;
    let mut last_batch = 0;
    let mut texts = 0;
    let mut skipped = 0;
    let text = std::str::from_utf8(raw).context("The corpus must be UTF-8")?;
    let mut inputs = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .lines()
        .enumerate()
        .filter_map(|(line, value)| {
            if value.trim().is_empty() {
                skipped += 1;
                return None;
            }
            Some(
                parse_line(value, options.model.task)
                    .with_context(|| format!("Input line {}", line + 1)),
            )
        });
    loop {
        let items = inputs
            .by_ref()
            .take(options.batch)
            .collect::<Result<Vec<_>>>()?;
        if items.is_empty() {
            break;
        }
        last_batch = items.len();
        texts += last_batch;
        batches += 1;
        pending.push(Batch { items });
        if pending.len() == options.group {
            frames.push(encode(std::mem::take(&mut pending), options)?);
        }
    }
    if !pending.is_empty() {
        frames.push(encode(pending, options)?);
    }
    ensure!(texts > 0, "No nonblank corpus lines");
    Ok(Corpus {
        frames,
        batches,
        last_batch,
        texts,
        skipped,
        sha256: sha256(raw),
    })
}

pub fn load(options: &Options) -> Result<Corpus> {
    if options.corpus.as_os_str() == "-" {
        return read(std::io::stdin().lock(), options);
    }
    let file = fs::File::open(&options.corpus)
        .with_context(|| format!("Reading corpus {}", options.corpus.display()))?;
    read(file, options)
}

fn read(source: impl Read, options: &Options) -> Result<Corpus> {
    const MAX_BYTES: u64 = 128 << 20;
    let mut raw = Vec::new();
    source.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Use a corpus of 128 MiB or less"
    );
    parse(&raw, options)
}
