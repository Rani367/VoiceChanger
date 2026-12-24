//! First half of the engine: from microphone audio to what was said and at which pitch. `docs/engines/speed.md`
//! describes every step; `tools/ml/fast/engine.py` is the reference that the tests compare with.

use super::{
    dsp::{Decimator, LogMel, Scale, decode_fcpe},
    live::Job,
    spec::*,
};
use crate::{Result, runtime::Graph};
use std::{sync::Arc, time::Instant};

const FFT_HALF: usize = 512;
/// Noise that is added to the pitch network's input, below the level of recent speech. The network was trained on
/// noisy recordings and makes three times as many octave errors on clean ones.
pub const NOISE_FLOOR: f32 = 0.063_095_73;

/// One row of every cache, as `quiet.npz` has them.
pub struct Quiet {
    pub feats: Vec<f32>,
    pub phone: Vec<f32>,
    /// Keys and values: [layers, 2, 1, width].
    pub kv: Vec<f32>,
    pub text: Vec<f32>,
    pub flow: Vec<f32>,
    /// The same for the graph of the graphics processor: size and numbers of each state.
    pub states: Vec<(Vec<usize>, Vec<f32>)>,
}

/// Writes rows into some slots of keys or values, kept as [layers, 2, slots, width].
fn put_rows(kept: &mut [f32], slots: usize, at: usize, from: &[f32], from_slots: usize, from_at: usize, count: usize) {
    for (kept, from) in kept.chunks_exact_mut(slots * CONTENT).zip(from.chunks_exact(from_slots * CONTENT)) {
        kept[at * CONTENT..][..count * CONTENT].copy_from_slice(&from[from_at * CONTENT..][..count * CONTENT]);
    }
}

/// Repeats every row of [layers, 2, 1, width] `slots` times.
pub fn repeat_rows(rows: &[f32], width: usize, slots: usize) -> Vec<f32> {
    rows.chunks_exact(width).flat_map(|r| std::iter::repeat_n(r, slots).flatten().copied()).collect()
}

/// The content network with what it remembers.
pub struct Content {
    graph: Graph,
    /// Slots that the next keys and values overwrite: among the finished tokens and among the middle ones.
    at: [usize; 2],
    start: ([usize; 2], Vec<f32>, Vec<f32>),
}

impl Content {
    pub fn new(graph: Graph, s: &Size, quiet: &Quiet) -> Self {
        let kept = |slots| repeat_rows(&quiet.kv, CONTENT, slots);
        Self { graph, at: [0; 2], start: ([0; 2], kept(s.finished), kept(s.second - s.newest - s.block / 2)) }
    }
}

/// What the first half remembers from block to block, apart from the networks' inputs.
#[derive(Clone)]
struct Memory {
    decimator: Decimator,
    /// 16 kHz, newest last.
    audio: Vec<f32>,
    /// First-layer features, one row per token.
    feats: Vec<f32>,
    /// Content features, one row per token.
    phone: Vec<f32>,
    /// Hz of the last frames, 0 where unvoiced.
    hz: Vec<f32>,
    /// Sums of the first layer for the input normalisation, and the samples in them.
    sums: Vec<f32>,
    count: f64,
    /// Loudness of recent speech.
    level: f32,
    /// Frames of silence so far.
    still: usize,
}

pub struct Listener {
    s: Size,
    front: Graph,
    pitch: Graph,
    /// `None`: the graph that speaks does this part too.
    content: Option<Content>,
    spectrum: LogMel,
    now: Memory,
    start: Memory,
    /// Sound for the pitch network, and its answer.
    window: Vec<f32>,
    found: Vec<f32>,
    /// Share of the input normalisation that is left after a block.
    decay: f64,
    /// Mean square below which a frame is silence, and frames of it after which the engine stands still.
    silence: f32,
    hold: usize,
}

pub struct Nets {
    pub front: Graph,
    pub pitch: Graph,
    pub content: Option<Content>,
}

impl Listener {
    /// `prior` is the mean and mean square of the first layer on average speech, `silence` a level in dBFS.
    pub fn new(s: Size, spec: &Spec, nets: Nets, quiet: &Quiet, prior: &Arc<[f32]>, silence: f32) -> Self {
        let start = Memory {
            decimator: Decimator::new(s.samples()),
            audio: vec![0.0; HOP16 * (s.block + s.look + 1).max(s.pitch - 1) + FFT_HALF + TAIL],
            feats: quiet.feats.repeat(REACH + s.second),
            phone: quiet.phone.repeat(s.second),
            hz: vec![0.0; s.remembered()],
            // As if one second of average speech had been heard.
            sums: prior.iter().map(|p| p * 3200.0).collect(),
            count: 3200.0,
            level: 0.0,
            still: 0,
        };
        Self {
            front: nets.front, pitch: nets.pitch, content: nets.content,
            spectrum: LogMel::new(Scale::Slaney),
            now: start.clone(), start,
            window: vec![0.0; LogMel::samples(s.pitch)],
            found: vec![0.0; s.pitch],
            decay: (-0.01 * s.block as f64 / spec.memory).exp(),
            silence: 10f32.powf(silence / 10.0),
            hold: spec.hold,
            s,
        }
    }

