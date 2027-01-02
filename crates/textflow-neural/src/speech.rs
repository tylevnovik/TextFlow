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
#[serde(try_from = "String", into = "String")]
pub enum Voice {
    #[default]
    Lvdou,
    KokoroFemale,
    KokoroMale,
    KokoroMaple,
    KokoroSol,
    KokoroMichael,
    KokoroFenrir,
    KokoroV1(OriginalVoice),
}

/// Only registered names can construct an original-model voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginalVoice(usize);
const V1_NAMES: [&str; 36] = [
    "kokoro_v1_af_alloy",
    "kokoro_v1_af_aoede",
    "kokoro_v1_af_bella",
    "kokoro_v1_af_heart",
    "kokoro_v1_af_jessica",
    "kokoro_v1_af_kore",
    "kokoro_v1_af_nicole",
    "kokoro_v1_af_nova",
    "kokoro_v1_af_river",
    "kokoro_v1_af_sarah",
    "kokoro_v1_af_sky",
    "kokoro_v1_am_adam",
    "kokoro_v1_am_echo",
    "kokoro_v1_am_eric",
    "kokoro_v1_am_fenrir",
    "kokoro_v1_am_liam",
    "kokoro_v1_am_michael",
    "kokoro_v1_am_onyx",
    "kokoro_v1_am_puck",
    "kokoro_v1_am_santa",
    "kokoro_v1_bf_alice",
    "kokoro_v1_bf_emma",
    "kokoro_v1_bf_isabella",
    "kokoro_v1_bf_lily",
    "kokoro_v1_bm_daniel",
    "kokoro_v1_bm_fable",
    "kokoro_v1_bm_george",
    "kokoro_v1_bm_lewis",
    "kokoro_v1_zf_xiaobei",
    "kokoro_v1_zf_xiaoni",
    "kokoro_v1_zf_xiaoxiao",
    "kokoro_v1_zf_xiaoyi",
    "kokoro_v1_zm_yunjian",
    "kokoro_v1_zm_yunxi",
    "kokoro_v1_zm_yunxia",
    "kokoro_v1_zm_yunyang",
];

impl TryFrom<String> for Voice {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::parse(&s).ok_or("未知语音音色")
    }
}
impl From<Voice> for String {
    fn from(voice: Voice) -> Self {
        voice.name().to_owned()
    }
}
impl Voice {
    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Lvdou,
            Self::KokoroFemale,
            Self::KokoroMale,
            Self::KokoroMaple,
            Self::KokoroSol,
            Self::KokoroMichael,
            Self::KokoroFenrir,
        ]
        .into_iter()
        .find(|v| v.name() == name)
        .or_else(|| {
            V1_NAMES
                .iter()
                .position(|n| *n == name)
                .map(|index| Self::KokoroV1(OriginalVoice(index)))
        })
    }
    pub fn original(self) -> bool {
        matches!(self, Self::KokoroV1(_))
    }
    pub fn british(self) -> bool {
        self.name().starts_with("kokoro_v1_b")
    }
    pub fn legacy(&self) -> bool {
        *self == Self::Lvdou
    }
    pub fn english(self) -> bool {
        !self.legacy()
            && !matches!(self, Self::KokoroFemale | Self::KokoroMale)
            && !self.name().starts_with("kokoro_v1_z")
    }
    /// Catalog order within each model. Only v1.1 has two extra voice files.
    pub fn kokoro_index(self) -> Option<usize> {
        Some(match self {
            Self::Lvdou => return None,
            Self::KokoroFemale => 0,
            Self::KokoroMale => 1,
            Self::KokoroMaple => 2,
            Self::KokoroSol => 3,
            Self::KokoroMichael => 4,
            Self::KokoroFenrir => 5,
            Self::KokoroV1(OriginalVoice(i)) => i,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Lvdou => "lvdou",
            Self::KokoroFemale => "kokoro_female",
            Self::KokoroMale => "kokoro_male",
            Self::KokoroMaple => "kokoro_maple",
            Self::KokoroSol => "kokoro_sol",
            Self::KokoroMichael => "kokoro_michael",
            Self::KokoroFenrir => "kokoro_fenrir",
            Self::KokoroV1(OriginalVoice(i)) => V1_NAMES[i],
        }
    }
}
/// Execution backend for Kokoro TTS. Lvdou TTS runs exclusively on CPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechBackend {
    #[default]
    Cpu,
    SpecializedGpu,
}

impl SpeechBackend {
    pub fn is_default(&self) -> bool {
        *self == Self::Cpu
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::SpecializedGpu => "specialized_gpu",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "cpu" => Some(Self::Cpu),
            "specialized_gpu" | "vulkan" => Some(Self::SpecializedGpu),
            _ => None,
        }
    }
}

/// Optional execution receipt emitted after the terminating zero-length frame
/// when the worker is started with `--speech-meta`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpeechMeta {
    pub kernel: String,
    pub precision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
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
    #[serde(default, skip_serializing_if = "SpeechBackend::is_default")]
    pub backend: SpeechBackend,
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
            return "avx2-i8";
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            return "neon-dotprod";
        }
        return "neon-f32";
    }
    "portable"
}

/// Whether `kernel` runs the residual vocoder convolutions with W8A8 integer math.
pub fn kokoro_vocoder_w8a8(kernel: &str) -> bool {
    matches!(kernel, "avx512vnni" | "avx2-i8" | "neon-dotprod")
}
