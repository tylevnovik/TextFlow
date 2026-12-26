//! Private, versioned protocol. Both binaries ship together. No network or file paths on the wire.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 2;
pub const MAX_BATCH: usize = 64;
pub const FRAME_BYTES: usize = 16 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Batch {
    pub items: Vec<Input>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Input {
    pub text: String,
    #[serde(default)]
    pub pair: Option<String>,
    /// Prefix embeddings for a search query instead of a document.
    #[serde(default)]
    pub query: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Prediction {
    /// L2-normalized embedding or raw classifier logits. Empty for NER.
    pub values: Vec<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<Entity>,
    /// Non-padding tokens including special tokens.
    pub tokens: usize,
    /// The input exceeds the token or attention budget. In v2 such a row
    /// bypasses the network and both output arrays are empty. Callers must
    /// split document windows or report a too-long query before reading values.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    /// UTF-8 byte offsets [start, end) in Input.text, excluding prefixes.
    pub start: usize,
    pub end: usize,
    pub label: String,
    pub score: f32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Reply {
    Ready {
        protocol: u32,
        engine: String,
        fingerprint: String,
    },
    Predictions {
        rows: Vec<Prediction>,
    },
    Error {
        message: String,
    },
}
