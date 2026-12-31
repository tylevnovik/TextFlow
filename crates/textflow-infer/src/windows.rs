//! Explicit, opt-in accelerator for the Windows x64 worker. No library
//! discovery from PATH, project data, the current directory or ORT_DYLIB_PATH.
use crate::{Options, backend::input_names, encode::Padded};
use anyhow::{Context, Result, ensure};
use ort::session::Session;
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};
use textflow_models::{
    Model, ModelStore,
    acceleration::{self, RuntimeFiles},
};

pub struct Accelerated {
    session: Session,
    model: &'static Model,
    gpu: bool,
    scratch: Vec<Vec<i64>>,
    // The read-only handles outlive the session.
    _files: RuntimeFiles,
}

#[allow(unsafe_code)]
fn load_verified(files: &RuntimeFiles) -> Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, SetDefaultDllDirectories,
    };
    fn wide(path: &Path) -> Result<Vec<u16>> {
        ensure!(path.is_absolute(), "加速库路径必须是绝对路径");
        let mut chars = OsStr::new(path).encode_wide().collect::<Vec<_>>();
        ensure!(!chars.contains(&0), "加速库路径无效");
        chars.push(0);
        Ok(chars)
    }
    // SAFETY: this is a dedicated, single-model process. Restrict implicit
    // dependencies for its full lifetime, including subsequent ORT calls.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        return Err(std::io::Error::last_os_error()).context("无法限制系统动态库搜索目录");
    }
    for path in [&files.directml, &files.onnxruntime] {
        let name = wide(path)?;
        // SAFETY: only paths from verified_runtime, which retains the
        // read-only file handles. NUL-terminated UTF-16 lives across the call.
        // Keep modules resident until process exit, as ort caches function
        // pointers globally. Dependencies may only use loaded/system DLLs.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(std::io::Error::last_os_error())
                .context("无法载入校验通过的 Windows 加速库");
        }
    }
    Ok(())
}

impl Accelerated {
    pub fn new(
        store: &ModelStore,
        model: &'static Model,
        weights: Vec<u8>,
        options: &Options,
    ) -> Result<Self> {
        let files = acceleration::verified_runtime(store)?;
        load_verified(&files)?;
        let env = ort::init_from(&files.onnxruntime)?
            .with_telemetry(false)
            .build()?;
        let gpu = options.backend == textflow_neural::Backend::Directml;
        let mut builder = Session::builder(&env)?
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
            .map_err(ort::Error::<()>::from)?
            .with_intra_threads(options.threads)
            .map_err(ort::Error::<()>::from)?
            .with_inter_threads(1)
            .map_err(ort::Error::<()>::from)?
            .with_parallel_execution(false)
            .map_err(ort::Error::<()>::from)?;
        if gpu {
            builder = builder
                .with_memory_pattern(false)
                .map_err(ort::Error::<()>::from)?
                .with_execution_providers([ort::ep::DirectML::default()
                    .with_performance_preference(
                        ort::ep::directml::PerformancePreference::HighPerformance,
                    )
                    .build()
                    .error_on_failure()])
                .map_err(ort::Error::<()>::from)
                .context("无法创建 DirectML 推理设备，请检查驱动或手动选择 CPU")?;
        }
        let session = builder.commit_from_memory(&weights)?;
        let names: Vec<_> = session.inputs().iter().map(|i| i.name()).collect();
        input_names(model, &names)?;
        ensure!(
            session.outputs().iter().any(|o| o.name() == model.output),
            "模型没有注册输出"
        );
        let scratch = (0..model.inputs.len()).map(|_| Vec::new()).collect();
        Ok(Self {
            session,
            model,
            gpu,
            scratch,
            _files: files,
        })
    }
}

impl Accelerated {
    pub(crate) fn name(&self) -> &'static str {
        if self.gpu {
            textflow_neural::DIRECTML_ENGINE
        } else {
            textflow_neural::ORT_ENGINE
        }
    }

    pub(crate) fn forward(&mut self, batch: &Padded) -> Result<Vec<f32>> {
        let mut inputs = Vec::with_capacity(self.model.inputs.len());
        for (name, buf) in self.model.inputs.iter().zip(&mut self.scratch) {
            let col = batch.column(name)?;
            buf.clear();
            buf.extend(col.iter().copied().map(i64::from));
            let tensor = ort::value::TensorRef::from_array_view((batch.shape, buf.as_slice()))?;
            inputs.push((name.as_str(), ort::session::SessionInputValue::from(tensor)));
        }
        let outputs = self.session.run(inputs)?;
        let result = outputs
            .get(&self.model.output)
            .context("未返回预期的模型输出")?;
        let (shape, values) = result.try_extract_tensor::<f32>()?;
        ensure!(
            shape
                .iter()
                .copied()
                .eq(batch.output_shape(self.model).iter().map(|&n| n as i64)),
            "推理结果与模型形状不符"
        );
        Ok(values.to_vec())
    }
}
