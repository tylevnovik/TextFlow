use anyhow::{Result, ensure};
use std::collections::HashMap;

struct ZhEntry {
    key_off: u32,
    key_len: u16,
    phone_off: u32,
    phone_len: u16,
}

struct ZhLexicon {
    raw: Vec<u8>,
    phones: Vec<u8>,
    entries: Vec<ZhEntry>,
}

impl ZhLexicon {
    fn build(tokens: &[u8], raw: Vec<u8>) -> Result<Self> {
        let symbols = std::str::from_utf8(tokens)?
            .lines()
            .filter_map(|s| s.rsplit_once(' '))
            .filter_map(|(k, v)| v.parse::<u8>().ok().map(|id| (k, id)))
            .collect::<HashMap<_, _>>();
        let text = std::str::from_utf8(&raw)?;
        let base = text.as_ptr() as usize;
        let mut entries = Vec::with_capacity(text.lines().count());
        let mut phones = Vec::with_capacity(raw.len() / 2);
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let Some(word) = fields.next() else {
                continue;
            };
            let start = phones.len();
            let mut valid = true;
            for p in fields {
                if let Some(&id) = symbols.get(p) {
                    phones.push(id);
                } else {
                    valid = false;
                    break;
                }
            }
            if !valid || phones.len() == start {
                phones.truncate(start);
                continue;
            }
            let (Ok(key_off), Ok(key_len), Ok(phone_off), Ok(phone_len)) = (
                u32::try_from(word.as_ptr() as usize - base),
                u16::try_from(word.len()),
                u32::try_from(start),
                u16::try_from(phones.len() - start),
            ) else {
                phones.truncate(start);
                continue;
            };
            entries.push(ZhEntry {
                key_off,
                key_len,
                phone_off,
                phone_len,
            });
        }
        // Sort by key bytes, breaking ties by original order (keep last match
        // to preserve HashMap::insert overwrite semantics for duplicate words).
        entries.sort_by(|a, b| {
            let ka = &raw[a.key_off as usize..a.key_off as usize + a.key_len as usize];
            let kb = &raw[b.key_off as usize..b.key_off as usize + b.key_len as usize];
            ka.cmp(kb).then_with(|| a.phone_off.cmp(&b.phone_off))
        });
        entries.dedup_by(|later, earlier| {
            let ka = &raw[later.key_off as usize..later.key_off as usize + later.key_len as usize];
            let kb =
                &raw[earlier.key_off as usize..earlier.key_off as usize + earlier.key_len as usize];
            if ka == kb {
                *earlier = ZhEntry {
                    key_off: later.key_off,
                    key_len: later.key_len,
                    phone_off: later.phone_off,
                    phone_len: later.phone_len,
                };
                true
            } else {
                false
            }
        });
        entries.shrink_to_fit();
        phones.shrink_to_fit();
        Ok(Self {
            raw,
            phones,
            entries,
        })
    }

    fn get(&self, key: &str) -> Option<&[u8]> {
        let kb = key.as_bytes();
        let idx = self
            .entries
            .binary_search_by(|e| {
                let s = &self.raw[e.key_off as usize..e.key_off as usize + e.key_len as usize];
                s.cmp(kb)
            })
            .ok()?;
        let e = &self.entries[idx];
        Some(&self.phones[e.phone_off as usize..e.phone_off as usize + e.phone_len as usize])
    }
}

