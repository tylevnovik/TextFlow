//! Speech mode. Live sessions prefix each request with a little-endian u32 length. This never shares frames with semantic protocol 2.
//! stdin is bounded JSON. stdout starts with the pinned model fingerprint,
//! then little-endian PCM16 byte frames (zero length marks a complete stream).
use serde::{Deserialize, Serialize};
pub const RATE: u32 = 24_000;
pub const MAX_TEXT: usize = 64 * 1024;
pub const MAX_FRAME: usize = 4 * 1024 * 1024;
pub const MAX_REQUEST: usize = MAX_TEXT * 6 + 1024;
pub const MAX_PCM: usize = 256 * 1024 * 1024;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Voice {
    #[default]
    Lvdou,
    KokoroFemale,
    KokoroMale,
    KokoroMaple,
    KokoroSol,
}
impl Voice {
    pub fn legacy(&self) -> bool {
        *self == Self::Lvdou
    }
    pub fn english(self) -> bool {
        matches!(self, Self::KokoroMaple | Self::KokoroSol)
    }
    /// Ordered as in the pinned voices.bin and catalog labels.
    pub fn kokoro_index(self) -> Option<usize> {
        Some(match self {
            Self::Lvdou => return None,
            Self::KokoroFemale => 0,
            Self::KokoroMale => 1,
            Self::KokoroMaple => 2,
            Self::KokoroSol => 3,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Lvdou => "lvdou",
            Self::KokoroFemale => "kokoro_female",
            Self::KokoroMale => "kokoro_male",
            Self::KokoroMaple => "kokoro_maple",
            Self::KokoroSol => "kokoro_sol",
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub text: String,
    pub speed: f64,
    #[serde(default, skip_serializing_if = "Voice::legacy")]
    pub voice: Voice,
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

/// Keep execution and the workflow receipt on the same CPU dispatch policy.
pub fn kokoro_kernel() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx512f") {
            return if is_x86_feature_detected!("avx512vnni") {
                "avx512vnni"
            } else {
                "avx512f"
            };
        }
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            return "avx2-fma";
        }
    }
    "portable"
}
