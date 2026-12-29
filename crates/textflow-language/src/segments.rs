//! Partition original text on UTF-8 character boundaries. Every non-whitespace
//! character belongs to exactly one chunk, preserving offsets for NER and review.
use crate::{Check, Unit};
use anyhow::Result;
use std::{collections::VecDeque, ops::Range};
use textflow_semantic::{Budget, Reservation};

const CHECK_BYTES: usize = 64 * 1024;

fn trim(text: &str, start: usize, end: usize) -> Option<Range<usize>> {
    let slice = &text[start..end];
    let left = slice.trim_start();
    let trimmed = left.trim_end();
    let from = end - left.len();
    (!trimmed.is_empty()).then_some(from..from + trimmed.len())
}

fn boundary(unit: Unit, ch: char, next: Option<char>) -> bool {
    unit != Unit::Document
        && (matches!(ch, '\n' | '\r')
            || unit == Unit::Sentence
                && (matches!(ch, '。' | '！' | '？' | '!' | '?' | '；' | ';')
                    || ch == '.' && next.is_none_or(char::is_whitespace)))
}
fn trailer(ch: char) -> bool {
    matches!(ch, '”' | '’' | '"' | '!' | '?' | '！' | '？' | '。')
}

/// Visit one unit at a time. The caller can reject the very next unit before
/// copying or tokenizing it, even when a single document has millions of lines.
pub fn units(
    text: &str,
    unit: Unit,
    check: &Check<'_>,
    mut visit: impl FnMut(Range<usize>) -> Result<()>,
) -> Result<()> {
    if unit == Unit::Document {
        if let Some(part) = trim(text, 0, text.len()) {
            visit(part)?;
        }
        return Ok(());
    }
    let mut next_check = CHECK_BYTES;
    let mut checkpoint = |offset: usize| -> Result<()> {
        if offset >= next_check {
            check()?;
            next_check = offset.saturating_add(CHECK_BYTES);
        }
        Ok(())
    };
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        checkpoint(i)?;
        if boundary(unit, c, it.peek().map(|(_, ch)| *ch)) {
            let mut end = i + c.len_utf8();
            if unit == Unit::Sentence {
                while let Some(&(j, k)) = it.peek().filter(|(_, k)| trailer(*k)) {
                    end = j + k.len_utf8();
                    checkpoint(end)?;
                    it.next();
                }
            }
            if let Some(part) = trim(text, start, end) {
                visit(part)?;
            }
            start = end;
        }
    }
    if let Some(part) = trim(text, start, text.len()) {
        visit(part)?;
    }
    Ok(())
}

// Keep the raw cursor separate from the trimmed range. Restarting from a
// trimmed end would move the next window when a batch ends in whitespace.
fn window(text: &str, max: usize, cursor: &mut usize) -> Option<Range<usize>> {
    let start = *cursor;
    let mut split = None;
    let mut end = text.len();
    for (index, (i, c)) in text[start..].char_indices().enumerate() {
        if index == max {
            end = start + i;
            break;
        }
        if index >= max / 2 && (c.is_whitespace() || "。！？!?;；，,.".contains(c)) {
            split = Some(start + i + c.len_utf8());
        }
    }
    if let Some(pos) = split
        && end < text.len()
    {
        end = pos;
    }
    *cursor = end;
    trim(text, start, end)
}

// Bound lookahead even for a single very long sentence. Tokenizer retries
// below only split this slice, so cannot join two different sentences.
fn unit_window(text: &str, max: usize, cursor: &mut usize, unit: Unit) -> Option<Range<usize>> {
    if unit != Unit::Document {
        let start = *cursor;
        let mut chars = text[start..].char_indices().peekable();
        for i in 0..max {
            let Some((offset, ch)) = chars.next() else {
                break;
            };
            if boundary(unit, ch, chars.peek().map(|(_, c)| *c)) {
                let mut end = offset + ch.len_utf8();
                if unit == Unit::Sentence {
                    for (j, c) in chars.take(max - i - 1).take_while(|(_, c)| trailer(*c)) {
                        end = j + c.len_utf8();
                    }
                }
                *cursor = start + end;
                return trim(text, start, *cursor);
            }
        }
    }
    window(text, max, cursor)
}

