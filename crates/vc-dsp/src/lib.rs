//! Signal processing on mono 48 kHz `f32` blocks. See `docs/architecture.md` for the rules.

pub mod character;
pub mod clean;
mod dfn3;
pub mod filter;
pub mod fx;
pub mod level;
pub mod meter;
pub mod resample;
pub mod shape;

/// Sample rate of everything in the live graph.
pub const RATE: f32 = 48_000.0;

/// An in-place processor. After `prepare` no call allocates, locks or logs.
pub trait Block: Send {
    /// Called once, off the audio path, with the largest block that will be processed.
    fn prepare(&mut self, _max_block: usize) {}
    fn process(&mut self, audio: &mut [f32]);
    /// Samples by which the output lags the input.
    fn latency(&self) -> usize {
        0
    }
    /// Audio before and after this call is unrelated.
    fn reset(&mut self);
}
