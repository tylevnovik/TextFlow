//! Compare portable source paths, including files which have not been created yet.
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::Path};
use unicode_normalization::UnicodeNormalization;

pub(super) fn text(value: &str, label: &str, limit: usize) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.chars().count() <= limit && !value.chars().any(char::is_control),
        "{label} must be one non-empty line of at most {limit} characters"
    );
    Ok(value.to_owned())
}

pub(super) fn normalize(root: &Path, scopes: &[String]) -> Result<Vec<String>> {
    let mut paths = BTreeMap::new();
    for raw in scopes {
        let raw = text(raw, "--scope", 512)?.replace('\\', "/");
        let (path, symbol) = raw
            .split_once('#')
            .map_or((raw.as_str(), None), |(p, s)| (p, Some(s)));
        let path = path
            .strip_prefix("./")
            .unwrap_or(path)
            .trim_end_matches('/');
        let mut current = root.to_owned();
        for part in path.split('/') {
            ensure!(
                !part.is_empty()
                    && !part.ends_with([' ', '.'])
                    && !part.contains([':', '*', '?', '<', '>', '|', '"'])
                    && !matches!(
                        part.to_ascii_lowercase().as_str(),
                        ".git" | "target" | "deprecated" | "dist"
                    ),
                "Use a repository-relative source path without traversal or globs: {raw}"
            );
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(meta) => ensure!(
                    !meta.is_symlink(),
                    "Use the real source path instead of a symlink: {raw}"
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e).with_context(|| format!("Inspecting {raw}")),
            }
        }
        let display = if let Some(symbol) = symbol {
            ensure!(
                !current.is_dir()
                    && symbol.split("::").all(
                        |s| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
                    ),
                "Use file#symbol or file#module::symbol: {raw}"
            );
            format!("{path}#{symbol}")
        } else {
            path.to_owned()
        };
        paths.insert(key(&display), display);
    }
    Ok(paths.into_values().collect())
}

fn key(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

fn covers(parent: &str, child: &str) -> bool {
    child.strip_prefix(parent).is_some_and(|tail| {
        tail.is_empty() || tail.starts_with('/') || tail.starts_with('#') || tail.starts_with("::")
    })
}

pub(super) fn overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|left| {
        let left = key(left);
        b.iter().any(|right| {
            let right = key(right);
            covers(&left, &right) || covers(&right, &left)
        })
    })
}
