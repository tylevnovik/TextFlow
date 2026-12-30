//! Source excerpts are reading aids. The recorded token positions remain
//! authoritative when the raw spelling, segmentation or occurrence count differs.
use super::{Passage, Target};
use std::{borrow::Cow, ops::Range};
use textflow_compute::semantic::semantic::compact_script;

#[derive(Debug, Default)]
pub(super) struct SourceMarks([Word; 2]);
#[derive(Debug, Default)]
struct Word {
    tokens: Vec<usize>,
    matches: Vec<Range<usize>>,
    approximate: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Spelling {
    Literal,
    Approximate,
    Partial,
    Missing,
}

pub struct Excerpt {
    pub text: String,
    /// UTF-8 byte ranges relative to the normalized excerpt. The flag marks
    /// the second term. Ranges are ordered and never overlap.
    pub highlights: Vec<(Range<usize>, bool)>,
    pub spelling: Spelling,
}

fn separated(text: &str, needle: &str, limit: usize) -> Vec<Range<usize>> {
    let parts = needle
        .split('_')
        .filter(|p| !p.is_empty())
        .take(17)
        .collect::<Vec<_>>();
    if !(2..=16).contains(&parts.len()) {
        return vec![];
    }
    text.match_indices(parts[0])
        .filter_map(|(start, first)| {
            let mut end = start + first.len();
            for next in parts.iter().skip(1) {
                let boundary = end;
                for c in text[end..].chars().take(4) {
                    if !c.is_whitespace() && !"，。！？：；、（）—–-.,;:!?/".contains(c)
                    {
                        break;
                    }
                    end += c.len_utf8();
                }
                // Do not invent a boundary inside an unbroken Latin word.
                if boundary == end
                    && next.as_bytes()[0].is_ascii_alphanumeric()
                    && text.as_bytes()[end - 1].is_ascii_alphanumeric()
                {
                    return None;
                }
                if !text[end..].starts_with(next) {
                    return None;
                }
                end += next.len();
            }
            Some(start..end)
        })
        .take(limit)
        .collect()
}

impl SourceMarks {
    pub fn keyword(
        original: &str,
        positions: &[usize],
        query: &super::phrases::Keyword,
        columns: &[super::yake::Column],
    ) -> Self {
        let needle = query.query();
        let limit = positions.len() + 1;
        let matches = if columns.is_empty() {
            keyword_ranges(original, needle, limit)
        } else {
            // Searching the assembled string would let a literal match across
            // two columns steal the excerpt of a genuine within-column hit.
            let mut found = Vec::new();
            for col in columns {
                let offset = col.range.start;
                found.extend(
                    keyword_ranges(&original[col.range.clone()], needle, limit - found.len())
                        .into_iter()
                        .map(|m| offset + m.start..offset + m.end),
                );
                if found.len() >= limit {
                    break;
                }
            }
            found
        };
        let approximate = matches.len() != positions.len()
            || matches
                .iter()
                .any(|span| !original[span.clone()].eq_ignore_ascii_case(needle));
        Self([
            Word {
                tokens: positions.to_vec(),
                matches,
                approximate,
            },
            Word::default(),
        ])
    }

