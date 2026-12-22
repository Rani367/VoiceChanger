use super::{
    AHEAD, BACK, CLIP, ENCODED, FRAMES, Files, FileVoice, LARGEST, MARGIN, MELS, PROMPT, Role, SECOND_24K, SEEN, SILENCE, STEPS, TOKEN, VOCODED,
    dsp::{PLAIN, Resampler, SHARP, levels, loudest, noise, quiet, resample, voice_mel, without_rumble},
    spec::shape,
    voice::ten_seconds,
};
use crate::{Converted, FileEngine, Params, Result, Voice, VoiceError, runtime::Graph, sane};
use std::{ops::ControlFlow, sync::Arc};

/// The result's sample rate, the one of the rest of the app.
const RATE: u32 = 48000;
/// Of the frames that hold silence: the logarithm of the smallest value a mel spectrum has.
const SILENT: f32 = -11.512_925;
/// Windows of the tokenizer overlap by this many tokens at each end, because its guesses are worse there.
const SEAM: usize = 25;
/// Share of the work that is done before the first pass.
const LISTENING: f32 = 0.08;
/// Tokens of silence before the recording, cut from the result: the first frames still echo the voice's clip.
const LEAD: usize = 5;

/// Bands by frames, as the networks want it, from rows of one frame each.
fn columns<'a>(rows: impl Iterator<Item = &'a [f32; MELS]>, frames: usize, out: &mut [f32]) {
    for (i, row) in rows.enumerate() {
        (0..MELS).for_each(|b| out[b * frames + i] = row[b]);
    }
}

/// Turns recordings into tokens and timbres.
pub struct Ear {
    tokenizer: Graph,
    timbre: Option<Graph>,
}

impl Ear {
    /// Tokens of a whole recording at 16 kHz, `x.len() / 640` rounded up, without the silence gate.
    fn tokens(&mut self, x: &[f32], mut progress: impl FnMut(f32) -> Result<()>) -> Result<Vec<i64>> {
        let (n, top) = (x.len().div_ceil(TOKEN), loudest(x));
        let mut tokens = Vec::with_capacity(n);
        while tokens.len() < n {
            // The seam lies in the middle of the overlap. The first window starts at the start.
            let start = tokens.len().saturating_sub(SEAM);
            let window = &x[start * TOKEN..x.len().min((start + PROMPT) * TOKEN)];
            let input = self.tokenizer.input(0);
            input[..window.len()].copy_from_slice(window);
            input[window.len()..].fill(0.0);
            self.tokenizer.input(1)[0] = top;
            self.tokenizer.run()?;
            let end = if start + PROMPT >= n { n } else { start + PROMPT - SEAM };
            let found = &self.tokenizer.output(0)[tokens.len() - start..end - start];
            tokens.extend(found.iter().map(|t| *t as i64));
            progress(end as f32 / n as f32)?;
        }
        Ok(tokens)
    }

    /// The timbre of up to ten seconds of speech at 16 kHz, repeated if it is shorter.
    pub fn timbre(&mut self, x: &[f32]) -> Result<Vec<f32>> {
        let net = self.timbre.as_mut().ok_or_else(|| VoiceError::Internal("this ear knows no timbres".into()))?;
        let end = x.len().min(PROMPT * TOKEN);
        net.input(0).iter_mut().zip(x[..end].iter().cycle()).for_each(|(a, b)| *a = *b);
        net.run()?;
        Ok(net.output(0).to_vec())
    }

    /// A voice from up to ten seconds of clean speech.
    pub fn voice(&mut self, x: &[f32], rate: u32) -> Result<FileVoice> {
        let (x24, x16) = (resample(x, rate, 24000, PLAIN), resample(x, rate, 16000, PLAIN));
        if x16.len() < TOKEN {
            return Err(VoiceError::Recording("The recording is empty.".into()));
        }
        let timbre = self.timbre(&x16)?;
        let (x24, x16) = ten_seconds(&x24, &x16);
        let tokens = self.tokens(&x16, |_| Ok(()))?;
        Ok(FileVoice { tokens: tokens.iter().map(|t| *t as f32).collect(), mel: voice_mel(&x24).into(), timbre: timbre.into() })
    }
}

impl Files {
    pub fn ear(&self) -> Result<Ear> {
        Ok(Ear { tokenizer: self.graph(Role::Tokenizer)?, timbre: Some(self.graph(Role::Timbre)?) })
    }

