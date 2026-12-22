//! Whole-number rate changes, for running a piece of an effect at a lower or higher rate.

use super::parts::dot;
use std::f64::consts::PI;

/// Symmetric low-pass of odd length `taps`, unity gain at DC. `cutoff` is a fraction of the sample rate.
fn low_pass(taps: usize, cutoff: f64) -> Vec<f64> {
    let middle = (taps - 1) as f64 / 2.0;
    let bessel = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..30 {
            term *= (x / (2.0 * k as f64)).powi(2);
            sum += term;
        }
        sum
    };
    const BETA: f64 = 7.0; // about 70 dB of rejection
    let raw: Vec<f64> = (0..taps)
        .map(|i| {
            let t = i as f64 - middle;
            let sinc = if t == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * t).sin() / (PI * t)
            };
            sinc * bessel(BETA * (1.0 - (t / (middle + 1.0)).powi(2)).sqrt())
        })
        .collect();
    let sum: f64 = raw.iter().sum();
    raw.iter().map(|h| h / sum).collect()
}

/// The last `len` samples as one slice, newest last.
#[derive(Clone)]
struct Recent {
    data: Box<[f32]>,
    len: usize,
    at: usize,
}

impl Recent {
    fn new(len: usize) -> Self {
        Self {
            data: vec![0.0; 2 * len].into(),
            len,
            at: 0,
        }
    }
    fn push(&mut self, x: f32) {
        // Written twice, so that a full window never wraps.
        self.data[self.at] = x;
        self.data[self.at + self.len] = x;
        self.at = (self.at + 1) % self.len;
    }
    fn window(&self) -> &[f32] {
        &self.data[self.at..self.at + self.len]
    }
}

/// Keeps one sample in `factor`.
#[derive(Clone)]
pub struct Down {
    taps: Box<[f32]>,
    recent: Recent,
    factor: usize,
    phase: usize,
}

/// Puts `factor - 1` new samples after each one.
#[derive(Clone)]
pub struct Up {
    /// One set of taps per output phase, stored oldest sample first.
    phases: Box<[Box<[f32]>]>,
    recent: Recent,
}

/// Half the filter length: the delay of `Down`, or of `Up`, in samples at the higher rate.
fn half(factor: usize, sharpness: usize) -> usize {
    factor * sharpness / 2
}

impl Down {
    /// `sharpness` is the filter length in low-rate samples, an even number: 8 is soft, 32 is steep.
    pub fn new(factor: usize, sharpness: usize, cutoff: f64) -> Self {
        let taps = low_pass(2 * half(factor, sharpness) + 1, cutoff / factor as f64);
        Self {
            recent: Recent::new(taps.len()),
            taps: taps.iter().map(|&h| h as f32).collect(),
            factor,
            phase: 0,
        }
    }
    /// Returns a low-rate sample on the first of every `factor` calls.
    pub fn push(&mut self, x: f32) -> Option<f32> {
        self.recent.push(x);
        let due = self.phase == 0;
        self.phase = (self.phase + 1) % self.factor;
        due.then(|| dot(self.recent.window(), &self.taps))
    }
    pub fn clear(&mut self) {
        self.recent.data.fill(0.0);
        self.phase = 0;
    }
}

impl Up {
    pub fn new(factor: usize, sharpness: usize, cutoff: f64) -> Self {
        let taps = low_pass(2 * half(factor, sharpness) + 1, cutoff / factor as f64);
        let per_phase = taps.len().div_ceil(factor);
        let phases = (0..factor).map(|p| {
            let phase = (0..per_phase).rev().map(|j| {
                taps.get(j * factor + p)
                    .map_or(0.0, |&h| (h * factor as f64) as f32)
            });
            phase.collect()
        });
        Self {
            phases: phases.collect(),
            recent: Recent::new(per_phase),
        }
    }
    pub fn push(&mut self, x: f32) {
        self.recent.push(x);
    }
    /// The high-rate sample `phase` steps after the last `push`.
    pub fn at(&self, phase: usize) -> f32 {
        dot(self.recent.window(), &self.phases[phase])
    }
    pub fn clear(&mut self) {
        self.recent.data.fill(0.0);
    }
}

/// Runs a sample-by-sample function at a lower rate.
#[derive(Clone)]
pub struct Slower {
    down: Down,
    up: Up,
    phase: usize,
}

impl Slower {
    pub fn new(factor: usize, sharpness: usize) -> Self {
        Self {
            down: Down::new(factor, sharpness, 0.46),
            up: Up::new(factor, sharpness, 0.46),
            phase: 0,
        }
    }
    pub fn latency(&self) -> usize {
        self.down.taps.len() - 1
    }
    pub fn step(&mut self, x: f32, mut inner: impl FnMut(f32) -> f32) -> f32 {
        self.phase += 1;
        if let Some(low) = self.down.push(x) {
            self.up.push(inner(low));
            self.phase = 0;
        }
        self.up.at(self.phase)
    }
    pub fn clear(&mut self) {
        self.down.clear();
        self.up.clear();
    }
}

/// Runs a sample-by-sample function at four times the rate, so that new harmonics do not fold back.
#[derive(Clone)]
pub struct Faster {
    up: Up,
    down: Down,
}

const TIMES: usize = 4;

impl Faster {
    pub fn new() -> Self {
        Self {
            up: Up::new(TIMES, 16, 0.44),
            down: Down::new(TIMES, 16, 0.44),
        }
    }
    pub fn latency(&self) -> usize {
        (self.down.taps.len() - 1) / TIMES
    }
    pub fn step(&mut self, x: f32, mut inner: impl FnMut(f32) -> f32) -> f32 {
        self.up.push(x);
        let mut out = 0.0;
        for phase in 0..TIMES {
            if let Some(y) = self.down.push(inner(self.up.at(phase))) {
                out = y;
            }
        }
        out
    }
    pub fn clear(&mut self) {
        self.up.clear();
        self.down.clear();
    }
}

impl Default for Faster {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RATE;
    use crate::fx::testing::{db, sine};

    #[test]
    fn slower_delays_by_its_latency_and_keeps_the_band() {
        for (factor, sharpness) in [(2, 16), (3, 24), (6, 16)] {
            let mut slower = Slower::new(factor, sharpness);
            let input = sine(0.3 * RATE / factor as f32, 4800);
            let out: Vec<f32> = input.iter().map(|&x| slower.step(x, |y| y)).collect();
            let late = slower.latency();
            let error: Vec<f32> = (2000..4800).map(|i| out[i] - input[i - late]).collect();
            assert!(db(&error) < -50.0, "{factor}: {}", db(&error));
        }
    }

    #[test]
    fn slower_removes_what_cannot_fit() {
        let mut slower = Slower::new(6, 16);
        let out: Vec<f32> = sine(5500.0, 9600)
            .iter()
            .map(|&x| slower.step(x, |y| y))
            .collect();
        assert!(db(&out[2000..]) < -55.0, "{}", db(&out[2000..]));
    }

    #[test]
    fn faster_is_a_pure_delay_for_a_straight_line() {
        let mut faster = Faster::new();
        let input = sine(9000.0, 4800);
        let out: Vec<f32> = input.iter().map(|&x| faster.step(x, |y| y)).collect();
        let error: Vec<f32> = (500..4800)
            .map(|i| out[i] - input[i - faster.latency()])
            .collect();
        assert!(db(&error) < -50.0, "{}", db(&error));
    }
}
