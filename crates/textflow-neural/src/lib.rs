//! Private, versioned protocol. Both binaries ship together. No network or file paths on the wire.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

pub mod frame;
mod handshake;
pub mod limits;
mod request;
pub mod speech;
mod vectors;

pub use handshake::{Handshake, HandshakeError};
pub use request::{ReplyFormat, Request};

pub const PROTOCOL: u32 = 2;
pub const MAX_BATCH: usize = 64;
pub const FRAME_BYTES: usize = 16 << 20;
/// Only engines that explicitly support grouped requests can receive these
/// frames. A batch *inside* the group retains the protocol 2 numerical contract.
pub const MAX_GROUP_BATCHES: usize = 8;
pub const MAX_GROUP_ROWS: usize = 128;

// Change this when any numerical policy in the packed encoder changes. It is
// independent of the wire protocol and the version of the desktop app.
const SPECIALIZED_REVISION: &str = "3";
const SPECIALIZED_GPU_REVISION: &str = "2";
// Fixed engines must match the versions shipped with the verified runtime.
// Keep the original cache namespaces stable while rejecting unrelated workers.
pub const RTEN_ENGINE: &str = "rten/0.28.0";
pub const RTEN_PARALLEL_ENGINE: &str = "rten_parallel/0.28.0+pack";
// The former combined package also reported 1.24.4 but shipped different DLLs.
pub const ORT_ENGINE: &str = "ort/1.24.4+cpu";

/// Local feature class for the vector cache. The host needs to compute this
/// before launching a worker, including on machines with no installed models.
fn cpu_class() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx512f")
            && is_x86_feature_detected!("avx512bw")
            && is_x86_feature_detected!("avx512vl")
            && is_x86_feature_detected!("avx512vnni")
            && is_x86_feature_detected!("avx512bf16")
        {
            return "x64-vnni-bf16";
        }
        if is_x86_feature_detected!("avx512f") && is_x86_feature_detected!("avx512vnni") {
            return "x64-vnni";
        }
        if is_x86_feature_detected!("avx512f") {
            return "x64-avx512";
        }
        if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
            return "x64-avx2-fma";
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("i8mm") {
            return "arm64-i8mm";
        }
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            return "arm64-dotprod";
        }
    }
    std::env::consts::ARCH
}

/// Shared by Studio, Compute, the worker and the independent benchmark.
/// Choosing an engine is persistent. Runtime CPU features are not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum Backend {
    #[default]
    Rten,
    RtenParallel,
    Specialized,
    SpecializedQ8,
    SpecializedGpu,
    Ort,
}

impl TryFrom<String> for Backend {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::requested(&value)
    }
}

impl Backend {
    pub const RETIRED_MESSAGE: &str = "DirectML 已退役。请手动修改节点的推理引擎或 backend 参数，选用 Vulkan GPU（specialized_gpu）、RTen CPU（rten）或单独安装 ort-cpu-x64 后选 ort。请另存新流程并重新绑定模型版本。";

    pub fn is_retired(value: &str) -> bool {
        value.eq_ignore_ascii_case("directml") || value.eq_ignore_ascii_case("dml")
    }

