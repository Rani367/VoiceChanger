//! What a user can change while speaking, and how a change arrives without a jump.

use super::spec::VOICE;
use crate::Params;

/// How the pitch of the speaker becomes the pitch of the voice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Melody {
    /// Natural logarithm of the pitch factor.
    pub shift: f32,
    /// Factor on the distance from the middle of the speaker's melody.
    pub range: f32,
}

impl Melody {
    /// More than four octaves is no pitch of a voice, and what is not a number counts as no change: it would stay in
    /// the memory of the networks as full volume.
    pub fn of(p: Params) -> Self {
        let sane = |x: f32, most: f32| if x.is_nan() { 0.0 } else { x.clamp(-most, most) };
        Self { shift: sane(p.semitones, 48.0) / 12.0 * std::f32::consts::LN_2, range: 1.0 + sane(p.expression, 1.0) }
    }
    fn toward(&self, to: &Self, share: f32) -> Self {
        Self { shift: self.shift + (to.shift - self.shift) * share, range: self.range + (to.range - self.range) * share }
    }
    /// `middle` is the logarithm of a pitch, if one is known. Unvoiced stays 0.
    pub fn apply(&self, hz: f32, middle: Option<f32>) -> f32 {
        match middle {
            _ if hz <= 0.0 => 0.0,
            Some(m) if self.range != 1.0 => (m + (hz.ln() - m) * self.range + self.shift).exp().clamp(20.0, 2000.0),
            _ => (hz * self.shift.exp()).clamp(20.0, 2000.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub voice: [f32; VOICE],
    pub melody: Melody,
}

impl Default for Controls {
    fn default() -> Self {
        Self { voice: [0.0; VOICE], melody: Melody::of(Params::default()) }
    }
}

impl Controls {
    fn approach(&mut self, to: &Self, share: f32) {
        self.voice.iter_mut().zip(&to.voice).for_each(|(a, b)| *a += (b - *a) * share);
        self.melody = self.melody.toward(&to.melody, share);
    }
}

/// Changes of the controls, spread over a few frames.
pub struct Glide {
    from: Controls,
    to: Controls,
    /// Frames since the last change, up to `length`.
    at: usize,
    length: usize,
}

impl Glide {
    pub fn new(length: usize) -> Self {
        Self { from: Controls::default(), to: Controls::default(), at: length, length }
    }
    /// Share of the change that is done after `frames` more frames.
    fn share(&self, frames: usize) -> f32 {
        if self.length == 0 { 1.0 } else { ((self.at + frames) as f32 / self.length as f32).min(1.0) }
    }
    pub fn aim(&mut self, to: &Controls, at_once: bool) {
        if self.to != *to {
            let share = self.share(0);
            self.from.approach(&self.to, share);
            self.to = *to;
            self.at = 0;
        }
        if at_once {
            self.at = self.length;
        }
    }
    pub fn advance(&mut self, frames: usize) {
        self.at = (self.at + frames).min(self.length);
    }
    pub fn melody(&self, frames: usize) -> Melody {
        let share = self.share(frames);
        if share == 1.0 { self.to.melody } else { self.from.melody.toward(&self.to.melody, share) }
    }
    pub fn write_voice(&self, frames: usize, out: &mut [f32]) {
        let share = self.share(frames);
        for ((y, a), b) in out.iter_mut().zip(&self.from.voice).zip(&self.to.voice) {
            *y = if share == 1.0 { *b } else { a + (b - a) * share };
        }
    }

    /// Pitch of the new voice from the pitch of the speaker. The last `ahead` frames are the block that is about
    /// to leave and what follows it. The past is heard as if it had always been spoken this way.
    pub fn sing(&self, hz: &[f32], middle: &Middle, block: usize, ahead: usize, out: &mut [f32]) {
        let past = hz.len() - ahead;
        for (i, (new, old)) in out.iter_mut().zip(hz).enumerate() {
            let frame = if i < past { block } else { i - past + 1 };
            *new = self.melody(frame).apply(*old, middle.log());
        }
    }
}

/// Middle of the speaker's own melody: the mean of the logarithm of the pitch over the last voiced seconds.
#[derive(Clone, Default)]
pub struct Middle {
    log: f32,
    heard: f32,
}

impl Middle {
    /// Voiced frames until a frame counts only 1/e: 5 s.
    const MEMORY: f32 = 500.0;
    pub fn hear(&mut self, hz: f32) {
        if hz > 0.0 {
            self.heard = (self.heard + 1.0).min(Self::MEMORY);
            self.log += (hz.ln() - self.log) / self.heard;
        }
    }
    fn log(&self) -> Option<f32> {
        (self.heard > 0.0).then_some(self.log)
    }
}
