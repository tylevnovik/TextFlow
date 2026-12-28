//! Native CPU inference by default. The optional Win64 backend consumes the
//! same token IDs and returns the same unpooled tensor as RTen.
use std::sync::Arc;

use anyhow::{Result, ensure};
use textflow_models::{Model, ModelStore};

use crate::{Options, encode::Padded, schedule::Pools, specialized};
use textflow_neural::Backend;

pub(crate) enum Engine {
    Cpu {
        network: Network,
        pools: Pools,
    },
    #[cfg(all(windows, target_arch = "x86_64"))]
    Windows(Box<crate::windows::Accelerated>, Option<rayon::ThreadPool>),
}

pub(crate) enum Network {
    Graph(Box<CpuGraph>),
    Specialized(Box<specialized::Encoder>),
    SpecializedGpu(Box<specialized::gpu::GpuEncoder>),
}

impl Engine {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Cpu { network, .. } => match network {
                Network::Graph(graph) if graph.parallel => textflow_neural::RTEN_PARALLEL_ENGINE,
                Network::Graph(_) => "rten/0.28.0",
                Network::Specialized(worker) => worker.name(),
                Network::SpecializedGpu(worker) => worker.name(),
            },
            #[cfg(all(windows, target_arch = "x86_64"))]
            Self::Windows(w, _) => w.name(),
        }
    }
}

pub(crate) fn open(
    _store: &ModelStore,
    model: &'static Model,
    weights: Vec<u8>,
    options: &Options,
    gpu: Option<specialized::gpu::Device>,
) -> Result<Engine> {
    let pools = Pools::new(options.threads, options.backend)?;
    let network = match options.backend {
        Backend::Rten | Backend::RtenParallel => Network::Graph(Box::new(CpuGraph::new(
            model,
            weights,
            options.backend.grouped(),
        )?)),
        Backend::Specialized | Backend::SpecializedQ8 => Network::Specialized(Box::new(
            specialized::Encoder::new(model, weights, options.backend, pools.dispatch.as_ref())?,
        )),
        Backend::SpecializedGpu => {
            Network::SpecializedGpu(Box::new(specialized::gpu::GpuEncoder::new(
                model,
                weights,
                gpu.ok_or_else(|| anyhow::anyhow!("Vulkan 设备未初始化"))?,
                pools.dispatch.as_ref(),
            )?))
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        Backend::Ort | Backend::Directml => {
            return Ok(Engine::Windows(
                Box::new(crate::windows::Accelerated::new(
                    _store, model, weights, options,
                )?),
                pools.dispatch,
            ));
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        Backend::Ort | Backend::Directml => anyhow::bail!("该系统不支持所选加速后端，请选择 RTen"),
    };
    Ok(Engine::Cpu { network, pools })
}

pub(crate) fn input_names(model: &Model, actual: &[&str]) -> Result<()> {
    ensure!(
        actual.len() == model.inputs.len()
            && model.inputs.iter().all(|n| actual.contains(&n.as_str())),
        "模型输入与本地目录不一致"
    );
    Ok(())
}

pub(crate) struct CpuGraph {
    model: &'static Model,
    graph: rten::Model,
    parallel: bool,
}

impl CpuGraph {
    fn new(model: &'static Model, weights: Vec<u8>, parallel: bool) -> Result<Self> {
        let graph = rten::ModelOptions::with_all_ops()
            .prepack_weights(parallel)
            .load(weights)?;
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
        Ok(Self {
            model,
            graph,
            parallel,
        })
    }
    pub fn forward(&self, batch: &Padded, pool: &Arc<rten::ThreadPool>) -> Result<Vec<f32>> {
        let mut inputs = Vec::with_capacity(self.model.inputs.len());
        for name in &self.model.inputs {
            let input = rten::ValueView::from_shape(batch.shape, batch.column(name)?)?;
            inputs.push((self.graph.node_id(name)?, input.into()));
        }
        let opts = rten::RunOptions::default().with_thread_pool(Some(pool.clone()));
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
