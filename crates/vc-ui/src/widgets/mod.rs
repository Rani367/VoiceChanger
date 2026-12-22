//! Ready-made controls. Each is a small builder with a `show` that returns what happened.
//! They read their colours from [`crate::theme::Theme`] and their motion from [`crate::motion`].
mod audio;
mod chrome;
mod controls;
mod field;
mod keys;
mod lists;
mod overlays;
mod slider;

pub use audio::{LevelMeter, Waveform, WaveformEvent};
#[cfg(windows)]
pub(crate) use chrome::CAPTION;
pub use chrome::caption_buttons;
pub use controls::{Button, DropZone, IconButton, Kind, Progress, Segmented, Toggle};
pub use field::TextField;
pub use keys::{KeyCapture, Shortcut};
pub use lists::{Cell, Dropdown, Grid, GridEvent};
pub use overlays::{Popover, Sheet, Tone};
pub(crate) use overlays::{ToastState, toasts};
pub use slider::Slider;
