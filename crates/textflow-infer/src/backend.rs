//! Native CPU inference by default. The optional Win64 backend consumes the
//! same token IDs and returns the same unpooled tensor as RTen.
use std::sync::Arc;

use anyhow::{Result, ensure};
use textflow_models::{Model, ModelStore};

use crate::{Options, encode::Padded};

pub(crate) trait Backend {
    fn name(&self) -> &'static str;
    fn forward(&mut self, batch: &Padded) -> Result<Vec<f32>>;
}

pub(crate) fn open(
    _store: &ModelStore,
    model: &'static Model,
    weights: Vec<u8>,
    options: &Options,
) -> Result<Box<dyn Backend>> {
    match options.backend.as_str() {
        "rten" => Ok(Box::new(Cpu::new(model, weights, options.threads)?)),
        #[cfg(all(windows, target_arch = "x86_64"))]
        "ort" | "directml" => Ok(Box::new(crate::windows::Accelerated::new(
            _store, model, weights, options,
        )?)),
        _ => anyhow::bail!("该系统不支持所选加速后端，请选择 RTen"),
    }
}

pub(crate) fn input_names(model: &Model, actual: &[&str]) -> Result<()> {
    ensure!(
        actual.len() == model.inputs.len()
            && model.inputs.iter().all(|n| actual.contains(&n.as_str())),
        "模型输入与本地目录不一致"
    );
    Ok(())
}

struct Cpu {
    model: &'static Model,
    graph: rten::Model,
    pool: Arc<rten::ThreadPool>,
}

impl Cpu {
    fn new(model: &'static Model, weights: Vec<u8>, threads: usize) -> Result<Self> {
        let graph = rten::ModelOptions::with_all_ops().load(weights)?;
        let names: Vec<_> = graph
            .input_ids()
            .iter()
            .filter_map(|&id| graph.node_info(id)?.name())
            .collect();
        input_names(model, &names)?;
        ensure!(
            graph.output_ids().contains(&graph.node_id(&model.output)?),
            "找不到已配置的模型输出"
        );
        let pool = Arc::new(rten::ThreadPool::with_num_threads(threads));
        Ok(Self { model, graph, pool })
    }
}

impl Backend for Cpu {
    fn name(&self) -> &'static str {
        "rten/0.28.0"
    }
    fn forward(&mut self, batch: &Padded) -> Result<Vec<f32>> {
        let mut inputs = Vec::with_capacity(self.model.inputs.len());
        for name in &self.model.inputs {
            let input = rten::ValueView::from_shape(batch.shape, batch.column(name)?)?;
            inputs.push((self.graph.node_id(name)?, input.into()));
        }
        let opts = rten::RunOptions::default().with_thread_pool(Some(self.pool.clone()));
        let [out] = self.graph.run_n(
            inputs,
            [self.graph.node_id(&self.model.output)?],
            Some(opts),
        )?;
        let expected = batch.output_shape(self.model);
        if expected.len() == 3 {
            let (shape, values) = out.into_shape_vec::<f32, 3>()?;
            ensure!(shape.as_slice() == expected, "模型输出形状与注册配置不同");
            Ok(values)
        } else {
            let (shape, values) = out.into_shape_vec::<f32, 2>()?;
            ensure!(shape.as_slice() == expected, "分类器输出形状与注册配置不同");
            Ok(values)
        }
    }
}
