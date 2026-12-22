//! Second half of the engine: from what was said to the new voice.

use super::{
    controls::{Glide, Middle},
    dsp::{Noise, Place, coarse, excitation},
    gate::{Gate, Threshold},
    listen::{Quiet, repeat_rows},
    live::Job,
    spec::*,
};
use crate::{Result, runtime::Graph};
use std::time::Instant;

/// The networks that make the sound: on the processor latent and decoder, on the graphics processor one graph for
/// everything after the first layer, with its memory inside.
pub struct Body {
    pub first: Graph,
    pub decoder: Option<Graph>,
}

// Inputs that both forms have at the same place.
const PITCH: usize = 1;
const VOICE_IN: usize = 2;
const NOISE: usize = 3;

/// What the second half remembers from block to block, apart from the networks' inputs.
#[derive(Clone)]
struct Memory {
    /// Latent noise as [`LATENT`] rows of block and lookahead.
    noise: Vec<f32>,
    /// One value per output sample that is computed, so that a sample keeps its noise when it is computed again.
    breath: Vec<f32>,
    /// Of the excitation at the first frame that is decoded, in cycles.
    phase: f64,
    /// Frames that the text encoder has seen, as far as it looks back.
    seen: usize,
    middle: Middle,
    /// Where the source of the noise stands.
    source: Place,
}

pub struct Speaker {
    s: Size,
    body: Body,
    now: Memory,
    start: Memory,
    /// What the latent and the decoder network carry, at the start of a stream.
    start_inputs: [Vec<f32>; 3],
    source: Noise,
    scale: f32,
    /// Hz of the new voice.
    hz: Vec<f32>,
    gate: Gate,
    glide: Glide,
}

impl Speaker {
    pub fn new(s: Size, spec: &Spec, mut body: Body, quiet: &Quiet, noise: Noise, gate: Threshold) -> Self {
        let mut start_inputs = [vec![], vec![], vec![]];
        match body.decoder {
            Some(_) => start_inputs = [repeat_rows(&quiet.text, LATENT, s.text), quiet.flow.clone(), vec![0.0; spec.context]],
            None => quiet.states.iter().enumerate().for_each(|(i, (shape, row))| body.first.set_start(i, shape, row)),
        }
        let played = s.block + s.look;
        // The networks were tuned for a stream that begins with half a second of silence.
        let start = Memory { noise: vec![0.0; LATENT * played], breath: vec![0.0; played * HOP48], phase: 0.0, seen: 50, middle: Middle::default(), source: noise.place() };
        Self {
            body, start_inputs, scale: spec.noise, source: noise,
            now: start.clone(), start,
            hz: vec![0.0; s.remembered()],
            gate: Gate::new(gate),
            glide: Glide::new(spec.glide),
            s,
        }
    }

    pub fn run(&mut self, job: &mut Job) -> Result<()> {
        if job.restart {
            self.restart();
        }
        let started = Instant::now();
        self.glide.aim(&job.controls, job.restart);
        self.make_noise();
        if job.still {
            job.output.fill(0.0);
            (job.times.latent, job.times.decoder) = (0.0, 0.0);
        } else {
            self.speak(job, started)?;
        }
        self.glide.advance(self.s.block);
        if job.keep {
            self.keep();
        }
        job.threshold = self.gate.threshold();
        job.times.whole = job.started.elapsed().as_secs_f32();
        Ok(())
    }

    fn restart(&mut self) {
        let (now, start) = (&mut self.now, &self.start);
        now.noise.copy_from_slice(&start.noise);
        now.breath.copy_from_slice(&start.breath);
        (now.phase, now.seen, now.middle) = (start.phase, start.seen, start.middle.clone());
        self.source.go_to(start.source);
        let [text, flow, context] = &self.start_inputs;
        match &mut self.body {
            Body { first, decoder: Some(decoder) } => {
                first.input(4).copy_from_slice(text);
                first.input(5).copy_from_slice(flow);
                decoder.input(3).copy_from_slice(context);
            }
            Body { first, decoder: None } => first.start_over(),
        }
        self.gate.reset();
    }

    fn keep(&mut self) {
        self.start = Memory { source: self.source.place(), ..self.now.clone() };
        let [text, flow, context] = &mut self.start_inputs;
        match &mut self.body {
            Body { first, decoder: Some(decoder) } => {
                text.copy_from_slice(first.input(4));
                flow.copy_from_slice(first.input(5));
                context.copy_from_slice(decoder.input(3));
            }
            Body { first, decoder: None } => first.start_from_here(),
        }
    }

    /// Noise belongs to absolute frames, so a frame keeps its noise when it is computed again.
    fn make_noise(&mut self) {
        let (block, m) = (self.s.block, &mut self.now);
        for row in m.noise.chunks_exact_mut(block + self.s.look) {
            row.copy_within(block.., 0);
            let at = row.len() - block;
            self.source.fill(&mut row[at..]);
        }
        m.breath.copy_within(block * HOP48.., 0);
        let at = m.breath.len() - block * HOP48;
        self.source.fill(&mut m.breath[at..]);
    }

    fn speak(&mut self, job: &mut Job, started: Instant) -> Result<()> {
        let Size { block, look, text, .. } = self.s;
        let (m, played) = (&mut self.now, block + look);
        job.hz[job.hz.len() - block..].iter().for_each(|hz| m.middle.hear(*hz));
        self.glide.sing(&job.hz, &m.middle, block, played, &mut self.hz);

        let Body { first, decoder } = &mut self.body;
        let tokens = first.input_i64(PITCH);
        // Silence after the newest sound.
        tokens.fill(1);
        tokens.iter_mut().zip(&self.hz).for_each(|(p, hz)| *p = coarse(*hz));
        self.glide.write_voice(block, first.input(VOICE_IN));
        // The silent frames at the end get no noise.
        let columns = played + self.s.quiet;
        for (row, noise) in first.input(NOISE).chunks_exact_mut(columns).zip(m.noise.chunks_exact(played)) {
            row[..played].iter_mut().zip(noise).for_each(|(y, n)| *y = n * self.scale);
        }
        let hz = &self.hz[self.hz.len() - played..];
        let seen = m.seen as f32;
        m.seen = (m.seen + block).min(text);

        if let Some(decoder) = decoder {
            for (twice, row) in first.input(0).as_chunks_mut::<{ 2 * CONTENT }>().0.iter_mut().zip(job.said.as_chunks::<CONTENT>().0.iter()) {
                twice[..CONTENT].copy_from_slice(row);
                twice[CONTENT..].copy_from_slice(row);
            }
            first.input(6)[0] = seen;
            first.run()?;
            first.feed_back(1, 4);
            first.feed_back(2, 5);
            let found = Instant::now();
            decoder.input(0).copy_from_slice(first.output(0));
            m.phase = excitation(hz, m.phase, &m.breath, decoder.input(1), block);
            decoder.input(2).copy_from_slice(first.input(VOICE_IN));
            decoder.run()?;
            decoder.feed_back(1, 3);
            job.output.copy_from_slice(decoder.output(0));
            (job.times.latent, job.times.decoder) = ((found - started).as_secs_f32(), found.elapsed().as_secs_f32());
        } else {
            first.input(0).copy_from_slice(&job.said);
            m.phase = excitation(hz, m.phase, &m.breath, first.input(4), block);
            first.input(5)[0] = seen;
            first.run()?;
            job.output.copy_from_slice(first.output(0));
            (job.times.latent, job.times.decoder) = (0.0, started.elapsed().as_secs_f32());
        }
        job.check_sound()?;
        self.gate.run(&job.power, &mut job.output);
        Ok(())
    }
}
