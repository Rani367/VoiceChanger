//! Second half of the engine: from what was said to the new voice.

use super::{
    Controls, Job, Melody,
    dsp::{Noise, coarse, excitation, fade_in},
    gate::{Gate, Threshold},
    spec::*,
};
use crate::{Result, runtime::Graph};
use std::time::Instant;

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
}

/// Middle of the speaker's own melody: the mean of the logarithm of the pitch over the last voiced seconds.
#[derive(Default)]
struct Middle {
    log: f32,
    heard: f32,
}

impl Middle {
    /// Voiced frames until a frame counts only 1/e: 5 s.
    const MEMORY: f32 = 500.0;
    fn hear(&mut self, hz: f32) {
        if hz > 0.0 {
            self.heard = (self.heard + 1.0).min(Self::MEMORY);
            self.log += (hz.ln() - self.log) / self.heard;
        }
    }
}

pub struct Speaker {
    s: Setting,
    latent: Graph,
    decoder: Graph,
    noise: Noise,
    /// One value per output sample that is computed, so that a sample keeps its noise when it is computed again.
    breath: Vec<f32>,
    /// Hz of the new voice over the text window.
    hz: Vec<f32>,
    /// Of the excitation at the first frame that is decoded, in cycles.
    phase: f64,
    /// What the last block already said about the start of this one.
    tail: Vec<f32>,
    rise: Vec<f32>,
    gate: Gate,
    glide: Glide,
    middle: Middle,
}

impl Speaker {
    pub fn new(s: Setting, mut latent: Graph, mut decoder: Graph, noise: Noise, gate: Threshold) -> Self {
        let frames = latent.input_i64(1).len();
        latent.input_i64(4)[0] = (frames - WARM - s.block - s.look - 2 * PAD) as i64;
        decoder.input_i64(4)[0] = s.block as i64;
        let fade = s.fade * HOP48;
        Self {
            latent, decoder, noise,
            breath: vec![0.0; (s.block + s.look) * HOP48],
            hz: vec![0.0; s.text],
            phase: 0.0,
            tail: vec![0.0; fade],
            rise: fade_in(fade),
            gate: Gate::new(gate),
            glide: Glide::new(s.glide),
            middle: Middle::default(),
            s,
        }
    }

    fn reset(&mut self) {
        self.latent.input(3).fill(0.0);
        self.decoder.input(3).fill(0.0);
        self.breath.fill(0.0);
        self.tail.fill(0.0);
        self.phase = 0.0;
        self.gate.reset();
        self.middle = Middle::default();
    }

    pub fn run(&mut self, job: &mut Job) -> Result<()> {
        if job.restart {
            self.reset();
        }
        self.glide.aim(&job.controls, job.restart);
        let started = Instant::now();
        self.find_latent(job)?;
        let found = Instant::now();
        self.decode()?;
        self.glide.advance(self.s.block);
        self.join(job);
        job.times.latent = (found - started).as_secs_f32();
        job.times.decoder = found.elapsed().as_secs_f32();
        job.times.whole = job.started.elapsed().as_secs_f32();
        job.threshold = self.gate.threshold();
        Ok(())
    }

    /// The pitch of the new voice, and the latent frames of the block and its lookahead.
    fn find_latent(&mut self, job: &Job) -> Result<()> {
        let Setting { block, look, text, .. } = self.s;
        let ahead = text - block - look;
        job.hz[text - block..].iter().for_each(|hz| self.middle.hear(*hz));
        let middle = (self.middle.heard > 0.0).then_some(self.middle.log);
        for (i, (new, old)) in self.hz.iter_mut().zip(&job.hz).enumerate() {
            // The past is heard as if it had always been spoken this way; a change starts with this block.
            let frame = if i < ahead { block } else { i - ahead + 1 };
            *new = self.glide.melody(frame).apply(*old, middle);
        }

        let phone = self.latent.input(0);
        for (twice, row) in phone.as_chunks_mut::<{ 2 * CONTENT }>().0.iter_mut().zip(job.phone.as_chunks::<CONTENT>().0.iter()) {
            twice[..CONTENT].copy_from_slice(row);
            twice[CONTENT..].copy_from_slice(row);
        }
        let pitch = self.latent.input_i64(1);
        pitch.fill(1);
        pitch.iter_mut().zip(&self.hz).for_each(|(p, hz)| *p = coarse(*hz));
        self.glide.write_voice(block, self.latent.input(2));
        // Noise belongs to absolute frames, so a frame keeps its noise when it is computed again. The silent
        // frames at the end get none.
        let (noise, scale) = (self.latent.input(3), self.s.noise);
        let columns = noise.len() / LATENT;
        let known = columns - 2 * PAD;
        for row in noise.chunks_exact_mut(columns) {
            row.copy_within(block..known, 0);
            self.noise.fill(&mut row[known - block..known]);
            row[known - block..known].iter_mut().for_each(|n| *n *= scale);
        }
        self.latent.run()
    }

    fn decode(&mut self) -> Result<()> {
        let Setting { block, look, text, .. } = self.s;
        let new = block * HOP48;
        self.breath.copy_within(new.., 0);
        let at = self.breath.len() - new;
        self.noise.fill(&mut self.breath[at..]);
        self.phase = excitation(&self.hz[text - block - look..], self.phase, &self.breath, self.decoder.input(1), block);
        let z = self.decoder.input(0);
        z.copy_from_slice(&self.latent.output(0)[..z.len()]);
        self.decoder.input(2).copy_from_slice(self.latent.input(2));
        self.decoder.run()?;
        self.decoder.feed_back(1, 3);
        Ok(())
    }

    /// Blends the start of the block with what the last one said about it, and keeps silence silent.
    fn join(&mut self, job: &mut Job) {
        let (block, rest) = self.decoder.output(0).split_at(job.output.len());
        job.output.copy_from_slice(block);
        for ((y, old), up) in job.output.iter_mut().zip(&self.tail).zip(&self.rise) {
            *y = *y * up + old * (1.0 - up);
        }
        self.tail.iter_mut().zip(rest).for_each(|(t, y)| *t = *y);
        self.gate.run(&job.power, &mut job.output);
    }
}
