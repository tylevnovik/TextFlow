//! Native CPU inference by default. The optional Win64 backend consumes the
//! same token IDs and returns the same unpooled tensor as RTen.
use std::sync::Arc;

use anyhow::{Result, ensure};
use textflow_models::{Model, ModelStore};

use crate::{Options, encode::Padded, specialized};
use textflow_neural::Backend;

/// A dispatch pool may tokenize or pack weights even for a GPU network.
/// RTen uses one model-local pool for tokenization, batches and matrix kernels.
pub(crate) struct Engine {
    pub(crate) network: Network,
    pub(crate) dispatch: Option<rayon::ThreadPool>,
}

pub(crate) enum Network {
    Graph(Box<CpuGraph>),
    Specialized(Box<specialized::Encoder>),
    Vulkan(Box<specialized::gpu::GpuEncoder>),
    #[cfg(all(windows, target_arch = "x86_64"))]
    Windows(Box<crate::windows::Accelerated>),
}

impl Engine {
    pub(crate) fn name(&self) -> &str {
        match &self.network {
            Network::Graph(graph) if graph.parallel => textflow_neural::RTEN_PARALLEL_ENGINE,
            Network::Graph(_) => textflow_neural::RTEN_ENGINE,
            Network::Specialized(worker) => worker.name(),
            Network::Vulkan(worker) => worker.name(),
            #[cfg(all(windows, target_arch = "x86_64"))]
            Network::Windows(w) => w.name(),
        }
    }
}

// Extra dispatch lanes outside of RTen. One lane runs on the calling thread.
fn lanes(threads: usize, backend: Backend) -> usize {
    match backend {
        Backend::Rten | Backend::RtenParallel => 1,
        Backend::Specialized | Backend::SpecializedQ8 | Backend::SpecializedGpu => threads,
        Backend::Ort | Backend::Directml => threads.min(4),
    }
}

pub(crate) fn open(
    _store: &ModelStore,
    model: &'static Model,
    weights: Vec<u8>,
    options: &Options,
    gpu: Option<specialized::gpu::Device>,
) -> Result<Engine> {
    let lanes = lanes(options.threads, options.backend);
    let dispatch = if lanes > 1 {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(lanes)
                .thread_name(|i| format!("textflow-batch-{i}"))
                .build()?,
        )
    } else {
        None
    };
    let network = match options.backend {
        Backend::Rten | Backend::RtenParallel => {
            Network::Graph(Box::new(CpuGraph::new(model, weights, options)?))
        }
        Backend::Specialized | Backend::SpecializedQ8 => Network::Specialized(Box::new(
            specialized::Encoder::new(model, weights, options.backend, dispatch.as_ref())?,
        )),
        Backend::SpecializedGpu => Network::Vulkan(Box::new(specialized::gpu::GpuEncoder::new(
            model,
            weights,
            gpu.ok_or_else(|| anyhow::anyhow!("Vulkan 设备未初始化"))?,
            dispatch.as_ref(),
        )?)),
        #[cfg(all(windows, target_arch = "x86_64"))]
        Backend::Ort | Backend::Directml => Network::Windows(Box::new(
            crate::windows::Accelerated::new(_store, model, weights, options)?,
        )),
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        Backend::Ort | Backend::Directml => anyhow::bail!("该系统不支持所选加速后端，请选择 RTen"),
    };
    Ok(Engine { network, dispatch })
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
    pub(crate) parallel: bool,
    pool_override: Option<Arc<rten::ThreadPool>>,
}

fn pool_width(pool: &rten::ThreadPool) -> Option<usize> {
    // RTen runs the closure on the caller if pool creation failed. Do not
    // let nested iterators silently fall back to the global Rayon pool.
    let caller = std::thread::current().id();
    pool.run(|| (std::thread::current().id() != caller).then(rayon::current_num_threads))
}

fn graph_pool(threads: usize, prepacked: bool) -> Result<Option<Arc<rten::ThreadPool>>> {
    // RTen already created a process pool for weight prepacking. The host
    // requests the same width, but a standalone caller or CPU cap can differ.
    if prepacked && pool_width(rten::thread_pool()) == Some(threads) {
        return Ok(None);
    }
    let pool = rten::ThreadPool::with_num_threads(threads);
    ensure!(
        pool_width(&pool) == Some(threads),
        "无法创建指定线程数的 RTen 线程池，请减少线程数后重试"
    );
    Ok(Some(Arc::new(pool)))
}

impl CpuGraph {
    fn new(model: &'static Model, weights: Vec<u8>, options: &Options) -> Result<Self> {
        let parallel = options.backend.grouped();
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
            pool_override: graph_pool(options.threads, parallel)?,
        })
    }
    pub(crate) fn run<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        self.pool_override
            .as_deref()
            .unwrap_or_else(|| rten::thread_pool())
            .run(f)
    }
    pub fn forward(&self, batch: &Padded) -> Result<Vec<f32>> {
        let mut inputs = Vec::with_capacity(self.model.inputs.len());
        for name in &self.model.inputs {
            let input = rten::ValueView::from_shape(batch.shape, batch.column(name)?)?;
            inputs.push((self.graph.node_id(name)?, input.into()));
        }
        let opts = rten::RunOptions::default().with_thread_pool(self.pool_override.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_graph_work_stays_inside_the_requested_pool() -> Result<()> {
        use rayon::prelude::*;
        let global = pool_width(rten::thread_pool()).unwrap();
        assert!(graph_pool(global, true)?.is_none());
        assert!(graph_pool(1, false)?.is_some());
        for n in [1, 3, 6] {
            let selected = graph_pool(n, true)?;
            assert_eq!(selected.is_some(), n != global);
            let pool = selected.as_deref().unwrap_or_else(|| rten::thread_pool());
            let widths = pool.run(|| {
                (0..8)
                    .into_par_iter()
                    .map(|i| pool.run(|| (i, rayon::current_num_threads())))
                    .collect::<Vec<_>>()
            });
            assert_eq!(widths, (0..8).map(|i| (i, n)).collect::<Vec<_>>());
        }
        Ok(())
    }

    #[test]
    fn extra_lanes_follow_the_selected_backend_and_thread_limit() {
        for backend in Backend::ALL {
            assert_eq!(lanes(1, backend), 1);
        }
        assert_eq!(lanes(16, Backend::Rten), 1);
        assert_eq!(lanes(16, Backend::RtenParallel), 1);
        for backend in [
            Backend::Specialized,
            Backend::SpecializedQ8,
            Backend::SpecializedGpu,
        ] {
            assert_eq!(lanes(16, backend), 16);
        }
        assert_eq!(lanes(16, Backend::Ort), 4);
        assert_eq!(lanes(16, Backend::Directml), 4);
    }
}
