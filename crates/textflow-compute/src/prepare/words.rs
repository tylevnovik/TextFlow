//! Literal phrase identities, word boundaries and opt-in word rules. The
//! dictionary editor calls the same predicate as the engine on bounded samples.
use super::*;
use std::ops::Range;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w&&\P{Han}]").unwrap());
static TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\d{4}(?:年\d{1,2}月\d{1,2}日?|[-/.]\d{1,2}[-/.]\d{1,2})|\d{1,2}[:：]\d{2}(?:[:：]\d{2})?)").unwrap()
});

fn word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else if ('一'..='鿿').contains(&c)
        || c.is_whitespace()
        || matches!(
            c,
            '，' | '。'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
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
                | '＋'
                | '＝'
                | '／'
                | '｜'
                | '＊'
                | '＆'
                | '％'
                | '＃'
                | '＠'
                | '＾'
                | '｀'
        )
    {
        false
    } else {
        WORD.is_match(c.encode_utf8(&mut [0; 4]))
    }
}

/// A Han neighbour is permitted on either side of "AI". Letters, digits,
/// combining marks and underscores are continuations of a non-Han word.
/// Inspect the whole text even when earlier rules have split it into pieces.
pub(super) fn boundary(text: &str, span: Range<usize>) -> bool {
    let term = &text[span.clone()];
    !(term.chars().next().is_some_and(word)
        && text[..span.start].chars().next_back().is_some_and(word)
        || term.chars().next_back().is_some_and(word)
            && text[span.end..].chars().next().is_some_and(word))
}

/// A rejected prefix may overlap a valid multi-word hit ("xa a a" vs "a a").
/// Resume at a possible word edge without rechecking every offset in a long
/// uninterrupted sequence. Accepted spans never overlap.
pub(super) fn literal_hits<'a>(
    re: &'a Regex,
    text: &'a str,
    piece: &'a str,
    offset: usize,
    require_boundary: bool,
) -> impl Iterator<Item = (regex::Match<'a>, bool)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let hit = re.find_at(piece, at)?;
        let accepted =
            !require_boundary || boundary(text, offset + hit.start()..offset + hit.end());
        at = hit.end();
        if !accepted && let Some((index, c)) = hit.as_str().char_indices().find(|(_, c)| !word(*c))
        {
            at = hit.start() + index + c.len_utf8();
        }
        Some((hit, accepted))
    })
}

/// Preserve a user-defined spelling. Only generated phrase tokens join their
/// words with underscores. Never rewrite unrelated identifiers globally.
pub fn phrase_key(source: &str, target: Option<&str>) -> String {
    target.filter(|v| !v.is_empty()).map_or_else(
        || source.split_whitespace().collect::<Vec<_>>().join("_"),
        str::to_owned,
    )
}

/// Only generated keys that actually occurred can acquire display names.
/// Keep audit fields, exports and all downstream joins on the stable key.
pub(crate) fn phrase_labels(
    options: &Options,
    rules: &[Rule],
    docs: &[Prepared],
) -> std::collections::BTreeMap<String, String> {
    let mut labels = std::collections::BTreeMap::new();
    if !options.use_phrase_lexicon
        || !options.preserve_domain_phrases
        || options.phrase_matching == PhraseMatching::Legacy
    {
        return labels;
    }
    let mut generated = HashMap::new();
    for (_, r) in options
        .selected_rules(rules)
        .filter(|(_, r)| r.enabled && r.kind == Kind::PhraseLexicon && r.source.contains(' '))
    {
        let key = phrase_key(&r.source, None);
        if r.target.as_deref().is_none_or(|s| s.is_empty() || s == key) {
            generated.entry(key).or_insert(&r.source);
        }
    }
    if !generated.is_empty() {
        for row in docs {
            for token in row
                .phrases
                .iter()
                .chain(row.audit.iter().filter_map(|h| h.target_term.as_ref()))
            {
                if let Some((key, label)) = generated.remove_entry(token) {
                    labels.insert(key, label.clone());
                }
            }
            if generated.is_empty() {
                break;
            }
        }
    }
    labels
}

