use super::{DEFAULT_REPO, INDEX, Pages};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::{Captures, Regex};
use std::{collections::BTreeSet, path::Path, sync::LazyLock};

// Match the published Wiki's URI-component escaping. Keep path separators,
// but encode parentheses so the destination stays valid in Markdown.
const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'');

fn encode(path: &str) -> String {
    utf8_percent_encode(path, ESCAPE).to_string()
}

// Resolve repository URLs as POSIX paths on both Windows and Unix.
fn resolve(file: &str, relative: &str) -> Option<String> {
    if relative.contains(['\\', '\0']) {
        return None;
    }
    let mut parts = Vec::new();
    if !relative.starts_with('/') {
        parts.extend(file.split('/'));
        parts.pop();
    }
    for component in relative.split('/') {
        match component {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            value => parts.push(value),
        }
    }
    Some(parts.join("/"))
}

fn destination(
    url: &str,
    file: &str,
    root: &Path,
    pages: &Pages,
    repo: &str,
    warnings: &mut BTreeSet<String>,
) -> Option<String> {
    static EXTERNAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:[a-z][a-z0-9+.-]*:|//|[?#]|$)").unwrap());
    static IMAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.(png|jpe?g|gif|webp|avif|svg|bmp|ico)$").unwrap());
    if EXTERNAL.is_match(url) {
        return None;
    }
    let (raw, suffix) = url.split_at(url.find(['?', '#']).unwrap_or(url.len()));
    let raw = raw.replace(r"\(", "(").replace(r"\)", ")");
    if raw.split('%').skip(1).any(|part| {
        !part
            .as_bytes()
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    }) {
        return None;
    }
    let decoded = percent_decode_str(&raw).decode_utf8().ok()?;
    let key = resolve(file, &decoded)?;
    if let Some(page) = pages
        .get(&key)
        .or_else(|| pages.get(&format!("{key}/README.md")))
    {
        return Some(format!("{}{suffix}", encode(page.strip_suffix(".md")?)));
    }
    let path = root.join(&key);
    if !path.starts_with(root) {
        return None;
    }
    if !path.canonicalize().is_ok_and(|p| p.starts_with(root)) {
        warnings.insert(format!("{file} → {url}"));
        return None;
    }
    let directory = path.is_dir();
    let base = if !directory && IMAGE.is_match(&key) {
        format!("https://raw.githubusercontent.com/{repo}/main")
    } else {
        let kind = if directory { "tree" } else { "blob" };
        format!("https://github.com/{repo}/{kind}/main")
    };
    let path = if key.is_empty() {
        String::new()
    } else {
        format!("/{}", encode(&key))
    };
    Some(format!("{base}{path}{suffix}"))
}

fn prose(chunk: &str, link: &mut impl FnMut(&str) -> String) -> String {
    static MARKDOWN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(\]\(\s*|^ {0,3}\[[^\]]+\]:\s+)(<[^>\n]+>|(?:\\.|[^\s()<>\\]|\([^()\n]*\))+)")
            .unwrap()
    });
    static HTML: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(<(?:img|a)\b[^>]*?\b(?:src|href)\s*=\s*)(?:"([^"]*)"|'([^']*)')"#)
            .unwrap()
    });
    let text = MARKDOWN.replace_all(chunk, |m: &Captures<'_>| {
        let url = &m[2];
        if url.starts_with('<') {
            format!("{}<{}>", &m[1], link(&url[1..url.len() - 1]))
        } else {
            format!("{}{}", &m[1], link(url))
        }
    });
    HTML.replace_all(&text, |m: &Captures<'_>| match m.get(2) {
        Some(url) => format!(r#"{}"{}""#, &m[1], link(url.as_str())),
        None => format!("{}'{}'", &m[1], link(&m[3])),
    })
    .into_owned()
}

