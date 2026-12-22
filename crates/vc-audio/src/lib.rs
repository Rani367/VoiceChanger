//! Audio layer of Voice Changer.
//!
//! ```text
//!  mic (its own clock)                              any number of outputs (each on its own clock)
//!  IO thread -> capture ring -> worker thread        IO thread <- resampler <- playout ring
//!               + clock model   (Processor)                        steered by timestamps
//! ```
//!
//! * [`backend`]  the [`Backend`] trait: devices, streams, worker threads, time. Everything above it
//!   is hardware independent.
//! * [`native`]   the real backend of this system, [`NativeBackend`]: `coreaudio` (macOS HAL, one
//!   IOProc per device) or `wasapi` (Windows, one thread per stream).
//! * [`sim`]      a deterministic backend with drifting clocks and jitter, faster than real time.
//! * [`probe`]    measures a virtual cable end to end.
//! * [`session`]  start, stop, device switching, hotplug, latency reports.
//!
//! Safety property: an output can only read the playout ring, and only the worker writes it, after
//! [`Processor::process`]. When converted audio is late, missing or the processor dies, listeners
//! hear silence. No code path carries the raw microphone to an output.

pub mod backend;
pub mod capture;
pub mod clock;
pub mod common;
#[cfg(target_os = "macos")]
pub mod coreaudio;
pub mod engine;
pub mod memory;
pub mod playout;
pub mod probe;
pub mod resample;
pub mod ring;
pub mod session;
pub mod sim;
pub mod synthetic;
#[cfg(windows)]
pub mod wasapi;
pub mod winio;
pub mod winlogic;

#[cfg(target_os = "macos")]
pub use coreaudio::{self as native, CoreAudio as NativeBackend};
#[cfg(windows)]
pub use wasapi::{self as native, Wasapi as NativeBackend};

pub use backend::*;
pub use common::WorkerPriority;
pub use engine::Processor;
pub use playout::{DelayMode, PlayoutConfig, PlayoutState, PlayoutStats};
pub use session::{LatencyReport, Notice, Route, SLOTS, Session, SessionConfig, Slot};

/// UIDs of the devices published by `driver/` (macOS). Frozen: other apps remember them. Portable
/// code uses [`Route::VirtualMic`] and [`Backend::cables`] instead.
pub const VIRTUAL_MIC_UID: &str = "dev.voicechanger.audio.mic";
/// Hidden output the app plays converted speech into. See [`VIRTUAL_MIC_UID`].
pub const VIRTUAL_SINK_UID: &str = "dev.voicechanger.audio.sink";
