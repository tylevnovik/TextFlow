//! End-to-end evaluation against pinned corpora. Keep the reference labels out
//! of Compute requests and retain only aggregates in published results.
pub mod benchmark;
mod metrics;
pub mod summarize;

const LEXICAL: [&str; 9] = [
    "tfidf",
    "yake",
    "rake",
    "textrank",
    "positionrank",
    "topicrank",
    "multipartiterank",
    "c_value",
    "nc_value",
];
const SIMILARITY: [&str; 3] = ["cosine", "jaccard", "dice"];
const SEMANTIC: [&str; 2] = ["keybert", "embedrank"];
const VARIANTS: [(&str, Option<f64>); 6] = [
    ("cold", None),
    ("warm", None),
    ("control", Some(1.0)),
    ("mmr", Some(0.7)),
    ("mmr50", Some(0.5)),
    ("mmr85", Some(0.85)),
];

const MAX_SAFE: u64 = (1 << 53) - 1;

// Historical table fingerprints and CSV records use shortest decimal numbers,
// with exponent notation below 10^-6 and above or equal to 10^21.
fn decimal(value: f64) -> String {
    if value == 0. {
        "0".into()
    } else if value.abs() >= 1e21 {
        format!("{value:e}").replace('e', "e+")
    } else if value.abs() < 1e-6 {
        format!("{value:e}")
    } else {
        value.to_string()
    }
}
