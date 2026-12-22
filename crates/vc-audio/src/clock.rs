//! Clock models. A device clock is described by "frame `pos` happens at host time `host`, and one
//! frame lasts `spf` seconds". Times are seconds of the host clock.

use std::f64::consts::{PI, SQRT_2};
use std::sync::atomic::{AtomicU64, Ordering::*, fence};

/// Second-order delay-locked loop (F. Adriaensen, "Using a DLL to filter time"): smooths callback
/// timestamps and learns the true sample rate. Starts wide to lock within a second or two and then
/// narrows, so timestamp noise does not reach the resampler.
#[derive(Clone, Copy, Debug)]
pub struct Dll {
    nominal: f64,
    pos: f64,
    host: f64,
    spf: f64,
    age: f64,
    running: bool,
}

/// Loop bandwidth once settled.
const FINAL_BANDWIDTH_HZ: f64 = 0.05;
/// A timestamp further off than this is a real discontinuity, not noise.
const RELOCK_SECONDS: f64 = 0.005;

impl Dll {
    pub fn new(rate: f64) -> Self {
        Self { nominal: 1.0 / rate, pos: 0.0, host: 0.0, spf: 1.0 / rate, age: 0.0, running: false }
    }

    /// Forgets the phase but keeps the learned rate.
    pub fn restart(&mut self) {
        self.running = false;
    }

    /// Feeds the timestamp of frame `pos`. Returns false when the loop had to jump.
    pub fn update(&mut self, pos: f64, host: f64) -> bool {
        let frames = pos - self.pos;
        let dt = frames * self.spf;
        let err = host - (self.host + dt);
        if !self.running || frames <= 0.0 || err.abs() > RELOCK_SECONDS {
            let first = !self.running;
            *self = Self { pos, host, age: 0.0, running: true, ..*self };
            return first;
        }
        self.age += dt;
        let bandwidth = (0.6 / self.age).clamp(FINAL_BANDWIDTH_HZ, 1.0);
        // Long callbacks must not push the loop towards instability.
        let w = (2.0 * PI * bandwidth * dt).min(0.3);
        self.pos = pos;
        self.host += dt + SQRT_2 * w * err;
        self.spf = (self.spf + w * w * err / frames)
            .clamp(self.nominal * (1.0 - 5e-3), self.nominal * (1.0 + 5e-3));
        true
    }

    pub fn host(&self) -> f64 {
        self.host
    }
    pub fn spf(&self) -> f64 {
        self.spf
    }
    pub fn point(&self, epoch: u64, start: f64, rate: f64) -> ClockPoint {
        ClockPoint { epoch, start, pos: self.pos, host: self.host, spf: self.spf, rate, lag: 0.0 }
    }
}

/// A published clock. `epoch` changes whenever positions before and after are unrelated in time
/// (new device, long gap). Epoch 0 means "nothing yet".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClockPoint {
    pub epoch: u64,
    /// First position of this epoch.
    pub start: f64,
    pub pos: f64,
    pub host: f64,
    pub spf: f64,
    /// Nominal rate.
    pub rate: f64,
    /// Engine only: how long after its capture the first frame of the newest block became readable.
    pub lag: f64,
}

impl ClockPoint {
    pub fn host_at(&self, pos: f64) -> f64 {
        self.host + (pos - self.pos) * self.spf
    }
    pub fn pos_at(&self, host: f64) -> f64 {
        self.pos + (host - self.host) / self.spf
    }
}

/// Sequence-locked cell: one writer, wait-free on both sides.
#[derive(Default)]
pub struct ClockCell {
    seq: AtomicU64,
    v: [AtomicU64; 7],
}

impl ClockCell {
    /// Single writer only.
    pub fn publish(&self, p: ClockPoint) {
        let s = self.seq.load(Relaxed);
        self.seq.store(s + 1, Relaxed);
        fence(Release);
        let w = [p.epoch, p.start.to_bits(), p.pos.to_bits(), p.host.to_bits(), p.spf.to_bits(), p.rate.to_bits(), p.lag.to_bits()];
        for (a, b) in self.v.iter().zip(w) {
            a.store(b, Relaxed);
        }
        self.seq.store(s + 2, Release);
    }

    /// `None` if the writer was busy during every attempt (keep the previous value then).
    pub fn read(&self) -> Option<ClockPoint> {
        for _ in 0..16 {
            let s = self.seq.load(Acquire);
            if s & 1 == 0 {
                let v = [0, 1, 2, 3, 4, 5, 6].map(|i: usize| self.v[i].load(Relaxed));
                fence(Acquire);
                if self.seq.load(Relaxed) == s {
                    let f = f64::from_bits;
                    return Some(ClockPoint { epoch: v[0], start: f(v[1]), pos: f(v[2]), host: f(v[3]), spf: f(v[4]), rate: f(v[5]), lag: f(v[6]) });
                }
            }
            std::hint::spin_loop();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_learns_rate_and_rejects_noise() {
        let mut rng = crate::sim::Rng::new(3);
        for ppm in [-200.0, 0.0, 200.0] {
            let spf = 1.0 / (48000.0 * (1.0 + ppm * 1e-6));
            let mut d = Dll::new(48000.0);
            let (mut worst_phase, mut worst_rate) = (0.0f64, 0.0f64);
            for k in 0..(48000 * 60 / 128) {
                let pos = (k * 128) as f64;
                let truth = 1000.0 + pos * spf;
                d.update(pos, truth + rng.gauss() * 5e-6);
                if pos > 48000.0 * 20.0 {
                    worst_phase = worst_phase.max((d.host() - truth).abs());
                    worst_rate = worst_rate.max((d.spf() / spf - 1.0).abs() * 1e6);
                }
            }
            assert!(worst_phase < 2e-6 && worst_rate < 1.0, "{ppm}: {worst_phase} s, {worst_rate} ppm");
        }
    }

    #[test]
    fn dll_reports_jumps() {
        let mut d = Dll::new(48000.0);
        assert!(d.update(0.0, 1.0));
        assert!(d.update(128.0, 1.0 + 128.0 / 48000.0));
        assert!(!d.update(256.0, 2.0));
        assert!((d.host() - 2.0).abs() < 1e-12);
    }
}