    pub fn run(&mut self, job: &mut Job) -> Result<()> {
        if job.restart {
            self.restart();
        }
        let block = HOP16 * self.s.block;
        let m = &mut self.now;
        m.audio.copy_within(block.., 0);
        let end = m.audio.len();
        m.decimator.push(&job.input, &mut m.audio[end - block..]);

        let newest = m.audio[end - block - HOP16..].as_chunks::<HOP16>().0;
        let loudest = newest.iter().map(|x| x.iter().map(|x| x * x).sum::<f32>() / HOP16 as f32).fold(0.0, f32::max);
        m.still = if loudest > self.silence { 0 } else { (m.still + self.s.block).min(1 << 20) };
        job.still = m.still >= self.hold;
        if job.still {
            (job.times.pitch, job.times.content) = (0.0, 0.0);
            job.sure.fill(0.0);
        } else {
            let started = Instant::now();
            self.find_pitch(job)?;
            let found = Instant::now();
            self.find_content(job)?;
            job.measure(&self.now.audio, self.s.look);
            (job.times.pitch, job.times.content) = ((found - started).as_secs_f32(), found.elapsed().as_secs_f32());
        }
        if job.keep {
            self.keep();
        }
        Ok(())
    }

    fn restart(&mut self) {
        let (now, start) = (&mut self.now, &self.start);
        now.decimator.copy_from(&start.decimator);
        for (a, b) in [(&mut now.audio, &start.audio), (&mut now.feats, &start.feats), (&mut now.phone, &start.phone), (&mut now.hz, &start.hz), (&mut now.sums, &start.sums)] {
            a.copy_from_slice(b);
        }
        (now.count, now.level, now.still) = (start.count, start.level, start.still);
        if let Some(c) = &mut self.content {
            c.at = c.start.0;
            c.graph.input(1).copy_from_slice(&c.start.1);
            c.graph.input(2).copy_from_slice(&c.start.2);
        }
    }

    fn keep(&mut self) {
        self.start = self.now.clone();
        if let Some(c) = &mut self.content {
            c.start.0 = c.at;
            c.start.1.copy_from_slice(c.graph.input(1));
            c.start.2.copy_from_slice(c.graph.input(2));
        }
    }

    fn find_pitch(&mut self, job: &mut Job) -> Result<()> {
        let m = &mut self.now;
        let known = self.window.len() - (FFT_HALF - TAIL);
        // Zeros stand in for sound that does not exist yet.
        self.window[..known].copy_from_slice(&m.audio[m.audio.len() - known..]);
        self.window[known..].fill(0.0);
        let rms = (self.window.iter().map(|x| x * x).sum::<f32>() / self.window.len() as f32).sqrt();
        m.level = rms.max(0.97 * m.level);
        self.spectrum.run(&self.window, m.level * NOISE_FLOOR, self.pitch.input(0));
        self.pitch.run()?;
        decode_fcpe(self.pitch.output(0), &mut self.found);
        m.hz.copy_within(self.s.block.., 0);
        // The frames at the edges of the network's window are poor.
        let good = &self.found[3..self.s.pitch - 1];
        let from = m.hz.len() - good.len();
        m.hz[from..].copy_from_slice(good);
        job.hz.copy_from_slice(&m.hz);
        let rows = &self.pitch.output(0).as_chunks::<BINS>().0[..self.s.pitch - 1];
        job.sure.iter_mut().rev().zip(rows.iter().rev()).for_each(|(s, row)| *s = row.iter().copied().fold(0.0, f32::max));
        Ok(())
    }

    fn find_content(&mut self, job: &mut Job) -> Result<()> {
        let Size { block, newest, second, silent, finished, .. } = self.s;
        let (m, step) = (&mut self.now, block / 2);
        let audio = self.front.input(0);
        audio.copy_from_slice(&m.audio[m.audio.len() - audio.len()..]);
        let decay = self.decay as f32;
        self.front.input(1).iter_mut().zip(&m.sums).for_each(|(a, s)| *a = s * decay);
        m.count *= self.decay;
        self.front.input(2)[0] = m.count as f32;
        self.front.run()?;
        m.sums.copy_from_slice(self.front.output(1));
        m.count += (32 * block) as f64;

        // The tokens of the block, one that the end of the sound has touched, and silence.
        let (heard, rest) = self.front.output(0).split_at(step * FEATURE);
        let (edge, silence) = rest.split_at(FEATURE);
        m.feats.copy_within(step * FEATURE.., 0);
        let at = m.feats.len() - heard.len();
        m.feats[at..].copy_from_slice(heard);
        let feats = self.content.as_mut().map_or(&mut job.said[..], |c| c.graph.input(0));
        let (past, ahead) = feats.split_at_mut(m.feats.len());
        past.copy_from_slice(&m.feats);
        ahead.as_chunks_mut::<FEATURE>().0.iter_mut().enumerate().for_each(|(i, row)| row.copy_from_slice(if i == 0 { edge } else { silence }));

        let Some(c) = &mut self.content else { return Ok(()) };
        c.graph.run()?;
        let middle = second - newest - step;
        let (inputs, fresh) = c.graph.input_and_output(1, 1);
        put_rows(inputs, finished, c.at[0], fresh, 2 * step, 0, step);
        let (inputs, fresh) = c.graph.input_and_output(2, 1);
        put_rows(inputs, middle, c.at[1], fresh, 2 * step, step, step);
        c.at = [(c.at[0] + step) % finished, (c.at[1] + step) % middle];

        // Tokens of a certain age get their last value, the newest ones their first.
        let (last, rest) = c.graph.output(0).split_at(step * CONTENT);
        let (new, silence) = rest.split_at(newest * CONTENT);
        m.phone.copy_within(step * CONTENT.., 0);
        m.phone[..last.len()].copy_from_slice(last);
        let at = m.phone.len() - new.len();
        m.phone[at..].copy_from_slice(new);
        let (known, ahead) = job.said.split_at_mut(m.phone.len());
        known.copy_from_slice(&m.phone);
        debug_assert_eq!(ahead.len(), silent * CONTENT);
        ahead.copy_from_slice(silence);
        Ok(())
    }
}
