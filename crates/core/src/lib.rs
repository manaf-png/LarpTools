//! Tools and services. Nothing in here knows about the interface.

pub mod ctx;
pub mod describe;
pub mod error;
pub mod jobs;
pub mod output;
pub mod portable;
pub mod preview;
pub mod probe;
pub mod process;
pub mod settings;
pub mod tool;
pub mod tools;
pub mod win;

pub use error::{Error, Result};

/// Rename the app here. The window, folders, exe details and installer all read it.
pub const APP_NAME: &str = "Workbench";