    pub fn build(original: &str, tokens: &[String], target: &Target) -> Self {
        let mut out = Self::default();
        let lower = if original.bytes().any(|c| c.is_ascii_uppercase()) {
            Cow::Owned(original.to_ascii_lowercase())
        } else {
            Cow::Borrowed(original)
        };
        for (side, query) in std::iter::once(&target.term)
            .chain(target.second.iter())
            .enumerate()
        {
            let positions = tokens
                .iter()
                .enumerate()
                .filter_map(|(i, t)| (t == query).then_some(i))
                .collect::<Vec<_>>();
            if positions.is_empty() {
                continue;
            }
            let needle = if query.bytes().any(|c| c.is_ascii_uppercase()) {
                Cow::Owned(query.to_ascii_lowercase())
            } else {
                Cow::Borrowed(query.as_str())
            };
            let limit = positions.len() + 1;
            let mut matches = lower
                .match_indices(&*needle)
                .take(limit)
                .map(|(i, s)| i..i + s.len())
                .collect::<Vec<_>>();
            let mut approximate = matches.len() != positions.len();
            if matches.is_empty() && needle.contains('_') {
                matches = separated(&lower, &needle, limit);
                approximate = true;
            }
            out.0[side] = Word {
                tokens: positions,
                matches,
                approximate,
            };
        }
        out
    }
}

// Keep original UTF-8 byte offsets through case folding and whitespace
// normalization. Newlines and punctuation must not disappear here.
// Returning `false` from `emit` stops scanning early.
fn spelling(text: &str, underscores: bool, mut emit: impl FnMut(char, Range<usize>) -> bool) {
    let mut previous = None;
    let mut blank = None;
    for (at, ch) in text.char_indices() {
        let horizontal =
            ch.is_whitespace() && !matches!(ch, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if horizontal || (underscores && ch == '_') {
            blank.get_or_insert(at);
            continue;
        }
        // A rendered "AI 芯片" can be written "AI芯片" in the source.
        // Ignore these horizontal spaces on both sides of a Han/kana
        // boundary, while keeping Latin word divisions and line breaks.
        if let Some(start) = blank.take()
            && let Some(last) = previous
            && !(compact_script(last) && ch.is_alphanumeric()
                || compact_script(ch) && last.is_alphanumeric())
            && !emit(' ', start..at)
        {
            return;
        }
        for lower in ch.to_lowercase() {
            if !emit(lower, at..at + ch.len_utf8()) {
                return;
            }
        }
        previous = Some(ch);
    }
}

fn keyword_ranges(original: &str, query: &str, limit: usize) -> Vec<Range<usize>> {
    let aliases = query.contains([' ', '_']);
    let mut needle = String::new();
    spelling(query, aliases, |ch, _| {
        needle.push(ch);
        true
    });
    if needle.is_empty() {
        return vec![];
    }
    let mut text = String::with_capacity(original.len());
    spelling(original, aliases, |ch, _| {
        text.push(ch);
        true
    });
    let word = |c: char| (c.is_alphanumeric() || c == '_') && !compact_script(c);
    let left = needle.starts_with(word);
    let right = needle.ends_with(word);
    let mut hits = text
        .match_indices(&needle)
        .map(|(start, found)| start..start + found.len())
        .peekable();
    let mut spans = Vec::new();
    if hits.peek().is_some() {
        // Replay once rather than allocating an offset per source byte.
        let (mut offset, mut begin) = (0, 0);
        spelling(original, aliases, |ch, raw| {
            if spans.len() >= limit {
                return false;
            }
            let Some(hit) = hits.peek() else {
                return false;
            };
            if offset == hit.start {
                begin = raw.start;
            }
            offset += ch.len_utf8();
            if offset == hit.end {
                // Guard the original edges. An internal underscore can
                // spell a space, but "pre_solar_energy" is a larger word.
                if !(left && original[..begin].ends_with(word))
                    && !(right && original[raw.end..].starts_with(word))
                {
                    spans.push(begin..raw.end);
                }
                hits.next();
            }
            spans.len() < limit && hits.peek().is_some()
        });
    }
    spans
}
impl Word {
    fn locate(&self, window: &Range<usize>) -> Option<Range<usize>> {
        let which = self.tokens.partition_point(|i| *i < window.start);
        if *self.tokens.get(which)? >= window.end {
            return None;
        }
        self.matches.get(which).or(self.matches.first()).cloned()
    }
}

fn push_flat(dst: &mut String, s: &str) {
    dst.reserve(s.len());
    for c in s.chars() {
        dst.push(if c.is_whitespace() { ' ' } else { c });
    }
}

fn flat_len(s: &str) -> usize {
    s.chars()
        .map(|c| if c.is_whitespace() { 1 } else { c.len_utf8() })
        .sum()
}

impl Passage {
    fn column(&self, occurrence: usize) -> Option<&super::yake::Column> {
        let matches = &self.marks.0[0].matches;
        if self.columns.is_empty() || matches.len() != self.positions.len() {
            return None;
        }
        let hit = matches.get(occurrence)?;
        let index = self
            .columns
            .partition_point(|col| col.range.end <= hit.start);
        self.columns.get(index)
    }

    pub fn source_at(&self, occurrence: usize) -> &str {
        self.column(occurrence)
            .map_or(&self.keyword_source, |col| &col.label)
    }

    pub fn original_at(&self, occurrence: usize) -> &str {
        self.column(occurrence)
            .map_or(&self.original, |col| &self.original[col.range.clone()])
    }

    pub fn snippet(&self, occurrence: usize, width: Option<usize>, chars: usize) -> Excerpt {
        let text = &self.original;
        let start = self.positions.get(occurrence).copied().unwrap_or_default();
        let end = self
            .unit_ends
            .get(occurrence)
            .copied()
            .unwrap_or_else(|| start.saturating_add(width.unwrap_or(1)));
        let tokens = start..end;
        let mut hits = Vec::with_capacity(2);
        let mut approximate = false;
        for (i, term) in self.marks.0.iter().enumerate() {
            if let Some(span) = term.locate(&tokens) {
                hits.push((span, i == 1));
                approximate |= term.approximate;
            }
        }
        hits.sort_by_key(|v| v.0.start);
        let scope = self
            .column(occurrence)
            .map_or(0..text.len(), |col| col.range.clone());
        let at = hits.first().map_or(scope.start, |h| h.0.start);
        let left = text[scope.start..at]
            .char_indices()
            .rev()
            .nth(chars / 3)
            .map_or(scope.start, |(i, _)| scope.start + i);
        let right = text[left..scope.end]
            .char_indices()
            .nth(chars)
            .map_or(scope.end, |(i, _)| left + i);
        let mut fragment = String::with_capacity(
            (right - left)
                + if left > scope.start { 3 } else { 0 }
                + if right < scope.end { 3 } else { 0 },
        );
        if left > scope.start {
            fragment.push('…')
        }
        let prefix = fragment.len();
        push_flat(&mut fragment, &text[left..right]);
        if right < scope.end {
            fragment.push('…')
        }
        let mut highlights = Vec::new();
        let mut previous = left;
        for (mut span, other) in hits {
            if span.start >= right || span.end <= previous {
                continue;
            }
            span.start = span.start.max(previous);
            span.end = span.end.min(right);
            if span.start >= span.end {
                continue;
            }
            let begin = prefix + flat_len(&text[left..span.start]);
            let end = begin + flat_len(&text[span.clone()]);
            highlights.push((begin..end, other));
            previous = span.end;
        }
        let spelling = if highlights.is_empty() {
            Spelling::Missing
        } else if width.is_some() && highlights.len() != 2 {
            Spelling::Partial
        } else if approximate {
            Spelling::Approximate
        } else {
            Spelling::Literal
        };
        Excerpt {
            text: fragment,
            highlights,
            spelling,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example(text: &str, tokens: &[&str], pair: bool) -> Passage {
        let target = Target {
            term: tokens[0].into(),
            second: pair.then(|| tokens[1].into()),
            document: None,
        };
        let tokens = tokens.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        Passage {
            id: "d".into(),
            title: "T".into(),
            year: None,
            source: String::new(),
            keyword_source: String::new(),
            columns: Vec::new(),
            original: text.into(),
            positions: (0..tokens.len()).collect(),
            unit_ends: Vec::new(),
            widths: Vec::new(),
            marks: SourceMarks::build(text, &tokens, &target),
            tokens,
        }
    }
    #[test]
    fn phrase_candidates_are_marked_as_approximate() {
        let p = example(
            "档案　稀土磁体；循环利用。",
            &["稀土_磁体", "磁体_循环"],
            true,
        );
        let s = p.snippet(0, Some(5), 128);
        assert_eq!(s.spelling, Spelling::Approximate);
        assert_eq!(s.highlights.len(), 2);
        assert_eq!(&s.text[s.highlights[0].0.clone()], "稀土磁体");
        assert_eq!(&s.text[s.highlights[1].0.clone()], "；循环");
        let s = example("one toothbrush", &["tooth_brush"], false).snippet(0, None, 30);
        assert_eq!(s.spelling, Spelling::Missing);
        let s = example("New   York", &["new_york"], false).snippet(0, None, 30);
        assert_eq!(s.spelling, Spelling::Approximate);
    }
    #[test]
    fn occurrence_follows_raw_spelling_but_does_not_invent_matches() {
        let p = example(
            "🔎 River　城市\n其他文字量比较长的段落，再次看到 RIVER ends",
            &["river", "river"],
            false,
        );
        let first = p.snippet(0, None, 14);
        let second = p.snippet(1, None, 14);
        assert_ne!(first.text, second.text);
        assert_eq!(first.spelling, Spelling::Literal);
        assert_eq!(&second.text[second.highlights[0].0.clone()], "RIVER");
        assert!(!first.text.contains('\n'));
        let x = example("旧词 new", &["旧词", "新词"], true).snippet(0, Some(5), 12);
        assert_eq!(x.spelling, Spelling::Partial);
    }
}
