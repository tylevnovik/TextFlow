//! Recover gaps without inserting unfiltered text into the analysis stream.
use super::{Check, compact_script};
use anyhow::Result;
use std::borrow::Cow;
use std::collections::HashSet;
use unicode_normalization_alignments::UnicodeNormalization;

const RECOVERY_BYTES: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub struct TokenBoundaries {
    /// One flag per input token. A true flag forbids joining to its predecessor.
    pub gap_before: Vec<bool>,
    /// Retain only sentence breaks, not intervening stop words or commas.
    /// Unaligned replacements are conservatively isolated on both sides.
    pub sentence_before: Vec<bool>,
    /// Every token could be located in source order.
    pub aligned: bool,
    pub matched_tokens: usize,
}

fn folded_into(text: &str, key: &mut String, check: &Check<'_>) -> Result<()> {
    key.clear();
    let mut space = None;
    for (i, (c, _)) in text.nfkc().enumerate() {
        if i != 0 && i % 4096 == 0 {
            check()?;
        }
        if c.is_whitespace() {
            if matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}') {
                space = Some('\n');
            } else if space.is_none() {
                space = Some(' ');
            }
        } else {
            if let Some(separator) = space.take()
                && !key.is_empty()
            {
                key.push(separator);
            }
            key.extend(c.to_lowercase());
        }
    }
    Ok(())
}

fn folded(text: &str, check: &Check<'_>) -> Result<String> {
    let mut key = String::with_capacity(text.len());
    folded_into(text, &mut key, check)?;
    Ok(key)
}

fn word(c: char) -> bool {
    (c.is_alphanumeric() || c == '_') && !compact_script(c)
}

fn whole(source: &str, start: usize, key: &str) -> bool {
    !(key.starts_with(word) && source[..start].ends_with(word)
        || key.ends_with(word) && source[start + key.len()..].starts_with(word))
}

fn sentence_break(source: &str, from: usize, end: usize) -> bool {
    source[from..end].char_indices().any(|(offset, c)| match c {
        '。' | '!' | '?' | '\n' => true,
        '.' => {
            let index = from + offset;
            !(source[..index].ends_with(|c: char| c.is_ascii_digit())
                && source[index + 1..].starts_with(|c: char| c.is_ascii_digit()))
        }
        _ => false,
    })
}

