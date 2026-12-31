//! Vulkan keeps the original order of valid sequences. Its wave size is a
//! device limit, independent of CPU bucket costs and logical request batches.
use super::GpuEncoder;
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

impl GpuEncoder {
    pub(crate) fn predict(
        &mut self,
        inputs: &[Input],
        rows: &[Encoded],
        output: &mut [Prediction],
    ) -> Result<()> {
        let valid = valid_indices(rows);
        let waves = plan(rows, &valid, self.max_wave_tokens());
        if waves.is_empty() {
            return Ok(());
        }
        self.run_waves(inputs, rows, &waves, output)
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
}
