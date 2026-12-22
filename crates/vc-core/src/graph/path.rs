//! A neural engine as a [`Stage`]: any engine block size behind the fixed hop of the graph, and
//! silence whenever the engine fails.

use super::slot::Stage;
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
    },
    time::Instant,
};
use vc_voice::{LiveEngine, Params, Quality, VoiceId};

/// Which engine a path contains: what must be equal for it to be used again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    pub quality: Quality,
    /// Block sizes above the usual one.
    pub step: usize,
}

/// What the control thread reads about the engine that runs.
#[derive(Default)]
pub struct EngineHealth {
    /// Computing time per block over the length of the block: smoothed, as `f32` bits.
    load: AtomicU32,
    /// Blocks that no engine had ready in time, since the start.
    misses: AtomicU64,
}

impl EngineHealth {
    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Relaxed))
    }
    pub fn misses(&self) -> u64 {
        self.misses.load(Relaxed)
    }
    fn measured(&self, load: f32) {
        self.load.store((self.load() + 0.1 * (load - self.load())).to_bits(), Relaxed);
    }
}

/// Length of the ramp at the start of a failed block.
const END: usize = 240;

pub struct Path {
    engine: Box<dyn LiveEngine>,
    pub spec: Spec,
    pub voice: VoiceId,
    health: Arc<EngineHealth>,
    /// Collects one engine block.
    x: Vec<f32>,
    y: Vec<f32>,
    /// Converted, waiting to be played.
    out: VecDeque<f32>,
    /// Zeros put in front, so that `out` never runs dry whatever the sizes.
    head: usize,
    last: f32,
    /// Misses of this engine that are already counted.
    missed: u64,
    /// The engine panicked or made invalid numbers. It is never called again: silence until there is
    /// another. Every engine has its own flag, because one that is just leaving may fail as well.
    pub failed: Arc<AtomicBool>,
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

impl Path {
    /// `engine` is warmed up and has its voice.
    pub fn new(engine: Box<dyn LiveEngine>, spec: Spec, voice: VoiceId, hop: usize, health: Arc<EngineHealth>) -> Self {
        let n = engine.block();
        let head = n - gcd(n, hop);
        let missed = engine.misses();
        let mut p = Self {
            engine, spec, voice, health, x: Vec::with_capacity(n), y: vec![0.0; n], out: VecDeque::with_capacity(2 * n + 2 * hop), head,
            last: 0.0, missed, failed: Arc::default(),
        };
        p.restart();
        p
    }

    pub fn into_engine(self) -> Option<Box<dyn LiveEngine>> {
        (!self.failed.load(Relaxed)).then_some(self.engine)
    }
    pub fn set_params(&mut self, p: Params) {
        if !self.failed.load(Relaxed) {
            self.engine.set_params(p);
        }
    }

    fn restart(&mut self) {
        self.x.clear();
        self.out.clear();
        self.out.extend(std::iter::repeat_n(0.0, self.head));
        self.last = 0.0;
    }

    fn convert(&mut self) {
        self.y.fill(0.0);
        let started = Instant::now();
        let fine = !self.failed.load(Relaxed) && catch_unwind(AssertUnwindSafe(|| self.engine.process(&self.x, &mut self.y))).is_ok() && self.y.iter().all(|v| v.is_finite());
        // An engine with threads of its own hands over at once: only it knows how busy it is.
        match self.engine.load() {
            Some(load) => self.health.load.store(load.to_bits(), Relaxed),
            None => self.health.measured(started.elapsed().as_secs_f32() * 48_000.0 / self.x.len() as f32),
        }
        let missed = self.engine.misses();
        self.health.misses.fetch_add(missed.saturating_sub(self.missed), Relaxed);
        MISSES.fetch_add(missed.saturating_sub(self.missed), Relaxed);
        self.missed = missed;
        if !fine {
            self.failed.store(true, Relaxed);
            // Let the last sample die away instead of cutting the wave, then silence.
            for (i, v) in self.y.iter_mut().enumerate() {
                *v = self.last * (1.0 - i as f32 / END as f32).max(0.0);
            }
        }
        self.last = self.y.last().copied().unwrap_or(0.0);
        self.out.extend(&self.y);
        self.x.clear();
    }
}

impl Stage for Path {
    fn run(&mut self, x: &[f32], y: &mut [f32]) {
        let (mut rest, n) = (x, self.y.len());
        while !rest.is_empty() {
            let (now, later) = rest.split_at(rest.len().min(n - self.x.len()));
            self.x.extend_from_slice(now);
            rest = later;
            if self.x.len() == n {
                self.convert();
            }
        }
        y.iter_mut().for_each(|v| *v = self.out.pop_front().unwrap_or(0.0));
    }
    fn latency(&self) -> usize {
        self.engine.latency() + self.head
    }
    fn reset(&mut self) {
        if !self.failed.load(Relaxed) && catch_unwind(AssertUnwindSafe(|| self.engine.reset())).is_err() {
            self.failed.store(true, Relaxed);
        }
        self.restart();
    }
}

pub static MISSES: AtomicU64 = AtomicU64::new(0);