/// Match whole upstream tokens against a case- and NFKC-normalized source.
/// Only horizontal whitespace can separate adjacent parts of a phrase.
/// Unknown replacements stay intact, isolated on both sides. If nothing
/// matches, callers can still use the original token-only sequence.
pub fn token_boundaries(
    source: &str,
    tokens: &[String],
    check: &Check<'_>,
) -> Result<TokenBoundaries> {
    check()?;
    let mut gap_before = vec![false; tokens.len()];
    let mut sentence_before = vec![true; tokens.len()];
    if let Some(first) = sentence_before.first_mut() {
        *first = false;
    }
    let source = folded(source, check)?;
    let mut spaced = None;
    let mut cursor = 0;
    let mut matched_tokens = 0;
    let mut previous_matched = false;
    // Allow several substituted tokens before a distant anchor, without
    // rescanning a long suffix for every unknown token. Consecutive repeats
    // of a proven miss cost no additional search budget.
    let mut retries = source.len().saturating_mul(4);
    let mut absent = HashSet::<String>::new();
    let mut truncated = false;
    let mut key_buf = String::new();
    let mut anchor_buf = String::new();
    for (index, token) in tokens.iter().enumerate() {
        if index % 1024 == 0 {
            check()?;
        }
        folded_into(token, &mut key_buf, check)?;
        // The native phrase lexicon joins words with underscores unless a
        // replacement is given. Search a same-byte-length view lazily so an
        // intact "solar_energy" can match "solar energy" or "solar_energy".
        // Gap checks still read the original characters, never this view.
        if key_buf.is_empty() || absent.contains(key_buf.as_str()) {
            previous_matched = false;
            gap_before[index] = index > 0;
            continue;
        }
        let compound =
            key_buf.contains('_') && !key_buf.starts_with('_') && !key_buf.ends_with('_');
        let key_owned;
        let (key, haystack): (&str, &str) = if compound {
            key_owned = key_buf.replace('_', " ");
            (
                key_owned.as_str(),
                spaced.get_or_insert_with(|| {
                    if source.contains('_') {
                        Cow::Owned(source.replace('_', " "))
                    } else {
                        Cow::Borrowed(source.as_str())
                    }
                }),
            )
        } else {
            (key_buf.as_str(), source.as_str())
        };
        let rest = &haystack[cursor..];
        let limit = retries
            .max(RECOVERY_BYTES)
            .saturating_add(key.len())
            .min(rest.len());
        let window = &rest[..rest.floor_char_boundary(limit)];
        let mut rejected_part = false;
        let start = window.match_indices(key).find_map(|(i, _)| {
            let start = cursor + i;
            // In "cart energy", a filtered "art" must not match "cart".
            if !whole(&source, start, key) {
                rejected_part = true;
                None
            } else {
                Some(start)
            }
        });
        if let Some(start) = start {
            // Tokenization can split e.g. “μm” into a bare “m”. Stealing a
            // later genuine “m” would also lose every intervening term.
            // Prefer a nearby following anchor when that happened.
            if rejected_part && let Some(next) = tokens.get(index + 1) {
                folded_into(next, &mut anchor_buf, check)?;
                let gap = &source[cursor..start];
                if !anchor_buf.is_empty()
                    && gap[..gap.floor_char_boundary(RECOVERY_BYTES.min(gap.len()))]
                        .match_indices(anchor_buf.as_str())
                        .any(|(p, _)| whole(&source, cursor + p, anchor_buf.as_str()))
                {
                    retries = retries.saturating_sub(gap.len());
                    previous_matched = false;
                    gap_before[index] = index > 0;
                    continue;
                }
            }
            gap_before[index] =
                index > 0 && (!previous_matched || !matches!(&source[cursor..start], "" | " "));
            if index > 0 {
                sentence_before[index] = !previous_matched
                    || sentence_break(&source, cursor, start)
                    || source[..cursor].ends_with(['.', '。', '!', '?', '\n']);
            }
            cursor = start + key.len();
            previous_matched = true;
            matched_tokens += 1;
        } else {
            if window.len() != rest.len() {
                truncated = true;
            } else if !compound && absent.len() < 4096 {
                absent.insert(key_buf.clone());
            }
            retries = retries.saturating_sub(window.len());
            previous_matched = false;
            gap_before[index] = index > 0;
        }
    }
    // Only a complete failure permits the token-only fallback. If the
    // bounded scan ran out, keep uncertain joins isolated.
    if matched_tokens == 0 && !truncated {
        gap_before.fill(false);
    }
    Ok(TokenBoundaries {
        gap_before,
        sentence_before,
        aligned: matched_tokens == tokens.len(),
        matched_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locate(text: &str, terms: &[&str]) -> Result<TokenBoundaries> {
        token_boundaries(
            text,
            &terms.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
            &|| Ok(()),
        )
    }

    #[test]
    fn matches_case_width_accents_ligatures_and_protected_compounds() -> Result<()> {
        let b = locate(
            "ＣＡＦＥ\u{301}   oﬃce\tDATA. mother  of pearl and 城市公交\n城市交通",
            &[
                "Café",
                "office",
                "data",
                "Mother of Pearl",
                "城市",
                "公交",
                "城市交通",
            ],
        )?;
        assert!(b.aligned);
        assert_eq!(b.matched_tokens, 7);
        assert_eq!(b.gap_before, [false, false, false, true, true, false, true]);
        let protected = locate(
            "SOLAR energy networks and power_grid storage",
            &["solar_energy", "networks", "power_grid", "storage"],
        )?;
        assert!(protected.aligned);
        assert_eq!(protected.gap_before, [false, false, true, false]);
        Ok(())
    }

    #[test]
    fn unknown_replacements_are_isolated_without_matching_substrings() -> Result<()> {
        let b = locate(
            "cart energy drives rail traffic",
            &["art", "energy", "promotes", "rail", "traffic"],
        )?;
        assert!(!b.aligned);
        assert_eq!(b.matched_tokens, 3);
        assert_eq!(b.gap_before, [false, true, true, true, false]);
        for original in ["", "nothing matches"] {
            let b = locate(original, &["new", "terms"])?;
            assert!(!b.aligned);
            assert_eq!(b.matched_tokens, 0);
            assert_eq!(b.gap_before, [false, false]);
        }
        Ok(())
    }

    #[test]
    fn distant_anchors_recover_after_replacements_without_forging_a_join() -> Result<()> {
        let text = format!("旧名{}城市。交通网络", "。".repeat(400));
        let b = locate(&text, &["规范名", "城市", "交通", "网络"])?;
        assert_eq!(b.matched_tokens, 3);
        assert_eq!(b.gap_before, [false, true, true, false]);
        let b = locate(&text, &["甲", "乙", "丙", "丁", "戊", "城市", "交通"])?;
        assert!(b.gap_before[6]);
        let b = locate("μm 光纤。检测 m 结果", &["m", "光纤", "检测", "m", "结果"])?;
        assert_eq!(b.matched_tokens, 4);
        assert_eq!(b.gap_before, [false, true, true, false, false]);
        Ok(())
    }

    #[test]
    fn long_unmatched_runs_recover_and_check_for_cancellation() -> Result<()> {
        let text = format!("{}energy; cities", "ignored ".repeat(16384));
        let mut words = vec![String::from("absent"); 16384];
        words.extend(["ignored".to_owned(), "ignored".to_owned()]);
        let b = token_boundaries(&text, &words, &|| Ok(()))?;
        assert_eq!(b.matched_tokens, 2);
        assert_eq!(&b.gap_before[16384..], &[true, false]);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let cancelled = token_boundaries(&text, &words, &|| {
            anyhow::ensure!(
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4,
                "cancel"
            );
            Ok(())
        });
        assert_eq!(cancelled.unwrap_err().to_string(), "cancel");
        Ok(())
    }
}