type Piece = (usize, Range<usize>);

/// Generate the initial windows in input order. Only tokenizer overflows
/// need to live beyond a batch. Retry each depth after the preceding depth,
/// preserving the exact ordered batches required by dynamic quantization.
pub struct WindowBatches<'a> {
    length: usize,
    unit: Unit,
    batch: usize,
    index: usize,
    cursor: usize,
    progress: Range<f32>,
    pub depth: usize,
    remaining: usize,
    retries: VecDeque<Piece>,
    memory: Reservation<'a>,
}

impl<'a> WindowBatches<'a> {
    pub fn new(length: usize, batch: usize, budget: &'a Budget) -> Result<Self> {
        debug_assert!(length > 0 && batch > 0);
        Ok(Self {
            length,
            unit: Unit::Document,
            batch,
            index: 0,
            cursor: 0,
            progress: 0.0..0.0,
            depth: 0,
            remaining: 0,
            retries: VecDeque::new(),
            memory: budget.reserve("超长窗口重试", 0)?,
        })
    }

    pub fn by_unit(mut self, unit: Unit) -> Self {
        self.unit = unit;
        self
    }

    pub fn next<'s>(
        &mut self,
        count: usize,
        text: impl Fn(usize) -> &'s str,
        check: &Check<'_>,
        part: &mut Vec<Piece>,
    ) -> Result<bool> {
        part.clear();
        check()?;
        let mut scanned = 0;
        while self.index < count && part.len() < self.batch {
            let source = text(self.index);
            while self.cursor < source.len() && part.len() < self.batch {
                let start = self.cursor;
                if let Some(range) = unit_window(source, self.length, &mut self.cursor, self.unit) {
                    part.push((self.index, range));
                }
                scanned += self.cursor - start;
                if scanned >= CHECK_BYTES {
                    check()?;
                    scanned = 0;
                }
            }
            if self.cursor == source.len() {
                self.index += 1;
                self.cursor = 0;
            }
        }
        if !part.is_empty() {
            let fraction = if self.cursor == 0 {
                0.
            } else {
                self.cursor as f32 / text(self.index).len() as f32
            };
            // Report position within the source without scanning it twice.
            self.progress = self.progress.end..(self.index as f32 + fraction) / count as f32;
            return Ok(true);
        }
        if self.remaining == 0 {
            self.depth += 1;
            self.remaining = self.retries.len();
        }
        let take = self.remaining.min(self.batch);
        part.extend(self.retries.drain(..take));
        self.remaining -= take;
        Ok(take > 0)
    }

    pub fn progress(&self, fraction: f32) -> Option<f32> {
        (self.depth == 0)
            .then_some(self.progress.start + (self.progress.end - self.progress.start) * fraction)
    }

    pub fn retry(&mut self, index: usize, start: usize, text: &str, half: usize) -> Result<()> {
        debug_assert!(half > 0);
        let mut cursor = 0;
        while cursor < text.len() {
            if let Some(range) = window(text, half, &mut cursor) {
                if self.retries.len() == self.retries.capacity() {
                    let slots = self.retries.capacity().max(1);
                    self.memory
                        .grow("超长窗口重试", slots.saturating_mul(size_of::<Piece>()))?;
                    self.retries.reserve_exact(slots);
                }
                self.retries
                    .push_back((index, start + range.start..start + range.end));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str, unit: Unit) -> Result<Vec<&str>> {
        let mut out = vec![];
        units(text, unit, &|| Ok(()), |r| {
            out.push(&text[r]);
            Ok(())
        })?;
        Ok(out)
    }

    #[test]
    fn multibyte_round_trip_and_boundaries() -> Result<()> {
        let s = " 价格 3.5元！？”  后续\r\nMixed. Test 🐢 ";
        assert_eq!(
            parts(s, Unit::Sentence)?,
            ["价格 3.5元！？”", "后续", "Mixed.", "Test 🐢"]
        );
        assert_eq!(parts(s, Unit::Paragraph)?.len(), 2);
        assert_eq!(parts(s, Unit::Document)?, [s.trim()]);
        let budget = Budget::new()?;
        for n in 1..14 {
            let mut windows = WindowBatches::new(n, 1, &budget)?;
            let mut ranges = vec![];
            let mut parts = vec![];
            while windows.next(1, |_| s, &|| Ok(()), &mut ranges)? {
                assert_eq!(ranges.len(), 1);
                parts.push(ranges[0].1.clone());
            }
            assert!(
                parts
                    .iter()
                    .all(|r| !s[r.clone()].trim().is_empty() && s[r.clone()].chars().count() <= n)
            );
            assert_eq!(
                parts
                    .iter()
                    .flat_map(|r| s[r.clone()].chars().filter(|c| !c.is_whitespace()))
                    .collect::<String>(),
                s.chars().filter(|c| !c.is_whitespace()).collect::<String>()
            );
        }
        Ok(())
    }

    #[test]
    fn long_spans_are_cancellable_even_without_emitting_a_unit() {
        for s in ["a", "!", "\n"] {
            let text = s.repeat(CHECK_BYTES + 2);
            let result = units(&text, Unit::Sentence, &|| anyhow::bail!("stop"), |_| {
                panic!("must stop before visiting the first unit")
            });
            assert!(result.is_err_and(|e| e.to_string() == "stop"));
        }
    }

    #[test]
    fn windows_are_lazy_and_retry_each_depth_across_batch_boundaries() -> Result<()> {
        let budget = Budget::new()?;
        let mut windows = WindowBatches::new(4, 3, &budget)?;
        let texts = ["ab cdef", "甲乙丙丁", "1234"];
        let mut part = vec![];
        let mut observed = vec![];
        let mut previous = 0.;
        while windows.next(texts.len(), |i| texts[i], &|| Ok(()), &mut part)? {
            if let Some(f) = windows.progress(1.) {
                assert!(f > previous && f <= 1.);
                previous = f;
            } else {
                assert_eq!(previous, 1.);
            }
            let mut words = vec![];
            for (index, range) in &part {
                let word = &texts[*index][range.clone()];
                if matches!(word, "cdef" | "甲乙丙丁" | "cd" | "丙丁") {
                    windows.retry(*index, range.start, word, word.chars().count() / 2)?;
                }
                words.push(word);
            }
            observed.push((windows.depth, words));
        }
        assert_eq!(
            observed,
            [
                (0, vec!["ab", "cdef", "甲乙丙丁"]),
                (0, vec!["1234"]),
                (1, vec!["cd", "ef", "甲乙"]),
                (1, vec!["丙丁"]),
                (2, vec!["c", "d", "丙"]),
                (2, vec!["丁"]),
            ]
        );
        drop(windows);
        assert_eq!(budget.audit()["estimate_bytes"], 0);
        Ok(())
    }

    #[test]
    fn first_batch_does_not_read_later_documents_and_retry_is_budgeted() -> Result<()> {
        let budget = textflow_semantic::with_host_budget(Some(0), Budget::new)?;
        let mut windows = WindowBatches::new(2, 2, &budget)?;
        let mut part = vec![];
        assert!(windows.next(
            2,
            |i| {
                assert_eq!(i, 0);
                "abcde"
            },
            &|| Ok(()),
            &mut part
        )?);
        assert_eq!(part, [(0, 0..2), (0, 2..4)]);
        assert!(windows.retry(0, 0, "ab", 1).is_err());
        assert_eq!(budget.audit()["estimate_bytes"], 0);
        Ok(())
    }
}
