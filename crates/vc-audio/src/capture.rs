//! Input side: copies microphone blocks into the capture ring and models the microphone's clock.

use crate::{
    backend::{BlockTime, InputSink, StreamInfo, Waker},
    clock::{ClockCell, Dll},
    ring::RingWriter,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicU64, Ordering::*},
};

/// Numbers the user interface may read at any time.
#[derive(Default)]
pub struct CaptureShared {
    /// Blocks the device skipped; the gap was filled with silence.
    pub gaps: AtomicU64,
    peak: AtomicU32,
    /// Frames in a row that were exactly zero. A real microphone never does this for long, so about
    /// a second of it means the microphone permission is missing.
    pub zero_run: AtomicU64,
}

impl CaptureShared {
    /// Highest level since the last call, 0 to 1.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }
}

/// Lives as long as the session; travels into each input callback and comes back when it closes.
pub struct Capture {
    pub writer: RingWriter,
    pub clock: Arc<ClockCell>,
    pub shared: Arc<CaptureShared>,
    pub epoch: u64,
    pub start: f64,
}

pub type CaptureSlot = Arc<Mutex<Option<Capture>>>;

pub struct CaptureCallback {
    capture: Option<Capture>,
    home: CaptureSlot,
    dll: Dll,
    rate: f64,
    next_sample: Option<f64>,
    waker: Waker,
}

impl CaptureCallback {
    /// Control thread. `None` while another stream still holds the ring.
    pub fn new(home: &CaptureSlot, info: &StreamInfo, waker: Waker) -> Option<Self> {
        let capture = home.lock().unwrap().take()?;
        Some(Self { capture: Some(capture), home: home.clone(), dll: Dll::new(info.rate), rate: info.rate, next_sample: None, waker })
    }
}

impl Drop for CaptureCallback {
    fn drop(&mut self) {
        *self.home.lock().unwrap() = self.capture.take();
    }
}

impl InputSink for CaptureCallback {
    fn capture(&mut self, t: &BlockTime, x: &[f32]) {
        let Some(c) = self.capture.as_mut() else { return };
        let gap = self.next_sample.map_or(f64::MAX, |n| t.sample_time - n);
        if gap.abs() >= 0.5 {
            if gap > 0.0 && gap < self.rate * 0.1 {
                // The device lost a little audio. Keep positions in step with time.
                c.writer.write_silence(gap.round() as usize);
                c.shared.gaps.fetch_add(1, Relaxed);
            } else {
                c.epoch += 1;
                c.start = c.writer.end() as f64;
                self.dll.restart();
            }
        }
        self.next_sample = Some(t.sample_time + x.len() as f64);
        self.dll.update(c.writer.end() as f64, t.host_time);
        c.writer.write(x);
        c.clock.publish(self.dll.point(c.epoch, c.start, self.rate));

        let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if peak > f32::from_bits(c.shared.peak.load(Relaxed)) {
            c.shared.peak.store(peak.to_bits(), Relaxed);
        }
        let zeros = if peak == 0.0 { c.shared.zero_run.load(Relaxed) + x.len() as u64 } else { 0 };
        c.shared.zero_run.store(zeros, Relaxed);
        (self.waker)();
    }
}
