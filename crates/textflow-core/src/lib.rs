//! Project, workflow and analysis models shared by the native client and its tools.
mod archive;
pub use textflow_compute::speech;
mod audit;
mod materialize;
pub use textflow_kernels::runtime::{limit as thread_limit, prefer_threads};
mod native;
pub use native::concordance;
pub use native::{
    BindingReport, InputPreview, Inspection, Issue, NodeBinding, TargetPreview, inspect_workflow,
    preview_voice,
};
mod native_index;
mod outcome;
mod quick;
mod semantic_nodes;
pub use textflow_compute::exchange::{is_default_branch_label, method_note};
pub use textflow_compute::resources;
pub use textflow_compute::semantic;
pub use textflow_compute::title_from_filename;
pub use textflow_compute::wasm::Contract as TableContract;
pub use textflow_compute::{PhrasePreview, phrase_key, preview_phrase};
pub use textflow_compute::{RESULT_KEYS as QUICK_TABLES, result_base, result_key};
pub use textflow_files::figure;
pub mod engine;
pub mod export;
pub mod ingest;
pub mod model;
pub mod repository;
pub mod retrieval;
pub mod table;
pub mod views;
pub mod workflow;