    pub fn requested(value: &str) -> Result<Self, &'static str> {
        if Self::is_retired(value) {
            return Err(Self::RETIRED_MESSAGE);
        }
        Self::parse(value).ok_or("请指定有效的推理引擎，检查 backend 参数")
    }

    pub const ALL: [Self; 6] = [
        Self::Rten,
        Self::RtenParallel,
        Self::Specialized,
        Self::SpecializedQ8,
        Self::SpecializedGpu,
        Self::Ort,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.name() == value)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rten => "rten",
            Self::RtenParallel => "rten_parallel",
            Self::Specialized => "specialized",
            Self::SpecializedQ8 => "specialized_q8",
            Self::SpecializedGpu => "specialized_gpu",
            Self::Ort => "ort",
        }
    }

    pub fn accepts(self, engine: &str) -> bool {
        match self {
            Self::Rten => engine == RTEN_ENGINE,
            Self::RtenParallel => engine == RTEN_PARALLEL_ENGINE,
            Self::Ort => engine == ORT_ENGINE,
            Self::SpecializedGpu => self.gpu_precision(engine).is_some(),
            Self::Specialized | Self::SpecializedQ8 => engine
                .strip_prefix(&self.cache_namespace())
                .and_then(|rest| rest.strip_prefix('+'))
                .is_some_and(|kernel| !kernel.trim().is_empty()),
        }
    }

    /// Require the worker to confirm the numerical policy used for the cache
    /// and audit trail. A matching backend name alone cannot establish it.
    pub fn accepts_model(self, engine: &str, model: &str, source: &str) -> bool {
        if !self.specialized() {
            return self.accepts(engine);
        }
        let Some(suffix) = engine.strip_prefix(&self.cache_namespace()) else {
            return false;
        };
        match self.precision(model, source).0 {
            "int8" => matches!(
                suffix,
                "+int8-token+avx512vnni"
                    | "+int8-token+avxvnni"
                    | "+int8-token+avx2i8"
                    | "+int8-token+neondot"
                    | "+int8-token+neoni8"
                    | "+int8-token+rten-i8"
                    | "+int8-token+rten-i8-split"
            ),
            "fp32" => matches!(
                suffix,
                "+fp32+avx512f" | "+fp32+avx2fma" | "+fp32+neonf32" | "+fp32+rten-f32"
            ),
            _ => false,
        }
    }

    pub fn cache_namespace(self) -> String {
        if self.specialized() {
            format!("{}/{SPECIALIZED_REVISION}+{}", self.name(), cpu_class())
        } else if self.specialized_gpu() {
            format!("{}/{SPECIALIZED_GPU_REVISION}", self.name())
        } else if self == Self::RtenParallel {
            format!("{RTEN_PARALLEL_ENGINE}+{}", cpu_class())
        } else if self == Self::Ort {
            ORT_ENGINE.to_owned()
        } else {
            self.name().to_owned()
        }
    }

    pub fn specialized(self) -> bool {
        matches!(self, Self::Specialized | Self::SpecializedQ8)
    }

    pub fn specialized_gpu(self) -> bool {
        self == Self::SpecializedGpu
    }

    /// Only a live device can resolve the Vulkan precision. Do not infer it
    /// from the weight file or the presence of an environment override.
    pub fn gpu_precision(self, engine: &str) -> Option<&'static str> {
        if !self.specialized_gpu() {
            return None;
        }
        match engine.strip_prefix(&self.cache_namespace())? {
            "+fp16+vk-coop" => Some("fp16"),
            "+fp32+vk-tiled" => Some("fp32"),
            _ => None,
        }
    }

    pub fn requantizes(self, model: &str) -> bool {
        self == Self::SpecializedQ8 && matches!(model, "bge-small-zh-v1.5" | "minilm-xnli")
    }

    /// Precision of the encoder projections and how their inputs are scaled.
    /// Neither the stored model nor its fingerprint changes at runtime.
    pub fn precision<'a>(self, model: &str, source: &'a str) -> (&'a str, &'static str) {
        if self.specialized_gpu() {
            ("auto", "none")
        } else if self.specialized() && (source == "int8" || self.requantizes(model)) {
            ("int8", "per_token")
        } else if source == "int8" {
            (source, "onnx_dynamic")
        } else {
            (source, "none")
        }
    }

    pub fn grouped(self) -> bool {
        self == Self::RtenParallel || self.specialized() || self.specialized_gpu()
    }

    pub fn needs_acceleration(self) -> bool {
        matches!(self, Self::Ort)
    }
}

/// Wire extension for engines that support grouped inference. The normal `Batch` and
/// `Reply::Predictions` shapes do not change. Results are flattened in order.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchGroup {
    pub batches: Vec<Batch>,
}

/// Opt in to a compact embedding reply for one or more independent batches.
/// Other tasks and existing protocol 2 clients continue using plain JSON.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorRequest {
    pub vectors: BatchGroup,
}

