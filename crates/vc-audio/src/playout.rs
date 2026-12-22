//! Output side: plays the playout ring on another device's clock.
//!
//! # Drift correction
//! The usual approach steers a resampler from the ring's fill level, which jumps by a whole engine
//! block every time the engine finishes one. This one steers by timestamps instead. The invariant is
//!
//! > audio captured at host time `T` is played at host time `T + delay`
//!
//! Both clocks are known (see [`crate::clock`]), so every callback can compute where in the ring it
//! should be reading, and only noise-free clock drift reaches the resampler.
//!
//! # Delay
//! `required` is the smallest delay that serves a callback, given when the engine finished its last
//! block and how early this device asks for audio. It covers buffers, safety offsets, block
//! accumulation, computing time and jitter without knowing any of them, and it assumes the worst
//! alignment of engine blocks and callbacks, because drift walks through all of them. The delay follows the largest `required` of the last
//! `window` seconds plus a margin. It is slewed by at most `MAX_SLEW`, a pitch change of under two
//! cents; when there is much latency to win back it jumps during a pause in the speech instead.
//! A single long stall costs one gap and is not allowed to raise the latency; repeated ones are.
//!
//! # Fail-silent
//! When data is missing the last few milliseconds of converted audio fade out (mirrored in time, so
//! there is no click) and silence follows until a safe delay is reached again.

