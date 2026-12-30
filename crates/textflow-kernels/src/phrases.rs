//! Multi-pattern prefilter. Only discard impossible rules. Priority, Unicode case matching
//! and replacement stay in the respective literal matchers.
use aho_corasick::{AhoCorasick, AhoCorasickBuilder};
use std::borrow::Cow;

/// Repetitive patterns can make building case-insensitive failure links
/// quadratic in pattern length. Index a necessary prefix, then let the
/// original matcher verify the entire literal. Colliding prefixes are
/// intentional; all corresponding priorities must reach verification.
const MAX_PREFIX_BYTES: usize = 128;

#[derive(Debug)]
pub struct PhraseIndex {
    machine: Option<AhoCorasick>,
    priorities: Vec<usize>,
    verify: Vec<usize>,
}

impl PhraseIndex {
    /// Sources must be sorted by the desired priority. All overlapping matches
    /// matter, even if a shorter one begins to the left of a longer one.
    pub fn new<S: AsRef<str>>(sources: &[S]) -> Result<Self, String> {
        let mut priorities = Vec::new();
        let mut verify = Vec::new();
        for (i, rule) in sources.iter().enumerate() {
            let s = rule.as_ref();
            if s.is_empty() {
                return Err("empty phrase".to_owned());
            }
            if s.chars().all(|c| {
                c.is_ascii()
                    || ('一'..='鿿').contains(&c)
                    || matches!(
                        c,
                        '，' | '。'
                            | '！'
                            | '？'
                            | '；'
                            | '：'
                            | '、'
                            | '（'
                            | '）'
                            | '《'
                            | '》'
                            | '【'
                            | '】'
                            | '「'
                            | '」'
                            | '『'
                            | '』'
                            | '“'
                            | '”'
                            | '‘'
                            | '’'
                            | '—'
                            | '…'
                            | '·'
                            | '～'
                            | '￥'
                            | '〔'
                            | '〕'
                            | '〈'
                            | '〉'
                            | '\u{3000}'
                    )
            }) {
                priorities.push(i);
            } else {
                // Delegate uncommon Unicode character classes to the reference matcher.
                verify.push(i);
            }
        }
        let machine = if priorities.is_empty() {
            None
        } else {
            Some(
                AhoCorasickBuilder::new()
                    .ascii_case_insensitive(true)
                    .build(priorities.iter().map(|i| {
                        let text = sources[*i].as_ref();
                        &text[..text.floor_char_boundary(MAX_PREFIX_BYTES)]
                    }))
                    .map_err(|err| err.to_string())?,
            )
        };
        Ok(Self {
            machine,
            priorities,
            verify,
        })
    }

    pub fn candidates(&self, text: &str) -> Vec<usize> {
        let Some(machine) = &self.machine else {
            return self.verify.clone();
        };
        // Legacy case-insensitive rules also match these four characters against a-z.
        // Rewriting for this existence test does not change offsets in the real input.
        let input = if !text.is_ascii() && text.contains(['İ', 'ı', 'ſ', 'K']) {
            Cow::Owned(
                text.replace(['İ', 'ı'], "i")
                    .replace('ſ', "s")
                    .replace('K', "k"),
            )
        } else {
            Cow::Borrowed(text)
        };
        let mut ids = Vec::with_capacity(self.verify.len() + 8);
        ids.extend_from_slice(&self.verify);
        for hit in machine.find_overlapping_iter(input.as_bytes()) {
            ids.push(self.priorities[hit.pattern().as_usize()]);
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_overlaps_priorities_and_duplicates() {
        let index = PhraseIndex::new(&["BCDE", "CDE", "AB", "AB", "A", "知识", "不存在"]).unwrap();
        assert_eq!(index.candidates("abcDEaB 知识"), [0, 1, 2, 3, 4, 5]);
        assert!(index.candidates("xyz").is_empty());
        assert!(PhraseIndex::new(&[""]).is_err());
    }

    #[test]
    fn preserve_possible_unicode_matches() {
        let index = PhraseIndex::new(&["iSk", "Été", "知识图谱", "test"]).unwrap();
        assert_eq!(index.candidates("ıſK"), [0, 1]);
        assert_eq!(index.candidates("中文"), [1]);
        assert_eq!(index.candidates("İSk知识图谱TEST"), [0, 1, 2, 3]);
    }

    #[test]
    fn bounded_prefix_preserves_long_collisions_and_chinese_boundaries() {
        let first = format!("{}a", "long".repeat(2050));
        let second = format!("{}b", "long".repeat(2050));
        let chinese = "论文库".repeat(180);
        let index = PhraseIndex::new(&[&first, &second, &chinese]).unwrap();
        assert!(index.candidates("long 论文库").is_empty());
        assert_eq!(index.candidates(&second.to_uppercase()), [0, 1]);
        assert_eq!(index.candidates(&chinese), [2]);
        assert_eq!(index.candidates("短文"), Vec::<usize>::new());
    }
}
