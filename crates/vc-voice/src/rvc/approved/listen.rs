//! First half of the approved engine: from microphone audio to what was said and at which pitch.

use super::{
    super::{
        dsp::{Decimator, LogMel, Scale, decode_rmvpe},
        live::Job,
        spec::*,
        stage::Chain,
    },
    spec::*,
};
use crate::{Result, VoiceError, runtime::Graph};
use std::{sync::Arc, time::Instant};

const FFT_HALF: usize = 512;

/// Sound for the pitch network, and its answer.
struct PitchJob {
    audio: Vec<f32>,
    hz: Vec<f32>,
    seconds: f32,
}

pub struct Listener {
    s: Setting,
    decimator: Decimator,
    /// 16 kHz, newest last.
    audio: Vec<f32>,
    front: Graph,
    content: Graph,
    /// Content features of the text window, one row per 20 ms.
    phone: Vec<f32>,
    prior: Arc<[f32]>,
    /// Samples that the input normalisation has seen, and how much of them it remembers after a block.
    count: f64,
    decay: f64,
    /// Hz of the last frames, 0 where unvoiced.
    hz: Vec<f32>,
    fresh: bool,
    pitch: Chain<PitchJob>,
    spare: Option<PitchJob>,
}

impl Listener {
    /// `prior` is the mean and mean square of the first layer on average speech.
    pub fn new(s: Setting, front: Graph, content: Graph, mut pitch: Graph, prior: Arc<[f32]>, on_thread: fn()) -> Result<Self> {
        let mut spectrum = LogMel::new(Scale::Htk);
        let find_pitch = move |j: &mut PitchJob| -> Result<()> {
            let started = Instant::now();
            spectrum.run(&j.audio, 0.0, pitch.input(0));
            pitch.run()?;
            decode_rmvpe(pitch.output(0), &mut j.hz);
            j.seconds = started.elapsed().as_secs_f32();
            Ok(())
        };
        let history = HOP16 * (s.block + s.look + 1).max(s.pitch_frames - 1) + FFT_HALF + TAIL;
        let mut listener = Self {
            decimator: Decimator::new(s.samples()),
            audio: vec![0.0; history],
            front, content,
            phone: vec![0.0; s.text / 2 * CONTENT],
            prior,
            count: 0.0,
            decay: (-0.01 * s.block as f64 / s.memory).exp(),
            hz: vec![0.0; s.text],
            fresh: true,
            pitch: Chain::new(on_thread, vec![("voice-pitch", Box::new(find_pitch))])?,
            spare: Some(PitchJob { audio: vec![0.0; LogMel::samples(s.pitch_frames)], hz: vec![0.0; s.pitch_frames], seconds: 0.0 }),
            s,
        };
        // Nobody tells this one when sound begins.
        listener.pitch.hurry();
        listener.reset();
        Ok(listener)
    }

    fn reset(&mut self) {
        self.decimator.reset();
        self.audio.fill(0.0);
        self.hz.fill(0.0);
        // As if one second of average speech had been heard.
        self.count = 3200.0;
        self.front.input(1).iter_mut().zip(&*self.prior).for_each(|(a, p)| *a = p * 3200.0);
        self.fresh = true;
    }

    pub fn run(&mut self, job: &mut Job) -> Result<()> {
        if job.restart {
            self.reset();
        }
        let block = HOP16 * self.s.block;
        self.audio.copy_within(block.., 0);
        let end = self.audio.len();
        self.decimator.push(&job.input, &mut self.audio[end - block..]);

        // Pitch and content do not depend on each other.
        let mut p = self.spare.take().ok_or_else(|| VoiceError::Internal("the pitch buffers are gone".into()))?;
        let known = p.audio.len() - (FFT_HALF - TAIL);
        // Zeros stand in for sound that does not exist yet.
        p.audio[..known].copy_from_slice(&self.audio[end - known..]);
        p.audio[known..].fill(0.0);
        self.pitch.start(p)?;
        let started = Instant::now();
        self.find_content()?;
        job.times.content = started.elapsed().as_secs_f32();
        let p = self.pitch.finish()?;
        job.times.pitch = p.seconds;
        self.hz.copy_within(self.s.block.., 0);
        // The frames at the edges of the network's window are poor.
        let good = &p.hz[3..self.s.pitch_frames - 1];
        let from = self.hz.len() - good.len();
        self.hz[from..].copy_from_slice(good);
        self.spare = Some(p);

        job.hz.copy_from_slice(&self.hz);
        job.sure.iter_mut().rev().zip(self.hz.iter().rev()).for_each(|(s, hz)| *s = (*hz > 0.0) as u8 as f32);
        // The silence after the newest sound stays in until the text encoder has seen it.
        let (heard, silence) = job.said.split_at_mut(self.phone.len());
        heard.copy_from_slice(&self.phone);
        silence.copy_from_slice(&self.content.output(0)[self.s.window / 2 * CONTENT..]);
        job.measure(&self.audio, self.s.look);
        Ok(())
    }

    /// Brings `phone` up to date. The rest of the content network's output belongs to the silence at its end.
    fn find_content(&mut self) -> Result<()> {
        let Setting { block, window, fresh, .. } = self.s;
        let new = block / 2;
        let audio = self.front.input(0);
        audio.copy_from_slice(&self.audio[self.audio.len() - audio.len()..]);
        let decay = self.decay as f32;
        self.front.input(1).iter_mut().for_each(|a| *a *= decay);
        self.count *= self.decay;
        self.front.input(2)[0] = self.count as f32;
        self.front.run()?;
        self.front.feed_back(1, 1);
        self.count += (32 * block) as f64;

        // The features of the block, one that the end of the sound has touched, and silence.
        let (heard, silence) = self.front.output(0).split_at((new + 1) * FEATURE);
        let feats = self.content.input(0);
        if self.fresh {
            feats.as_chunks_mut::<FEATURE>().0.iter_mut().for_each(|row| row.copy_from_slice(silence));
        }
        let end = window / 2 * FEATURE;
        feats.copy_within(new * FEATURE..end, 0);
        feats[end - new * FEATURE..end + FEATURE].copy_from_slice(heard);
        feats[end + FEATURE..].as_chunks_mut::<FEATURE>().0.iter_mut().for_each(|row| row.copy_from_slice(silence));
        self.content.run()?;

        let phone = &self.content.output(0)[..window / 2 * CONTENT];
        if self.fresh {
            let past = &phone[window / 4 * CONTENT..][..CONTENT];
            self.phone.as_chunks_mut::<CONTENT>().0.iter_mut().for_each(|row| row.copy_from_slice(past));
            self.fresh = false;
        }
        self.phone.copy_within(new * CONTENT.., 0);
        let (to, from) = (self.phone.len() - fresh / 2 * CONTENT, phone.len() - fresh / 2 * CONTENT);
        self.phone[to..].copy_from_slice(&phone[from..]);
        Ok(())
    }
}
