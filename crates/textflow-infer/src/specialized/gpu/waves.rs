//! Vulkan keeps the original order of valid sequences. Its wave size is a
//! device limit, independent of CPU bucket costs and logical request batches.
//! Within each wave, spans are sorted by descending token length so tail
//! attention workgroups finish together without changing external output order.
use super::{
    GpuEncoder,
    queue::{self, Queue},
};
use crate::{encode::Encoded, specialized::valid_indices};
use anyhow::Result;
use textflow_neural::{Input, Prediction};

fn plan<'a>(rows: &[Encoded], mut valid: &'a [usize], budget: usize) -> Vec<&'a [usize]> {
    let mut waves = Vec::new();
    while !valid.is_empty() {
        let mut tokens = 0;
        let mut count = 0;
        for &i in valid {
            // Keep an individual sequence intact. Exact allocation limits are
            // checked against the padded shape before the first submission.
            if count > 0 && tokens + rows[i].len() > budget {
                break;
            }
            tokens += rows[i].len();
            count += 1;
        }
        let (wave, rest) = valid.split_at(count);
        waves.push(wave);
        valid = rest;
    }
    waves
}

fn sort_wave_desc(rows: &[Encoded], wave: &[usize]) -> Vec<usize> {
    let mut sorted = wave.to_vec();
    sorted.sort_by(|&a, &b| rows[b].len().cmp(&rows[a].len()).then_with(|| a.cmp(&b)));
    sorted
}

impl GpuEncoder {
    pub(crate) fn predict(
        &mut self,
        inputs: &[Input],
        rows: &[Encoded],
        output: &mut [Prediction],
    ) -> Result<()> {
        // Check before growing scratch or writing any host-mapped metadata.
        self.ctx.ensure_usable()?;
        let valid = valid_indices(rows);
        let waves = plan(rows, &valid, self.max_wave_tokens());
        if waves.is_empty() {
            return Ok(());
        }
        self.run_waves(inputs, rows, &waves, output)
    }

    /// Execute one or more waves with dual-slot 2-in-flight host/GPU pipelining.
    fn run_waves(
        &mut self,
        inputs: &[Input],
        rows: &[Encoded],
        waves: &[&[usize]],
        output: &mut [Prediction],
    ) -> Result<()> {
        let use_tiled_attn = self.pipes.attn_all_tiled.is_some();
        let attn_br = if self.ctx.coop_mat() && use_tiled_attn {
            32
        } else {
            8
        };

        // Pre-size shared scratch for the largest wave so no wave reallocates
        // buffers while the previous wave is still executing on the GPU.
        let mut max_m_pad = 0usize;
        let mut max_b_pad = 0usize;
        let mut max_meta_bytes = 0u64;
        for &indices in waves {
            let n_spans = indices.len();
            let total_tok: usize = indices.iter().map(|&i| rows[i].len()).sum();
            let num_tiles: usize = if use_tiled_attn {
                indices
                    .iter()
                    .map(|&i| rows[i].len().div_ceil(attn_br))
                    .sum()
            } else {
                0
            };
            let m_pad = total_tok.next_multiple_of(64);
            let b_pad = n_spans.next_multiple_of(64);
            max_m_pad = max_m_pad.max(m_pad);
            max_b_pad = max_b_pad.max(b_pad.max(n_spans));
            max_meta_bytes =
                max_meta_bytes.max(((64 + total_tok * 4 + n_spans * 2 + num_tiles * 2) * 4) as u64);
        }
        self.ensure_scratch(max_m_pad, max_b_pad, max_meta_bytes)?;

        let sorted_waves: Vec<Vec<usize>> =
            waves.iter().map(|&w| sort_wave_desc(rows, w)).collect();
        let wave_slices: Vec<&[usize]> = sorted_waves.iter().map(Vec::as_slice).collect();

        // Keep the queue handle alive independently of the encoder borrow.
        let queue = self.ctx.clone();
        queue::execute(
            &queue,
            self,
            &wave_slices,
            |gpu, slot, indices| gpu.record_wave(slot, rows, indices),
            |gpu, slot, indices, meta| gpu.decode_wave(slot, inputs, rows, indices, meta, output),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_preserve_source_indices_and_skip_truncated_rows() {
        let row = Encoded::test_row;
        let rows = [
            row(7, false),
            row(80, true),
            row(3, false),
            row(8, false),
            row(12, false),
            row(6, false),
            row(1, true),
        ];
        let valid = valid_indices(&rows);
        let waves = plan(&rows, &valid, 10);
        assert_eq!(waves, [&[0, 2][..], &[3], &[4], &[5]]);
        assert!(plan(&rows, &valid_indices(&rows[1..2]), 10).is_empty());
    }

    #[test]
    fn wave_spans_sort_descending_by_length_and_break_ties_stably() {
        let row = Encoded::test_row;
        let rows = [
            row(4, false),
            row(16, false),
            row(4, false),
            row(32, false),
            row(8, false),
        ];
        let sorted = sort_wave_desc(&rows, &[0, 1, 2, 3, 4]);
        assert_eq!(sorted, vec![3, 1, 4, 0, 2]);
    }
}