/// Convert link destinations outside inline code, code fences and indented code.
pub(super) fn rewrite(
    text: &str,
    file: &str,
    root: &Path,
    pages: &Pages,
    repo: &str,
    warnings: &mut BTreeSet<String>,
) -> String {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^ {0,3}(`{3,}|~{3,})(.*)$").unwrap());
    let mut link = |url: &str| {
        destination(url, file, root, pages, repo, warnings).unwrap_or_else(|| url.to_owned())
    };
    let mut fence = None;
    let mut result = String::with_capacity(text.len());
    for mut line in text.split_inclusive('\n') {
        let opening = FENCE.captures(line.trim_end_matches('\n'));
        if let Some(delimiter) = fence {
            if opening.is_some_and(|m| m[1].starts_with(delimiter) && m[2].trim().is_empty()) {
                fence = None;
            }
            result.push_str(line);
            continue;
        }
        if let Some(m) = opening {
            fence = Some(m.get(1).unwrap().as_str());
            result.push_str(line);
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            result.push_str(line);
            continue;
        }
        while let Some(at) = line.find('`') {
            result.push_str(&prose(&line[..at], &mut link));
            line = &line[at..];
            let width = line.len() - line.trim_start_matches('`').len();
            let end = line[width..]
                .find(&line[..width])
                .map_or(width, |i| 2 * width + i);
            result.push_str(&line[..end]);
            line = &line[end..];
        }
        result.push_str(&prose(line, &mut link));
    }
    result
}

// Reproduce the unmarked converter's exact output for the previous checkout.
// A different representation cannot establish ownership of a handwritten page.
pub(super) fn previous_body(body: &str, file: &str, root: &Path, pages: &Pages) -> String {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\(([^)]+)\)").unwrap());
    LINK.replace_all(body, |m: &Captures<'_>| {
        let url = &m[2];
        let (target, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
        if !target.ends_with(".md")
            || ["https://", "http://", "mailto:"]
                .iter()
                .any(|s| url.starts_with(s))
        {
            return m[0].to_string();
        }
        let Some(key) = resolve(file, target.trim_start_matches('/')) else {
            return m[0].to_string();
        };
        let href = if let Some(page) = pages.get(&key) {
            page.strip_suffix(".md").unwrap().to_owned()
        } else if root.join(&key).starts_with(root) && root.join(&key).exists() {
            format!("https://github.com/{DEFAULT_REPO}/blob/main/{key}")
        } else {
            return m[0].to_string();
        };
        format!("[{}]({href}{fragment})", &m[1])
    })
    .into_owned()
}

// Use the section's own reading order and labels for a linked subdirectory.
// Its unlisted pages follow in filename order so a new guide stays reachable.
fn section(url: &str, pages: &Pages, rendered: &Pages) -> Vec<(String, String)> {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[([^\]\n]+)\]\(([^\s)#?]+)\)").unwrap());
    let address = |name: &str| encode(name.strip_suffix(".md").unwrap());
    let Some((index, name)) = pages.iter().find(|(file, name)| {
        file.as_str() != INDEX && file.ends_with("/README.md") && address(name) == url
    }) else {
        return Vec::new();
    };
    let prefix = index.strip_suffix("README.md").unwrap();
    let mut children = Pages::new();
    for (file, page) in pages {
        if file != index && file.starts_with(prefix) {
            let title = rendered[page]
                .lines()
                .find_map(|line| line.strip_prefix("# "))
                .unwrap_or_else(|| page.strip_suffix(".md").unwrap());
            children.insert(address(page), title.replace(']', r"\]"));
        }
    }
    let mut ordered = Vec::new();
    for link in LINK.captures_iter(&rendered[name]) {
        if children.remove(&link[2]).is_some() {
            ordered.push((link[2].to_string(), link[1].to_string()));
        }
    }
    ordered.extend(children);
    ordered
}

pub(super) fn sidebar(home: &str, pages: &Pages, rendered: &Pages) -> String {
    static ITEM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(- \[[^\]]+\]\((\S+?)\)) · .+").unwrap());
    let mut listed: BTreeSet<_> = home
        .lines()
        .filter_map(|line| ITEM.captures(line).map(|m| m[2].to_owned()))
        .collect();
    if listed.is_empty() {
        return home.to_owned();
    }
    let mut rows = vec!["**[TextFlow Studio](Home)**".to_string()];
    for line in home.lines() {
        if line.starts_with("## ") && line.len() > 3 {
            rows.extend([String::new(), line.to_owned(), String::new()]);
        }
        if let Some(m) = ITEM.captures(line) {
            rows.push(m[1].to_owned());
            for (url, label) in section(&m[2], pages, rendered) {
                if listed.insert(url.clone()) {
                    rows.push(format!("  - [{label}]({url})"));
                }
            }
        }
    }
    rows.push(String::new());
    rows.join("\n")
}