pub(super) fn alias<'a>(aliases: &'a HashMap<String, String>, text: &str) -> Option<&'a String> {
    if aliases.is_empty() || !text.contains([' ', '_', '\t', '\n', '\r']) {
        return None;
    }
    let key = lower(text);
    if key.contains(char::is_whitespace) {
        aliases.get(&phrase_key(&key, None))
    } else {
        aliases.get(key.as_ref())
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct PhrasePreview {
    pub matched: usize,
    pub blocked: usize,
    pub matched_example: Option<String>,
    pub blocked_example: Option<String>,
}

fn example(text: &str, span: Range<usize>) -> String {
    let start = text[..span.start]
        .char_indices()
        .nth_back(16)
        .map_or(0, |(i, _)| i);
    let end = text[span.end..]
        .char_indices()
        .nth(16)
        .map_or(text.len(), |(i, _)| span.end + i);
    format!(
        "{}【{}】{}",
        &text[start..span.start],
        &text[span.clone()],
        &text[span.end..end]
    )
    .replace(['\r', '\n'], " ")
}

/// Preview one literal rule on source snippets, before cleanup and priority
/// resolution. Caller bounds the total sample size to keep live editing cheap.
pub fn preview_phrase<'a>(
    source: &str,
    rows: impl IntoIterator<Item = &'a str>,
) -> Result<PhrasePreview> {
    let mut preview = PhrasePreview::default();
    if !source.trim().is_empty() {
        let re = Regex::new(&format!("(?i){}", regex::escape(source)))?;
        for text in rows {
            for (hit, accepted) in literal_hits(&re, text, text, 0, true) {
                if accepted {
                    preview.matched += 1;
                    preview
                        .matched_example
                        .get_or_insert_with(|| example(text, hit.range()));
                } else {
                    preview.blocked += 1;
                    preview
                        .blocked_example
                        .get_or_insert_with(|| example(text, hit.range()));
                }
            }
        }
    }
    Ok(preview)
}

fn dates(text: &str) -> impl Iterator<Item = regex::Match<'_>> {
    TIME.find_iter(text).filter(|m| boundary(text, m.range()))
}

/// An isolated ISO date can look exactly like a phone number. Protect date
/// spans only when the requested normalization order gives dates priority.
pub(super) fn remove_phones(text: &str) -> Cow<'_, str> {
    let mut cursor = 0;
    let mut result = String::new();
    for date in dates(text) {
        result.push_str(&PHONE.replace_all(&text[cursor..date.start()], " "));
        result.push_str(date.as_str());
        cursor = date.end();
    }
    if cursor == 0 {
        return PHONE.replace_all(text, " ");
    }
    result.push_str(&PHONE.replace_all(&text[cursor..], " "));
    Cow::Owned(result)
}

/// Preserve date/time separators through punctuation cleanup. The replacement
/// itself must stay in normalization so previews and audit order remain true.
pub(super) fn around_dates(text: &str, o: &Options) -> String {
    let mut spans = dates(text).peekable();
    let mut out = String::with_capacity(text.len());
    for (index, c) in text.char_indices() {
        if spans.peek().is_some_and(|m| index >= m.end()) {
            spans.next();
        }
        let in_date = spans.peek().is_some_and(|m| index >= m.start());
        if !in_date
            && ((o.normalize_punctuation && is_builtin_punct(c))
                || (o.remove_special_chars && is_special_char(c)))
        {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    if o.normalize_whitespace || o.remove_special_chars {
        collapse(&out)
    } else {
        out
    }
}

pub(super) fn normalize_time(text: String) -> (String, usize) {
    let mut out = String::new();
    let mut last = 0;
    let mut n = 0;
    for span in dates(&text) {
        out.push_str(&text[last..span.start()]);
        out.push_str(" TIME_TOKEN ");
        last = span.end();
        n += 1;
    }
    if n == 0 {
        return (text, 0);
    }
    out.push_str(&text[last..]);
    (out, n)
}

/// Only contiguous, enumerated review patterns are marked. Never infer
/// polarity or carry a negation across a space, clause or sentence boundary.
pub(super) static NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(没有|不是|不能|并非|并不|不|没|未|无)(太|很|够|特别|怎么|再)?(满意|喜欢|推荐|方便|安全|划算|合理|靠谱|值得|好用|舒服|开心|好吃|理想|及时|专业|合适|新鲜|支持|收到|退款|解决|问题|服务|干净|稳定|清楚|耐用|错|贵|好|快|慢|差|行|稳|美|值|难|高|低|热|冷|香|甜)").unwrap()
});

