//! Validate the identity a worker reports before accepting any predictions.
use crate::{Backend, PROTOCOL, Reply};

#[derive(Debug, PartialEq, Eq)]
pub enum HandshakeError {
    UnexpectedEvent,
    Protocol,
    Engine,
    Fingerprint,
    Profile,
}

#[derive(Debug)]
pub struct Handshake {
    pub engine: String,
    pub fingerprint: String,
    pub gpu_profile: Option<String>,
}

impl Reply {
    /// The application supplies its exact catalog fingerprint. A worker
    /// benchmark without the full catalog records the validated digest instead.
    /// Only a client explicitly deferring Vulkan weights can accept GpuReady.
    pub fn into_handshake(
        self,
        backend: Backend,
        model: &str,
        source_precision: &str,
        expected_fingerprint: Option<&str>,
        defer_gpu_weights: bool,
    ) -> Result<Handshake, HandshakeError> {
        let (protocol, engine, fingerprint, gpu_profile) = match self {
            Self::Ready {
                protocol,
                engine,
                fingerprint,
            } if !defer_gpu_weights => (protocol, engine, fingerprint, None),
            Self::GpuReady {
                protocol,
                engine,
                fingerprint,
                profile,
            } if defer_gpu_weights && backend.specialized_gpu() => {
                if profile.is_empty()
                    || profile.len() > 64
                    || !profile.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                {
                    return Err(HandshakeError::Profile);
                }
                (protocol, engine, fingerprint, Some(profile))
            }
            _ => return Err(HandshakeError::UnexpectedEvent),
        };
        if protocol != PROTOCOL {
            return Err(HandshakeError::Protocol);
        }
        if !backend.accepts_model(&engine, model, source_precision) {
            return Err(HandshakeError::Engine);
        }
        if fingerprint.len() != 64
            || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
            || expected_fingerprint.is_some_and(|expected| expected != fingerprint)
        {
            return Err(HandshakeError::Fingerprint);
        }
        Ok(Handshake {
            engine,
            fingerprint,
            gpu_profile,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DIRECTML_ENGINE, ORT_ENGINE, RTEN_ENGINE, RTEN_PARALLEL_ENGINE};

    fn ready(engine: &str, protocol: u32) -> Reply {
        Reply::Ready {
            protocol,
            engine: engine.into(),
            fingerprint: "a".repeat(64),
        }
    }

    #[test]
    fn fixed_backends_require_the_entire_pinned_engine_identifier() {
        for (backend, expected, stale) in [
            (Backend::Rten, RTEN_ENGINE, "rten/0.27.0"),
            (
                Backend::RtenParallel,
                RTEN_PARALLEL_ENGINE,
                "rten_parallel/0.28.0",
            ),
            (Backend::Ort, ORT_ENGINE, "ort/1.23.0"),
            (
                Backend::Directml,
                DIRECTML_ENGINE,
                "directml/1.15.4+ort/1.23.0",
            ),
        ] {
            let check = |reply: Reply| {
                reply.into_handshake(
                    backend,
                    "bge-small-zh-v1.5",
                    "fp32",
                    Some(&"a".repeat(64)),
                    false,
                )
            };
            assert_eq!(check(ready(expected, PROTOCOL)).unwrap().engine, expected);
            for bad in [stale.to_owned(), format!("{expected}+other")] {
                assert_eq!(
                    check(ready(&bad, PROTOCOL)).unwrap_err(),
                    HandshakeError::Engine
                );
            }
            assert_eq!(
                check(ready(expected, PROTOCOL + 1)).unwrap_err(),
                HandshakeError::Protocol
            );
            let mismatch = ready(expected, PROTOCOL).into_handshake(
                backend,
                "bge-small-zh-v1.5",
                "fp32",
                Some(&"b".repeat(64)),
                false,
            );
            assert_eq!(mismatch.unwrap_err(), HandshakeError::Fingerprint);
        }
    }

    #[test]
    fn vulkan_device_identity_precedes_deferred_loading_only() {
        let backend = Backend::SpecializedGpu;
        let engine = format!("{}+fp32+vk-tiled", backend.cache_namespace());
        let check = |reply: Reply, deferred| {
            reply.into_handshake(backend, "bge-m3", "int8", None, deferred)
        };
        let probe = |profile: &str| Reply::GpuReady {
            protocol: PROTOCOL,
            engine: engine.clone(),
            fingerprint: "a".repeat(64),
            profile: profile.to_owned(),
        };
        assert!(check(ready(&engine, PROTOCOL), false).is_ok());
        assert_eq!(
            check(ready(&engine, PROTOCOL), true).unwrap_err(),
            HandshakeError::UnexpectedEvent
        );
        assert_eq!(
            check(probe("a1-b2"), false).unwrap_err(),
            HandshakeError::UnexpectedEvent
        );
        assert_eq!(
            check(probe("a1-b2"), true).unwrap().gpu_profile.as_deref(),
            Some("a1-b2")
        );
        for invalid in ["", "not-a-profile", &"f".repeat(65)] {
            assert_eq!(
                check(probe(invalid), true).unwrap_err(),
                HandshakeError::Profile
            );
        }
    }
}
