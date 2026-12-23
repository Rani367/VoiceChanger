//! Worker side: microphone audio in, converted audio out, on the microphone's clock.
//!
//! Output frame `e` of the playout ring corresponds in time to input frame `e` of the engine
//! timeline. The published clock says when that input frame was captured, which is all an output
//! needs to place it correctly in its own time.

use crate::{
    backend::Work,
    clock::{ClockCell, ClockPoint},
    resample::Kernel,
    ring::{RingReader, RingWriter},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::*},
};

/// The voice converter. Runs on a worker thread, not on an IO thread.
pub trait Processor: Send {
    /// Frames per call at the engine rate. Constant.
    fn block_frames(&self) -> usize;
    /// How far the content of an output frame lags the input frame of the same number (lookahead).
    fn latency_frames(&self) -> usize {
        0
    }
    /// `output` is what others hear. It arrives zeroed. Both slices are `block_frames` long.
    fn process(&mut self, input: &[f32], output: &mut [f32]);
    /// What the user hears of the block just processed. Return false when it is the same.
    fn monitor(&mut self, _output: &mut [f32]) -> bool {
        false
    }
    /// Input before and after this call is unrelated.
    fn reset(&mut self) {}
    /// Between two blocks, and now and then while no input is open.
    fn idle(&mut self) {}
}

#[derive(Default)]
pub struct EngineShared {
    pub blocks: AtomicU64,
    /// Times the worker fell so far behind that it dropped input to catch up.
    pub skips: AtomicU64,
    /// Samples that were not finite and were replaced by silence.
    pub bad_samples: AtomicU64,
}

pub struct EngineWork {
    processor: Box<dyn Processor>,
    rate: f64,
    max_backlog: f64,
    input: RingReader,
    input_clock: Arc<ClockCell>,
    /// One per [`crate::Slot`], always written together, so one clock describes both.
    outputs: [RingWriter; 2],
    output_clock: Arc<ClockCell>,
    shared: Arc<EngineShared>,
    /// Newest input clock and the input epoch being processed.
    clock: ClockPoint,
    in_epoch: u64,
    out_epoch: u64,
    out_start: f64,
    /// Capture position of the next engine input frame.
    pos: f64,
    /// Input frames per engine frame, and the filter when that is not 1.
    step: f64,
    kernel: Option<Kernel>,
    scratch: Vec<f32>,
    x: Vec<f32>,
    y: [Vec<f32>; 2],
}

impl EngineWork {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        processor: Box<dyn Processor>,
        rate: f64,
        max_backlog: f64,
        input: RingReader,
        input_clock: Arc<ClockCell>,
        outputs: [RingWriter; 2],
        output_clock: Arc<ClockCell>,
        shared: Arc<EngineShared>,
    ) -> Self {
        let n = processor.block_frames();
        Self {
            processor, rate, max_backlog, input, input_clock, outputs, output_clock, shared,
            clock: ClockPoint::default(), in_epoch: 0, out_epoch: 0, out_start: 0.0, pos: 0.0, step: 1.0,
            kernel: None, scratch: Vec::new(), x: vec![0.0; n], y: [vec![0.0; n], vec![0.0; n]],
        }
    }

    /// Starts a new, unrelated stretch of audio at capture position `pos`.
    fn restart(&mut self, pos: f64) {
        self.pos = pos;
        self.out_epoch += 1;
        self.out_start = self.outputs[0].end() as f64;
        self.processor.reset();
    }

    /// First capture frame not needed for the next block.
    fn needed_end(&self) -> f64 {
        let n = self.x.len();
        match &self.kernel {
            None => self.pos + n as f64,
            Some(k) => {
                let (first, count) = k.span(self.pos, self.step, n);
                (first + count as u64) as f64
            }
        }
    }
}

impl Work for EngineWork {
    fn prepare(&mut self) -> bool {
        if let Some(c) = self.input_clock.read() {
            self.clock = c;
        }
        if self.clock.epoch == 0 {
            self.processor.idle();
            return false;
        }
        let n = self.x.len();
        let end = self.input.end() as f64;
        if self.clock.epoch != self.in_epoch {
            self.in_epoch = self.clock.epoch;
            self.step = self.clock.rate / self.rate;
            self.kernel = (self.step != 1.0).then(|| Kernel::new(self.step, 32));
            let room = n as f64 * self.step + self.kernel.as_ref().map_or(0, |k| 2 * k.half() + 2) as f64;
            self.scratch.resize(room.ceil() as usize + 8, 0.0);
            self.restart(self.clock.start);
        }
        if self.needed_end() > end {
            self.processor.idle();
            return false;
        }
        if (end - self.pos) / self.clock.rate > self.max_backlog {
            self.shared.skips.fetch_add(1, Relaxed);
            let keep = self.needed_end() - self.pos;
            self.restart((end - keep).floor());
        }
        match &self.kernel {
            None => {
                self.input.read(self.pos as u64, &mut self.x);
            }
            Some(k) => {
                let (first, count) = k.span(self.pos, self.step, n);
                self.input.read(first, &mut self.scratch[..count]);
                k.render(&self.scratch[..count], first, self.pos, self.step, &mut self.x);
            }
        }
        let [others, me] = &mut self.y;
        others.fill(0.0);
        self.processor.process(&self.x, others);
        if !self.processor.monitor(me) {
            me.copy_from_slice(others);
        }
        let mut bad = 0;
        for v in self.y.iter_mut().flatten() {
            if !v.is_finite() {
                *v = 0.0;
                bad += 1;
            }
            *v = v.clamp(-1.0, 1.0);
        }
        self.shared.bad_samples.fetch_add(bad, Relaxed);
        true
    }

    fn publish(&mut self, now: f64) {
        let e = self.outputs[0].end() as f64;
        // Engine frame `e` was captured when capture frame `pos` was.
        let captured = self.clock.host_at(self.pos);
        self.output_clock.publish(ClockPoint {
            epoch: self.out_epoch,
            start: self.out_start,
            pos: e,
            host: captured,
            spf: self.clock.spf * self.step,
            rate: self.rate,
            lag: now - captured,
        });
        for (o, y) in self.outputs.iter_mut().zip(&self.y) {
            o.write(y);
        }
        self.pos += self.x.len() as f64 * self.step;
        self.shared.blocks.fetch_add(1, Relaxed);
    }
}
