//! Label rules are applied only to presentation. They never change a fit.
use super::{Model, TopicDiagnostics, round};
use crate::match_topics;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, sync::Arc};

enum Target {
    Index(usize),
    Words(BTreeSet<String>),
}

fn key(term: &str) -> String {
    term.replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn parse(text: &str) -> Result<Vec<(Arc<str>, Target)>> {
    let mut labels = BTreeSet::new();
    let mut indexes = BTreeSet::new();
    let mut anchors = BTreeSet::new();
    let mut rules = vec![];
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        if line.trim().is_empty() {
            continue;
        }
        ensure!(rules.len() < 32, "主题命名最多 32 行");
        let (left, right) = line
            .split_once(['=', '＝'])
            .with_context(|| format!("主题命名第 {n} 行请写 #0=名称 或 名称=词一|词二"))?;
        let (left, right) = (left.trim(), right.trim());
        ensure!(
            !right.contains(['=', '＝']),
            "主题命名第 {n} 行只能有一个等号"
        );
        let (label, target) = if let Some(id) = left.strip_prefix('#') {
            let index = id
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&i| i < 32)
                .with_context(|| format!("主题命名第 {n} 行请用表中的编号 0 至 31"))?;
            ensure!(
                indexes.insert(index),
                "主题命名第 {n} 行重复指定了编号 {index}"
            );
            (right, Target::Index(index))
        } else {
            let mut terms = BTreeSet::new();
            for word in right.split(['|', '｜']) {
                let word = key(word);
                ensure!(
                    (1..=128).contains(&word.chars().count()),
                    "主题命名第 {n} 行每个代表词需要 1 至 128 个字符"
                );
                terms.insert(word);
                ensure!(terms.len() <= 32, "主题命名第 {n} 行最多 32 个代表词");
            }
            ensure!(
                anchors.insert(terms.clone()),
                "主题命名第 {n} 行重复使用同一组代表词"
            );
            (left, Target::Words(terms))
        };
        ensure!(
            (1..=80).contains(&label.chars().count())
                && !label.contains(['|', '｜'])
                && !label.chars().any(char::is_control),
            "主题命名第 {n} 行请用 1 至 80 个字符命名，不含竖线或控制字符"
        );
        ensure!(
            labels.insert(label.to_lowercase()),
            "主题命名第 {n} 行的名称重复"
        );
        rules.push((Arc::from(label), target));
    }
    Ok(rules)
}

pub(crate) fn validate_labels(text: &str) -> Result<()> {
    if !text.trim().is_empty() {
        parse(text)?;
    }
    Ok(())
}

pub(super) struct Labels {
    pub names: Vec<Arc<str>>,
    pub unmatched: Vec<Arc<str>>,
}

pub(super) fn apply(model: &Model, text: &str, rows: &mut [TopicDiagnostics]) -> Result<Labels> {
    let mut names = model.labels.clone();
    let mut unmatched = vec![];
    let mut anchors = vec![];
    for (label, target) in parse(text)? {
        match target {
            Target::Index(id) if id < rows.len() => {
                rows[id].label_source = "renamed";
                names[id] = label;
            }
            Target::Index(_) => unmatched.push(label),
            Target::Words(words) => anchors.push((label, words)),
        }
    }
    if !anchors.is_empty() {
        let lists = model
            .terms
            .iter()
            .zip(&*rows)
            .map(|(ranked, row)| {
                ranked
                    .iter()
                    .take(row.topic_term_count)
                    .map(|(name, _)| key(name))
                    .collect::<BTreeSet<_>>()
            })
            .collect::<Vec<_>>();
        let scores = anchors
            .iter()
            .map(|(_, words)| {
                lists
                    .iter()
                    .zip(&*rows)
                    .map(|(list, row)| {
                        if row.label_source == "renamed" {
                            return 0.;
                        }
                        let common = words.intersection(list).count();
                        common as f64 / (words.len() + list.len() - common) as f64
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        for (r, ((label, _), index)) in anchors.into_iter().zip(match_topics(&scores)).enumerate() {
            if let Some(id) = index {
                names[id] = label;
                rows[id].label_source = "anchor";
                rows[id].label_locked = true;
                rows[id].label_similarity = Some(round(scores[r][id]));
            } else {
                unmatched.push(label);
            }
        }
    }
    Ok(Labels { names, unmatched })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_are_explicit_and_reject_ambiguous_targets() {
        assert!(parse("#0=通勤\n河流＝lake｜water").is_ok());
        for bad in [
            "#32=错",
            "A=B|",
            "=a",
            "x=a\nX=b",
            "#1=a\n#1=b",
            "x=a|b\ny=B|a",
            "a=b=c",
            "abc",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
