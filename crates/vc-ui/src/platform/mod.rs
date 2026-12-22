//! What only one of the two systems can do. Both modules offer the same `Native`.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "macos")]
pub use macos::{Native, loop_builder, window_attributes};
#[cfg(windows)]
pub use windows::{Native, loop_builder, window_attributes};