pub struct Lexicon {
    english: Vec<u8>,
    words: std::sync::Arc<ZhLexicon>,
}
impl Lexicon {
    #[cfg(test)]
    pub fn new(tokens: &[u8], lex: &[u8]) -> Result<Self> {
        Self::from_owned(tokens, lex.to_vec())
    }
    pub fn from_owned(tokens: &[u8], lex: Vec<u8>) -> Result<Self> {
        Ok(Self {
            words: ZhLexicon::build(tokens, lex)?.into(),
            english: vec![],
        })
    }
    pub fn with_other_english(&self, data: Vec<u8>) -> Result<Self> {
        Self {
            words: self.words.clone(),
            english: Vec::new(),
        }
        .with_english(data)
    }
    pub fn with_english(mut self, data: Vec<u8>) -> Result<Self> {
        ensure!(
            data.starts_with(b"TFE1") && data.len() >= 12,
            "英语词典格式错误"
        );
        let count = offset(&data[4..], 0);
        ensure!(
            count <= data.len() / 4 - 3 && 12 + count * 4 + offset(&data[8..], count) == data.len(),
            "英语索引长度错误"
        );
        self.english = data;
        Ok(self)
    }
    /// Binary search the catalog-verified English lexicon without rebuilding its index.
    fn lookup(&self, key: &str) -> Option<&[u8]> {
        if self.english.is_empty() {
            return None;
        }
        let count = offset(&self.english[4..], 0);
        let (table, blob) = self.english[8..].split_at((count + 1) * 4);
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let i = (lo + hi) / 2;
            let entry = &blob[offset(table, i)..offset(table, i + 1)];
            let end = entry.iter().position(|&x| x == 0)?;
            match entry[..end].cmp(key.as_bytes()) {
                std::cmp::Ordering::Less => lo = i + 1,
                std::cmp::Ordering::Greater => hi = i,
                std::cmp::Ordering::Equal => return Some(&entry[end + 1..]),
            }
        }
        None
    }
    // The lexicons include many inflected forms but lack common ones
    // such as "reports". Prefer exact entries, then apply regular suffixes.
    fn inflected(&self, word: &str) -> Option<Vec<u8>> {
        for ending in ["'s", "s", "es", "ies", "ed", "ing"] {
            let Some(root) = word.strip_suffix(ending).filter(|r| r.len() >= 2) else {
                continue;
            };
            let stem = match ending {
                "ies" => self.lookup(&format!("{root}y")),
                "ed" | "ing" => self
                    .lookup(root)
                    .or_else(|| self.lookup(&format!("{root}e"))),
                _ => self.lookup(root),
            };
            let Some(stem) = stem else {
                continue;
            };
            let mut phones = stem.to_vec();
            // Phone IDs in the pinned tokens.txt, including voicing and
            // an extra syllable after sibilants or final t/d in the past.
            let last = *stem.last()?;
            let suffix: &[u8] = match ending {
                "ing" => &[102, 112], // ɪŋ
                "ed" => match last {
                    62 | 46 => &[102, 46], // ɪd
                    48 | 53 | 58 | 61 | 119 | 131 | 133 => &[62],
                    _ => &[46],
                },
                _ => match last {
                    61 | 68 | 82 | 131 | 133 | 147 => &[177, 68], // ᵻz
                    48 | 53 | 58 | 62 | 119 => &[61],
                    _ => &[68],
                },
            };
            phones.extend_from_slice(suffix);
            return Some(phones);
        }
        None
    }
    fn english_word(&self, word: &str, ids: &mut Vec<usize>) {
        let lower = word.to_ascii_lowercase();
        let mut push = |phones: &[u8]| {
            if ids.len() > 1 && ids.last() != Some(&16) {
                ids.push(16);
            }
            ids.extend(phones.iter().copied().map(usize::from));
        };
        let spell = word.len() <= 5
            && word.bytes().all(|c| c.is_ascii_uppercase())
            && !matches!(word, "I" | "A" | "NASA");
        if !spell && let Some(phones) = self.lookup(&lower) {
            push(phones);
        } else if !spell && let Some(phones) = self.inflected(&lower) {
            push(&phones);
        } else {
            for i in 0..lower.len() {
                if let Some(phones) = self.lookup(&lower[i..i + 1]) {
                    push(phones);
                }
            }
        }
    }
    pub fn tokenize(&self, text: &str, english: bool) -> Result<Vec<Vec<usize>>> {
        let mut result = vec![];
        let mut ids = vec![0];
        let input = normalize(text, english);
        let mut s = input.as_str();
        while !s.is_empty() {
            let c = s.chars().next().unwrap();
            let mut skip = c.len_utf8();
            let mark = match c {
                '，' | ',' | '、' => 3,
                '。' | '.' | '\n' => 4,
                '！' | '!' => 5,
                '？' | '?' => 6,
                '；' | ';' => 1,
                '：' | ':' => 2,
                _ => 0,
            };
            if c.is_ascii_alphabetic() {
                // Cap unknown runs too, so even spelling out a long identifier
                // cannot exceed the style table or make tokenization quadratic.
                let n = s
                    .bytes()
                    .take(64)
                    .take_while(|v| v.is_ascii_alphabetic() || *v == 39)
                    .count();
                let word = s[..n].trim_end_matches(char::from(39));
                skip = word.len();
                if (n == 64 || self.lookup(&word.to_ascii_lowercase()).is_none()) && skip > 12 {
                    skip = 12;
                }
                self.english_word(&s[..skip], &mut ids);
            } else if mark == 0 {
                let mut best = None;
                for (pos, ch) in s.char_indices().take(8) {
                    let end = pos + ch.len_utf8();
                    if let Some(word) = self.words.get(&s[..end]) {
                        best = Some(word);
                        skip = end;
                    }
                }
                if let Some(word) = best {
                    ids.extend(word.iter().copied().map(usize::from));
                }
            }
            if ids.len() > 1 && ((mark != 0 && (mark != 3 || ids.len() >= 11)) || ids.len() >= 96) {
                ids.push(if mark == 0 { 3 } else { mark });
                ids.push(0);
                result.push(std::mem::replace(&mut ids, vec![0]));
            } else if mark == 3 && ids.len() > 1 {
                ids.push(3);
            }
            s = &s[skip..];
        }
        if ids.len() > 1 {
            ids.extend([4, 0]);
            result.push(ids);
        }
        ensure!(!result.is_empty(), "没有可朗读的文字");
        Ok(result)
    }
}

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
fn integer(s: &str, year: bool, out: &mut String) {
    // Years, identifiers and long runs of digits are read individually.
    let digits = year || s.starts_with('0') || s.len() > 4;
    let mut zero = false;
    for (i, v) in s.bytes().enumerate() {
        let place = s.len() - i - 1;
        if !digits && v == b'0' {
            zero = true;
            continue;
        }
        if zero {
            out.push('零');
            zero = false;
        }
        if digits || !(i == 0 && v == b'1' && place == 1) {
            out.push(DIGITS[(v - b'0') as usize]);
        }
        if !digits && place > 0 {
            out.push(['十', '百', '千'][place - 1]);
        }
    }
}
fn offset(table: &[u8], i: usize) -> usize {
    u32::from_le_bytes(table[4 * i..4 * i + 4].try_into().unwrap()) as usize
}
const SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
fn number_en(n: usize, out: &mut String) {
    match n {
        0..=19 => out.push_str(SMALL[n]),
        20..=99 => out.push_str(
            [
                "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty",
                "ninety",
            ][n / 10],
        ),
        _ => {
            let (unit, name) = if n >= 1000 {
                (1000, "thousand")
            } else {
                (100, "hundred")
            };
            number_en(n / unit, out);
            out.push_str(name);
            out.push(' ');
            if !n.is_multiple_of(unit) {
                number_en(n % unit, out);
            }
            return;
        }
    }
    out.push(' ');
    if n >= 20 && !n.is_multiple_of(10) {
        number_en(n % 10, out);
    }
}
fn digits_en(s: &str, out: &mut String) {
    for c in s.bytes() {
        number_en((c - b'0') as usize, out);
    }
}
fn normalize(mut text: &str, english: bool) -> String {
    let mut input = String::new();
    while let Some(c) = text.chars().next() {
        if c.is_ascii_digit() {
            let n = text.bytes().take_while(u8::is_ascii_digit).count();
            let (whole, rest) = text.split_at(n);
            text = rest;
            let mut fraction = "";
            if let Some(rest) = text.strip_prefix('.') {
                let n = rest.bytes().take_while(u8::is_ascii_digit).count();
                if n > 0 {
                    (fraction, text) = rest.split_at(n);
                }
            }
            if english {
                input.push(' ');
                if whole.len() > 6 || whole.starts_with('0') {
                    digits_en(whole, &mut input);
                } else {
                    number_en(whole.parse().unwrap(), &mut input);
                }
                if !fraction.is_empty() {
                    input.push_str("point ");
                    digits_en(fraction, &mut input);
                }
                if let Some(rest) = text.strip_prefix(['%', '％']) {
                    input.push_str("percent ");
                    text = rest;
                }
                continue;
            }
            if let Some(rest) = text.strip_prefix(['%', '％']) {
                input.push_str("百分之");
                text = rest;
            }
            integer(
                whole,
                whole.len() == 4 && text.starts_with('年'),
                &mut input,
            );
            if !fraction.is_empty() {
                input.push('点');
                integer(fraction, true, &mut input);
            }
            continue;
        }
        // Split CamelCase names into words before dictionary lookup.
        if c.is_ascii_uppercase() && input.ends_with(|v: char| v.is_ascii_lowercase()) {
            input.push(' ');
        }
        input.push(if c == '’' { '\'' } else { c });
        text = &text[c.len_utf8()..];
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spoken_numbers() {
        assert_eq!(
            normalize(
                "2027年，共105条，增长25.08％。编号001，10到19，1200。",
                false
            ),
            "二零二七年，共一百零五条，增长百分之二十五点零八。编号零零一，十到十九，一千二百。"
        );
        assert_eq!(
            normalize("0.5倍 1.2倍 0%", false),
            "零点五倍 一点二倍 百分之零"
        );
    }
    #[test]
    fn english_and_mixed_text() {
        let mut data = b"TFE1".to_vec();
        for i in [2u32, 0, 4, 8] {
            data.extend(i.to_le_bytes());
        }
        data.extend(b"go\0\x23to\0\x29");
        let lex = Lexicon::new(b"a 19", "重 a".as_bytes())
            .unwrap()
            .with_english(data)
            .unwrap();
        assert_eq!(lex.inflected("gos").unwrap(), vec![35, 68]);
        assert_eq!(
            lex.tokenize("Go to 重!", true).unwrap()[0],
            [0, 35, 16, 41, 19, 5, 0]
        );
        assert_eq!(
            normalize("TextFlow 25.05%", true)
                .split_whitespace()
                .collect::<Vec<_>>(),
            [
                "Text", "Flow", "twenty", "five", "point", "zero", "five", "percent"
            ]
        );
    }
    #[test]
    fn longest_word_and_bounded_utterances() {
        let lex = Lexicon::new(b"a 19\nb 23", "重 a\n重庆 b a".as_bytes()).unwrap();
        assert_eq!(
            lex.tokenize("重庆？重", false).unwrap(),
            [vec![0, 23, 19, 6, 0], vec![0, 19, 4, 0]]
        );
        assert!(lex.tokenize("？？", false).is_err());
        assert!(
            lex.tokenize(&"重".repeat(1000), false)
                .unwrap()
                .iter()
                .all(|ids| ids.len() <= 98)
        );
    }
}
