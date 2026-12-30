//! Small, language-aware lexical boundaries. Work on whole upstream tokens
//! so an explicitly protected phrase is never segmented a second time.
use std::{borrow::Cow, collections::HashSet, sync::LazyLock};

/// Roles in EmbedRank's adjective* noun+ grammar. An upstream tagger can
/// refine this heuristic without changing the document's lexical stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeywordRole {
    Boundary,
    Modifier,
    Head,
}

static FUNCTION_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
    a an the and or nor but so yet if then than as because though although while whereas whether
    i me my mine myself we us our ours ourselves you your yours yourself yourselves he him his
    himself she her hers herself it its itself they them their theirs themselves who whom whose
    what which where when why how this that these those here there each every both either neither
    some any another other all such same more most much many few several less also only very too
    am is are was were be being been do does did doing done have has had having would should
    could can cannot will shall might may must need not no never yes now however therefore thus
    about above across after against along among around at before behind below beneath beside
    between beyond by despite down during except for from in into of off on onto out over per
    since through to toward towards under until up upon via with within without
    的 地 得 了 着 过 之 其 以 于 在 和 及 及其 与 并 并且 或 或者 而 而且 但 但是 然而
    是 为 为了 有 没有 被 把 由 从 向 给 对 对于 将 让 于此 关于 由于 因为 所以 因此
    如果 则 当 虽然 即使 既 又 也 都 还 就 只 仅 不 没 会 可 可以 能 能够 可能 应 应该
    已 已经 正在 要 所 以及 通过 根据 比 如 若 即 等 中 上 下 内 外 后 前 时 到 至 来 去
    我 我们 你 你们 他 他们 她 她们 它 它们 这 这个 这些 那 那个 那些 该 其中 其他 自己
    什么 怎么 如何 哪 谁 何 这里 那里 一 一个 一种 一些 各 每 个 很 更 最 较 再 也许
    啊 哦 吗 呢 吧 么 嘛 呀 啦
    "
    .split_whitespace()
    .collect()
});

// Keep this separate from general keyword filtering: a reporting verb can
// be a useful token in a count table, but usually bounds a noun phrase.
static REPORTING_VERBS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "
    show shows showed shown showing indicate indicates indicated indicating
    demonstrate demonstrates demonstrated demonstrating reveal reveals revealed revealing
    propose proposes proposed proposing presents presented presenting introduce introduces
    introduced introducing describe describes described describing discuss discusses discussed
    discussing examine examines examined examining investigate investigates investigated
    investigating explore explores explored exploring suggest suggests suggested suggesting
    provide provides provided providing include includes included including involve involves
    involved involving develop develops developed developing obtain obtains obtained obtaining
    observed observing found finds uses used using based compared comparing applied applying
    achieved achieving evaluated evaluating performed performing considered considering
    "
    .split_whitespace()
    .collect()
});

fn content_token(token: &str) -> Option<Cow<'_, str>> {
    let token = token.trim();
    if !token.chars().any(char::is_alphabetic) {
        return None;
    }
    let lower = if token.bytes().any(|b| b.is_ascii_uppercase()) {
        if token.len() <= 64 {
            let mut buf = [0u8; 64];
            let src = token.as_bytes();
            for (dst, &b) in buf[..src.len()].iter_mut().zip(src) {
                *dst = b.to_ascii_lowercase();
            }
            if let Ok(s) = std::str::from_utf8(&buf[..src.len()]) {
                // Fast check without heap allocation on common short tokens.
                if matches!(s, "-lrb-" | "-rrb-" | "-lsb-" | "-rsb-" | "-lcb-" | "-rcb-")
                    || FUNCTION_WORDS.contains(s)
                {
                    return None;
                }
            }
        }
        Cow::Owned(token.to_ascii_lowercase())
    } else {
        Cow::Borrowed(token)
    };
    // Penn Treebank bracket markers sometimes survive external tokenization.
    // A bare acronym such as LRB can be an actual term.
    if matches!(
        lower.as_ref(),
        "-lrb-" | "-rrb-" | "-lsb-" | "-rsb-" | "-lcb-" | "-rcb-"
    ) {
        return None;
    }
    (!FUNCTION_WORDS.contains(lower.as_ref())).then_some(lower)
}

