//! Reconstruct keyword occurrences from the retained tokens. Source text
//! may veto a join or locate an excerpt, but can never create a hit.
use super::{Basis, Target};
use anyhow::Result;
use serde_json::Value;
use textflow_compute::{
    result_base,
    semantic::semantic::{compact_script, token_boundaries},
};

// C/NC, RAKE and EmbedRank use up to four tokens. The word graph, YAKE
// and KeyBERT use at most three. A dictionary phrase is still one token.
const MAX_WIDTH: usize = 4;

pub(super) fn operation(key: &str) -> Option<&'static str> {
    match result_base(key) {
        "keyword_result" => Some("keyword_extraction"),
        "semantic_keywords" => Some("semantic_keywords"),
        _ => None,
    }
}

/// Only a primary output can inherit the unqualified operation. A missing
/// secondary audit must never change which stream that branch searches.
pub(super) fn details<'a>(plan: &'a Value, key: &str) -> Option<&'a Value> {
    let op = operation(key)?;
    let operations = &plan["operations"];
    let data = plan["analysis_outputs"][key]["node_id"]
        .as_str()
        .and_then(|id| operations.get(format!("@{id}")))
        .or_else(|| (key == result_base(key)).then_some(&operations[op]))?;
    let details = &data["details"];
    if let Some(id) = details["shared_with"].as_str() {
        return operations.get(id).map(|owner| &owner["details"]);
    }
    Some(details)
}

/// A sorted token stream cannot be realigned to the original.
pub(super) fn tokens_only(plan: &Value, key: &str) -> bool {
    let Some(owner) = details(plan, key) else {
        return false;
    };
    if result_base(key) == "keyword_result" {
        if owner["field_boundaries"] == "separate" {
            owner["boundaries"]["method"] == "single_tokens"
        } else {
            owner["boundaries"]["source_checked_documents"] == 0
        }
    } else {
        owner["analysis"]["keywords"]["content_embedding"]["boundaries"]["method"]
            == "token_sequence"
    }
}

pub(super) struct Keyword {
    needle: String,
    // TF-IDF and YAKE publish a protected solar_energy as "solar energy".
    // An explicitly underscored query still requires that intact spelling.
    spaced_alias: bool,
}

fn append(out: &mut String, token: &str, spaced_alias: bool) {
    if token.is_ascii()
        && !token.is_empty()
        && !token
            .bytes()
            .any(|b| b.is_ascii_whitespace() || (spaced_alias && b == b'_'))
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.reserve(token.len());
        for b in token.bytes() {
            out.push(b.to_ascii_lowercase() as char);
        }
        return;
    }
    for part in token
        .split(|c: char| c.is_whitespace() || (spaced_alias && c == '_'))
        .filter(|s| !s.is_empty())
    {
        if let Some(last) = out.chars().next_back()
            && !(compact_script(last) && part.starts_with(compact_script))
        {
            out.push(' ');
        }
        out.extend(part.chars().flat_map(char::to_lowercase));
    }
}

impl Keyword {
    pub(super) fn for_target(basis: &Basis, target: &Target) -> Option<Self> {
        let kind = result_base(&basis.key);
        if !matches!(kind, "keyword_result" | "semantic_keywords")
            || target.second.is_some()
            || basis.focus.is_some()
            || basis.count_unit.is_some()
        {
            return None;
        }
        let mut needle = String::new();
        append(&mut needle, &target.term, false);
        let spaced_alias = kind == "keyword_result"
            && target.term.contains(char::is_whitespace)
            && !target.term.contains('_');
        Some(Self {
            needle,
            spaced_alias,
        })
    }

    pub(super) fn hits(
        &self,
        tokens: &[String],
        source: Option<&str>,
    ) -> Result<(Vec<usize>, Vec<u8>)> {
        let mut positions = Vec::new();
        let mut widths = Vec::new();
        let mut candidate = String::new();
        let mut gaps = Vec::new();
        for start in 0..tokens.len() {
            candidate.clear();
            for (offset, token) in tokens[start..].iter().take(MAX_WIDTH).enumerate() {
                let before = candidate.len();
                append(&mut candidate, token, self.spaced_alias);
                if candidate.len() == before || !self.needle.starts_with(&candidate) {
                    break;
                }
                if candidate != self.needle {
                    continue;
                }
                // Realign only documents with a possible multi-token hit.
                // Do it once per document, not once per occurrence.
                if offset > 0
                    && let Some(text) = source.filter(|s| !s.is_empty())
                {
                    if gaps.is_empty() {
                        gaps = token_boundaries(text, tokens, &|| Ok(()))?.gap_before;
                    }
                    if gaps[start + 1..=start + offset].iter().any(|&g| g) {
                        break;
                    }
                }
                positions.push(start);
                widths.push((offset + 1) as u8);
                break;
            }
        }
        Ok((positions, widths))
    }

    pub(super) fn query(&self) -> &str {
        &self.needle
    }
}
