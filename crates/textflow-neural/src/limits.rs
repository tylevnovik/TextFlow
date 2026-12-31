//! Limits for three distinct decisions. Host batching influences dynamic
//! quantization. Grouping affects transport. Execution waves bound CPU work
//! after tokenization. Vulkan uses a separate device-specific wave budget.
pub use crate::MAX_GROUP_ROWS;
use crate::{Backend, MAX_BATCH, MAX_GROUP_BATCHES};

const LOGICAL_CELLS: usize = 2_097_152;
pub const SINGLE_SEQUENCE_TOKENS: usize = 2048;
pub const PADDED_TOKENS: usize = 8192;
pub const ATTENTION_CELLS: usize = SINGLE_SEQUENCE_TOKENS * SINGLE_SEQUENCE_TOKENS;

/// Approximate longest row, including room for prefixes and special tokens.
/// Long inputs still occupy at least one row so the tokenizer can flag a retry.
pub fn estimated_width(chars: u64, model_limit: usize) -> usize {
    chars
        .saturating_add(16)
        .min(model_limit.clamp(1, SINGLE_SEQUENCE_TOKENS) as u64) as usize
}

/// Maximum logical rows at this estimated width, before tokenization.
pub fn logical_rows(requested: usize, width: usize) -> usize {
    let cells = width.saturating_mul(width).max(1);
    requested
        .clamp(1, MAX_BATCH)
        .min((LOGICAL_CELLS / cells).max(1))
}

impl Backend {
    /// Upper bound for independent logical batches in a transport group.
    /// Also usable by the memory estimator without constructing a worker.
    pub fn group_capacity(self, threads: usize) -> usize {
        if self.grouped() {
            threads.clamp(1, MAX_GROUP_BATCHES)
        } else {
            1
        }
    }

    /// Keep the RTen host framing policy stable across worker versions.
    /// For example, six threads and 32-row batches still send three at once.
    /// A group bounds transport, not a thread reservation for each batch.
    /// Check actual rows separately since a partial final batch may fit.
    pub fn group_limit(self, lanes: usize, first_batch: usize) -> usize {
        let lanes = self.group_capacity(lanes);
        let fit = MAX_GROUP_ROWS / first_batch.max(1);
        if self == Self::RtenParallel && fit < lanes && fit > lanes / 2 {
            lanes / 2
        } else {
            lanes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_width_is_independent_of_actual_wave_budgets() {
        for (chars, model, requested, rows) in [
            (16, 512, 64, 64),
            (496, 512, 64, 8),
            (496, 512, 4, 4),
            (1008, 8192, 64, 2),
            (1009, 8192, 64, 1),
            (u64::MAX, 8192, 64, 1),
        ] {
            assert_eq!(logical_rows(requested, estimated_width(chars, model)), rows);
        }
        assert_eq!(ATTENTION_CELLS / (512 * 512), 16);
        assert_eq!(PADDED_TOKENS / 512, 16);
    }

    #[test]
    fn transport_lanes_respect_backend_threads_and_partial_tail_batches() {
        for backend in Backend::ALL {
            assert_eq!(backend.group_capacity(0), 1);
            if !backend.grouped() {
                assert_eq!(backend.group_capacity(256), 1);
                assert_eq!(backend.group_limit(6, 32), 1);
                continue;
            }
            assert_eq!(backend.group_capacity(256), 8);
            assert_eq!(backend.group_limit(6, 16), 6);
            assert_eq!(
                backend.group_limit(6, 32),
                if backend == Backend::RtenParallel {
                    3
                } else {
                    6
                }
            );
        }
    }
}