    /// Runs the voice's own clip through the flow and keeps what later frames attend to: 229 MB.
    fn remember(&self, voice: &FileVoice) -> Result<Vec<Memory>> {
        let clip = shape(Role::Prompt).free[0];
        let (mu, spk) = {
            // The clip is twice as long as a pass.
            let mut size = shape(Role::Encoder);
            (size.inputs[0], size.outputs[0], size.free) = (vec![1, PROMPT], vec![1, MELS, clip], vec![PROMPT]);
            let mut encoder = self.runtime.graph(super::FOLDER, &crate::runtime::GraphSpec { device: Default::default(), ..self.spec.encoder.clone() }, &size)?;
            encoder.input_i64(0).iter_mut().zip(&*voice.tokens).for_each(|(a, b)| *a = *b as i64);
            encoder.input(1).copy_from_slice(&voice.timbre);
            encoder.run()?;
            (encoder.output(0).to_vec(), encoder.output(1).to_vec())
        };
        let mut net = self.graph(Role::Prompt)?;
        let start: Vec<[f32; MELS]> = (0..clip as u64).map(|i| noise(u64::MAX - i)).collect();
        columns(start.iter(), clip, net.input(0));
        net.input(1).copy_from_slice(&mu);
        net.input(2).copy_from_slice(&spk);
        columns(voice.mel.as_chunks().0.iter(), clip, net.input(3));
        let mut steps = Vec::with_capacity(STEPS.len());
        for (from, to) in STEPS {
            (net.input(4)[0], net.input(5)[0]) = (from, to);
            net.run()?;
            steps.push(Memory { keys: net.output(1).to_vec(), values: net.output(2).to_vec(), tails: net.output(3).to_vec() });
            advance(&mut net, to - from);
        }
        Ok(steps)
    }
}

/// `x += dt * v`, the first input and the first output of the flow.
fn advance(net: &mut Graph, dt: f32) {
    let v = net.output(0).to_vec();
    net.input(0).iter_mut().zip(&v).for_each(|(x, v)| *x += dt * v);
}

/// What the flow knows of a voice in one step.
struct Memory {
    keys: Vec<f32>,
    values: Vec<f32>,
    tails: Vec<f32>,
}

/// Mel frames in, sound out. Every frame is made with the frames around it, so there are no seams.
struct Singer {
    vocoder: Graph,
    /// Frames that are not finished, after [`MARGIN`] frames that are.
    waiting: Vec<[f32; MELS]>,
    /// Samples at 24 kHz to leave out first.
    skip: usize,
    upsampler: Resampler,
    out: Vec<f32>,
}

impl Singer {
    fn start(&mut self, skip: usize, length: usize) {
        self.waiting = vec![[SILENT; MELS]; MARGIN];
        self.upsampler = Resampler::new(SECOND_24K as u32, RATE, SHARP);
        (self.skip, self.out) = (skip, Vec::with_capacity(length));
    }

    fn sing(&mut self) -> Result<()> {
        while self.waiting.len() >= VOCODED {
            // Out of silence the network makes -106 dBFS, for a tenth of a second of work.
            let silent = self.waiting[..VOCODED].iter().all(|f| *f == [SILENT; MELS]);
            if !silent {
                columns(self.waiting[..VOCODED].iter(), VOCODED, self.vocoder.input(0));
                self.vocoder.run()?;
            }
            static NOTHING: [f32; 480 * (VOCODED - 2 * MARGIN)] = [0.0; 480 * (VOCODED - 2 * MARGIN)];
            let y = if silent { &NOTHING } else { &self.vocoder.output(0)[480 * MARGIN..480 * (VOCODED - MARGIN)] };
            if !y.iter().all(|v| v.is_finite()) {
                return Err(VoiceError::Internal("the vocoder gave no usable sound".into()));
            }
            let skip = self.skip.min(y.len());
            self.skip -= skip;
            self.upsampler.push(&y[skip..], &mut self.out);
            self.waiting.drain(..VOCODED - 2 * MARGIN);
        }
        Ok(())
    }

    /// The whole sound, `length` samples.
    fn finish(&mut self, length: usize) -> Result<Vec<f32>> {
        while self.out.len() < length + 2 * 480 {
            self.waiting.resize(VOCODED, [SILENT; MELS]);
            self.sing()?;
        }
        self.out.truncate(length);
        Ok(std::mem::take(&mut self.out))
    }
}

pub struct FileConverter {
    files: Arc<Files>,
    ear: Ear,
    encoder: Graph,
    flow: Graph,
    singer: Singer,
    /// The last voice. Preparing one takes a second or two.
    voice: Option<(FileVoice, Vec<Memory>)>,
}

impl FileConverter {
    pub(super) fn new(files: Arc<Files>) -> Result<Self> {
        let [tokenizer, encoder, flow, vocoder] = [files.graph(Role::Tokenizer)?, files.graph(Role::Encoder)?, files.graph(Role::Flow)?, files.graph(Role::Vocoder)?];
        let singer = Singer { vocoder, waiting: Vec::new(), skip: 0, upsampler: Resampler::new(1, 1, SHARP), out: Vec::new() };
        Ok(Self { files, ear: Ear { tokenizer, timbre: None }, encoder, flow, singer, voice: None })
    }
}

