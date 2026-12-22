//! The complete application behind the user interface: live voice, library, takes, files, soundboard,
//! settings. No pixels, no operating system calls beyond files. See `docs/architecture.md`.
//!
//! ```no_run
//! # fn config() -> vc_core::Config { unimplemented!() }
//! let core = vc_core::Core::start(config());
//! core.send(vc_core::Command::Power(true));
//! let state = core.state(); // an immutable snapshot
//! let level = core.meters().mic(); // moves all the time
//! ```

mod app;
pub mod chain;
pub mod coach;
pub mod codec;
mod command;
mod handle;
mod deck;
#[doc(hidden)]
pub mod graph;
mod jobs;
pub mod keys;
pub mod level;
pub mod library;
mod notice;
pub mod phrases;
pub mod pitch;
mod render;
mod settings;
pub mod state;
pub mod store;
pub mod testing;

pub use command::{Command, Fact, InstallStep, Permission};
pub use handle::{Config, Core, Manual};
pub use graph::Meters;
pub use notice::{AppAction, Fix, Notice, Part, Problem};
pub use state::State;
