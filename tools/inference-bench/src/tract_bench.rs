//! Tract supports dynamic batch and sequence dimensions via symbolic input facts.
use super::{Input, append_cls};
use anyhow::{Result, ensure};
use std::path::Path;
use tract_onnx::prelude::*;

pub struct Tract(Arc<TypedRunnableModel>);

impl Tract {
    pub fn load(model: &Path, threads: usize) -> Result<Self> {
        let executor = if threads == 1 {
            multithread::Executor::SingleThread
        } else {
            multithread::Executor::RayonGlobal
        };
        multithread::set_default_executor(executor);
        let mut net = onnx().model_for_path(model)?;
        let n = net.symbols.sym("N");
        let t = net.symbols.sym("T");
        for ix in 0..3 {
            net.set_input_fact(
                ix,
                InferenceFact::dt_shape(i64::datum_type(), tvec!(n.to_dim(), t.to_dim())),
            )?;
        }
        let plan = net.into_optimized()?.into_runnable()?;
        Ok(Self(plan))
    }
    pub fn run(&self, input: &Input, result: &mut Vec<f32>) -> Result<()> {
        let [n, t] = input.shape;
        let tensor = |v: &[u32]| -> Result<TValue> {
            let data = v.iter().copied().map(i64::from).collect::<Vec<_>>();
            Ok(Tensor::from_shape(&[n, t], &data)?.into_tvalue())
        };
        let out = self.0.run(tvec![
            tensor(&input.ids)?,
            tensor(&input.mask)?,
            tensor(&input.segments)?
        ])?;
        let values = out[0].to_plain_array_view::<f32>()?;
        ensure!(values.shape() == [n, t, super::D]);
        append_cls(
            values
                .as_slice()
                .ok_or_else(|| anyhow::anyhow!("non-contiguous output"))?,
            n,
            t,
            result,
        )
    }
}
