//! Single-request speech mode. This never shares frames with semantic protocol 2.
//! stdin is bounded JSON. stdout starts with the pinned model fingerprint,
//! then little-endian PCM16 byte frames (zero length marks a complete stream).
use serde::{Deserialize, Serialize};
pub const RATE: u32 = 24_000;
pub const MAX_TEXT: usize = 64 * 1024;
pub const MAX_FRAME: usize = 4 * 1024 * 1024;
pub const MAX_REQUEST: usize = MAX_TEXT * 6 + 1024;
pub const MAX_PCM: usize = 256 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub text: String,
    pub speed: f64,
    /// Only interactive guidance uses expressive timing. Omit this field
    /// for the original wire format used by the CLI and saved workflows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub narration: bool,
}
impl Request {
    pub fn valid(&self) -> bool {
        (0.5..=2.0).contains(&self.speed)
            && !self.text.trim().is_empty()
            && self.text.len() <= MAX_TEXT
            && !self.text.contains('\0')
    }
}