use crate::{
    backend::{BlockTime, OutputSource, StreamInfo},
    clock::{ClockCell, ClockPoint, Dll},
    resample::Kernel,
    ring::RingReader,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DelayMode {
    /// Follow the measured need.
    Adaptive { margin: f64, window: f64, max: f64 },
    /// Always this many seconds from capture timestamp to playback timestamp.
    Fixed(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct PlayoutConfig {
    pub delay: DelayMode,
    pub fade: f64,
    /// How long to watch the engine before the first sound.
    pub prime: f64,
}

impl Default for PlayoutConfig {
    fn default() -> Self {
        Self { delay: DelayMode::Adaptive { margin: 0.002, window: 20.0, max: 0.5 }, fade: 0.008, prime: 0.1 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PlayoutState {
    /// Nothing to play, or switched off.
    Silent = 0,
    /// Data arrives; measuring how much delay is needed.
    Priming = 1,
    Playing = 2,
    /// On the way to silence or to a new position.
    Fading = 3,
}

/// Written by the IO thread, read by anyone.
#[derive(Default)]
pub struct PlayoutShared {
    pub enabled: AtomicBool,
    gain: AtomicU32,
    state: AtomicU32,
    underruns: AtomicU64,
    resyncs: AtomicU64,
    delay: AtomicU64,
    required: AtomicU64,
    ppm: AtomicU64,
    fill: AtomicU64,
    peak: AtomicU32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayoutStats {
    pub state: PlayoutState,
    /// Times converted audio was missing while playing.
    pub underruns: u64,
    /// Deliberate jumps to a new delay or a new input.
    pub resyncs: u64,
    /// Capture timestamp to playback timestamp, seconds.
    pub delay: f64,
    /// Largest delay needed inside the window.
    pub required: f64,
    /// Output clock against input clock, including any slew.
    pub ppm: f64,
    /// Converted audio waiting in the ring when the last callback began, seconds.
    pub fill: f64,
}

impl PlayoutShared {
    pub fn new(gain: f32) -> Arc<Self> {
        let s = Self::default();
        s.set_gain(gain);
        s.enabled.store(true, Relaxed);
        Arc::new(s)
    }
    pub fn set_gain(&self, g: f32) {
        self.gain.store(if g.is_finite() { g.clamp(0.0, 8.0) } else { 0.0 }.to_bits(), Relaxed);
    }
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Relaxed))
    }
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }
    pub fn stats(&self) -> PlayoutStats {
        let f = |a: &AtomicU64| f64::from_bits(a.load(Relaxed));
        PlayoutStats {
            state: match self.state.load(Relaxed) {
                1 => PlayoutState::Priming,
                2 => PlayoutState::Playing,
                3 => PlayoutState::Fading,
                _ => PlayoutState::Silent,
            },
            underruns: self.underruns.load(Relaxed),
            resyncs: self.resyncs.load(Relaxed),
            delay: f(&self.delay),
            required: f(&self.required),
            ppm: f(&self.ppm),
            fill: f(&self.fill),
        }
    }
}

/// Position errors shrink by 1/e in this many seconds.
const LOOP_SECONDS: f64 = 1.0;
/// Fastest deliberate change of the delay (seconds per second): 1.7 cents of pitch.
const MAX_SLEW: f64 = 1e-3;
/// Hard limit of the resampler's deviation from the measured clock ratio.
const MAX_DEVIATION: f64 = 3e-3;
/// Further off than this means a clock jumped. Fade and start again.
const RESYNC_SECONDS: f64 = 0.004;
/// Smallest reduction of the delay worth making.
const DEADBAND_SECONDS: f64 = 0.001;
/// Delay worth giving back at the next pause, and what counts as a pause.
const PAUSE_GAIN_SECONDS: f64 = 0.004;
const PAUSE_LEVEL: f32 = 0.002;
const PAUSE_SECONDS: f64 = 0.03;
/// Length of the mirrored tail played when data runs out.
const TAIL: usize = 240;
/// How long data must flow again after a gap before playback resumes.
const RECOVER_SECONDS: f64 = 0.01;
/// A stall this much longer than anything recent raises the delay only when it keeps happening.
const STALL_SECONDS: f64 = 0.02;
const STALLS_BEFORE_GROWTH: u32 = 3;
const WINDOW_BUCKETS: usize = 32;
/// Largest callback rendered in one go; longer ones are split.
const CHUNK: usize = 512;

/// Maximum over a sliding time window.
struct WindowMax {
    buckets: [f64; WINDOW_BUCKETS],
    i: usize,
    left: f64,
    bucket_seconds: f64,
}

impl WindowMax {
    fn new(window: f64) -> Self {
        let bucket_seconds = window / WINDOW_BUCKETS as f64;
        Self { buckets: [f64::NEG_INFINITY; WINDOW_BUCKETS], i: 0, left: bucket_seconds, bucket_seconds }
    }
    fn clear(&mut self) {
        self.buckets = [f64::NEG_INFINITY; WINDOW_BUCKETS];
        self.left = self.bucket_seconds;
    }
    fn push(&mut self, v: f64, dt: f64) -> f64 {
        self.left -= dt;
        if self.left <= 0.0 {
            self.i = (self.i + 1) % WINDOW_BUCKETS;
            self.buckets[self.i] = f64::NEG_INFINITY;
            self.left = self.bucket_seconds;
        }
        self.buckets[self.i] = self.buckets[self.i].max(v);
        self.max()
    }
    fn max(&self) -> f64 {
        self.buckets.iter().fold(f64::NEG_INFINITY, |a, &b| a.max(b))
    }
    fn window(&self) -> f64 {
        self.bucket_seconds * WINDOW_BUCKETS as f64
    }
}

pub struct Playout {
    ring: RingReader,
    clock: Arc<ClockCell>,
    shared: Arc<PlayoutShared>,
    cfg: PlayoutConfig,
    kernel: Kernel,
    rate: f64,
    dll: Dll,
    next_sample: f64,
    source: ClockPoint,
    epoch: u64,
    state: PlayoutState,
    /// Ring position of the next output frame.
    pos: f64,
    delay: f64,
    /// Where the delay is heading.
    goal: f64,
    need: WindowMax,
    /// `need` describes this epoch, so a restart does not have to measure again.
    known: bool,
    /// Largest `required` of the outage in progress, 0 if none.
    spike: f64,
    strikes: u32,
    strike_age: f64,
    primed: f64,
    quiet: f64,
    /// Fade gain and its change per frame.
    fade: f32,
    fade_step: f32,
    gain: f32,
    history: [f32; TAIL],
    tail_left: usize,
    scratch: Vec<f32>,
}

impl Playout {
    /// `source_rate` is the nominal rate of the playout ring.
    pub fn new(ring: RingReader, clock: Arc<ClockCell>, shared: Arc<PlayoutShared>, cfg: PlayoutConfig, info: &StreamInfo, source_rate: f64) -> Self {
        let ratio = source_rate / info.rate;
        let kernel = Kernel::new(ratio, 32);
        let window = if let DelayMode::Adaptive { window, .. } = cfg.delay { window } else { 10.0 };
        let scratch = vec![0.0; (CHUNK as f64 * ratio * 1.01) as usize + 2 * kernel.half() + 8];
        shared.state.store(0, Relaxed);
        Self {
            ring, clock, shared, cfg, kernel, rate: info.rate, dll: Dll::new(info.rate), next_sample: f64::NAN,
            source: ClockPoint::default(), epoch: 0, state: PlayoutState::Silent, pos: 0.0, delay: 0.0, goal: 0.0,
            need: WindowMax::new(window), known: false, spike: 0.0, strikes: 0, strike_age: 0.0, primed: 0.0, quiet: 0.0, fade: 0.0, fade_step: 0.0, gain: 0.0,
            history: [0.0; TAIL], tail_left: 0, scratch,
        }
    }

    fn start_fade(&mut self, up: bool) {
        let step = 1.0 / (self.cfg.fade * self.rate).max(1.0) as f32;
        self.fade_step = if up { step } else { -step };
    }

    fn silence(&mut self, state: PlayoutState) {
        self.state = state;
        self.fade = 0.0;
        self.fade_step = 0.0;
        self.primed = 0.0;
    }

    /// Continues `out` with a mirrored, fading copy of what was just played.
    fn tail(&mut self, out: &mut [f32]) {
        for o in out {
            if self.tail_left == 0 {
                *o = 0.0;
                continue;
            }
            let k = TAIL - self.tail_left;
            let g = 0.5 + 0.5 * (std::f32::consts::PI * (k as f32 + 1.0) / (TAIL as f32 + 1.0)).cos();
            *o = self.history[TAIL - 1 - k] * g;
            self.tail_left -= 1;
        }
    }

    /// Updates the sliding maximum of `required` and returns it.
    fn track_need(&mut self, required: f64, dt: f64, max: f64) -> f64 {
        self.strike_age += dt;
        if !self.known {
            return if required <= max { self.need.push(required, dt) } else { required };
        }
        if required > self.delay {
            // Not served. Judge the outage when it is over.
            self.spike = self.spike.max(required);
            return self.need.max();
        }
        if self.spike > 0.0 {
            let spike = std::mem::take(&mut self.spike);
            let small = spike - self.need.max() <= STALL_SECONDS;
            if !small {
                if self.strike_age > self.need.window() {
                    self.strikes = 0;
                }
                self.strikes += 1;
                self.strike_age = 0.0;
            }
            if small || self.strikes >= STALLS_BEFORE_GROWTH {
                self.need.push(spike.min(max), 0.0);
            }
        }
        self.need.push(required, dt)
    }

    fn render_chunk(&mut self, t: &BlockTime, out: &mut [f32]) {
        let n = out.len();
        let block = n as f64 / self.rate;

        // 1. Our own clock.
        if (t.sample_time - self.next_sample).abs() > 0.5 {
            self.dll.restart();
        }
        self.next_sample = t.sample_time + n as f64;
        self.dll.update(t.sample_time, t.host_time);
        let (play, play_end) = (self.dll.host(), self.dll.host() + n as f64 * self.dll.spf());

        // 2. The source's clock.
        if let Some(c) = self.clock.read() {
            self.source = c;
        }
        let src = self.source;
        let on = self.shared.enabled.load(Relaxed) && src.epoch != 0;
        if src.epoch != self.epoch && self.state != PlayoutState::Fading {
            if self.state == PlayoutState::Playing {
                self.shared.resyncs.fetch_add(1, Relaxed);
                self.state = PlayoutState::Fading;
                self.start_fade(false);
            } else {
                self.epoch = src.epoch;
                self.need.clear();
                (self.known, self.spike, self.strikes, self.goal) = (false, 0.0, 0, 0.0);
                self.silence(PlayoutState::Priming);
            }
        }
        if !on {
            match self.state {
                PlayoutState::Playing => {
                    self.state = PlayoutState::Fading;
                    self.start_fade(false);
                }
                PlayoutState::Priming => self.silence(PlayoutState::Silent),
                _ => {}
            }
        } else if self.state == PlayoutState::Silent {
            self.silence(PlayoutState::Priming);
        }

        // 3. How much delay did this callback need?
        let same = src.epoch == self.epoch && src.epoch != 0;
        // Audio after a break belongs to another input; do not play into it.
        let end = if same { self.ring.end() as f64 } else { (self.ring.end() as f64).min(src.start) };
        let reach = (self.kernel.half() + 1) as f64 * src.spf;
        // What this callback needs, and what one just before the engine finished would have needed.
        let now_required = play_end + reach - src.host_at(end);
        let worst_case = src.lag + (play_end - t.now) + reach;
        let required = if same { now_required.max(worst_case) } else { 0.0 };
        let (mut want, mut worst, mut limit) = (self.delay, required, 0.0);
        if same {
            match self.cfg.delay {
                DelayMode::Fixed(d) => (want, limit) = (d, d),
                DelayMode::Adaptive { margin, max, .. } => {
                    worst = self.track_need(required, block, max);
                    // Follow growth at once, but ignore small shrinking so the pitch stands still.
                    let goal = (worst + margin).min(max);
                    if goal > self.goal || goal < self.goal - DEADBAND_SECONDS {
                        self.goal = goal;
                    }
                    (want, limit) = (self.goal, max);
                }
            }
        }

        // 4. Start when enough audio is there.
        if self.state == PlayoutState::Priming {
            self.primed = if same && now_required <= limit { self.primed + block } else { 0.0 };
            let long_enough = self.primed >= if self.known { RECOVER_SECONDS } else { self.cfg.prime };
            if long_enough && now_required <= want {
                self.delay = want;
                self.pos = src.pos_at(play - self.delay);
                self.known = true;
                self.gain = self.shared.gain();
                self.quiet = 0.0;
                self.state = PlayoutState::Playing;
                self.start_fade(true);
            }
        }
        if matches!(self.state, PlayoutState::Silent | PlayoutState::Priming) {
            self.tail(out);
            self.report(worst, 0.0, out);
            return;
        }

        // 5. Steer. `target` is where we should be reading at the start of this block, and
        // `target_end` where the next block should start after this block's share of slewing.
        let mut step = src.spf.recip() * self.dll.spf();
        let base = step;
        if same {
            let slew = (want - self.delay).clamp(-MAX_SLEW * block, MAX_SLEW * block);
            let target = src.pos_at(play - self.delay);
            self.delay += slew;
            let target_end = src.pos_at(play_end - self.delay);
            let off = target - self.pos;
            step = (target_end - target) / n as f64 + off * block / LOOP_SECONDS / n as f64;
            step = step.clamp(base * (1.0 - MAX_DEVIATION), base * (1.0 + MAX_DEVIATION));
            if self.state == PlayoutState::Playing {
                let jumped = (off * src.spf).abs() > RESYNC_SECONDS;
                let pause = self.quiet > PAUSE_SECONDS && self.delay - want > PAUSE_GAIN_SECONDS;
                if jumped || pause {
                    self.shared.resyncs.fetch_add(1, Relaxed);
                    self.state = PlayoutState::Fading;
                    self.start_fade(false);
                }
            }
        }

        // 6. Render what exists.
        self.shared.fill.store(((end - self.pos) * src.spf).to_bits(), Relaxed);
        let have = ((end - self.kernel.half() as f64 - 1.0 - self.pos) / step).floor().clamp(0.0, n as f64) as usize;
        let (now, rest) = out.split_at_mut(have);
        if !now.is_empty() {
            let (first, count) = self.kernel.span(self.pos, step, now.len());
            let count = count.min(self.scratch.len());
            self.ring.read(first, &mut self.scratch[..count]);
            self.kernel.render(&self.scratch[..count], first, self.pos, step, now);
            self.pos += step * now.len() as f64;
            let gain = self.shared.gain();
            let smooth = 1.0 - (-1.0 / (0.01 * self.rate as f32)).exp();
            for o in now.iter_mut() {
                self.gain += (gain - self.gain) * smooth;
                self.fade = (self.fade + self.fade_step).clamp(0.0, 1.0);
                // Raised-cosine-like curve without trigonometry.
                *o *= self.gain * self.fade * self.fade * (3.0 - 2.0 * self.fade);
                *o = o.clamp(-1.0, 1.0);
            }
            let loudest = now.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            self.quiet = if loudest < PAUSE_LEVEL { self.quiet + block } else { 0.0 };
            let keep = have.min(TAIL);
            self.history.copy_within(keep.., 0);
            self.history[TAIL - keep..].copy_from_slice(&now[have - keep..]);
        }
        if !rest.is_empty() {
            // Late. Never wait, never repeat, never use anything but converted audio.
            if self.state == PlayoutState::Playing {
                self.shared.underruns.fetch_add(1, Relaxed);
            }
            self.tail_left = TAIL;
            self.tail(rest);
            self.silence(PlayoutState::Priming);
        } else if self.state == PlayoutState::Fading && self.fade == 0.0 {
            // Silent now: either stay so, or start again at the right place.
            let next = if on { PlayoutState::Priming } else { PlayoutState::Silent };
            self.tail_left = 0;
            self.silence(next);
            if same && on {
                self.primed = self.cfg.prime;
            }
        }
        self.report(worst, (step / (self.rate.recip() / src.rate.recip()) - 1.0) * 1e6, out);
    }

    fn report(&self, required: f64, ppm: f64, out: &[f32]) {
        let s = &self.shared;
        s.state.store(self.state as u32, Relaxed);
        s.delay.store(self.delay.to_bits(), Relaxed);
        s.required.store(required.to_bits(), Relaxed);
        s.ppm.store(ppm.to_bits(), Relaxed);
        let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        if peak > f32::from_bits(s.peak.load(Relaxed)) {
            s.peak.store(peak.to_bits(), Relaxed);
        }
    }
}

impl OutputSource for Playout {
    fn render(&mut self, t: &BlockTime, mono: &mut [f32]) {
        let mut t = *t;
        for part in mono.chunks_mut(CHUNK) {
            self.render_chunk(&t, part);
            t.sample_time += part.len() as f64;
            t.host_time += part.len() as f64 / self.rate;
        }
    }
}
