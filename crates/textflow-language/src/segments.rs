//! Partition original text on UTF-8 character boundaries. Every non-whitespace
//! character belongs to exactly one chunk, preserving offsets for NER and review.
use crate::Unit;
use std::ops::Range;

fn trim(text: &str, start: usize, end: usize) -> Option<Range<usize>> {
    let slice = &text[start..end];
    let trimmed = slice.trim();
    let from = start + slice.len() - slice.trim_start().len();
    (!trimmed.is_empty()).then_some(from..from + trimmed.len())
}

pub fn units(text: &str, unit: Unit) -> Vec<Range<usize>> {
    if unit == Unit::Document {
        return trim(text, 0, text.len()).into_iter().collect();
    }
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let br = matches!(c, '\n' | '\r')
            || unit == Unit::Sentence
                && (matches!(c, '。' | '！' | '？' | '!' | '?' | '；' | ';')
                    || c == '.' && it.peek().is_none_or(|(_, v)| v.is_whitespace()));
        if br {
            let mut end = i + c.len_utf8();
            if unit == Unit::Sentence {
                while let Some(&(j, k)) = it
                    .peek()
                    .filter(|(_, k)| matches!(k, '”' | '’' | '"' | '!' | '?' | '！' | '？' | '。'))
                {
                    end = j + k.len_utf8();
                    it.next();
                }
            }
            if let Some(part) = trim(text, start, end) {
                out.push(part);
            }
            start = end;
        }
    }
    if let Some(part) = trim(text, start, text.len()) {
        out.push(part);
    }
    out
}

pub fn windows(text: &str, max: usize) -> Vec<Range<usize>> {
    let mut res = vec![];
    let mut start = 0;
    while start < text.len() {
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
        if let Some(part) = trim(text, start, end) {
            res.push(part);
        }
        start = end;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multibyte_round_trip_and_boundaries() {
        let s = " 价格 3.5元！？”  后续\r\nMixed. Test 🐢 ";
        assert_eq!(
            units(s, Unit::Sentence)
                .into_iter()
                .map(|r| &s[r])
                .collect::<Vec<_>>(),
            ["价格 3.5元！？”", "后续", "Mixed.", "Test 🐢"]
        );
        assert_eq!(units(s, Unit::Paragraph).len(), 2);
        for n in 1..14 {
            let parts = windows(s, n);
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
    }
}