pub(super) fn negation_key(span: &str) -> String {
    let Some(caps) = NEGATION.captures(span) else {
        return span.to_owned();
    };
    caps.iter()
        .skip(1)
        .flatten()
        .map(|m| m.as_str())
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Small offline English inflection rules. Dictionary phrases and the user's
/// exception list take priority. Leave unfamiliar shapes and acronyms alone.
pub(super) fn lemma(token: &str, exceptions: &HashSet<String>) -> Option<String> {
    if !token.as_bytes().iter().all(u8::is_ascii_alphabetic)
        || token.as_bytes().iter().all(u8::is_ascii_uppercase)
    {
        return None;
    }
    let key = lower(token);
    let s = key.as_ref();
    if exceptions.contains(s) {
        return None;
    }
    let irregular = match s {
        "am" | "is" | "are" | "was" | "were" | "been" | "being" => "be",
        "has" | "had" | "having" => "have",
        "does" | "did" | "done" | "doing" => "do",
        "went" | "gone" => "go",
        "made" | "making" => "make",
        "took" | "taken" | "taking" => "take",
        "wrote" | "written" | "writing" => "write",
        "ran" => "run",
        "saw" | "seen" => "see",
        "bought" => "buy",
        "gave" | "given" | "giving" => "give",
        "found" => "find",
        "built" => "build",
        "led" => "lead",
        "children" => "child",
        "people" => "person",
        "men" => "man",
        "women" => "woman",
        "feet" => "foot",
        "teeth" => "tooth",
        "mice" => "mouse",
        "indices" => "index",
        "matrices" => "matrix",
        "analyses" => "analysis",
        "using" | "used" => "use",
        "moving" | "moved" => "move",
        "studies" | "studied" => "study",
        "news" | "series" | "species" | "physics" | "economics" | "mathematics" | "statistics"
        | "analytics" | "graphics" | "data" | "this" | "thus" | "bias" | "gas" | "means"
        | "lens" | "during" | "nothing" | "something" | "morning" | "evening" | "building"
        | "string" | "spring" | "thing" | "king" | "bed" | "need" | "speed" | "seed" => {
            return None;
        }
        _ => "",
    };
    if !irregular.is_empty() {
        return Some(irregular.to_owned());
    }
    if s.len() > 4 && (s.ends_with("ied") || s.ends_with("ies")) {
        return Some(format!("{}y", &s[..s.len() - 3]));
    }
    if let Some(stem) = s.strip_suffix("ing").or_else(|| s.strip_suffix("ed"))
        && stem.len() >= 3
    {
        let b = stem.as_bytes();
        let last = b[b.len() - 1];
        if b[b.len() - 2] == last && b"bdgmnprt".contains(&last) {
            return Some(stem[..stem.len() - 1].to_owned());
        }
        if [
            "at", "iz", "iv", "ur", "anc", "enc", "includ", "provid", "chang", "improv", "reduc",
            "increas", "compar", "measur", "comput", "analyz", "valu", "serv", "lov", "lik",
        ]
        .iter()
        .any(|ending| stem.ends_with(ending))
        {
            return Some(format!("{stem}e"));
        }
        return Some(stem.to_owned());
    }
    if s.len() > 4
        && ["sses", "shes", "ches", "xes", "zes"]
            .iter()
            .any(|ending| s.ends_with(ending))
    {
        return Some(s[..s.len() - 2].to_owned());
    }
    if s.len() > 3
        && s.ends_with('s')
        && !["ss", "us", "is", "ous"]
            .iter()
            .any(|ending| s.ends_with(ending))
    {
        return Some(s[..s.len() - 1].to_owned());
    }
    None
}

#[cfg(test)]
mod char_class_tests {
    use super::*;
    #[test]
    fn fast_word_and_special_match_regex_across_bmp() {
        let mut buf = [0u8; 4];
        for code in 0u32..=0xFFFF {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            let s = c.encode_utf8(&mut buf);
            assert_eq!(word(c), WORD.is_match(s), "word mismatch at U+{code:04X}");
            assert_eq!(
                is_special_char(c),
                SPECIAL.is_match(s),
                "special mismatch at U+{code:04X}"
            );
        }
    }
}
