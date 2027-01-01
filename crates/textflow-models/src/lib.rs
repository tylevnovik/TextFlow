//! Bundled and user-managed inference assets shared by Studio and Compute.
#![forbid(unsafe_code)]

pub mod acceleration;
mod catalog;
mod download;
mod location;
mod store;

pub use catalog::{Model, ModelFile, Task, catalog, model};
pub use location::{
    default_root, default_workspace, has_override, set_workspace_root, workspace_root,
};
pub use store::{BUNDLED_DIR, ModelStore, Progress, State, Status};

pub const SPEECH_ID: &str = "lvdou-tts";
pub const KOKORO_V1_ID: &str = "kokoro-v1";
pub const KOKORO_ID: &str = "kokoro-zh";