/// Accept terms containing a letter (including Han characters), excluding
/// standalone function words. ASCII case folding does not alter the output.
pub fn is_keyword_content(token: &str) -> bool {
    content_token(token).is_some()
}

/// A nominal verb following a paper's self-reference is usually reporting
/// work. Keep the same token in noun phrases elsewhere, even in this unit.
/// Look at whole neighboring tokens only and never infer context across gaps.
pub fn is_reporting_boundary(tokens: &[String], gaps: &[bool], i: usize) -> bool {
    fn subject(word: &str) -> bool {
        matches!(
            word,
            "本文" | "该文" | "本研究" | "本工作" | "本论文" | "笔者" | "我们"
        )
    }
    let Some(raw) = tokens.get(i) else {
        return false;
    };
    if raw.is_ascii() {
        return false;
    }
    let word = raw.trim();
    if subject(word) {
        return true;
    }
    if !matches!(
        word,
        "研究"
            | "分析"
            | "讨论"
            | "考察"
            | "探讨"
            | "介绍"
            | "描述"
            | "比较"
            | "评估"
            | "报道"
            | "总结"
            | "设计"
            | "提出"
            | "采用"
            | "利用"
    ) || i == 0
        || gaps.get(i) == Some(&true)
        || !subject(tokens[i - 1].trim())
    {
        return false;
    }
    // “本文研究方法…” and “本文分析框架…” also admit a nominal reading.
    !(gaps.get(i + 1) != Some(&true)
        && tokens.get(i + 1).is_some_and(|next| {
            matches!(
                next.trim(),
                "方法"
                    | "对象"
                    | "结果"
                    | "框架"
                    | "背景"
                    | "机构"
                    | "成果"
                    | "领域"
                    | "模型"
                    | "工具"
                    | "系统"
            )
        }))
}

/// Default for callers without POS tags. Treat intact technical compounds
/// as heads. Limit the English suffix heuristic to common adjective endings.
pub fn keyword_role(token: &str) -> KeywordRole {
    let Some(lower) = content_token(token) else {
        return KeywordRole::Boundary;
    };
    if lower.len() >= 3 && lower.bytes().all(|b| b.is_ascii_alphabetic()) {
        if REPORTING_VERBS.contains(lower.as_ref()) {
            return KeywordRole::Boundary;
        }
        if matches!(
            lower.as_ref(),
            "new"
                | "large"
                | "small"
                | "high"
                | "low"
                | "novel"
                | "rare"
                | "first"
                | "second"
                | "different"
                | "various"
                | "several"
                | "multiple"
                | "significant"
        ) || lower.len() > 5
            && [
                "ical", "ional", "istic", "ous", "ative", "able", "ible", "less", "ful",
            ]
            .iter()
            .any(|s| lower.ends_with(s))
        {
            return KeywordRole::Modifier;
        }
    }
    KeywordRole::Head
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_filter_checks_whole_tokens_in_both_languages() {
        for token in [
            "", " ", " 123 ", "？", "#…", "a", "I", "THE", "iN", "和", "的", "通过", "-LRB-",
            "-rrb-",
        ] {
            assert!(!is_keyword_content(token), "{token}");
        }
        for token in [
            "水",
            "稀土",
            "B2B",
            "5G",
            "water",
            "mother of pearl",
            "我的世界",
            "C++",
        ] {
            assert!(is_keyword_content(token), "{token}");
        }
    }

    #[test]
    fn noun_phrase_filter_retains_compounds_and_deverbal_nouns() {
        for verb in ["Using", "presented", "SHOWING", "proposes"] {
            assert!(is_keyword_content(verb));
            assert_eq!(keyword_role(verb), KeywordRole::Boundary);
        }
        for noun in [
            "machine learning",
            "learning",
            "processing",
            "table",
            "storage",
        ] {
            assert_eq!(keyword_role(noun), KeywordRole::Head);
        }
        assert_eq!(keyword_role("rare"), KeywordRole::Modifier);
        assert_eq!(keyword_role("functional"), KeywordRole::Modifier);
    }
}
