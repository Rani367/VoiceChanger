//! Quiet input must stay quiet: the voice model turns silence into hiss at -30 to -37 dBFS.

use super::spec::HOP48;
use serde::{Deserialize, Serialize};

/// Below this level the output is pushed down by 2 dB per dB.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Threshold {
    /// In dBFS.
    Fixed(f32),
    /// Found from the input while it runs, see [`Room`].
    Automatic,
}

fn decibels(mean_square: f32) -> f32 {
    10.0 * mean_square.max(1e-12).log10()
}

/// Opens at once and one frame early, waits 15 frames before it closes, and closes by 3 dB per frame: gaps
/// between words keep their natural background, and only real pauses go silent.
pub struct Gate {
    threshold: Threshold,
    room: Room,
    db: f32,
    hold: u32,
    last: f32,
}

const CLOSED: f32 = -80.0;
/// The lowest threshold, in dBFS. The reference scores were made here.
pub const LOWEST: f32 = -60.0;

impl Gate {
    pub fn new(threshold: Threshold) -> Self {
        Self { threshold, room: Room::new(), db: CLOSED, hold: 0, last: 10f32.powf(CLOSED / 20.0) }
    }
    /// Closed, and in a room it does not know.
    pub fn reset(&mut self) {
        *self = Self::new(self.threshold);
    }
    pub fn threshold(&self) -> f32 {
        match self.threshold {
            Threshold::Fixed(db) => db,
            Threshold::Automatic => self.room.threshold(),
        }
    }

    /// `power` is the mean square of the 10 ms input frames before, in and after the block `y`.
    pub fn run(&mut self, power: &[f32], y: &mut [f32]) {
        power[1..power.len() - 1].iter().for_each(|p| self.room.hear(decibels(*p)));
        let threshold = self.threshold();
        for (around, y) in power.windows(3).zip(y.as_chunks_mut::<HOP48>().0.iter_mut()) {
            let level = decibels(around.iter().copied().fold(0.0, f32::max));
            let wanted = (2.0 * (level - threshold)).clamp(CLOSED, 0.0);
            if wanted >= self.db {
                (self.db, self.hold) = (wanted, 15);
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.db = wanted.max(self.db - 3.0);
            }
            let (from, to) = (self.last, 10f32.powf(self.db / 20.0));
            y.iter_mut().enumerate().for_each(|(i, y)| *y *= from + (to - from) * ((i + 1) as f32 / HOP48 as f32));
            self.last = to;
        }
    }
}

/// Levels heard lately, as a histogram that forgets, to tell the noise of the room from speech.
struct Room {
    /// Weight per decibel, from -100 dBFS up.
    seen: [f32; Self::RANGE],
}

impl Room {
    const RANGE: usize = 101;
    /// Frames until a level counts only 1/e: 10 s.
    const MEMORY: f32 = 1000.0;

    fn new() -> Self {
        let mut seen = [0.0; Self::RANGE];
        // Half a second of a quiet room, until the real one is known.
        seen[Self::RANGE - 1 - 58] = 50.0;
        Self { seen }
    }
    fn hear(&mut self, db: f32) {
        self.seen.iter_mut().for_each(|w| *w *= 1.0 - 1.0 / Self::MEMORY);
        self.seen[(db + 100.0).clamp(0.0, 100.0).round() as usize] += 1.0;
    }
    /// The level that a share `part` of the time stays below.
    fn level(&self, part: f32) -> f32 {
        let mut left = part * self.seen.iter().sum::<f32>();
        let i = self.seen.iter().position(|w| {
            left -= w;
            left <= 0.0
        });
        i.unwrap_or(Self::RANGE - 1) as f32 - 100.0
    }
    /// 8 dB above the quietest tenth of the time, at least 20 dB below the loudest one.
    fn threshold(&self) -> f32 {
        (self.level(0.1) + 8.0).min(self.level(0.9) - 20.0).clamp(LOWEST, -38.0)
    }
}