impl BatchGroup {
    pub fn valid(&self) -> bool {
        (1..=MAX_GROUP_BATCHES).contains(&self.batches.len())
            && self
                .batches
                .iter()
                .all(|b| (1..=MAX_BATCH).contains(&b.items.len()))
            && self.batches.iter().map(|b| b.items.len()).sum::<usize>() <= MAX_GROUP_ROWS
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

/// One entry per original input. Truncated rows occupy no vector bytes.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorMetadata {
    pub tokens: usize,
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Ready {
        protocol: u32,
        engine: String,
        fingerprint: String,
    },
    /// Sent only when a client explicitly requests a deferred Vulkan load.
    /// The device is initialized but no model files have been opened yet.
    GpuReady {
        protocol: u32,
        engine: String,
        fingerprint: String,
        profile: String,
    },
    Predictions {
        rows: Vec<Prediction>,
    },
    Vectors {
        dimensions: usize,
        rows: Vec<VectorMetadata>,
        /// Standard padded base64 of concatenated little-endian f32 vectors.
        values: String,
    },
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_frames_are_bounded_without_merging_quantization_batches() {
        let valid = |counts: &[usize]| {
            BatchGroup {
                batches: counts
                    .iter()
                    .map(|&n| Batch {
                        items: vec![Input::default(); n],
                    })
                    .collect(),
            }
            .valid()
        };
        assert!(valid(&[16; 8]) && valid(&[64, 64]));
        for counts in [&[][..], &[16, 0], &[65], &[64, 64, 1], &[1; 9]] {
            assert!(!valid(counts));
        }
    }

    #[test]
    fn stale_or_mislabelled_model_workers_cannot_populate_the_cache() {
        let backend = Backend::SpecializedQ8;
        let namespace = backend.cache_namespace();
        let accept = |s: &str| backend.accepts_model(s, "minilm-xnli", "fp32");
        assert!(accept(&format!("{namespace}+int8-token+rten-i8")));
        assert!(!accept(&format!(
            "specialized_q8/2+{}+int8-token+rten-i8",
            cpu_class()
        )));
        assert!(!accept(&format!("{namespace}+fp32+rten-f32")));
        assert!(!accept(&format!("{namespace}+fp32+avx512f")));
        assert!(!accept(&format!("{namespace}+int8-token+rten-f32")));
        assert!(!accept(&format!("{namespace}+int8-token+rten-i8+extra")));
        assert!(Backend::Specialized.accepts_model(
            &format!("{}+fp32+avx512f", Backend::Specialized.cache_namespace()),
            "bge-small-zh-v1.5",
            "fp32"
        ));
        for k in ["avx2fma", "neonf32"] {
            assert!(Backend::Specialized.accepts_model(
                &format!("{}+fp32+{k}", Backend::Specialized.cache_namespace()),
                "bge-small-zh-v1.5",
                "fp32"
            ));
        }
        for k in ["avxvnni", "avx2i8", "neondot", "neoni8"] {
            assert!(accept(&format!("{namespace}+int8-token+{k}")));
        }
        assert!(!Backend::RtenParallel.accepts("rten_parallel/0.28.0"));
    }

    #[test]
    fn cpu_engines_have_distinct_wire_names_and_no_runtime_pack() {
        for b in Backend::ALL {
            assert_eq!(Backend::parse(b.name()), Some(b));
            assert!(!(b.grouped() && b.needs_acceleration()));
        }
        assert!(Backend::SpecializedQ8.requantizes("bge-small-zh-v1.5"));
        assert!(Backend::SpecializedQ8.requantizes("minilm-xnli"));
        assert!(!Backend::SpecializedQ8.requantizes("bge-small-zh-v1.5-int8"));
        assert!(!Backend::Specialized.accepts("specialized_q8/1"));
        assert!(!Backend::Specialized.accepts("specialized/0+obsolete"));
        for b in [Backend::Specialized, Backend::SpecializedQ8] {
            assert!(b.accepts(&format!("{}+int8-token+rten-i8", b.cache_namespace())));
        }
        assert!(!Backend::Rten.accepts("rten_parallel/1"));
        assert!(Backend::SpecializedGpu.grouped());
        assert!(!Backend::SpecializedGpu.needs_acceleration());
        assert!(!Backend::SpecializedGpu.specialized());
        let gns = Backend::SpecializedGpu.cache_namespace();
        assert!(Backend::SpecializedGpu.accepts_model(
            &format!("{gns}+fp16+vk-coop"),
            "bge-small-zh-v1.5",
            "fp32"
        ));
        assert!(Backend::SpecializedGpu.accepts_model(
            &format!("{gns}+fp32+vk-tiled"),
            "bge-m3",
            "int8"
        ));
        assert!(!Backend::SpecializedGpu.accepts_model(
            "specialized_gpu/99+fp16+vk-coop",
            "bge-small-zh-v1.5",
            "fp32"
        ));
        assert!(!Backend::SpecializedGpu.accepts_model(
            &format!("{gns}+fp16+unknown"),
            "bge-small-zh-v1.5",
            "fp32"
        ));
        assert!(!Backend::Ort.accepts(&format!("{gns}+fp16+vk-coop")));
        assert_eq!(
            Backend::requested("directml"),
            Err(Backend::RETIRED_MESSAGE)
        );
        assert_eq!(Backend::Ort.cache_namespace(), ORT_ENGINE);
        assert_ne!(Backend::Ort.cache_namespace(), "ort");
        assert!(!Backend::Specialized.accepts(&format!("{gns}+fp16+vk-coop")));
        assert_eq!(
            Backend::SpecializedGpu.precision("bge-small-zh-v1.5", "fp32"),
            ("auto", "none")
        );
        let gpu = Backend::SpecializedGpu;
        for (kernel, precision) in [("fp16+vk-coop", "fp16"), ("fp32+vk-tiled", "fp32")] {
            assert_eq!(
                gpu.gpu_precision(&format!("{gns}+{kernel}")),
                Some(precision)
            );
        }
        assert!(!gpu.accepts(&format!("{gns}+fp16+vk-tiled")));
        assert!(!gpu.accepts(&format!("{gns}+fp32+vk-coop")));
        assert!(Backend::parse("auto").is_none());
    }
}
