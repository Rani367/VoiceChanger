//! Small pieces shared by the effects: gains, smoothing, delay lines, noise and slow random movement.

use crate::RATE;

/// What a processor lets in. Drivers and networks can produce broken or absurd numbers, and a single one would live
/// for ever in a filter or an average.
pub fn sane(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-8.0, 8.0)
    } else {
        0.0
    }
}

pub fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Per-sample coefficient of a one-pole that covers 63% of a step in `ms`.
pub fn pull(ms: f32) -> f32 {
    1.0 - (-1000.0 / (ms.max(0.01) * RATE)).exp()
}

/// `from` at 0, `to` at 1, in equal ratios. For frequencies.
pub fn sweep(from: f32, to: f32, amount: f32) -> f32 {
    from * (to / from).powf(amount)
}

/// Lane-wise dot product: the compiler may not reorder a plain float sum, so this is what makes it fast.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 8];
    let ((a8, a_rest), (b8, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    for (x, y) in a8.iter().zip(b8) {
        for i in 0..8 {
            lanes[i] += x[i] * y[i];
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(x, y)| x * y).sum();
    lanes.iter().sum::<f32>() + rest
}

/// Moves to its target without a step, so that no change is heard as a click.
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    now: f32,
    target: f32,
    pull: f32,
}

impl Smooth {
    pub fn new(value: f32, ms: f32) -> Self {
        Self {
            now: value,
            target: value,
            pull: pull(ms),
        }
    }
    /// Ignores what is not a number: it could never be left again.
    pub fn set(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
        }
    }
    pub fn target(&self) -> f32 {
        self.target
    }
    pub fn now(&self) -> f32 {
        self.now
    }
    pub fn jump(&mut self) {
        self.now = self.target;
    }
    pub fn step(&mut self) -> f32 {
        let left = self.target - self.now;
        // Arrive for good, so that a neutral setting becomes exactly neutral.
        self.now = if left.abs() < 1e-5 {
            self.target
        } else {
            self.now + left * self.pull
        };
        self.now
    }
}

/// Follows a level quickly up and slowly down.
#[derive(Clone, Copy, Debug)]
pub struct Follower {
    up: f32,
    down: f32,
    pub value: f32,
}

impl Follower {
    pub fn new(attack_ms: f32, release_ms: f32) -> Self {
        Self {
            up: pull(attack_ms),
            down: pull(release_ms),
            value: 0.0,
        }
    }
    pub fn step(&mut self, level: f32) -> f32 {
        let pull = if level > self.value {
            self.up
        } else {
            self.down
        };
        self.value += (level - self.value) * pull;
        self.value
    }
}

/// The recent past of a signal.
#[derive(Clone, Debug)]
pub struct Delay {
    data: Box<[f32]>,
    head: usize,
}

impl Delay {
    /// `longest` is the largest delay that will be read, in samples.
    pub fn new(longest: usize) -> Self {
        Self {
            data: vec![0.0; (longest + 4).next_power_of_two()].into(),
            head: 0,
        }
    }
    pub fn push(&mut self, x: f32) {
        self.head = (self.head + 1) & (self.data.len() - 1);
        self.data[self.head] = x;
    }
    /// 0 is the newest sample.
    pub fn back(&self, samples: usize) -> f32 {
        self.data[self.head.wrapping_sub(samples) & (self.data.len() - 1)]
    }
    /// Between samples, by a 4-point Hermite curve. `samples` must be at least 1.
    pub fn read(&self, samples: f32) -> f32 {
        let whole = samples as usize;
        let t = samples - whole as f32;
        let (a, b, c, d) = (
            self.back(whole.saturating_sub(1)),
            self.back(whole),
            self.back(whole + 1),
            self.back(whole + 2),
        );
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    }
    pub fn clear(&mut self) {
        self.data.fill(0.0);
    }
}

/// White noise, uniform in -1..1. Repeatable, so that renders and tests are.
#[derive(Clone, Copy, Debug)]
pub struct Noise(u32);

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9) | 1)
    }
    pub fn step(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as i32 as f32 / 2_147_483_648.0
    }
}

/// Slow random movement in -1..1. A plain sine is what makes modulation sound like a toy.
#[derive(Clone, Copy, Debug)]
pub struct Wander {
    noise: Noise,
    from: f32,
    to: f32,
    phase: f32,
    rate: f32,
}

impl Wander {
    /// `hz` is how often it picks a new direction, `step_every` how many samples pass between calls.
    pub fn new(hz: f32, step_every: usize, seed: u32) -> Self {
        let mut noise = Noise::new(seed);
        Self {
            from: 0.0,
            to: noise.step(),
            noise,
            phase: 0.0,
            rate: hz * step_every as f32 / RATE,
        }
    }
    pub fn step(&mut self) -> f32 {
        self.phase += self.rate;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.from = self.to;
            self.to = self.noise.step();
        }
        let t = self.phase * self.phase * (3.0 - 2.0 * self.phase);
        self.from + (self.to - self.from) * t
    }
}
