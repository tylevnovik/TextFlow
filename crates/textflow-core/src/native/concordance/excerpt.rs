//! Source excerpts are reading aids. The recorded token positions remain
//! authoritative when the raw spelling, segmentation or occurrence count differs.
use super::{Passage, Target};
use std::{borrow::Cow, ops::Range};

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
            let needle = query.to_ascii_lowercase();
            let limit = positions.len() + 1;
            let mut matches = lower
                .match_indices(&needle)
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
impl Word {
    fn locate(&self, window: &Range<usize>) -> Option<Range<usize>> {
        let which = self.tokens.partition_point(|i| *i < window.start);
        if *self.tokens.get(which)? >= window.end {
            return None;
        }
        self.matches.get(which).or(self.matches.first()).cloned()
    }
}

fn flat(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect()
}

impl Passage {
    pub fn snippet(&self, occurrence: usize, width: Option<usize>, chars: usize) -> Excerpt {
        let text = &self.original;
        let start = self.positions.get(occurrence).copied().unwrap_or_default();
        let tokens = start..start.saturating_add(width.unwrap_or(1));
        let mut hits = Vec::with_capacity(2);
        let mut approximate = false;
        for (i, term) in self.marks.0.iter().enumerate() {
            if let Some(span) = term.locate(&tokens) {
                hits.push((span, i == 1));
                approximate |= term.approximate;
            }
        }
        hits.sort_by_key(|v| v.0.start);
        let at = hits.first().map_or(0, |h| h.0.start);
        let left = text[..at]
            .char_indices()
            .rev()
            .nth(chars / 3)
            .map_or(0, |(i, _)| i);
        let right = text[left..]
            .char_indices()
            .nth(chars)
            .map_or(text.len(), |(i, _)| left + i);
        let mut fragment = String::new();
        if left > 0 {
            fragment.push('…')
        }
        let prefix = fragment.len();
        fragment.push_str(&flat(&text[left..right]));
        if right < text.len() {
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
            let begin = prefix + flat(&text[left..span.start]).len();
            let end = begin + flat(&text[span.clone()]).len();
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
            original: text.into(),
            positions: (0..tokens.len()).collect(),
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
