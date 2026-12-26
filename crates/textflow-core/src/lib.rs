//! Project, workflow and analysis models shared by the native client and its tools.
mod audit;
pub use textflow_kernels::runtime::{limit as thread_limit, prefer_threads};
mod native;
pub use native::concordance;
pub use native::{InputPreview, Inspection, Issue, inspect_workflow};
mod native_index;
mod quick;
mod semantic_nodes;
pub use textflow_compute::semantic;
pub use textflow_compute::{RESULT_KEYS as QUICK_TABLES, result_base, result_key};
pub mod engine;
pub mod ingest;
pub mod model;
pub mod repository;
pub mod table;
pub mod workflow;