impl FileEngine for FileConverter {
    /// The result has 48 kHz, but nothing above 12 kHz. `params` has no effect: the networks move the pitch to the
    /// voice's own by themselves, and shifting it before the conversion made the scores worse.
    fn convert(&mut self, audio: &[f32], rate: u32, voice: &Voice, _: Params, progress: &mut dyn FnMut(f32) -> ControlFlow<()>) -> Result<Converted> {
        let mut go_on = |p: f32| if progress(p).is_break() { Err(VoiceError::Cancelled) } else { Ok(()) };
        let voice = FileVoice::of(voice)?;
        if rate == 0 {
            return Err(VoiceError::Recording("The recording has no sample rate.".into()));
        }
        let length = (audio.len() as u64 * RATE as u64).div_ceil(rate as u64) as usize;
        if audio.is_empty() {
            return Ok(Converted { audio: Vec::new(), rate: RATE });
        }
        go_on(0.0)?;
        if self.voice.as_ref().is_none_or(|v| v.0 != voice) {
            // First free the memory of the old one.
            self.voice = None;
            self.voice = Some((voice.clone(), self.files.remember(&voice)?));
            go_on(0.0)?;
        }
        let memory = &self.voice.as_ref().ok_or_else(|| VoiceError::Internal("no voice".into()))?.1;

        // One broken sample would spread over its whole window.
        let broken = (!audio.iter().all(|v| v.abs() <= LARGEST)).then(|| audio.iter().map(|v| sane(*v, LARGEST)).collect::<Vec<_>>());
        let x = resample(broken.as_deref().unwrap_or(audio), rate, 16000, PLAIN);
        drop(broken);
        let mut tokens = vec![SILENCE; LEAD];
        tokens.extend(self.ear.tokens(&x, |p| go_on(LISTENING * p))?);
        let level = levels(&without_rumble(&x));
        drop(x);
        tokens[LEAD..].iter_mut().zip(quiet(&level, &level)).filter(|(_, quiet)| *quiet).for_each(|(t, _)| *t = SILENCE);

        self.singer.start(LEAD * TOKEN * 3 / 2, length + 2 * RATE as usize);
        self.encoder.input(1).copy_from_slice(&voice.timbre);
        let clip = voice.tokens[PROMPT - CLIP..].iter().map(|t| *t as i64);
        self.encoder.input_i64(0).iter_mut().zip(clip).for_each(|(a, b)| *a = b);
        // The newest finished frames, which the next pass sees again.
        let mut past = vec![[SILENT; MELS]; 2 * BACK];
        let (n, mut a) = (tokens.len(), 0);
        while a < n {
            let back = BACK.min(a);
            let b = if n - a <= FRAMES / 2 - back { n } else { a + SEEN - AHEAD - back };
            let seen: [i64; SEEN] = std::array::from_fn(|i| tokens.get(a - back + i).copied().unwrap_or(SILENCE));
            let made = if seen.iter().all(|t| *t == SILENCE) {
                vec![[SILENT; MELS]; 2 * (b - a)]
            } else {
                self.encoder.input_i64(0)[CLIP..].copy_from_slice(&seen);
                self.encoder.run()?;
                let start = 2 * (a - back) as u64;
                pass(&mut self.flow, &self.encoder, memory, start, &past[2 * (BACK - back)..])?;
                let x = self.flow.input(0);
                (2 * back..2 * (back + b - a)).map(|i| std::array::from_fn(|band| x[band * FRAMES + i])).collect()
            };
            past.extend_from_slice(&made);
            past.drain(..made.len());
            self.singer.waiting.extend(made);
            self.singer.sing()?;
            a = b;
            go_on(1.0 - (1.0 - LISTENING) * (n - a) as f32 / n as f32)?;
        }
        Ok(Converted { audio: self.singer.finish(length)?, rate: RATE })
    }
}

/// Runs the flow over the frames from `start` on. They end up in its first input. `past` holds the finished ones among them.
fn pass(flow: &mut Graph, encoder: &Graph, memory: &[Memory], start: u64, past: &[[f32; MELS]]) -> Result<()> {
    let start: Vec<[f32; MELS]> = (start..start + FRAMES as u64).map(noise).collect();
    columns(start.iter(), FRAMES, flow.input(0));
    for (row, all) in flow.input(1).as_chunks_mut::<FRAMES>().0.iter_mut().zip(encoder.output(0).as_chunks::<{ 2 * ENCODED }>().0) {
        row.copy_from_slice(&all[2 * CLIP..][..FRAMES]);
    }
    flow.input(2).copy_from_slice(encoder.output(1));
    flow.input(3).fill(0.0);
    columns(past.iter(), FRAMES, flow.input(3));
    for ((from, to), m) in STEPS.iter().zip(memory) {
        (flow.input(4)[0], flow.input(5)[0]) = (*from, *to);
        flow.input(6).copy_from_slice(&m.keys);
        flow.input(7).copy_from_slice(&m.values);
        flow.input(8).copy_from_slice(&m.tails);
        flow.run()?;
        advance(flow, to - from);
    }
    Ok(())
}
